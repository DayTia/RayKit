//! Launch Chaos's own VFB through installed V-Ray Standalone, not App SDK.
use crate::core::{self, Tool};
use eframe::egui::{self, Id, Modal, RichText};
use std::{
    fs,
    io,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver, TryRecvError},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use windows_sys::Win32::{
    Foundation::{HWND, LPARAM},
    UI::WindowsAndMessaging::{EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible},
};

const STARTUP_TIMEOUT: Duration = Duration::from_secs(30);

// No camera, geometry, includes, assets, history settings, or output filename.
const SCENE: &str = "SettingsOutput raykitVfbOutput {\n  img_width=16;\n  img_height=16;\n  img_file=\"\";\n}\n";
const SCENE_NAME: &str = "raykit-vfb-bootstrap.vrscene";
const VFB_ARGS: &[&str] = &[
    "-sceneFile=raykit-vfb-bootstrap.vrscene",
    "-display=1", "-autoClose=0", "-setFocus=1", "-numThreads=1", "-rtEngine=0",
];
const CLI_ENV: &[&str] = &["VRAY_CMD_PREFIX", "VRAY_CMD_PREFIX_x64", "VRAY_CMD_SUFFIX", "VRAY_CMD_SUFFIX_x64"];

struct Stage(PathBuf);
impl Stage {
    fn create() -> io::Result<Self> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
        let path = std::env::temp_dir().join(format!("RayKit-VFB-{}-{now}", std::process::id()));
        fs::create_dir(&path)?;
        let stage = Self(path);
        fs::write(stage.0.join(SCENE_NAME), SCENE)?;
        Ok(stage)
    }
}
impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.0.join(SCENE_NAME));
        let _ = fs::remove_dir(&self.0);
    }
}

fn prepare(executable: &Path, stage: &Stage) -> Command {
    let mut command = Command::new(executable);
    command.current_dir(&stage.0).args(VFB_ARGS)
        // CREATE_NO_WINDOW avoids a console, unlike SW_HIDE which hides the VFB too.
        .creation_flags(0x0800_0000)
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    for name in CLI_ENV { command.env_remove(name); }
    command
}

fn is_vfb_title(title: &str) -> bool {
    title.to_ascii_lowercase().starts_with("v-ray frame buffer")
}

fn has_visible_vfb(pid: u32) -> bool {
    struct Search { pid: u32, found: bool }
    unsafe extern "system" fn visit(hwnd: HWND, param: LPARAM) -> i32 {
        // EnumWindows invokes this synchronously while the stack context is alive.
        let search = unsafe { &mut *(param as *mut Search) };
        let mut owner_pid = 0;
        unsafe { GetWindowThreadProcessId(hwnd, &mut owner_pid) };
        if owner_pid == search.pid && unsafe { IsWindowVisible(hwnd) } != 0 {
            let mut title = [0u16; 256];
            let len = unsafe { GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32) };
            if len > 0 && is_vfb_title(&String::from_utf16_lossy(&title[..len as usize])) {
                search.found = true;
                return 0;
            }
        }
        1
    }
    let mut search = Search { pid, found: false };
    unsafe { EnumWindows(Some(visit), &mut search as *mut Search as LPARAM) };
    search.found
}

enum LaunchEvent {
    WindowVisible,
    StartupUnconfirmed,
    Finished(Result<(), String>),
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum LaunchPhase {
    #[default]
    Idle,
    Opening,
    Visible,
    Unconfirmed,
}

#[derive(Default)]
pub(crate) struct NativeVfb {
    result: Option<Receiver<LaunchEvent>>,
    phase: LaunchPhase,
    error: Option<String>,
}

impl NativeVfb {
    pub(crate) fn preview_setup(&mut self) {
        self.error = Some("V-Ray Standalone (vray.exe) was not found. Select your V-Ray installation in Settings and try again.".into());
    }

    pub(crate) fn running(&self) -> bool { self.result.is_some() }

    pub(crate) fn opening(&self) -> bool { self.phase == LaunchPhase::Opening }

    pub(crate) fn startup_unconfirmed(&self) -> bool { self.phase == LaunchPhase::Unconfirmed }

    pub(crate) fn hint(&self) -> &'static str {
        match self.phase {
            LaunchPhase::Idle => "Open the native V-Ray Frame Buffer. Uses a V-Ray license and a blank 16 × 16 CPU frame.",
            LaunchPhase::Opening => "Opening V-Ray Frame Buffer…",
            LaunchPhase::Visible => "V-Ray Frame Buffer is already open",
            LaunchPhase::Unconfirmed => "V-Ray is still running, but the Frame Buffer window was not found. Check V-Ray Standalone.",
        }
    }

    pub(crate) fn open(&mut self, selected: &str, detected: Option<PathBuf>, ctx: &egui::Context) {
        if self.running() { return; }
        self.error = None;
        let selected = selected.trim();
        let root = (!selected.is_empty()).then(|| PathBuf::from(selected));
        let ctx = ctx.clone();
        let (tx, rx) = mpsc::channel();
        match std::thread::Builder::new().name("raykit-native-vfb".into()).spawn(move || {
            let result = (|| {
                let executable = match root {
                    Some(ref path) if path.is_absolute() && path.is_dir() => detected
                        .filter(|p| p.is_absolute() && p.is_file())
                        .or_else(|| core::discover(Tool::Render, Some(path))),
                    Some(_) => None,
                    None => detected.filter(|p| p.is_absolute() && p.is_file())
                        .or_else(|| core::discover(Tool::Render, None)),
                }.ok_or("V-Ray Standalone (vray.exe) was not found. Select your V-Ray installation in Settings and try again.")?;
                let stage = Stage::create().map_err(|error| format!("Could not prepare the blank VFB frame: {error}"))?;
                let mut child = prepare(&executable, &stage).spawn()
                    .map_err(|error| format!("Could not run V-Ray Standalone: {error}"))?;
                let started_at = Instant::now();
                let mut visible = false;
                let mut timed_out = false;
                loop {
                    let exit = if visible {
                        child.wait().map(Some)
                    } else {
                        child.try_wait()
                    }.map_err(|error| format!("Could not monitor V-Ray Standalone: {error}"))?;
                    if let Some(exit) = exit {
                        if !exit.success() {
                            return Err(format!("V-Ray Standalone exited ({exit}). Check the V-Ray license and the installation selected in Settings."));
                        }
                        if !visible {
                            return Err("V-Ray Standalone exited before RayKit detected the Frame Buffer window.".into());
                        }
                        return Ok(());
                    }
                    if has_visible_vfb(child.id()) {
                        visible = true;
                        let _ = tx.send(LaunchEvent::WindowVisible);
                        ctx.request_repaint();
                        continue;
                    }
                    if !timed_out && started_at.elapsed() >= STARTUP_TIMEOUT {
                        timed_out = true;
                        let _ = tx.send(LaunchEvent::StartupUnconfirmed);
                        ctx.request_repaint();
                    }
                    std::thread::sleep(Duration::from_millis(if timed_out { 1000 } else { 100 }));
                }
            })();
            let _ = tx.send(LaunchEvent::Finished(result));
            ctx.request_repaint();
        }) {
            Ok(_) => { self.result = Some(rx); self.phase = LaunchPhase::Opening; }
            Err(error) => self.error = Some(format!("Could not start the VFB launcher: {error}")),
        }
    }

    pub(crate) fn poll(&mut self) {
        while let Some(event) = self.result.as_ref().map(Receiver::try_recv) {
            match event {
                Ok(LaunchEvent::WindowVisible) => self.phase = LaunchPhase::Visible,
                Ok(LaunchEvent::StartupUnconfirmed) => self.phase = LaunchPhase::Unconfirmed,
                Ok(LaunchEvent::Finished(outcome)) => {
                    self.result = None;
                    self.phase = LaunchPhase::Idle;
                    self.error = outcome.err();
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.result = None;
                    self.phase = LaunchPhase::Idle;
                    self.error = Some("The VFB launcher stopped unexpectedly.".into());
                }
            }
        }
    }

    pub(crate) fn show(&mut self, ctx: &egui::Context) {
        let Some(error) = &self.error else { return; };
        let response = Modal::new(Id::new("raykit-native-vfb-error")).show(ctx, |ui| {
            ui.set_width(350.);
            ui.label(RichText::new("Couldn't open V-Ray Frame Buffer").size(17.).strong().color(egui::Color32::from_rgb(232, 240, 242)));
            ui.add_space(6.);
            ui.label(RichText::new(error).color(egui::Color32::from_rgb(202, 213, 218)));
            ui.add_space(10.);
            ui.button("Close").clicked()
        });
        if response.inner || response.should_close() { self.error = None; }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indicator_stops_when_window_is_visible_without_allowing_a_second_launch() {
        let (tx, rx) = mpsc::channel();
        let mut vfb = NativeVfb { result: Some(rx), phase: LaunchPhase::Opening, error: None };
        assert!(vfb.opening());
        tx.send(LaunchEvent::WindowVisible).unwrap();
        vfb.poll();
        assert!(!vfb.opening());
        assert!(vfb.running());
        tx.send(LaunchEvent::Finished(Ok(()))).unwrap();
        vfb.poll();
        assert!(!vfb.running());
        assert!(vfb.error.is_none());
    }

    #[test]
    fn timeout_stops_animation_and_late_window_and_error_are_still_reported() {
        let (tx, rx) = mpsc::channel();
        let mut vfb = NativeVfb { result: Some(rx), phase: LaunchPhase::Opening, error: None };
        tx.send(LaunchEvent::StartupUnconfirmed).unwrap();
        vfb.poll();
        assert!(!vfb.opening());
        assert!(vfb.running());
        assert!(vfb.hint().contains("not found"));
        tx.send(LaunchEvent::WindowVisible).unwrap();
        vfb.poll();
        assert!(vfb.hint().contains("already open"));
        tx.send(LaunchEvent::Finished(Err("license error".into()))).unwrap();
        vfb.poll();
        assert!(!vfb.running());
        assert_eq!(vfb.error.as_deref(), Some("license error"));
    }

    #[test]
    fn recognizes_chaos_frame_buffer_title() {
        assert!(is_vfb_title("V-Ray Frame Buffer"));
        assert!(is_vfb_title("V-Ray Frame Buffer - History"));
        assert!(!is_vfb_title("V-Ray License Server"));
        assert!(!is_vfb_title("RayKit"));
    }

    #[test]
    fn fixed_blank_cpu_scene_has_no_external_inputs_or_outputs() {
        let stage = Stage::create().unwrap();
        let file = stage.0.join(SCENE_NAME);
        assert_eq!(fs::read_to_string(&file).unwrap(), SCENE);
        assert!(SCENE.contains("img_file=\"\""));
        assert!(!SCENE.contains("#include"));
        let command = prepare(Path::new(r"C:\Program Files\Chaos\vray.exe"), &stage);
        assert!(command.get_args().eq(VFB_ARGS.iter().copied()));
        assert_eq!(command.get_current_dir(), Some(stage.0.as_path()));
        for key in CLI_ENV {
            assert!(command.get_envs().any(|(name, value)| name == *key && value.is_none()));
        }
        drop(stage);
        assert!(!file.exists());
    }
}

//! Explicit, bounded checks of two fixed informational CLI commands.
//! Output describes advertised interfaces; it does not test licenses, GPUs or renders.
use crate::core::DenoiserEngine;
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

const MAX_BYTES: u64 = 64 * 1024;
const TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub renderer: ToolCheck,
    pub denoiser: ToolCheck,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolCheck {
    Missing,
    Error(String),
    Renderer {
        version: String,
    },
    Denoiser {
        engines: Vec<&'static str>,
        temporal: bool,
        upscale: bool,
        prefilter: bool,
        hidden_preview: bool,
        render_elements: bool,
    },
}

impl Report {
    /// A shareable snapshot drawn only from the interpreted version and help.
    /// Do not add paths, host identifiers, raw tool output or error strings.
    pub fn shareable_text(&self) -> String {
        use std::fmt::Write as _;

        let mut text = format!(
            "RayKit installation report (RayKit {})\n\n",
            env!("CARGO_PKG_VERSION")
        );
        let status = |result: &ToolCheck| match result {
            ToolCheck::Missing => "Executable not found in the selected installation",
            ToolCheck::Error(_) => "Check failed",
            _ => "No recognized result",
        };
        match &self.renderer {
            ToolCheck::Renderer { version } if valid_version(version) => {
                let _ = writeln!(text, "V-Ray Standalone: {version}");
            }
            result => {
                let _ = writeln!(text, "V-Ray Standalone: {}", status(result));
            }
        }
        match &self.denoiser {
            ToolCheck::Denoiser {
                engines,
                temporal,
                upscale,
                prefilter,
                hidden_preview,
                render_elements,
            } => {
                text.push_str("Denoiser: Help read\n");
                let listed = |value| if value { "Listed" } else { "Not listed" };
                for (title, present) in [
                    (
                        "V-Ray (explicit engine selector)",
                        engines.contains(&"vray"),
                    ),
                    ("NVIDIA AI", engines.contains(&"nvidia")),
                    ("Intel Open Image Denoise", engines.contains(&"intel")),
                    ("Temporal", *temporal),
                    ("2x upscaling", *upscale),
                    ("Prefilter", *prefilter),
                    ("Hide external preview", *hidden_preview),
                    ("Select render elements", *render_elements),
                ] {
                    let _ = writeln!(text, "  {title}: {}", listed(present));
                }
                if !engines.contains(&"vray") {
                    text.push_str("  Classic V-Ray may still be the executable default.\n");
                }
            }
            result => {
                let _ = writeln!(text, "Denoiser: {}", status(result));
            }
        }
        text.push_str("\nVersion and help only. No license, hardware, or render test.");
        text
    }
}

fn valid_version(value: &str) -> bool {
    value.len() <= 24
        && value.contains('.')
        && value
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|c| c.is_ascii_digit()))
}

/// Only a recognized help response can limit the options. A missing, failed,
/// or skipped check is not proof that a particular option is unsupported.
pub fn denoise_gate(
    report: Option<&Report>,
    engine: DenoiserEngine,
    want_upscale: bool,
    want_prefilter: bool,
) -> Option<&'static str> {
    let ToolCheck::Denoiser {
        engines,
        upscale,
        prefilter,
        ..
    } = &report?.denoiser
    else {
        return None;
    };
    match engine {
        DenoiserEngine::Vray => None,
        DenoiserEngine::Nvidia if !engines.contains(&"nvidia") => {
            Some("This installation does not list NVIDIA AI in Denoiser help.")
        }
        DenoiserEngine::Intel if !engines.contains(&"intel") => {
            Some("This installation does not list Intel Open Image Denoise in Denoiser help.")
        }
        DenoiserEngine::Nvidia if want_upscale && !upscale => {
            Some("This installation does not list 2× upscaling.")
        }
        DenoiserEngine::Intel if want_prefilter && !prefilter => {
            Some("This installation does not list prefiltering.")
        }
        _ => None,
    }
}

pub fn denoise_hidden_preview_gate(report: Option<&Report>) -> Option<&'static str> {
    matches!(&report?.denoiser, ToolCheck::Denoiser { hidden_preview: false, .. })
        .then_some("This installation does not list a way to hide the external Denoiser window. Select a different installation to run inside RayKit.")
}

pub fn denoise_render_elements_ready(report: Option<&Report>) -> bool {
    report.is_some_and(|r| matches!(r.denoiser, ToolCheck::Denoiser { render_elements: true, .. }))
}

#[derive(Clone, Copy)]
enum Probe {
    Renderer,
    Denoiser,
}
impl Probe {
    fn spec(self) -> (&'static str, &'static str) {
        match self {
            Self::Renderer => ("vray", "-version"),
            Self::Denoiser => ("vdenoise", "-help"),
        }
    }
}

pub struct CheckJob {
    pub result: mpsc::Receiver<Report>,
    cancel: Arc<AtomicBool>,
}
impl Drop for CheckJob {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

pub fn begin(
    renderer: Option<PathBuf>,
    denoiser: Option<PathBuf>,
    wake: impl FnOnce() + Send + 'static,
) -> Result<CheckJob, String> {
    let (send, result) = mpsc::sync_channel(1);
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel = Arc::clone(&cancel);
    thread::Builder::new()
        .name("raykit-installation-check".into())
        .spawn(move || {
            let report = Report {
                renderer: check(renderer.as_deref(), Probe::Renderer, &worker_cancel),
                denoiser: check(denoiser.as_deref(), Probe::Denoiser, &worker_cancel),
            };
            let _ = send.send(report);
            wake();
        })
        .map_err(|err| format!("Could not start the installation check: {err}"))?;
    Ok(CheckJob { result, cancel })
}

fn check(path: Option<&Path>, probe: Probe, cancel: &AtomicBool) -> ToolCheck {
    let Some(path) = path else {
        return ToolCheck::Missing;
    };
    match observed(path, probe, cancel).and_then(|(code, body)| interpret(probe, code, &body)) {
        Ok(info) => info,
        Err(message) => ToolCheck::Error(message),
    }
}

fn observed(
    path: &Path,
    probe: Probe,
    cancel: &AtomicBool,
) -> Result<(Option<i32>, String), String> {
    let (stem, arg) = probe.spec();
    if cancel.load(Ordering::Acquire) {
        return Err("Check stopped.".into());
    }
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    let expected = if cfg!(windows) {
        format!("{stem}.exe")
    } else {
        stem.to_owned()
    };
    if !path.is_absolute()
        || !name.eq_ignore_ascii_case(&expected)
        || !fs::metadata(path).is_ok_and(|metadata| metadata.is_file())
    {
        return Err("Selected executable is unavailable. Rescan the V-Ray installation.".into());
    }
    let mut command = Command::new(path);
    command
        .arg(arg)
        .env_remove("VRAY_CMD_PREFIX")
        .env_remove("VRAY_CMD_PREFIX_x64")
        .env_remove("VRAY_CMD_SUFFIX")
        .env_remove("VRAY_CMD_SUFFIX_x64")
        .env_remove("VRAY_PATH_REMAP_FILEPATH")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(parent) = path.parent() {
        command.current_dir(parent);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = command
        .spawn()
        .map_err(|err| format!("Could not open the tool's information command: {err}"))?;
    let mut collect = || -> Result<(Option<i32>, String), String> {
        let stdout = child
            .stdout
            .take()
            .ok_or("Could not capture tool output.")?;
        let stderr = child
            .stderr
            .take()
            .ok_or("Could not capture tool diagnostics.")?;
        let (tx, rx) = mpsc::sync_channel(2);
        capture(stdout, tx.clone())?;
        capture(stderr, tx)?;
        let deadline = Instant::now() + TIMEOUT;
        let status = loop {
            if cancel.load(Ordering::Acquire) {
                return Err("Check stopped.".into());
            }
            if Instant::now() >= deadline {
                return Err("The information command took too long.".into());
            }
            if let Some(status) = child
                .try_wait()
                .map_err(|err| format!("Could not wait for the tool: {err}"))?
            {
                break status;
            }
            thread::sleep(Duration::from_millis(20));
        };
        let mut combined = String::new();
        for _ in 0..2 {
            let data = rx
                .recv_timeout(Duration::from_millis(300))
                .map_err(|_| "The tool did not close its output streams.")??;
            if data.len() as u64 > MAX_BYTES {
                return Err("Tool information output was too long.".into());
            }
            combined.push_str(&String::from_utf8_lossy(&data));
            combined.push('\n');
        }
        Ok((status.code(), combined))
    };
    let result = collect();
    if !matches!(child.try_wait(), Ok(Some(_))) {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

fn capture(
    input: impl Read + Send + 'static,
    tx: mpsc::SyncSender<Result<Vec<u8>, String>>,
) -> Result<(), String> {
    thread::Builder::new()
        .name("raykit-check-output".into())
        .spawn(move || {
            let mut bytes = Vec::new();
            let result = input
                .take(MAX_BYTES + 1)
                .read_to_end(&mut bytes)
                .map(|_| bytes)
                .map_err(|_| "Could not read the tool information.".to_owned());
            let _ = tx.send(result);
        })
        .map(|_| ())
        .map_err(|_| "Could not read the tool information.".into())
}

fn interpret(probe: Probe, code: Option<i32>, body: &str) -> Result<ToolCheck, String> {
    match probe {
        Probe::Renderer if code == Some(0) && body.contains("V-Ray Standalone, version ") => {
            let version = body.lines().find_map(|line| {
                let (_, tail) = line.split_once("V-Ray core version is ")?;
                let value = tail.split_whitespace().next()?;
                valid_version(value).then(|| value.to_owned())
            });
            version
                .map(|version| ToolCheck::Renderer { version })
                .ok_or_else(|| "The tool did not report a recognized Standalone version.".into())
        }
        Probe::Denoiser if matches!(code, Some(0 | 1)) => {
            let lower = body.to_ascii_lowercase();
            let flag = |wanted: &str| {
                lower
                    .lines()
                    .any(|line| line.trim_start().starts_with(wanted))
            };
            if !lower.lines().any(|line| line.trim().eq("usage:"))
                || !(flag("-inputfile") || flag("-display="))
            {
                return Err("The tool did not return recognized Denoiser help.".into());
            }
            let engines = lower
                .lines()
                .find_map(|line| {
                    let choices = line
                        .trim_start()
                        .strip_prefix("-engine=")?
                        .split_whitespace()
                        .next()?;
                    let fields: Vec<_> = choices
                        .split(|c: char| !c.is_ascii_alphanumeric())
                        .collect();
                    Some(
                        ["vray", "nvidia", "intel"]
                            .into_iter()
                            .filter(|candidate| fields.contains(candidate))
                            .collect(),
                    )
                })
                .unwrap_or_default();
            Ok(ToolCheck::Denoiser {
                engines,
                temporal: flag("-temporalmode="),
                upscale: flag("-upscalemode="),
                prefilter: flag("-prefilter="),
                hidden_preview: flag("-display="),
                render_elements: flag("-denoiseelements="),
            })
        }
        _ => Err("The information command could not be verified for this executable.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renderer_version_requires_vendor_banner_and_success() {
        let good =
            "V-Ray Standalone, version 7, update 4 DR2 for x64\nV-Ray core version is 7.40.06\n";
        assert_eq!(
            interpret(Probe::Renderer, Some(0), good),
            Ok(ToolCheck::Renderer {
                version: "7.40.06".into()
            })
        );
        assert!(interpret(Probe::Renderer, Some(1), good).is_err());
        assert!(interpret(Probe::Renderer, Some(0), "not the V-Ray executable").is_err());
    }

    #[test]
    fn accepts_real_help_exit_code_without_guessing_unlisted_features() {
        let advertised = "Usage:\n    -engine={vray|nvidia|intel} - choose mode\n   -display=0/1\n    -temporalMode=0/1\n    -upscaleMode=0/1\n    -prefilter=0/1\n    -denoiseElements=Name\n";
        let expect = ToolCheck::Denoiser {
            engines: vec!["vray", "nvidia", "intel"],
            temporal: true,
            upscale: true,
            prefilter: true,
            hidden_preview: true,
            render_elements: true,
        };
        assert_eq!(interpret(Probe::Denoiser, Some(1), advertised), Ok(expect));
        let legacy = "Usage:\n    -inputFile=example.exr\n    -display=0/1\nUse the phrase upscaleMode below.";
        assert_eq!(
            interpret(Probe::Denoiser, Some(0), legacy),
            Ok(ToolCheck::Denoiser {
                engines: vec![],
                temporal: false,
                upscale: false,
                prefilter: false,
                hidden_preview: true,
                render_elements: false,
            })
        );
        assert!(interpret(Probe::Denoiser, Some(1), "Usage: other tool\n-engine foo").is_err());
        assert!(interpret(Probe::Denoiser, Some(9), advertised).is_err());
    }

    fn with_help(help: &str) -> Report {
        Report {
            renderer: ToolCheck::Missing,
            denoiser: interpret(Probe::Denoiser, Some(1), help).unwrap(),
        }
    }

    #[test]
    fn legacy_help_allows_classic_default_but_not_unlisted_engines() {
        let legacy = with_help("Usage:\n-inputFile=example.exr\n-display=0/1");
        assert!(denoise_gate(Some(&legacy), DenoiserEngine::Vray, false, false).is_none());
        for engine in [DenoiserEngine::Nvidia, DenoiserEngine::Intel] {
            assert!(denoise_gate(Some(&legacy), engine, false, false).is_some());
        }
        assert!(denoise_hidden_preview_gate(Some(&legacy)).is_none());
    }

    #[test]
    fn extras_are_gated_per_engine_but_unknown_capabilities_do_not_disable_them() {
        let modern = with_help(
            "Usage:\n-inputFile=example.exr\n-engine={vray|nvidia|intel}\n-display=0/1\n-prefilter=0/1",
        );
        assert!(denoise_gate(Some(&modern), DenoiserEngine::Nvidia, false, true).is_none());
        assert!(denoise_gate(Some(&modern), DenoiserEngine::Nvidia, true, false).is_some());
        assert!(denoise_gate(Some(&modern), DenoiserEngine::Intel, true, true).is_none());
        let failed = Report {
            renderer: ToolCheck::Missing,
            denoiser: ToolCheck::Error("No recognized output".into()),
        };
        for report in [None, Some(&failed)] {
            assert!(denoise_gate(report, DenoiserEngine::Nvidia, true, false).is_none());
            assert!(denoise_hidden_preview_gate(report).is_none());
        }
    }

    #[test]
    fn lack_of_hidden_preview_blocks_runs_independently_of_engine_choice() {
        let no_display = with_help("Usage:\n-inputFile=example.exr\n-engine={vray|nvidia|intel}");
        assert!(denoise_gate(Some(&no_display), DenoiserEngine::Intel, false, false).is_none());
        assert!(denoise_hidden_preview_gate(Some(&no_display)).is_some());
    }

    #[test]
    fn shareable_report_distinguishes_missing_from_not_listed() {
        let mut report =
            with_help("Usage:\n-inputFile=example.exr\n-engine={vray|nvidia}\n-display=0/1");
        report.renderer = ToolCheck::Renderer {
            version: "7.40.05".into(),
        };
        let text = report.shareable_text();
        for item in [
            "V-Ray Standalone: 7.40.05",
            "NVIDIA AI: Listed",
            "Intel Open Image Denoise: Not listed",
            "Hide external preview: Listed",
            "Prefilter: Not listed",
            "No license, hardware, or render test",
        ] {
            assert!(text.contains(item), "missing {item}");
        }
        let absent = Report {
            renderer: ToolCheck::Missing,
            denoiser: ToolCheck::Missing,
        }
        .shareable_text();
        assert!(absent.contains("Denoiser: Executable not found"));
        assert!(!absent.contains("Not listed"));
    }

    #[test]
    fn shareable_report_never_leaks_paths_or_raw_tool_strings() {
        let mut report = Report {
            renderer: ToolCheck::Renderer {
                version: "/private/project".into(),
            },
            denoiser: ToolCheck::Error("C:\\Users\\Private\\render".into()),
        };
        let text = report.shareable_text();
        assert!(!text.contains("private"));
        assert!(!text.contains("Users"));
        assert!(text.contains("Denoiser: Check failed"));
        report.denoiser = ToolCheck::Denoiser {
            engines: vec!["nvidia", "/hidden"],
            temporal: false,
            upscale: true,
            prefilter: false,
            hidden_preview: true,
            render_elements: false,
        };
        assert!(!report.shareable_text().contains("/hidden"));
    }

    #[test]
    fn missing_binaries_do_not_trigger_fallback_discovery() {
        let job = begin(None, None, || {}).unwrap();
        assert_eq!(
            job.result.recv_timeout(Duration::from_secs(2)).unwrap(),
            Report {
                renderer: ToolCheck::Missing,
                denoiser: ToolCheck::Missing
            }
        );
    }

    #[cfg(unix)]
    #[test]
    fn check_job_handles_partial_removed_and_hung_installations() {
        use std::os::unix::fs::PermissionsExt;

        let root = std::env::temp_dir().join(format!(
            "raykit-check-fixture-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let guard = Cleanup(root);
        let renderer = guard.0.join("vray");
        let denoiser = guard.0.join("vdenoise");
        let write_script = |path: &Path, script: &str| {
            fs::write(path, script).unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        };
        write_script(
            &renderer,
            "#!/bin/sh\n[ \"$1\" = -version ] || exit 9\nprintf '%s\\n' 'V-Ray Standalone, version 7' 'V-Ray core version is 7.40.06' \"$PWD\" PRIVATE-TOOL-OUTPUT\n",
        );
        let run_check = |renderer, denoiser| {
            begin(renderer, denoiser, || {})
                .unwrap()
                .result
                .recv_timeout(TIMEOUT + Duration::from_secs(3))
                .unwrap()
        };
        let partial = run_check(Some(renderer.clone()), None);
        assert_eq!(partial.renderer, ToolCheck::Renderer { version: "7.40.06".into() });
        assert_eq!(partial.denoiser, ToolCheck::Missing);
        let export = partial.shareable_text();
        assert!(export.contains("V-Ray Standalone: 7.40.06"));
        assert!(export.contains("Denoiser: Executable not found"));

        fs::remove_file(&renderer).unwrap();
        write_script(
            &denoiser,
            "#!/bin/sh\n[ \"$1\" = -help ] || exit 9\nprintf '%s\\n' \"$PWD\" PRIVATE-TOOL-OUTPUT >&2\nexec /bin/sleep 60\n",
        );
        let hung = run_check(Some(renderer), Some(denoiser));
        assert!(matches!(&hung.renderer, ToolCheck::Error(reason) if reason.contains("unavailable")));
        assert!(matches!(&hung.denoiser, ToolCheck::Error(reason) if reason.contains("took too long")));
        let hung_export = hung.shareable_text();
        assert!(hung_export.contains("V-Ray Standalone: Check failed"));
        assert!(hung_export.contains("Denoiser: Check failed"));
        for export in [&export, &hung_export] {
            assert!(!export.contains("PRIVATE-TOOL-OUTPUT"));
            assert!(!export.contains(guard.0.to_str().unwrap()));
        }
    }

    #[test]
    #[ignore = "requires local Chaos V-Ray binaries; only queries -version and -help"]
    fn chaos_selected_installation_advertises_known_capabilities() {
        use crate::core::{Tool, discover};
        let folder =
            PathBuf::from(std::env::var_os("RAYKIT_CHAOS_TOOLS").expect("selected V-Ray root"));
        let job = begin(
            discover(Tool::Render, Some(&folder)),
            discover(Tool::Denoise, Some(&folder)),
            || {},
        )
        .unwrap();
        let report = job.result.recv_timeout(Duration::from_secs(25)).unwrap();
        eprintln!("{report:?}");
        assert!(matches!(report.renderer, ToolCheck::Renderer { .. }));
        assert!(
            matches!(&report.denoiser,ToolCheck::Denoiser{engines,hidden_preview:true,..} if engines.contains(&"vray"))
        );
        let text = report.shareable_text();
        assert!(text.contains("V-Ray Standalone: "));
        assert!(text.contains("Hide external preview: Listed"));
        assert!(!text.contains(folder.to_string_lossy().as_ref()));
        let root = std::env::temp_dir().join(format!(
            "raykit-installation-report-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let path = root.join("raykit-installation.txt");
        crate::core::publish_transcript(&path, &text).unwrap();
        assert!(crate::core::publish_transcript(&path, "replacement").is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), format!("{text}\n"));
        fs::remove_file(path).unwrap();
        fs::remove_dir(root).unwrap();
    }
}

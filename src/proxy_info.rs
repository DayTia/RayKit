//! Read VRMesh metadata using the selected installation's headless converter.
use super::{Event, MAX_EVENT_BUFFER, Stage, Tool, cancel_check, extension,
    has_wildcards, is_executable, monitor};
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, atomic::AtomicBool, mpsc::{self, Receiver}},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Debug, PartialEq)]
pub struct Info {
    pub frames: u64,
    pub voxels: u64,
    pub triangles: u64,
    pub preview_triangles: Option<u64>,
    pub bounds: Option<([f64; 3], [f64; 3])>,
}

pub struct Inspection {
    pub cancel: Arc<AtomicBool>,
    pub result: Receiver<Result<Info, String>>,
}

const FORMAT_ERROR: &str = "V-Ray returned no recognizable metadata for the selected VRMesh.";

fn comparable_path(path: &str) -> String {
    path.replace('\\', "/").trim_start_matches("//?/").to_owned()
}

impl Info {
    fn parse(input: &Path, lines: impl Iterator<Item = String>) -> Result<Self, String> {
        let expected = comparable_path(&input.to_string_lossy());
        let mut header = false;
        let mut frames = None;
        let mut voxels = None;
        let mut triangles = None;
        let mut preview_triangles = None;
        let mut bounds = None;
        for line in lines {
            let line = line.trim();
            if let Some(path) = line.strip_prefix("Information for \"").and_then(|s| s.strip_suffix('"')) {
                if header || comparable_path(path) != expected {
                    return Err(FORMAT_ERROR.into());
                }
                header = true;
            } else if header {
                let (name, value) = match line.split_once(':') { Some(pair) => pair, None => continue };
                let target = match name {
                    "Number of frames" => &mut frames,
                    "Number of voxels" => &mut voxels,
                    "Total number of triangles" => &mut triangles,
                    "Preview triangles" => &mut preview_triangles,
                    "File bounding box" => {
                        if bounds.is_some() { return Err(FORMAT_ERROR.into()); }
                        bounds = read_bounds(value.trim());
                        continue;
                    }
                    _ => continue,
                };
                if target.is_some() { return Err(FORMAT_ERROR.into()); }
                let raw = value.trim();
                *target = (!raw.is_empty() && raw.bytes().all(|b| b.is_ascii_digit()))
                    .then(|| raw.parse::<u64>().ok()).flatten();
            }
        }
        let (Some(frames @ 1..), Some(voxels), Some(triangles)) = (frames, voxels, triangles) else {
            return Err(FORMAT_ERROR.into());
        };
        Ok(Self { frames, voxels, triangles, preview_triangles, bounds })
    }
}

fn read_bounds(value: &str) -> Option<([f64; 3], [f64; 3])> {
    fn point(raw: &str) -> Option<[f64; 3]> {
        let mut parts = raw.strip_prefix('[')?.strip_suffix(']')?.split(',');
        let mut coords = [0.0; 3];
        for item in &mut coords {
            *item = parts.next()?.trim().parse::<f64>().ok().filter(|x| x.is_finite())?;
        }
        parts.next().is_none().then_some(coords)
    }
    let (min, max) = value.split_once(" - ")?;
    let (min, max) = (point(min)?, point(max)?);
    (0..3).all(|i| min[i] <= max[i]).then_some((min, max))
}

fn plain_drive(path: &Path, canonical: bool) -> bool {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        path.is_absolute() && matches!(path.components().next(), Some(Component::Prefix(p)) if
            matches!(p.kind(), Prefix::Disk(_)) || canonical && matches!(p.kind(), Prefix::VerbatimDisk(_)))
    }
    #[cfg(not(windows))]
    {
        let _ = canonical;
        path.is_absolute() && !path.to_string_lossy().starts_with("//")
    }
}

#[cfg(windows)]
fn local_volume(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    let Some(Component::Prefix(prefix)) = path.components().next() else { return false; };
    let (Prefix::Disk(drive) | Prefix::VerbatimDisk(drive)) = prefix.kind() else { return false; };
    #[link(name = "kernel32")]
    unsafe extern "system" { fn GetDriveTypeW(root: *const u16) -> u32; }
    let root = [u16::from(drive), u16::from(b':'), 92, 0];
    matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, 2 | 3 | 5 | 6)
}

#[cfg(not(windows))]
fn local_volume(_: &Path) -> bool { true }

pub(super) fn valid_input_path(path: &Path) -> bool {
    plain_drive(path, false) && extension(path) == "vrmesh" && !has_wildcards(path)
        && path.to_str().is_some_and(|s| !s.contains('"') && !s.chars().any(char::is_control))
}

pub(super) fn existing_local_proxy(path: &Path) -> Result<PathBuf, String> {
    if !valid_input_path(path) || !local_volume(path) {
        return Err("Choose a VRMesh on a local drive, not a mapped network drive.".into());
    }
    let resolved = path.canonicalize().map_err(|_| "VRMesh file not found.")?;
    if !plain_drive(&resolved, true) || !local_volume(&resolved) || !resolved.is_file() {
        return Err("Choose one existing .vrmesh file on a local drive.".into());
    }
    Ok(resolved)
}

pub fn start(exe: PathBuf, input: PathBuf) -> Result<Inspection, String> {
    if !is_executable(Tool::Mesh, &exe) || !exe.is_absolute() {
        return Err("Choose a V-Ray installation containing ply2vrmesh.".into());
    }
    if !valid_input_path(&input) {
        return Err("Choose one .vrmesh file on a local drive.".into());
    }
    let (send, result) = mpsc::sync_channel(1);
    let cancel = Arc::new(AtomicBool::new(false));
    let worker = Arc::clone(&cancel);
    thread::Builder::new().name("raykit-vrmesh-info".into()).spawn(move || {
        let report = (|| {
            cancel_check(&worker)?;
            existing_local_proxy(&input)?;
            let stage = Stage::new(&std::env::temp_dir()).map_err(|_| "Could not prepare inspection.")?;
            let mut cmd = Command::new(&exe);
            cmd.arg(&input).arg("-info").current_dir(&stage.0)
                .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x0800_0000);
            }
            let child = cmd.spawn().map_err(|_| "Could not start the selected V-Ray proxy utility.")?;
            let (tx, rx) = mpsc::sync_channel(MAX_EVENT_BUFFER);
            let (status, _) = monitor(child, &worker, &tx, None, None, Some(Instant::now() + Duration::from_secs(20)))
                .map_err(|_| "V-Ray could not finish inspecting this proxy.")?;
            if !status.success() {
                return Err("V-Ray could not read this VRMesh. Check that it is valid and compatible.".into());
            }
            cancel_check(&worker)?;
            // Never return the raw transcript: proxies can store the source file
            // path and original export command from a different workstation.
            Info::parse(&input, rx.try_iter().filter_map(|e| match e {
                Event::Log(line) if !line.starts_with("Error output: ") => Some(line),
                _ => None,
            }))
        })();
        let _ = send.send(report);
    }).map_err(|_| "Could not start the inspection worker.")?;
    Ok(Inspection { cancel, result })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn parse(lines: &[&str]) -> Result<Info, String> {
        Info::parse(Path::new("D:/Test Mesh.vrmesh"), lines.iter().map(ToString::to_string))
    }

    #[test]
    fn reads_only_supported_values_and_never_exposes_exporter_private_paths() {
        let info = parse(&[
            "Information for \"D:\\Test Mesh.vrmesh\"", " Number of frames: 1", " Number of voxels: 2",
            " Exporter command line: X:\\private\\secret.obj", " Total number of triangles: 2",
            " Preview triangles: 2", " File bounding box: [0.000, -1.000, 0.000] - [2.000, 3.000, 0.000]",
        ]).unwrap();
        assert_eq!(info, Info { frames: 1, voxels: 2, triangles: 2, preview_triangles: Some(2), bounds: Some(([0., -1., 0.], [2., 3., 0.])) });
        assert!(!format!("{info:?}").contains("secret"));
    }

    #[test]
    fn rejects_unrelated_and_incomplete_stdout_and_never_invents_optional_counts() {
        for bad in [
            vec!["usage", "Number of frames: 1", "Number of voxels: 2"],
            vec!["Information for \"D:/Other.vrmesh\"", "Number of frames: 1", "Number of voxels: 2", "Total number of triangles: 0"],
            vec!["Information for \"D:/Test Mesh.vrmesh\"", "Number of frames: 1", "Number of frames: 8", "Number of voxels: 2", "Total number of triangles: 0"],
            vec!["Information for \"D:/Test Mesh.vrmesh\"", "Number of frames: 0", "Number of voxels: 2", "Total number of triangles: 0"],
        ] { assert!(parse(&bad).is_err()); }
        let empty = parse(&["Information for \"D:/Test Mesh.vrmesh\"", "Number of frames: 1",
            "Number of voxels: 1", "Total number of triangles: 0", "File bounding box: [NaN, 0, 0] - [0, 0, 0]"]).unwrap();
        assert_eq!(empty.triangles, 0);
        assert_eq!(empty.bounds, None);
        assert_eq!(empty.preview_triangles, None);
    }
}

//! Headless adapter for the selected local Chaos Irradiance Map Viewer.
use super::{
    Event, MAX_EVENT_BUFFER, Stage, absolute, cancel_check, destination_available, extension,
    has_wildcards, is_nonempty_regular, monitor, publish,
};
use std::{
    collections::HashSet,
    ffi::OsString,
    fs::{self, File},
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::AtomicBool,
        mpsc::{self, Receiver, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

const MAX_MAPS: usize = 16;
const MAX_PTS_BYTES: u64 = 128 * 1024 * 1024;
const MAX_POINT_COUNT: usize = 2_000_000;
const PREVIEW_POINTS: usize = 4096;
const MAP_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug)]
pub enum Request {
    Inspect(PathBuf),
    Merge {
        inputs: Vec<PathBuf>,
        output: PathBuf,
    },
    Export {
        input: PathBuf,
        output: PathBuf,
        rgb: bool,
    },
}

#[derive(Debug)]
pub struct Report {
    pub samples: usize,
    pub output: Option<PathBuf>,
    pub points: Vec<[f32; 3]>,
}

pub struct Job {
    pub result: Receiver<Result<Report, String>>,
    pub logs: Receiver<Event>,
    pub cancel: Arc<AtomicBool>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel
            .store(true, std::sync::atomic::Ordering::Release);
    }
}

fn named_tool(path: &Path) -> bool {
    path.file_name().is_some_and(|f| {
        f.eq_ignore_ascii_case("imapviewer.exe") || f.eq_ignore_ascii_case("imapviewer")
    }) && path.is_file()
}

pub fn discover(root: &Path) -> Option<PathBuf> {
    ["tools", "bin", "res/libs/win64", ""]
        .into_iter()
        .flat_map(|dir| ["imapviewer.exe", "imapviewer"].map(move |f| root.join(dir).join(f)))
        .find(|path| path.is_absolute() && named_tool(path))
}

pub fn start(exe: &Path, request: Request) -> Result<Job, String> {
    if !exe.is_absolute() || !named_tool(exe) {
        return Err("The selected V-Ray installation has no Irradiance Map Viewer.".into());
    }
    let exe = exe.to_path_buf();
    let (send_result, result) = mpsc::channel();
    let (send_log, logs) = mpsc::sync_channel(MAX_EVENT_BUFFER);
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel = Arc::clone(&cancel);
    thread::Builder::new()
        .name("raykit-gi".into())
        .spawn(move || {
            let r = run(&exe, request, &worker_cancel, &send_log);
            let _ = send_result.send(r);
        })
        .map_err(|e| format!("Could not start the GI worker: {e}"))?;
    Ok(Job {
        result,
        logs,
        cancel,
    })
}

fn source(path: &Path) -> Result<PathBuf, String> {
    let path = absolute(path)?;
    if extension(&path) != "vrmap" || has_wildcards(&path) || !path.is_file() {
        return Err(format!(
            "Choose an existing .vrmap file: {}",
            path.display()
        ));
    }
    Ok(path)
}

fn destination(path: &Path, kind: &str) -> Result<PathBuf, String> {
    let path = absolute(path)?;
    if extension(&path) != kind || has_wildcards(&path) || !path.parent().is_some_and(Path::is_dir)
    {
        return Err(format!("Choose a new .{kind} file in an existing folder."));
    }
    destination_available(&path)?;
    Ok(path)
}

fn run(
    exe: &Path,
    request: Request,
    cancel: &AtomicBool,
    logs: &SyncSender<Event>,
) -> Result<Report, String> {
    cancel_check(cancel)?;
    let (mut args, output, rgb) = match request {
        Request::Inspect(input) => (inspect_args(&source(&input)?), None, None),
        Request::Merge { inputs, output } => {
            if !(2..=MAX_MAPS).contains(&inputs.len()) {
                return Err(format!("Choose between 2 and {MAX_MAPS} irradiance maps."));
            }
            let mut seen = HashSet::with_capacity(inputs.len());
            let mut args = Vec::with_capacity(inputs.len() * 2 + 3);
            for input in inputs {
                let input = source(&input)?;
                let identity = fs::canonicalize(&input)
                    .map_err(|e| format!("Could not resolve '{}': {e}", input.display()))?;
                if !seen.insert(identity) {
                    return Err("Choose different source maps; one file was selected twice.".into());
                }
                args.extend(["-load".into(), input.into_os_string()]);
            }
            (args, Some(destination(&output, "vrmap")?), None)
        }
        Request::Export { input, output, rgb } => (
            vec!["-convert".into(), source(&input)?.into_os_string()],
            Some(destination(&output, "pts")?),
            Some(rgb),
        ),
    };
    let temp = std::env::temp_dir();
    let parent = output.as_deref().and_then(Path::parent).unwrap_or(&temp);
    let stage =
        Stage::new(parent).map_err(|e| format!("Could not prepare a GI work folder: {e}"))?;
    let Some(output) = output else {
        let samples = invoke(exe, &args, &stage.0, cancel, logs)?
            .ok_or("V-Ray did not report a recognizable irradiance map sample count.")?;
        return Ok(Report {
            samples,
            output: None,
            points: vec![],
        });
    };

    let staged = if let Some(rgb) = rgb {
        let path = stage.0.join("points.pts");
        args.push(path.as_os_str().to_owned());
        if rgb {
            args.push("-rgb".into());
        }
        path
    } else {
        let path = stage.0.join("merged.vrmap");
        args.extend([
            "-save".into(),
            path.as_os_str().to_owned(),
            "-noDisplay".into(),
            "-info".into(),
        ]);
        path
    };
    invoke(exe, &args, &stage.0, cancel, logs)?;
    if !is_nonempty_regular(&staged) {
        return Err("V-Ray did not write a usable GI output.".into());
    }
    let (samples, points) = if let Some(rgb) = rgb {
        parse_points(&staged, rgb, cancel)?
    } else {
        let samples = invoke(exe, &inspect_args(&staged), &stage.0, cancel, logs)?
            .filter(|&n| n > 0)
            .ok_or("The merged irradiance map could not be reopened with samples.")?;
        (samples, vec![])
    };
    cancel_check(cancel)?;
    publish(&staged, &output).map_err(|e| {
        format!(
            "Could not save '{}': {e}. Existing files were left unchanged.",
            output.display()
        )
    })?;
    Ok(Report {
        samples,
        output: Some(output),
        points,
    })
}

fn inspect_args(source: &Path) -> Vec<OsString> {
    vec![
        "-load".into(),
        source.as_os_str().to_owned(),
        "-noDisplay".into(),
        "-info".into(),
    ]
}

fn invoke(
    exe: &Path,
    args: &[OsString],
    cwd: &Path,
    cancel: &AtomicBool,
    logs: &SyncSender<Event>,
) -> Result<Option<usize>, String> {
    cancel_check(cancel)?;
    let mut command = Command::new(exe);
    command
        .current_dir(cwd)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let child = command
        .spawn()
        .map_err(|e| format!("Could not start Irradiance Map Viewer: {e}"))?;
    let (tx, rx) = mpsc::sync_channel(MAX_EVENT_BUFFER);
    let result = monitor(
        child,
        cancel,
        &tx,
        None,
        None,
        Some(Instant::now() + MAP_TIMEOUT),
    );
    let mut samples = None;
    for line in rx.try_iter() {
        if let Event::Log(text) = &line {
            if let Some(count) = text.trim().strip_prefix("Number of samples:") {
                samples = count.trim().parse::<usize>().ok();
            }
        }
        let _ = logs.try_send(line);
    }
    let (status, _) = result?;
    if !status.success() {
        return Err(format!(
            "V-Ray could not process the map ({status}). Check the in-app log."
        ));
    }
    Ok(samples)
}

fn parse_points(
    path: &Path,
    rgb: bool,
    cancel: &AtomicBool,
) -> Result<(usize, Vec<[f32; 3]>), String> {
    let error = |e| format!("Could not read the PTS export: {e}");
    let file = File::open(path).map_err(error)?;
    if file.metadata().map_err(error)?.len() > MAX_PTS_BYTES {
        return Err("The PTS output exceeds the 128 MiB limit.".into());
    }
    let mut reader = BufReader::new(file.take(MAX_PTS_BYTES + 1));
    let mut line = Vec::with_capacity(128);
    let mut bytes = 0u64;
    let mut count = 0usize;
    let mut points = Vec::with_capacity(PREVIEW_POINTS);
    let mut rng = 0x5045_d39a_u64;
    loop {
        line.clear();
        let read = reader
            .by_ref()
            .take(257)
            .read_until(b'\n', &mut line)
            .map_err(error)?;
        if read == 0 {
            break;
        }
        bytes += read as u64;
        if read == 257 || bytes > MAX_PTS_BYTES {
            return Err("The PTS export contains an oversized record.".into());
        }
        if count % 1024 == 0 {
            cancel_check(cancel)?;
        }
        let text = std::str::from_utf8(&line).map_err(|_| "The PTS export is not ASCII text.")?;
        let mut fields = text.split_ascii_whitespace();
        match fields.next() {
            None => continue,
            Some("v") => {}
            _ => return Err("V-Ray wrote an unsupported point record.".into()),
        }
        let mut xyz = [0f32; 3];
        for c in &mut xyz {
            *c = fields
                .next()
                .and_then(|f| f.parse::<f32>().ok())
                .filter(|v| v.is_finite() && v.abs() <= 1.0e15)
                .ok_or("The PTS export contains an invalid coordinate.")?;
        }
        if rgb {
            for _ in 0..3 {
                fields
                    .next()
                    .and_then(|f| f.parse::<u8>().ok())
                    .ok_or("The PTS export contains an invalid RGB sample.")?;
            }
        }
        if fields.next().is_some() {
            return Err("The PTS export has unexpected point fields.".into());
        }
        count += 1;
        if count > MAX_POINT_COUNT {
            return Err("The PTS output exceeds the two-million-point limit.".into());
        }
        if points.len() < PREVIEW_POINTS {
            points.push(xyz);
        } else {
            // A deterministic fixed-size reservoir avoids always previewing
            // the first spatial tile of a large map.
            rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
            let index = ((rng >> 32) % count as u64) as usize;
            if index < PREVIEW_POINTS {
                points[index] = xyz;
            }
        }
    }
    if count == 0 {
        return Err("V-Ray did not export any GI points.".into());
    }
    Ok((count, points))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pts_contract_checks_vendor_shape_and_invalid_values() {
        let s = Stage::new(&std::env::temp_dir()).unwrap();
        let p = s.0.join("points.pts");
        let cancel = AtomicBool::new(false);
        fs::write(
            &p,
            "v 0.2059 0.4939 0.0000 0 12 255\r\nv -1 2 -0.1 0 0 0\r\n",
        )
        .unwrap();
        let (count, points) = parse_points(&p, true, &cancel).unwrap();
        assert_eq!(count, 2);
        assert_eq!(points[1], [-1., 2., -0.1]);
        assert!(parse_points(&p, false, &cancel).is_err());
        for malformed in ["1 2 3", "v NaN 0 0", "v 0 0 0 1 2 256", "v 1 2", ""] {
            fs::write(&p, malformed).unwrap();
            assert!(parse_points(&p, malformed.ends_with("256"), &cancel).is_err());
        }
    }
    #[cfg(unix)]
    #[test]
    fn worker_runs_literal_paths_and_never_publishes_failed_or_occupied_outputs() {
        use std::os::unix::fs::PermissionsExt;
        let s = Stage::new(&std::env::temp_dir()).unwrap();
        let exe = s.0.join("imapviewer");
        let a = s.0.join("texture set one.vrmap");
        let b = s.0.join("texture set two.vrmap");
        let bad = s.0.join("corrupt.vrmap");
        for p in [&a, &b, &bad] {
            fs::write(p, "unmodified").unwrap();
        }
        fs::write(
            &exe,
            r#"#!/bin/sh
set -eu
if [ "$1" = "-convert" ]; then
  test "$#" = "4" && test "$4" = "-rgb" && test -f "$2"
  printf 'v 0 0 1 1 2 3\nv 1 0 0 4 5 6\n' > "$3"
  exit
fi
test "$1" = "-load" && test -f "$2"
if test "$#" -eq 8; then
  test "$3" = "-load" && test -f "$4" && test "$5" = "-save"
  test "$7" = "-noDisplay" && test "$8" = "-info"
  printf 'fake generated map' > "$6"
  case "$4" in */corrupt.vrmap) exit 2 ;; esac
else
  test "$#" = 4 && test "$3" = "-noDisplay" && test "$4" = "-info"
fi
printf 'Number of samples: 2\n'
"#,
        )
        .unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(discover(&s.0), Some(exe.clone()));
        let run = |request| {
            start(&exe, request)
                .unwrap()
                .result
                .recv_timeout(Duration::from_secs(5))
                .unwrap()
        };
        assert_eq!(run(Request::Inspect(a.clone())).unwrap().samples, 2);
        let output = s.0.join("do not overwrite.vrmap");
        let merge = |b| Request::Merge {
            inputs: vec![a.clone(), b],
            output: output.clone(),
        };
        assert!(run(merge(a.clone())).unwrap_err().contains("twice"));
        assert!(run(merge(bad)).is_err());
        assert!(!output.exists());
        let report = run(merge(b.clone())).unwrap();
        assert_eq!(report.output, Some(output.clone()));
        assert!(run(merge(b)).unwrap_err().contains("already exists"));
        assert_eq!(fs::read_to_string(&a).unwrap(), "unmodified");
        assert_eq!(fs::read_to_string(&output).unwrap(), "fake generated map");
        let pts = s.0.join("saved points.pts");
        let report = run(Request::Export {
            input: output,
            output: pts.clone(),
            rgb: true,
        })
        .unwrap();
        assert_eq!(report.points, [[0., 0., 1.], [1., 0., 0.]]);
        assert!(pts.is_file());
    }
}

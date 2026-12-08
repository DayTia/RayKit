//! A bounded queue of ordinary, no-clobber tiled EXR conversions.
use super::{
    Event, MAX_EVENT_BUFFER, Options, Request, Tool, absolute, destination_available, run, validate,
};
use std::{
    collections::HashSet,
    ffi::OsString,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
};

pub const MAX_FILES: usize = 128;

fn output_name(input: &Path) -> Option<OsString> {
    let stem = input.file_stem()?;
    if let Some(text) = stem.to_str() {
        let numbered_suffix = text
            .rmatch_indices(['.', '_', '-'])
            .next()
            .map(|(i, _)| i)
            .filter(|&i| {
                let digits = &text[i + 1..];
                i > 0
                    && !digits.is_empty()
                    && digits.len() <= 12
                    && digits.bytes().all(|c| c.is_ascii_digit())
            });
        if let Some(i) = numbered_suffix {
            return Some(format!("{}_tiled{}.exr", &text[..i], &text[i..]).into());
        }
        if !text.is_empty() && text.bytes().all(|c| c.is_ascii_digit()) {
            return Some(format!("tiled_{text}.exr").into());
        }
    }
    let mut name = stem.to_os_string();
    name.push("_tiled.exr");
    Some(name)
}

pub fn plan(
    executable: &Path,
    inputs: &[PathBuf],
    destination: &Path,
    options: &Options,
) -> Result<Vec<Request>, String> {
    if inputs.is_empty() || inputs.len() > MAX_FILES {
        return Err(format!("Select 1 to {MAX_FILES} textures."));
    }
    let output_dir = absolute(destination)?;
    if !output_dir.is_dir() {
        return Err("Select an existing destination folder.".into());
    }
    let mut names = HashSet::with_capacity(inputs.len());
    inputs
        .iter()
        .map(|input| {
            let name = output_name(input)
                .ok_or_else(|| format!("Can't derive a filename from '{}'.", input.display()))?;
            // Conservative case-insensitive preflight, including when a Linux
            // checkout writes to a case-insensitive shared disk. Publication
            // still uses the single-file no-clobber path for OS aliases/races.
            if !names.insert(name.to_string_lossy().to_uppercase()) {
                return Err(format!(
                    "More than one file would write '{}'. Rename one input or run separate batches.",
                    name.to_string_lossy()
                ));
            }
            validate(
                Request {
                    tool: Tool::Tiled,
                    executable: executable.to_path_buf(),
                    input: input.clone(),
                    output: output_dir.join(name),
                    options: options.clone(),
                },
                None,
            )
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileState {
    Pending,
    Running,
    Written,
    Failed(String),
    Cancelled,
}

#[derive(Clone, Debug)]
pub struct Row {
    pub input: PathBuf,
    pub output: PathBuf,
    pub state: FileState,
}

#[derive(Clone, Debug)]
pub struct Status {
    pub files: Vec<Row>,
    pub finished: bool,
    pub cancelled: bool,
}

pub struct Batch {
    pub logs: mpsc::Receiver<Event>,
    cancel: Arc<AtomicBool>,
    status: Arc<Mutex<Status>>,
}

fn locked(status: &Mutex<Status>) -> MutexGuard<'_, Status> {
    status.lock().unwrap_or_else(|e| e.into_inner())
}

impl Batch {
    pub fn status(&self) -> Status {
        locked(&self.status).clone()
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }
}

impl Drop for Batch {
    fn drop(&mut self) {
        self.cancel();
    }
}

pub fn start(
    executable: &Path,
    inputs: &[PathBuf],
    destination: &Path,
    options: &Options,
) -> Result<Batch, String> {
    let requests = plan(executable, inputs, destination, options)?;
    let status = Arc::new(Mutex::new(Status {
        files: requests
            .iter()
            .map(|r| Row {
                input: r.input.clone(),
                output: r.output.clone(),
                state: FileState::Pending,
            })
            .collect(),
        finished: false,
        cancelled: false,
    }));
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel = Arc::clone(&cancel);
    let worker_status = Arc::clone(&status);
    let (tx, logs) = mpsc::sync_channel(MAX_EVENT_BUFFER);
    thread::Builder::new()
        .name("raykit-texture-batch".into())
        .spawn(move || {
            let telemetry = Mutex::new(None);
            let progress = Arc::new(Mutex::new(None));
            for (i, request) in requests.iter().enumerate() {
                if worker_cancel.load(Ordering::Acquire) {
                    break;
                }
                locked(&worker_status).files[i].state = FileState::Running;
                let _ = tx.try_send(Event::Log(format!(
                    "[{}/{}] {}",
                    i + 1,
                    requests.len(),
                    request.input.display()
                )));
                let result = destination_available(&request.output)
                    .and_then(|()| run(request, None, &worker_cancel, &tx, &telemetry, &progress, None));
                locked(&worker_status).files[i].state = match result {
                    // Once a whole output was published, a racing cancellation
                    // must not mark it as missing or remove it.
                    Ok(_) => FileState::Written,
                    Err(_) if worker_cancel.load(Ordering::Acquire) => FileState::Cancelled,
                    Err(error) => FileState::Failed(error),
                };
            }
            let mut status = locked(&worker_status);
            if worker_cancel.load(Ordering::Acquire) {
                for row in &mut status.files {
                    if row.state == FileState::Pending {
                        row.state = FileState::Cancelled;
                    }
                }
            }
            status.cancelled = status
                .files
                .iter()
                .any(|row| row.state == FileState::Cancelled);
            status.finished = true;
        })
        .map_err(|e| format!("Can't start texture batch: {e}"))?;
    Ok(Batch {
        logs,
        cancel,
        status,
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::fs::PermissionsExt,
        time::{Duration, Instant},
    };

    fn wait(batch: &Batch, condition: impl Fn(&Status) -> bool) -> Status {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let status = batch.status();
            if condition(&status) {
                return status;
            }
            assert!(Instant::now() < deadline, "{status:?}");
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn queue_reports_each_result_and_cancel_keeps_completed_files() {
        let scratch = super::super::Stage::new(&std::env::temp_dir()).unwrap();
        let exe = scratch.0.join("img2tiledexr");
        let out = scratch.0.join("out");
        fs::create_dir(&out).unwrap();
        fs::write(&exe, r#"#!/bin/sh
case "$1" in
  */fail.png) exit 23 ;;
  */slow.png) exec sleep 30 ;;
esac
printf '\166\057\061\001\002\002\000\000compression\000compression\000\001\000\000\000\003tiles\000tiledesc\000\011\000\000\000\100\000\000\000\100\000\000\000\021\000data' > "$2"
"#).unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
        let inputs = ["first.png", "fail.png", "slow.png", "last.png"].map(|n| scratch.0.join(n));
        for p in &inputs {
            fs::write(p, b"unaltered").unwrap();
        }
        let batch = start(&exe, &inputs, &out, &Options::default()).unwrap();
        let during = wait(&batch, |s| s.files[2].state == FileState::Running);
        assert_eq!(during.files[0].state, FileState::Written);
        assert!(matches!(during.files[1].state, FileState::Failed(_)));
        batch.cancel();
        let after = wait(&batch, |s| s.finished);
        assert!(after.cancelled);
        assert!(after.files[0].output.is_file());
        for row in &after.files[1..] {
            assert!(!row.output.exists());
        }
        assert_eq!(after.files[2].state, FileState::Cancelled);
        assert_eq!(after.files[3].state, FileState::Cancelled);
        for p in &inputs {
            assert_eq!(fs::read(p).unwrap(), b"unaltered");
        }
        assert!(
            batch
                .logs
                .try_iter()
                .any(|e| matches!(e, Event::Log(s) if s.contains("[1/4]")))
        );
        assert_eq!(fs::read_dir(&out).unwrap().count(), 1);
    }

    #[test]
    fn keeps_number_tokens_at_the_end_for_udim_and_frames() {
        for (input, output) in [
            ("brick_srgb.1001.png", "brick_srgb_tiled.1001.exr"),
            ("brick_srgb.1002.png", "brick_srgb_tiled.1002.exr"),
            ("smoke_0001.tga", "smoke_tiled_0001.exr"),
            ("normal-1001.tiff", "normal_tiled-1001.exr"),
            ("1001.png", "tiled_1001.exr"),
            ("Brick.Wall.png", "Brick.Wall_tiled.exr"),
        ] {
            assert_eq!(output_name(Path::new(input)).unwrap(), output);
        }
    }

    #[test]
    fn preserves_order_and_refuses_ambiguous_or_occupied_outputs() {
        let scratch = super::super::Stage::new(&std::env::temp_dir()).unwrap();
        let tools = scratch.0.join("tools");
        let out = scratch.0.join("out");
        fs::create_dir(&tools).unwrap();
        fs::create_dir(&out).unwrap();
        let exe = tools.join("img2tiledexr");
        fs::write(&exe, b"#!/bin/sh\nexit 41\n").unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
        let inputs = ["Z.png", "a.jpg", "z.jpg"].map(|file| scratch.0.join(file));
        for path in &inputs {
            fs::write(path, b"fixture").unwrap();
        }
        let options = Options {
            tile_size: Some(32),
            ..Options::default()
        };
        let jobs = plan(&exe, &inputs[..2], &out, &options).unwrap();
        assert_eq!(jobs[0].input, inputs[0]);
        assert!(jobs[0].output.ends_with("Z_tiled.exr"));
        assert!(jobs[1].output.ends_with("a_tiled.exr"));
        assert_eq!(jobs[1].options.tile_size, Some(32));
        assert!(
            plan(&exe, &inputs, &out, &options)
                .unwrap_err()
                .contains("More than one")
        );
        fs::write(&jobs[1].output, b"existing").unwrap();
        assert!(
            plan(&exe, &inputs[..2], &out, &options)
                .unwrap_err()
                .contains("already exists")
        );
        assert!(!jobs[0].output.exists());
        assert_eq!(fs::read(&jobs[1].output).unwrap(), b"existing");
    }
}

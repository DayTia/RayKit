//! Serial queue. Every frame uses the same isolated render/publish path as a single render.
use super::{
    Event, Job, LocalRender, MAX_EVENT_BUFFER, MAX_RENDER_FRAME, Request, Tool, cancel_check,
    destination_available, run, validate_destination,
};
use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
};

pub const MAX_FRAMES: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameRange {
    pub first: u32,
    pub last: u32,
    pub step: u32,
}

impl FrameRange {
    pub fn frames(self) -> Result<Vec<u32>, String> {
        if self.first > self.last || self.last > MAX_RENDER_FRAME || self.step == 0 {
            return Err(format!(
                "Choose an ascending range within 0–{MAX_RENDER_FRAME} and a step of at least 1."
            ));
        }
        let count = ((self.last - self.first) / self.step + 1) as usize;
        if count > MAX_FRAMES {
            return Err(format!("Choose up to {MAX_FRAMES} frames per queue."));
        }
        Ok((0..count)
            .map(|i| self.first + (i as u32) * self.step)
            .collect())
    }
}

pub fn parse_frames(text: &str) -> Result<Vec<u32>, String> {
    if text.len() > MAX_FRAMES * 10 {
        return Err("The frame list is too long.".into());
    }
    let frames = text
        .split(',')
        .map(|part| {
            let part = part.trim();
            if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
                return Err("Enter comma-separated frame numbers, for example 1, 5, 12.".to_owned());
            }
            part.parse::<u32>()
                .map_err(|_| format!("Frame numbers must be within 0–{MAX_RENDER_FRAME}."))
        })
        .collect::<Result<Vec<_>, _>>()?;
    check_frames(&frames)?;
    Ok(frames)
}

fn check_frames(frames: &[u32]) -> Result<(), String> {
    if frames.is_empty() || frames.len() > MAX_FRAMES {
        return Err(format!("Choose 1–{MAX_FRAMES} frames per queue."));
    }
    if frames.iter().any(|&frame| frame > MAX_RENDER_FRAME) {
        return Err(format!(
            "Frame numbers must be within 0–{MAX_RENDER_FRAME}."
        ));
    }
    if frames
        .iter()
        .copied()
        .collect::<std::collections::HashSet<_>>()
        .len()
        != frames.len()
    {
        return Err("A frame number appears twice. List each frame once.".into());
    }
    Ok(())
}

pub fn output_path(base: &Path, frame: u32) -> Result<PathBuf, String> {
    let mut name = OsString::from(
        base.file_stem()
            .ok_or("Choose a filename for the EXR sequence.")?,
    );
    name.push(format!(".{frame:04}.exr"));
    Ok(base.with_file_name(name))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FrameState {
    Pending,
    Inspecting,
    Rendering,
    Rendered,
    Skipped,
    Failed(String),
    Cancelled,
}

#[derive(Clone, Debug)]
pub struct FrameResult {
    pub frame: u32,
    pub output: PathBuf,
    pub state: FrameState,
}

pub type Report = Arc<Mutex<Vec<FrameResult>>>;

fn set(report: &Report, i: usize, state: FrameState) {
    report.lock().unwrap_or_else(|e| e.into_inner())[i].state = state;
}

/// Require a decodable, size-bounded OpenEXR rather than trusting a file with an
/// EXR suffix or magic bytes. This cannot establish that it matches the scene.
fn can_skip(path: &Path, cancel: &AtomicBool) -> Result<(), String> {
    cancel_check(cancel)?;
    let conflict = || {
        format!(
            "'{}' exists but could not be verified as a readable OpenEXR within the queue's safety limits. It was not changed.",
            path.display()
        )
    };
    let metadata = fs::symlink_metadata(path).map_err(|_| conflict())?;
    if !metadata.is_file() || metadata.len() == 0 || metadata.len() > 512 * 1024 * 1024 {
        return Err(conflict());
    }
    let file = std::io::BufReader::new(fs::File::open(path).map_err(|_| conflict())?);
    use image::ImageDecoder;
    let decoder = image::codecs::openexr::OpenExrDecoder::new(file).map_err(|_| conflict())?;
    let (w, h) = decoder.dimensions();
    if w == 0 || h == 0 || w > 8192 || h > 8192 || u64::from(w) * u64::from(h) > 16_777_216 {
        return Err(conflict());
    }
    cancel_check(cancel)?;
    image::DynamicImage::from_decoder(decoder).map_err(|_| conflict())?;
    cancel_check(cancel)
}

pub fn start(
    request: Request,
    frames: Vec<u32>,
    scene_trusted: bool,
    skip_existing: bool,
) -> Result<(Job, Report), String> {
    if request.tool != Tool::Render {
        return Err("Choose a standalone render request.".into());
    }
    if !scene_trusted {
        return Err(super::LOCAL_RENDER_NOTICE.into());
    }
    if request.options.render_profiler != super::RenderProfiler::Off {
        return Err("The profiler is for a single frame. Turn it off to start a frame queue.".into());
    }
    if request.options.render_detailed_timing {
        return Err("Detailed timing is available for a single frame, not a frame queue.".into());
    }
    check_frames(&frames)?;
    if request.options.render_overrides.denoiser != super::RenderDenoiserMode::Scene {
        return Err("The denoiser override is for a single frame. Select From scene to start a frame queue.".into());
    }
    request.options.render_overrides.validate()?;
    let request = validate_destination(request, frames.first().copied(), false)?;
    let items = frames
        .into_iter()
        .map(|frame| {
            Ok(FrameResult {
                frame,
                output: output_path(&request.output, frame)?,
                state: FrameState::Pending,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let report = Arc::new(Mutex::new(items.clone()));
    let worker_report = Arc::clone(&report);
    let (tx, events) = mpsc::sync_channel(MAX_EVENT_BUFFER);
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel = Arc::clone(&cancel);
    let telemetry = Arc::new(Mutex::new(None));
    let worker_telemetry = Arc::clone(&telemetry);
    let progress = Arc::new(Mutex::new(None));
    let worker_progress = Arc::clone(&progress);
    thread::Builder::new()
        .name("raykit-render-queue".into())
        .spawn(move || {
            let result = (|| -> Result<PathBuf, String> {
                let cancel = &*worker_cancel;
                if !skip_existing {
                    for (i, item) in items.iter().enumerate() {
                        cancel_check(cancel)?;
                        if let Err(e) = destination_available(&item.output) {
                            set(&worker_report, i, FrameState::Failed(e.clone()));
                            return Err(format!("Queue did not start. Frame {}: {e}", item.frame));
                        }
                    }
                }
                let fallback = items
                    .last()
                    .expect("validated nonempty queue")
                    .output
                    .clone();
                let mut last_rendered = None;
                for (i, item) in items.into_iter().enumerate() {
                    cancel_check(cancel)?;
                    let mut request = request.clone();
                    request.output = item.output.clone();
                    let result: Result<FrameState, String> = (|| {
                        match fs::symlink_metadata(&item.output) {
                            Ok(_) if skip_existing => {
                                set(&worker_report, i, FrameState::Inspecting);
                                can_skip(&item.output, cancel)?;
                                return Ok(FrameState::Skipped);
                            }
                            _ => destination_available(&item.output)?,
                        }
                        set(&worker_report, i, FrameState::Rendering);
                        let local = LocalRender {
                            frame: item.frame,
                            show_vfb: false,
                            overrides: request.options.render_overrides,
                        };
                        last_rendered = Some(run(
                            &request,
                            Some(local),
                            cancel,
                            &tx,
                            &worker_telemetry,
                            &worker_progress,
                            None,
                        )?);
                        Ok(FrameState::Rendered)
                    })();
                    if let Ok(mut sample) = worker_telemetry.lock() {
                        *sample = None;
                    }
                    super::clear_progress(&worker_progress);
                    match result {
                        Ok(state) => set(&worker_report, i, state),
                        Err(e) => {
                            let stopped = cancel.load(Ordering::Acquire);
                            set(
                                &worker_report,
                                i,
                                if stopped {
                                    FrameState::Cancelled
                                } else {
                                    FrameState::Failed(e.clone())
                                },
                            );
                            return Err(if stopped {
                                "Queue stopped. Completed frames were kept.".into()
                            } else {
                                format!("Queue stopped on frame {}. {e}", item.frame)
                            });
                        }
                    }
                }
                Ok(last_rendered.unwrap_or(fallback))
            })();
            if let Ok(mut sample) = worker_telemetry.lock() {
                *sample = None;
            }
            let result = if result.is_err() && worker_cancel.load(Ordering::Acquire) {
                Err("Queue stopped. Completed frames were kept.".into())
            } else {
                result
            };
            super::clear_progress(&worker_progress);
            let _ = tx.send(Event::Done(result));
        })
        .map_err(|e| format!("Can't start the frame queue: {e}"))?;
    Ok((
        Job {
            events,
            cancel,
            telemetry,
            progress,
            timing: None,
        },
        report,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_range_and_caps_work_before_allocation() {
        assert_eq!(
            FrameRange {
                first: 1,
                last: 8,
                step: 3
            }
            .frames()
            .unwrap(),
            [1, 4, 7]
        );
        assert_eq!(
            FrameRange {
                first: 0,
                last: 127,
                step: 1
            }
            .frames()
            .unwrap()
            .len(),
            128
        );
        for range in [
            FrameRange {
                first: 0,
                last: 128,
                step: 1,
            },
            FrameRange {
                first: 2,
                last: 1,
                step: 1,
            },
            FrameRange {
                first: 0,
                last: 10,
                step: 0,
            },
            FrameRange {
                first: 0,
                last: MAX_RENDER_FRAME + 1,
                step: 1,
            },
        ] {
            assert!(range.frames().is_err());
        }
    }

    #[test]
    fn verifies_explicit_frames_and_derives_literal_paths() {
        assert_eq!(parse_frames("12, 1, 003").unwrap(), [12, 1, 3]);
        for list in [
            "",
            "2,02",
            "1,2,",
            "1-5",
            "1,-5",
            "1,1000001",
            "99999999999",
        ] {
            assert!(parse_frames(list).is_err(), "accepted {list}");
        }
        let base = Path::new("scene pass.v2.EXR");
        assert_eq!(
            output_path(base, 2).unwrap(),
            Path::new("scene pass.v2.0002.exr")
        );
        assert_eq!(
            output_path(base, 12345).unwrap(),
            Path::new("scene pass.v2.12345.exr")
        );
    }
}

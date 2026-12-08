//! Timings from the end-of-run V-Ray Standalone Runtimes block.
use std::{path::Path, time::Duration};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimingStage {
    SceneRead,
    SceneSetup,
    FrameSetup,
    CompileGeometry,
    BuildAccelerator,
    RenderImage,
    ClearGeometry,
}

impl TimingStage {
    pub fn label(self) -> &'static str {
        match self {
            Self::SceneRead => "Read scene",
            Self::SceneSetup => "Prepare scene",
            Self::FrameSetup => "Prepare frame",
            Self::CompileGeometry => "Compile geometry",
            Self::BuildAccelerator => "Build ray accelerator",
            Self::RenderImage => "Render image",
            Self::ClearGeometry => "Clear geometry",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct RenderTiming {
    pub frame: u32,
    pub rows: Vec<(TimingStage, Duration)>,
}

pub(crate) struct Reader {
    report: RenderTiming,
    scene: String,
    started: bool,
    frame_seen: bool,
    valid: bool,
}

impl Reader {
    pub(crate) fn new(frame: u32, scene: &Path) -> Self {
        Self {
            report: RenderTiming { frame, rows: Vec::new() },
            scene: scene.to_string_lossy().replace('\\', "/"),
            started: false,
            frame_seen: false,
            valid: true,
        }
    }

    pub(crate) fn line(&mut self, raw: &str) {
        let Some(line) = crate::render_progress::vendor_line(raw) else { return; };
        if !self.valid { return; }
        if line == "Runtimes:" {
            self.valid = !self.started;
            self.started = true;
        } else if self.started {
            if let Some(frame) = line.strip_prefix("Frame ").and_then(|s| s.trim_end().strip_suffix(':')) {
                self.valid = !self.frame_seen && frame.parse::<u32>() == Ok(self.report.frame);
                self.frame_seen = self.valid;
                return;
            }
            let Some((name, duration)) = line.rsplit_once(" :") else { return; };
            let name = name.trim_end().trim_end_matches('.');
            let stage = match (self.frame_seen, name) {
                (false, "Preparing scene for rendering") => TimingStage::SceneSetup,
                (false, path) if path.replace('\\', "/") == self.scene => TimingStage::SceneRead,
                (true, "Preparing scene for frame") => TimingStage::FrameSetup,
                (true, "Compiling geometry") => TimingStage::CompileGeometry,
                (true, "Building static raycast accelerator") => TimingStage::BuildAccelerator,
                (true, "Rendering image") => TimingStage::RenderImage,
                (true, "Clearing geometry") => TimingStage::ClearGeometry,
                _ => return,
            };
            if let Some(duration) = parse_seconds(duration.trim()) {
                if self.report.rows.iter().any(|(item, _)| *item == stage) {
                    // A repeated stage might represent another sub-pass rather than a total.
                    self.valid = false;
                } else {
                    self.report.rows.push((stage, duration));
                }
            }
        }
    }

    pub(crate) fn finish(self) -> Option<RenderTiming> {
        (self.valid && self.frame_seen &&
            self.report.rows.iter().any(|(stage, _)| *stage == TimingStage::RenderImage))
            .then_some(self.report)
    }
}

fn parse_seconds(input: &str) -> Option<Duration> {
    let seconds = input.strip_suffix(" sec")?;
    let (whole, fraction) = seconds.split_once('.')?;
    if fraction.len() != 3 || !fraction.bytes().all(|b| b.is_ascii_digit())
        || whole.is_empty() || whole.len() > 9 || !whole.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    Some(Duration::from_millis(whole.parse::<u64>().ok()? * 1000 + fraction.parse::<u64>().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn log(reader: &mut Reader, entries: &[&str]) {
        for line in entries {
            reader.line(&format!("[2026/Nov/30|00:51:53] [245 MB] {line}"));
        }
    }

    #[test]
    fn real_format_never_treats_live_progress_as_timing() {
        let mut r = Reader::new(0, Path::new("D:/scene.vrscene"));
        log(&mut r, &["Rendering image...: done [ 0h  0m  0.1s]", "Frame took 0.12 s.",
            "Runtimes:", "D:\\scene.vrscene :  0.000 sec", "Preparing scene for rendering..... :  0.016 sec",
            "Frame 0: ", "Rendering image............. :  1.023 sec"]);
        let report = r.finish().unwrap();
        assert_eq!(report.rows, vec![(TimingStage::SceneRead, Duration::ZERO),
            (TimingStage::SceneSetup, Duration::from_millis(16)), (TimingStage::RenderImage, Duration::from_millis(1023))]);
    }

    #[test]
    fn rejects_missing_wrong_frame_duplicate_or_bad_time() {
        for lines in [
            vec!["Frame 0:", "Rendering image.. :  0.000 sec"],
            vec!["Runtimes:", "Frame 2:", "Rendering image.. :  0.000 sec"],
            vec!["Runtimes:", "Frame 0:", "Rendering image.. :  inf sec"],
            vec!["Runtimes:", "Frame 0:", "Rendering image.. :  +1.000 sec"],
            vec!["Runtimes:", "Frame 0:", "Rendering image.. :  0.000 sec", "Rendering image.. :  0.100 sec"],
        ] {
            let mut r = Reader::new(0, Path::new("scene.vrscene"));
            log(&mut r, &lines);
            assert!(r.finish().is_none(), "{lines:?}");
        }
    }
}

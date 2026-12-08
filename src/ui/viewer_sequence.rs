//! Main Viewer playback. Uses the same transport and image decoder as Denoise,
//! with a separate read-only source list and no denoising job.
use super::*;

const MAX_FRAMES: usize = 10_000;
const MAX_ENTRIES: usize = 100_000;

#[derive(Debug)]
struct Shot {
    start: u32,
    frames: Vec<PathBuf>,
    gap: bool,
}

fn discover(first: &Path) -> Result<Shot, String> {
    let ext = first.extension().and_then(|x| x.to_str()).unwrap_or("");
    if ![
        "exr", "png", "jpg", "jpeg", "tif", "tiff", "bmp", "hdr", "tga",
    ]
    .iter()
    .any(|e| e.eq_ignore_ascii_case(ext))
    {
        return Err("Choose the first numbered EXR or supported raster image.".into());
    }
    let stem = first
        .file_stem()
        .and_then(|x| x.to_str())
        .ok_or("Cannot read the first frame name.")?;
    let (prefix, digits) = stem.split_at(stem.trim_end_matches(|c: char| c.is_ascii_digit()).len());
    let start = digits
        .parse::<u32>()
        .ok()
        .filter(|_| (1..=9).contains(&digits.len()))
        .ok_or("The filename must end with a frame number, like shot_0001.exr.")?;
    let folder = first
        .parent()
        .filter(|f| !f.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut matching = std::collections::BTreeMap::new();
    for (i, entry) in fs::read_dir(folder)
        .map_err(|e| format!("Cannot open the sequence folder: {e}"))?
        .enumerate()
    {
        if i >= MAX_ENTRIES {
            return Err("Too many files in this folder. Put the shot in its own folder.".into());
        }
        let entry = entry.map_err(|e| format!("Cannot list sequence frames: {e}"))?;
        let path = entry.path();
        if !path
            .extension()
            .and_then(|x| x.to_str())
            .is_some_and(|x| x.eq_ignore_ascii_case(ext))
        {
            continue;
        }
        let Some(digits_here) = path
            .file_stem()
            .and_then(|x| x.to_str())
            .and_then(|x| x.strip_prefix(prefix))
        else {
            continue;
        };
        if digits_here.len() != digits.len() || !digits_here.bytes().all(|n| n.is_ascii_digit()) {
            continue;
        }
        let Ok(number) = digits_here.parse::<u32>() else {
            continue;
        };
        if number < start || !entry.file_type().is_ok_and(|f| f.is_file()) {
            continue;
        }
        if matching.insert(number, path).is_some() {
            return Err(format!("Frame {number} has more than one matching file."));
        }
    }
    let mut frames = Vec::new();
    while let Some(path) = matching.remove(&(start + frames.len() as u32)) {
        if frames.len() == MAX_FRAMES {
            return Err(format!("Open a shot of up to {MAX_FRAMES} frames."));
        }
        frames.push(path);
    }
    if frames.len() < 2 {
        return Err(
            "No contiguous sequence found. Choose the first frame of a numbered shot.".into(),
        );
    }
    Ok(Shot {
        start,
        frames,
        gap: !matching.is_empty(),
    })
}

pub(super) struct Playback {
    scan: Option<mpsc::Receiver<Result<Shot, String>>>,
    shot: Option<Shot>,
    frame: u32,
    playing: bool,
    due: Option<Instant>,
    next: Option<Instant>,
    layer: Option<String>,
    fps: u16,
}

impl Default for Playback {
    fn default() -> Self {
        Self {
            scan: None,
            shot: None,
            frame: 0,
            playing: false,
            due: None,
            next: None,
            layer: None,
            fps: 24,
        }
    }
}

impl Playback {
    pub(super) fn active(&self) -> bool {
        self.shot.is_some()
    }
    pub(super) fn scanning(&self) -> bool {
        self.scan.is_some()
    }
    pub(super) fn clear(&mut self, viewer: &mut Viewer) {
        self.scan = None;
        self.shot = None;
        self.playing = false;
        self.due = None;
        self.next = None;
        self.layer = None;
        viewer.set_sequence_navigation(false);
    }

    pub(super) fn open(&mut self, ctx: &Context, first: PathBuf, viewer: &mut Viewer) {
        if self.scanning() || viewer.loading() {
            return;
        }
        self.playing = false;
        let (tx, rx) = mpsc::sync_channel(1);
        let ctx = ctx.clone();
        match thread::Builder::new()
            .name("raykit-viewer-sequence".into())
            .spawn(move || {
                let _ = tx.send(discover(&first));
                ctx.request_repaint();
            }) {
            Ok(_) => self.scan = Some(rx),
            Err(e) => viewer.message = Some(format!("Cannot scan the sequence: {e}")),
        }
    }

    fn seek(&mut self, viewer: &mut Viewer, target: u32, delay: Duration) {
        self.frame = target;
        self.due = Some(Instant::now() + delay);
        viewer.cancel();
    }

    pub(super) fn tick(&mut self, ctx: &Context, visible: bool, viewer: &mut Viewer) {
        if let Some(rx) = &self.scan {
            let result = match rx.try_recv() {
                Ok(result) => Some(result),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => {
                    Some(Err("The sequence scan ended unexpectedly.".into()))
                }
            };
            if let Some(result) = result {
                self.scan = None;
                match result {
                    Ok(shot) => {
                        self.shot = Some(shot);
                        self.layer = None;
                        viewer.clear();
                        viewer.set_sequence_navigation(true);
                        self.seek(viewer, 0, Duration::ZERO);
                    }
                    Err(e) => viewer.message = Some(e),
                }
            }
        }
        if !visible {
            self.playing = false;
            return;
        }
        let Some(shot) = self.shot.as_ref() else {
            return;
        };
        let last = shot.frames.len() as u32 - 1;
        if viewer.loading() {
            return;
        }
        let now = Instant::now();
        if let Some(due) = self.due {
            if due > now {
                ctx.request_repaint_after(due - now);
                return;
            }
            self.due = None;
            self.layer = viewer
                .source_element_name()
                .map(str::to_owned)
                .or(self.layer.take());
            if let Err(e) = viewer.open(
                ctx,
                Slot::Source,
                shot.frames[self.frame as usize].clone(),
                None,
            ) {
                viewer.message = Some(e);
                self.playing = false;
            }
            return;
        }
        if viewer.message.is_some() {
            self.playing = false;
            return;
        }
        if let Some(layer) = self.layer.take() {
            if let Err(e) = viewer.select_exr_element(ctx, &layer) {
                viewer.message = Some(e);
                self.playing = false;
            }
            if viewer.loading() {
                return;
            }
        }
        if self.playing {
            if let Some(wait) = self.next.and_then(|next| next.checked_duration_since(now)) {
                ctx.request_repaint_after(wait);
            } else if self.frame < last {
                self.seek(viewer, self.frame + 1, Duration::ZERO);
                self.next = Some(now + Duration::from_secs_f64(1. / f64::from(self.fps)));
                ctx.request_repaint();
            } else {
                self.playing = false;
            }
        }
    }

    pub(super) fn source_file(&self) -> Option<&Path> {
        self.shot.as_ref()?.frames.first().map(PathBuf::as_path)
    }

    pub(super) fn range_label(&self) -> Option<String> {
        self.shot.as_ref().map(|shot| {
            format!(
                "Frames {}–{}",
                shot.start,
                shot.start + shot.frames.len() as u32 - 1
            )
        })
    }

    pub(super) fn info(&mut self, ui: &mut Ui) {
        if self.scanning() {
            ui.horizontal(|ui| {
                ui.spinner();
                label(ui, "Finding frames…", 11.5, SUB);
            });
        }
        if let Some(shot) = &self.shot {
            ui.horizontal_wrapped(|ui| {
                export_controls::option_menu(
                    ui,
                    "Target playback rate; uncached frames may play slower",
                    "viewer-fps",
                    &mut self.fps,
                    &[
                        (6, "6 fps"),
                        (12, "12 fps"),
                        (24, "24 fps"),
                        (30, "30 fps"),
                        (60, "60 fps"),
                    ],
                    vec2(94., 30.),
                );
            });
            if shot.gap {
                label(ui, "Range ends at the first missing frame.", 11.5, SUB);
            }
        }
    }

    pub(super) fn timeline(&mut self, ui: &mut Ui, viewer: &mut Viewer) {
        let (start, last) = self
            .shot
            .as_ref()
            .map_or((viewer.has_image().then_some(1), 0), |shot| {
                (Some(shot.start), shot.frames.len() as u32 - 1)
            });
        let action = sequence_timeline::show(
            ui,
            start,
            last,
            self.frame,
            self.playing,
            viewer.loading() || self.due.is_some(),
        );
        match action {
            Some(sequence_timeline::Action::Seek(target)) => {
                self.playing = false;
                self.seek(viewer, target, Duration::from_millis(90));
            }
            Some(sequence_timeline::Action::TogglePlay) => {
                self.playing = !self.playing;
                if self.playing {
                    if self.frame == last {
                        self.seek(viewer, 0, Duration::ZERO);
                    }
                    self.next = Some(Instant::now());
                }
            }
            None => {}
        }
        if !viewer.loading() {
            let wake = self.due.or(if self.playing { self.next } else { None });
            if let Some(at) = wake {
                ui.ctx().request_repaint_after_for(
                    at.saturating_duration_since(Instant::now()),
                    ViewportId::ROOT,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_only_matching_contiguous_frames_and_preserves_padding() {
        let dir =
            std::env::temp_dir().join(format!("raykit-viewer-discover-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(dir.clone());
        for name in [
            "shot_1001.exr",
            "shot_1002.EXR",
            "shot_1004.exr",
            "shot_01003.exr",
            "other1003.exr",
            "shot_1003.png",
        ] {
            fs::write(dir.join(name), []).unwrap();
        }
        let shot = discover(&dir.join("shot_1001.exr")).unwrap();
        assert_eq!(shot.start, 1001);
        assert_eq!(
            shot.frames,
            [dir.join("shot_1001.exr"), dir.join("shot_1002.EXR")]
        );
        assert!(shot.gap);
        assert!(discover(&dir.join("shot_1004.exr")).is_err());
        assert!(discover(&dir.join("unindexed.exr")).is_err());
    }
}

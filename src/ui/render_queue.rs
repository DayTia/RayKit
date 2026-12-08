use super::*;

use crate::core::frame_queue::{self, FrameRange, FrameState, Report};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Mode {
    #[default]
    Single,
    Range,
    List,
}

#[derive(Clone)]
pub(super) struct RenderQueueForm {
    mode: Mode,
    range: FrameRange,
    list: String,
    pub(super) skip_existing: bool,
}

impl Default for RenderQueueForm {
    fn default() -> Self {
        Self {
            mode: Mode::Single,
            range: FrameRange {
                first: 1,
                last: 10,
                step: 1,
            },
            list: String::new(),
            skip_existing: false,
        }
    }
}

impl RenderQueueForm {
    #[cfg(test)]
    pub(super) fn test_list(&mut self, text: &str) {
        self.mode = Mode::List;
        self.list = text.to_owned();
    }

    pub(super) fn enabled(&self) -> bool {
        self.mode != Mode::Single
    }

    pub(super) fn frames(&self) -> Result<Vec<u32>, String> {
        match self.mode {
            Mode::Single => Err("Select frame range or list first.".into()),
            Mode::Range => self.range.frames(),
            Mode::List => frame_queue::parse_frames(&self.list),
        }
    }

    pub(super) fn show(&mut self, ui: &mut Ui, frame: &mut u32, output: &Path) {
        // The segmented strip is 414 pt; the label and numeric field require
        // their own space. Let small panes stack rather than growing the card.
        let inline = ui.available_width() >= 650.;
        let single_input = |ui: &mut Ui, frame: &mut u32| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Scene frame").size(13.).color(SUB));
                input_fields::number(ui, DragValue::new(frame).range(0..=1_000_000).speed(1));
            });
        };
        let modes = [
            (Mode::Single, "Single frame", Glyph::Frame),
            (Mode::Range, "Range", Glyph::FrameRange),
            (Mode::List, "Custom list", Glyph::FrameList),
        ];
        // Keep the selector in the same layout and ID scope in every mode.
        ui.horizontal(|ui| {
            render_controls::frame_modes(ui, &mut self.mode, modes);
            if inline {
                let single = self.mode == Mode::Single;
                let amount = motion::blend(ui.ctx(), ui.id().with("scene-frame-field"), single, 0.14);
                if amount > 0. {
                    ui.add_space(6.);
                    ui.scope(|ui| {
                        if !single { ui.disable(); }
                        ui.multiply_opacity(amount);
                        single_input(ui, frame);
                    });
                }
            }
        });
        if !inline {
            motion::reveal(ui, "scene-frame", self.mode == Mode::Single, |ui| single_input(ui, frame));
        }
        motion::reveal(ui, "frame-range", self.mode == Mode::Range, |ui| {
            ui.add_space(2.);
            ui.horizontal_wrapped(|ui| {
                for (caption, value, min) in [
                    ("First", &mut self.range.first, 0),
                    ("Last", &mut self.range.last, 0),
                    ("Step", &mut self.range.step, 1),
                ] {
                    ui.horizontal(|ui| {
                        label(ui, caption, 13., SUB);
                        input_fields::number(ui, DragValue::new(value).range(min..=1_000_000).speed(1));
                    });
                }
            });
        });
        motion::reveal(ui, "frame-list", self.mode == Mode::List, |ui| {
            input_fields::text_sized(ui, ui.available_width(),
                TextEdit::singleline(&mut self.list)
                    .char_limit(frame_queue::MAX_FRAMES * 10)
                    .hint_text("Example: 1, 5, 12"),
            );
        });
        motion::reveal(ui, "queue-details", self.enabled(), |ui| self.queue_details(ui, output));
    }

    fn queue_details(&mut self, ui: &mut Ui, output: &Path) {
        match self.frames() {
            Err(e) if self.enabled() && (self.mode != Mode::List || !self.list.is_empty()) => {
                ui.add(Label::new(RichText::new(e).size(12.).color(WARN)).wrap());
            }
            Ok(frames) => {
                let example = output
                    .extension()
                    .filter(|ext| ext.eq_ignore_ascii_case("exr"))
                    .and_then(|_| frame_queue::output_path(output, frames[0]).ok())
                    .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                    .unwrap_or_else(|| format!("beauty.{:04}.exr", frames[0]));
                ui.add(
                    Label::new(
                        RichText::new(format!(
                            "{} {}  ·  starts with {example}",
                            frames.len(),
                            if frames.len() == 1 { "frame" } else { "frames" }
                        ))
                        .size(12.)
                        .color(SUB),
                    )
                    .wrap(),
                );
            }
            _ => {}
        }
        render_controls::check(ui, &mut self.skip_existing, "Skip readable EXRs already at these paths")
            .on_hover_text("RayKit checks that the file decodes as EXR; it cannot prove it came from this scene. This is not partial render recovery.");
        ui.add(
            Label::new(
                RichText::new(
                    "One frame at a time. Stops on the first error and keeps finished frames.",
                )
                .size(12.)
                .color(QUIET),
            )
            .wrap(),
        );
    }
}

pub(super) enum FrameAction {
    View(PathBuf),
    Denoise(PathBuf),
}

pub(super) fn show_report(ui: &mut Ui, report: &Report, denoise_idle: bool) -> Option<FrameAction> {
    let items = report.try_lock().ok()?.clone();
    let count = items
        .iter()
        .filter(|f| matches!(f.state, FrameState::Rendered | FrameState::Skipped))
        .count();
    let mut selected = None;
    let summary = format!("{count}/{} ready", items.len());
    render_disclosure::show(ui, "frame-queue-results", "Frame results", &summary,
        Glyph::Result, true, |ui| {
        ScrollArea::vertical()
            .id_salt("frame-result-scroll")
            .max_height(172.)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for f in items {
                    let (caption, color) = match &f.state {
                        FrameState::Pending => ("Not run", QUIET),
                        FrameState::Inspecting => ("Checking EXR", ACCENT),
                        FrameState::Rendering => ("Rendering", ACCENT),
                        FrameState::Rendered => ("Rendered", SUCCESS),
                        FrameState::Skipped => ("Kept existing", SUB),
                        FrameState::Failed(_) => ("Failed", WARN),
                        FrameState::Cancelled => ("Cancelled", SUB),
                    };
                    ui.horizontal(|ui| {
                        ui.add_sized(
                            [72., 22.],
                            Label::new(
                                RichText::new(format!("Frame {}", f.frame))
                                    .size(12.)
                                    .color(INK),
                            )
                            .truncate(),
                        )
                        .on_hover_text(f.output.display().to_string());
                        let status = ui.label(RichText::new(caption).color(color).size(12.));
                        if let FrameState::Failed(reason) = &f.state {
                            status.on_hover_text(reason);
                        }
                        if matches!(f.state, FrameState::Rendered | FrameState::Skipped)
                            && ui
                                .small_button("View")
                                .on_hover_text(f.output.display().to_string())
                                .clicked()
                        {
                            selected = Some(FrameAction::View(f.output.clone()));
                        }
                        if f.state == FrameState::Rendered
                            && ui
                                .add_enabled(denoise_idle, Button::new("Denoise").small())
                                .on_hover_text(
                                    "Open this rendered EXR in Denoise without starting a job.",
                                )
                                .clicked()
                        {
                            selected = Some(FrameAction::Denoise(f.output));
                        }
                    });
                }
            });
    });
    selected
}

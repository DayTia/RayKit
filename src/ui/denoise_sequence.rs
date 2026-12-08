//! Native controls for an explicit numbered EXR sequence. App owns dialogs,
//! jobs, cancellation and verification; this module never touches disk.
use super::*;

const MIN_FRAMES: u32 = 2;
const MAX_FRAMES: u32 = 120;
const DISPLAY_LOG_LINES: usize = 120;
const TEMPORAL_REQUIREMENTS: &str = "Every frame needs a multichannel V-Ray EXR with Velocity (motion vectors). Process each shot separately.";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Action {
    #[default]
    None,
    PickInput,
    PickDestination,
    Run,
    Cancel,
}

struct SequencePreview {
    viewer: Viewer,
    first: String,
    frame: u32,
    due: Option<Instant>,
    playing: bool,
    next: Option<Instant>,
    restore_layer: Option<String>,
}

impl Default for SequencePreview {
    fn default() -> Self {
        Self { viewer: Viewer::for_sequence(), first: String::new(), frame: 0,
            due: None, playing: false, next: None, restore_layer: None }
    }
}

impl SequencePreview {
    fn seek(&mut self, frame: u32) {
        self.frame = frame;
        self.due = Some(Instant::now() + Duration::from_millis(115));
        self.viewer.cancel();
    }
}

pub(super) struct SequenceForm {
    preview: SequencePreview,
    pub(super) input: String,
    pub(super) destination: String,
    pub(super) count: u32,
    pub(super) nvidia_temporal: bool,
    pub(super) engine: DenoiserEngine,
    pub(super) blend_neighbors: bool,
    pub(super) outside_context: bool,
    pub(super) status: Option<(String, bool)>,
    pub(super) progress: Option<(u32, u32)>,
    pub(super) log: VecDeque<String>,
    pub(super) dialog_busy: bool,
    pub(super) blocked_reason: Option<&'static str>,
}

impl Default for SequenceForm {
    fn default() -> Self {
        Self {
            preview: SequencePreview::default(),
            input: String::new(),
            destination: String::new(),
            count: 2,
            nvidia_temporal: false,
            engine: DenoiserEngine::Vray,
            blend_neighbors: false,
            outside_context: false,
            status: None,
            progress: None,
            log: VecDeque::new(),
            dialog_busy: false,
            blocked_reason: None,
        }
    }
}

impl SequenceForm {
    pub(super) fn viewer(&mut self) -> &mut Viewer { &mut self.preview.viewer }

    pub(super) fn show_settings(&mut self, ui: &mut Ui, installed: bool, busy: bool) -> Action {
        self.setup(ui, installed, busy)
    }

    pub(super) fn show_activity(&self, ui: &mut Ui, busy: bool) {
        self.activity(ui, busy);
    }

    pub(super) fn tick_preview(&mut self, ctx: &Context, visible: bool) {
        let p = &mut self.preview;
        p.viewer.tick(ctx);
        if !visible {
            p.playing = false;
            if p.due.take().is_some() || p.viewer.loading() {
                p.viewer.cancel();
                p.first.clear();
            }
            return;
        }
        let now = Instant::now();
        let input = self.input.trim();
        if p.first != input {
            p.first = input.to_owned();
            p.frame = 0;
            p.playing = false;
            p.restore_layer = None;
            p.viewer.clear();
            p.due = (!input.is_empty()).then_some(now + Duration::from_millis(320));
        }
        let last = self.count.clamp(MIN_FRAMES, MAX_FRAMES) - 1;
        if p.frame > last { p.seek(last); }
        if p.viewer.loading() { return; }
        if let Some(due) = p.due {
            if let Some(wait) = due.checked_duration_since(now) { ctx.request_repaint_after(wait); return; }
            p.due = None;
            p.restore_layer = p.viewer.source_element_name().map(str::to_owned).or(p.restore_layer.take());
            match core::denoise_sequence::preview_frame(Path::new(&p.first), p.frame)
                .and_then(|(_, frame)| p.viewer.open(ctx, Slot::Source, frame, None))
            {
                Ok(()) => {}
                Err(error) => { p.playing = false; p.viewer.message = Some(error); }
            }
            return;
        }
        if p.viewer.message.is_some() {
            p.playing = false;
            return;
        }
        if let Some(layer) = p.restore_layer.take() {
            if let Err(error) = p.viewer.select_exr_element(ctx, &layer) {
                p.viewer.message = Some(error);
                p.playing = false;
            }
            if p.viewer.loading() { return; }
        }
        if p.playing {
            if let Some(wait) = p.next.and_then(|next| next.checked_duration_since(now)) {
                ctx.request_repaint_after(wait);
            } else if p.frame < last {
                p.seek(p.frame + 1);
                p.next = Some(now + Duration::from_millis(250));
                ctx.request_repaint_after(Duration::from_millis(115));
            } else {
                p.playing = false;
            }
        }
    }

    pub(super) fn show_timeline(&mut self, ui: &mut Ui, floating: bool) {
        let p = &mut self.preview;
            let first = core::denoise_sequence::preview_frame(Path::new(self.input.trim()), 0).ok().map(|(n, _)| n);
            let last = self.count.clamp(MIN_FRAMES, MAX_FRAMES) - 1;
            match sequence_timeline::show(ui, first, last, p.frame, p.playing, p.viewer.loading() || p.due.is_some()) {
                Some(sequence_timeline::Action::Seek(target)) => {
                    p.playing = false;
                    p.seek(target);
                }
                Some(sequence_timeline::Action::TogglePlay) => {
                    p.playing = !p.playing;
                    if p.playing {
                        if p.frame == last { p.seek(0); }
                        else if !p.viewer.has_image() { p.seek(p.frame); }
                        p.next = Some(Instant::now() + Duration::from_millis(250));
                    }
                }
                None => {}
            }
            if let Some(due) = p.due { ui.ctx().request_repaint_after(due.saturating_duration_since(Instant::now())); }
            else if p.playing { ui.ctx().request_repaint_after(Duration::from_millis(50)); }
            if floating && (p.due.is_some() || p.playing || p.viewer.loading()) {
                ui.ctx().request_repaint_after_for(Duration::from_millis(100), ViewportId::ROOT);
            }
    }

    fn setup(&mut self, ui: &mut Ui, installed: bool, busy: bool) -> Action {
        frame(SIDE, 14)
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                if ui.ctx().screen_rect().height() < 550. {
                    ui.spacing_mut().item_spacing.y = 4.;
                }
                let mut action = Action::None;
                with_glyph(ui, Glyph::Tune, "Sequence setup", 17., INK);
                note(ui, "Denoise consecutive, numbered OpenEXR frames.", SUB);
                ui.add_space(2.);
                ui.add_enabled_ui(!busy, |ui| {
                    with_glyph(ui, Glyph::Source, "First EXR frame", 13., INK);
                    if path_input(ui, "denoise-first-exr", &mut self.input, "e.g. beauty.0001.exr", !self.dialog_busy) {
                        action = Action::PickInput;
                    }
                    ui.add_space(1.);
                    with_glyph(ui, Glyph::Folder, "Output parent folder", 13., INK);
                    if path_input(
                        ui, "denoise-sequence-destination", &mut self.destination,
                        "Choose where to create the result folder", !self.dialog_busy,
                    ) {
                        action = Action::PickDestination;
                    }
                    note(ui, "For shot_0001.exr, saves inside a new shot-denoised folder. Originals stay unchanged.", SUB);
                    ui.add_space(2.);
                    motion::reveal(ui, "temporal-mode", self.engine == DenoiserEngine::Nvidia, |ui| {
                        render_controls::check(ui, &mut self.nvidia_temporal, "NVIDIA Temporal");
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 12.;
                        ui.horizontal(|ui| {
                            label(ui, "Frame count", 13., INK);
                            input_fields::number(ui,
                                DragValue::new(&mut self.count)
                                    .range(MIN_FRAMES..=MAX_FRAMES)
                                    .speed(0.25)
                                    .max_decimals(0),
                            )
                            .on_hover_text("2 to 120 consecutive frames, including the first frame.");
                        });
                        if self.engine == DenoiserEngine::Vray {
                            ui.horizontal(|ui| {
                                label(ui, "Blending", 13., INK);
                                use render_controls::Choice;
                                let options = [
                                    Choice { hint: "Denoise each frame independently.", ..Choice::new(false, "Off") },
                                    Choice { hint: "Blend with one neighboring frame on each side where available.", ..Choice::new(true, "Adjacent frames") },
                                ];
                                if let Some(blend) = render_controls::choices(ui, "sequence-blend", self.blend_neighbors, &options, None) {
                                    self.blend_neighbors = blend;
                                    if !blend { self.outside_context = false; }
                                }
                            });
                        }
                    });
                    if self.engine == DenoiserEngine::Nvidia && self.nvidia_temporal {
                        note(ui, TEMPORAL_REQUIREMENTS, SUB);
                    } else if self.engine == DenoiserEngine::Vray && self.blend_neighbors {
                        render_controls::check(ui, &mut self.outside_context, "Use frames just outside this range");
                        note(ui, "Reads one frame before and one after, if available, with the same filename prefix. Only selected frames are saved. Leave off at shot cuts.", SUB);
                    } else {
                        note(ui, "Count includes the first frame. Use consecutive numbers with no gaps.", SUB);
                    }
                });
                ui.add_space(4.);
                if busy {
                    if render_controls::action(ui, "Cancel sequence", render_controls::ActionState::Running).clicked() {
                        action = Action::Cancel;
                    }
                } else {
                    let has_input = self.has_numbered_exr();
                    let has_destination = !self.destination.trim().is_empty();
                    let valid_count = (MIN_FRAMES..=MAX_FRAMES).contains(&self.count);
                    let disabled = if !installed {
                        Some("Choose a V-Ray installation with Denoiser in Settings.")
                    } else if self.blocked_reason.is_some() {
                        self.blocked_reason
                    } else if self.dialog_busy {
                        Some("Finish selecting a file or folder first.")
                    } else if !has_input || !has_destination {
                        Some("Choose a numbered EXR and an output folder to start.")
                    } else if !valid_count {
                        Some("Choose a frame count from 2 to 120.")
                    } else {
                        None
                    };
                    let state = if disabled.is_none() { render_controls::ActionState::ReadyQueue } else { render_controls::ActionState::Unavailable };
                    if render_controls::action(ui, "Denoise sequence", state)
                    .on_disabled_hover_text(disabled.unwrap_or_default())
                    .clicked()
                    {
                        action = Action::Run;
                    }
                    if !installed {
                        note(ui, "V-Ray Denoiser was not found. Choose an installation in Settings.", WARN);
                    } else if let Some(reason) = self.blocked_reason {
                        note(ui, reason, WARN);
                    } else if !self.input.trim().is_empty() && !has_input {
                        note(ui, "Choose an EXR ending in a frame number, such as beauty.0001.exr.", WARN);
                    }
                }
                action
            })
            .inner
    }

    fn has_numbered_exr(&self) -> bool {
        let p = Path::new(self.input.trim());
        p.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exr"))
            && p.file_stem()
                .and_then(|stem| stem.as_encoded_bytes().last())
                .is_some_and(u8::is_ascii_digit)
    }

    fn activity(&self, ui: &mut Ui, busy: bool) {
        frame(SIDE, 14).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            with_glyph(ui, Glyph::Log, "Sequence activity", 17., INK);
            match self.status.as_ref() {
                Some((status, error)) => note(ui, status, if *error { WARN } else { INK }),
                None if busy => note(ui, "Processing sequence…", ACCENT),
                None => note(ui, "No sequence started", SUB),
            };
            if let Some((done, total)) = self.progress.filter(|&(_, total)| total > 0) {
                let done = done.min(total);
                ui.add(
                    ProgressBar::new(done as f32 / total as f32)
                        .fill(SEL)
                        .text(format!("{done} / {total} frames")),
                );
            }
            ui.add_space(2.);
            frame(INSET, 8).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                if self.log.is_empty() {
                    note(ui, "V-Ray messages will appear here.", QUIET);
                } else {
                    ScrollArea::vertical()
                        .id_salt("denoise-sequence-transcript")
                        .max_height(183.)
                        .auto_shrink([false, true])
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 3.;
                            for line in self
                                .log
                                .iter()
                                .skip(self.log.len().saturating_sub(DISPLAY_LOG_LINES))
                            {
                                let display: String = line.chars().take(480).collect();
                                note(ui, &display, SUB);
                            }
                        });
                }
            });
        });
    }
}

fn path_input(
    ui: &mut Ui,
    id: &'static str,
    path: &mut String,
    placeholder: &'static str,
    can_browse: bool,
) -> bool {
    ui.horizontal(|ui| {
        let measured = ui.fonts(|f| {
            f.layout_no_wrap("Browse".into(), FontId::proportional(13.), INK)
                .size()
                .x
        });
        let reserve =
            measured + 21. + 2. * ui.spacing().button_padding.x + ui.spacing().item_spacing.x;
        // TextEdit includes horizontal margins outside its desired width.
        let width = (ui.available_width() - reserve - 16.).max(1.);
        input_fields::text_field(ui,
            TextEdit::singleline(path)
                .id_salt(id)
                .hint_text(placeholder)
                .desired_width(width),
        );
        ui.add_enabled_ui(can_browse, |ui| btn(ui, "Browse", Glyph::Folder, false))
            .inner
            .on_disabled_hover_text("Finish selecting a file or folder first.")
            .clicked()
    })
    .inner
}

fn note(ui: &mut Ui, text: &str, color: Color32) {
    ui.add(Label::new(RichText::new(text).size(11.5).color(color)).wrap());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> SequenceForm {
        SequenceForm {
            input: "D:/Studio/shot_0010.exr".into(),
            destination: "D:/Studio/Finishing".into(),
            count: 12,
            ..SequenceForm::default()
        }
    }

    fn paint(
        form: &mut SequenceForm,
        ctx: &Context,
        width: f32,
        installed: bool,
        busy: bool,
        events: Vec<egui::Event>,
    ) -> (FullOutput, Action) {
        let mut action = Action::None;
        let output = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 470.))),
                events,
                ..Default::default()
            },
            |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    action = form.show_settings(ui, installed, busy);
                    form.show_activity(ui, busy);
                });
            },
        );
        (output, action)
    }

    fn captions(output: &FullOutput, needle: &str) -> Vec<Rect> {
        output
            .shapes
            .iter()
            .filter_map(|clipped| {
                let Shape::Text(text) = &clipped.shape else {
                    return None;
                };
                let bounds = text.visual_bounding_rect();
                (text.galley.text() == needle && clipped.clip_rect.contains_rect(bounds))
                    .then_some(bounds)
            })
            .collect()
    }

    fn caption(output: &FullOutput, needle: &str) -> Rect {
        *captions(output, needle)
            .first()
            .unwrap_or_else(|| panic!("fully visible caption missing: {needle}"))
    }

    fn click(pos: Pos2) -> Vec<egui::Event> {
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        vec![egui::Event::PointerMoved(pos), button(true), button(false)]
    }

    #[test]
    fn timeline_seek_preserves_the_named_layer_in_the_next_frame() {
        use exr::prelude::*;
        let base = std::env::temp_dir().join(format!("raykit-timeline-fixture-{}", std::process::id()));
        fs::create_dir(&base).unwrap();
        struct Clean(PathBuf);
        impl Drop for Clean { fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); } }
        let _clean = Clean(base.clone());
        for i in [42, 43] {
            let channels = SpecificChannels::build().with_channel("R").with_channel("G").with_channel("B")
                .with_channel("Reflection.R").with_channel("Reflection.G").with_channel("Reflection.B")
                .with_pixel_fn(move |_| (0.2f32, 0.4f32, 0.6f32, i as f32, 0.1f32, 0.2f32));
            Image::from_channels((8,4), channels).write().non_parallel()
                .to_file(base.join(format!("shot.{i:04}.exr"))).unwrap();
        }
        let ctx = Context::default();
        let mut form = SequenceForm { input: base.join("shot.0042.exr").to_string_lossy().into(), ..Default::default() };
        form.tick_preview(&ctx, true);
        form.preview.due = Some(Instant::now());
        let finish = |form: &mut SequenceForm| {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                form.tick_preview(&ctx, true);
                if !form.preview.viewer.loading() { break; }
                assert!(Instant::now() < deadline);
                thread::sleep(Duration::from_millis(3));
            }
            assert!(form.preview.viewer.message.is_none(), "{:?}", form.preview.viewer.message);
        };
        finish(&mut form);
        assert!(form.preview.viewer.has_image());
        form.preview.viewer.select_exr_element(&ctx, "Reflection").unwrap();
        finish(&mut form);
        form.preview.seek(1);
        form.preview.due = Some(Instant::now());
        finish(&mut form);
        assert_eq!(form.preview.viewer.source_element_name(), Some("Reflection"));
        assert_eq!(form.preview.frame, 1);
    }

    #[test]
    fn form_stays_readable_and_activity_reflows_at_both_sizes() {
        for w in [660., 1100.] {
            let (o, _) = paint(&mut fixture(), &Context::default(), w, true, false, vec![]);
            let setup = caption(&o, "Sequence setup");
            let activity = caption(&o, "Sequence activity");
            for label in [
                "First EXR frame",
                "Output parent folder",
                "Frame count",
                "Adjacent frames",
                "Denoise sequence",
                "No sequence started",
            ] {
                caption(&o, label);
            }
            assert_eq!(captions(&o, "Browse").len(), 2);
            assert!(setup.bottom() < activity.top());
            assert!((setup.left() - activity.left()).abs() < 1.);
        }
    }

    #[test]
    fn browse_blend_start_and_cancel_are_pointer_actions() {
        let ctx = Context::default();
        let mut f = fixture();
        let (o, _) = paint(&mut f, &ctx, 660., true, false, vec![]);
        let browse = captions(&o, "Browse");
        for (point, expected) in [
            (browse[0].center(), Action::PickInput),
            (browse[1].center(), Action::PickDestination),
            (caption(&o, "Adjacent frames").center(), Action::None),
        ] {
            assert_eq!(
                paint(&mut f, &ctx, 660., true, false, click(point)).1,
                expected
            );
        }
        assert!(f.blend_neighbors);
        let (o, _) = paint(&mut f, &ctx, 660., true, false, vec![]);
        let run = caption(&o, "Denoise sequence").center();
        assert_eq!(
            paint(&mut f, &ctx, 660., true, false, click(run)).1,
            Action::Run
        );
        let (o, _) = paint(&mut f, &ctx, 660., true, true, vec![]);
        caption(&o, "Processing sequence…");
        let adjacent = caption(&o, "Off").center();
        let stop = caption(&o, "Cancel sequence").center();
        assert_eq!(
            paint(&mut f, &ctx, 660., true, true, click(adjacent)).1,
            Action::None
        );
        assert!(f.blend_neighbors);
        assert_eq!(
            paint(&mut f, &ctx, 660., true, true, click(stop)).1,
            Action::Cancel
        );
    }

    #[test]
    fn outside_context_is_visible_only_with_blending_and_resets_on_off() {
        const OPTION: &str = "Use frames just outside this range";
        const HELP: &str = "Reads one frame before and one after, if available, with the same filename prefix. Only selected frames are saved. Leave off at shot cuts.";
        for w in [660., 1100.] {
            let ctx = Context::default();
            let mut f = fixture();
            assert!(!f.outside_context);
            let (before, _) = paint(&mut f, &ctx, w, true, false, vec![]);
            assert!(captions(&before, OPTION).is_empty());
            let adjacent = caption(&before, "Adjacent frames").center();
            paint(&mut f, &ctx, w, true, false, click(adjacent));
            let (inside, _) = paint(&mut f, &ctx, w, true, false, vec![]);
            caption(&inside, HELP);
            assert!(!f.outside_context);
            let check = caption(&inside, OPTION).center();
            paint(&mut f, &ctx, w, true, false, click(check));
            assert!(f.outside_context);
            paint(&mut f, &ctx, w, true, true, click(check));
            assert!(f.outside_context, "busy jobs lock input choices");
            let (ready, _) = paint(&mut f, &ctx, w, true, false, vec![]);
            let off = caption(&ready, "Off").center();
            paint(&mut f, &ctx, w, true, false, click(off));
            let (after, _) = paint(&mut f, &ctx, w, true, false, vec![]);
            assert!(!f.outside_context);
            assert!(captions(&after, OPTION).is_empty());
            assert_eq!(
                caption(&before, "Frame count"),
                caption(&after, "Frame count")
            );
        }
    }

    #[test]
    fn temporal_engine_replaces_classic_options_and_requires_velocity() {
        for w in [420., 660., 1100.] {
            let ctx = Context::default();
            let mut f = SequenceForm {
                blend_neighbors: true,
                outside_context: true,
                ..fixture()
            };
            const CONTEXT: &str = "Use frames just outside this range";
            let (classic, _) = paint(&mut f, &ctx, w, true, false, vec![]);
            assert!(!f.nvidia_temporal);
            caption(&classic, CONTEXT);
            assert!(captions(&classic, TEMPORAL_REQUIREMENTS).is_empty());

            f.engine = DenoiserEngine::Nvidia;
            // The exclusive fields finish revealing before testing their final geometry.
            for _ in 0..14 { paint(&mut f, &ctx, w, true, false, vec![]); }
            let (nvidia, _) = paint(&mut f, &ctx, w, true, false, vec![]);
            assert!(captions(&nvidia, "Blending").is_empty());
            let temporal_pick = caption(&nvidia, "NVIDIA Temporal").center();
            paint(&mut f, &ctx, w, true, false, click(temporal_pick));
            let (temporal, _) = paint(&mut f, &ctx, w, true, false, vec![]);
            assert!(f.nvidia_temporal);
            caption(&temporal, TEMPORAL_REQUIREMENTS);
            caption(&temporal, "Frame count");
            for classic_only in ["Blending", "Adjacent frames", CONTEXT] {
                assert!(captions(&temporal, classic_only).is_empty());
            }
            f.engine = DenoiserEngine::Vray;
            for _ in 0..14 { paint(&mut f, &ctx, w, true, false, vec![]); }
            let (classic, _) = paint(&mut f, &ctx, w, true, false, vec![]);
            assert!(captions(&classic, "NVIDIA Temporal").is_empty());
            assert!(f.blend_neighbors && f.outside_context);
            caption(&classic, CONTEXT);
        }
    }

    #[test]
    fn capability_gate_explains_disabled_start_without_hiding_browse() {
        let ctx = Context::default();
        let blocked = "This Denoiser does not advertise hidden preview support.";
        let mut f = SequenceForm {
            blocked_reason: Some(blocked),
            ..fixture()
        };
        let (o, _) = paint(&mut f, &ctx, 660., true, false, vec![]);
        caption(&o, blocked);
        let run = caption(&o, "Denoise sequence").center();
        let browse = caption(&o, "Browse").center();
        assert_eq!(
            paint(&mut f, &ctx, 660., true, false, click(run)).1,
            Action::None
        );
        assert_eq!(
            paint(&mut f, &ctx, 660., true, false, click(browse)).1,
            Action::PickInput
        );
    }

    #[test]
    fn stops_start_for_malformed_blank_or_busy_requests() {
        for (input, folder, installed, picker) in [
            ("plain.exr", "out", true, false),
            ("image.0001.png", "out", true, false),
            ("image.0001.exr", "", true, false),
            ("image.0001.exr", "out", false, false),
            ("image.0001.exr", "out", true, true),
        ] {
            let ctx = Context::default();
            let mut f = SequenceForm {
                input: input.into(),
                destination: folder.into(),
                dialog_busy: picker,
                ..fixture()
            };
            let (o, _) = paint(&mut f, &ctx, 660., installed, false, vec![]);
            let run = caption(&o, "Denoise sequence").center();
            assert_eq!(
                paint(&mut f, &ctx, 660., installed, false, click(run)).1,
                Action::None
            );
            if picker {
                let browse = caption(&o, "Browse").center();
                assert_eq!(
                    paint(&mut f, &ctx, 660., installed, false, click(browse)).1,
                    Action::None
                );
            }
        }
    }
}

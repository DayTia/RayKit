//! A source, its denoiser and its A/B viewer form one workspace. Detaching moves
//! presentation only; no second decoder, copy of a texture, or duplicate job.
use super::*;

const ENGINES: [(DenoiserEngine, &str, &str, Glyph); 3] = [
    (
        DenoiserEngine::Vray,
        "V-Ray",
        "Adjustable strength",
        Glyph::Tune,
    ),
    (
        DenoiserEngine::Nvidia,
        "NVIDIA AI",
        "GPU denoising",
        Glyph::Pulse,
    ),
    (
        DenoiserEngine::Intel,
        "Intel OIDN",
        "Open Image Denoise",
        Glyph::Chain,
    ),
];

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum ElementMode {
    #[default]
    Default,
    All,
    Choose,
}

pub(super) struct DenoiseBench {
    pub(super) preview: Viewer,
    pub(super) engine: DenoiserEngine,
    pub(super) current_job: Option<u64>,
    pub(super) strength: f32,
    pub(super) radius: u32,
    pub(super) intel_prefilter: bool,
    pub(super) nvidia_upscale_2x: bool,
    pub(super) elements: Vec<String>,
    pub(super) element_mode: ElementMode,
    source: PathBuf,
    load_at: Option<Instant>,
    result: Option<PathBuf>,
    pub(super) detached: bool,
    sized: bool,
}
impl Default for DenoiseBench {
    fn default() -> Self {
        Self {
            preview: Viewer::for_denoise(),
            engine: DenoiserEngine::Vray,
            current_job: None,
            strength: 1.,
            radius: 10,
            intel_prefilter: false,
            nvidia_upscale_2x: false,
            elements: Vec::new(),
            element_mode: ElementMode::Default,
            source: PathBuf::new(),
            load_at: None,
            result: None,
            detached: false,
            sized: false,
        }
    }
}
impl DenoiseBench {
    pub(super) fn offer_room(&mut self, ctx: &Context) {
        if self.sized {
            return;
        }
        self.sized = true;
        let target = ctx.input(|i| {
            let v = i.viewport();
            if v.maximized == Some(true) || v.fullscreen == Some(true) {
                return None;
            }
            let window = v.inner_rect?;
            // A resized or restored custom window is a user preference.
            if (window.width() - 1100.).abs() > 5. || (window.height() - 730.).abs() > 5. {
                return None;
            }
            let monitor = v.monitor_size?;
            let pos = window.min;
            // egui reports desktop coordinates, not this monitor's work-area origin.
            // On a secondary monitor with ambiguous bounds, trust the window the user placed.
            if pos.x < 0.
                || pos.y < 0.
                || pos.x + window.width() > monitor.x + 1.
                || pos.y + window.height() > monitor.y + 1.
            {
                return None;
            }
            let available = (monitor - pos.to_vec2() - vec2(24., 56.)).max(window.size());
            let target = vec2(1360., 830.).min(available).max(window.size());
            ((target - window.size()).length() > 8.).then_some(target)
        });
        if let Some(target) = target {
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(target));
        }
    }
    pub(super) fn select_source(&mut self, source: PathBuf) {
        if self.source == source {
            return;
        }
        self.source = source;
        self.elements.clear();
        self.element_mode = ElementMode::Default;
        self.preview.clear();
        self.current_job = None;
        self.result = None;
        // Short debounce while the user types a path; only decode EXR/VRIMG.
        self.load_at = self
            .source
            .extension()
            .and_then(|ext| ext.to_str())
            .filter(|ext| Tool::Denoise.input_extensions().iter().any(|e| ext.eq_ignore_ascii_case(e)))
            .map(|_| Instant::now() + Duration::from_millis(300));
    }
    pub(super) fn retry_vrimg_source(&mut self) {
        if self
            .source
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("vrimg"))
            && !self.preview.has_image()
        {
            self.load_at = Some(Instant::now());
        }
    }
    pub(super) fn begin(&mut self, id: u64) {
        self.current_job = Some(id);
        self.result = None;
        self.preview.clear_result();
    }
    pub(super) fn publish(&mut self, result: PathBuf) {
        self.result = Some(result);
    }
    pub(super) fn cancel(&mut self) {
        self.load_at = None;
        self.result = None;
        self.preview.cancel();
    }
    pub(super) fn tick(&mut self, ctx: &Context, extractor: Option<PathBuf>) {
        self.preview.tick(ctx);
        if self.preview.loading() {
            return;
        }
        if let Some(due) = self.load_at {
            if let Some(delay) = due.checked_duration_since(Instant::now()) {
                ctx.request_repaint_after(delay);
                return;
            }
            self.load_at = None;
            if let Err(e) = self
                .preview
                .open(ctx, Slot::Source, self.source.clone(), extractor)
            {
                self.preview.message = Some(e);
            }
            return;
        }
        if self.preview.has_image() {
            if let Some(result) = self.result.take() {
                if let Err(e) = self.preview.open(ctx, Slot::Result, result, extractor) {
                    self.preview.message = Some(e);
                }
            }
        }
    }
}

pub(super) fn viewport_button(ui: &mut Ui, dock: bool) -> Response {
    drawn_button(ui, if dock { "Dock preview" } else { "Detach" }, false,
        |ui, rect, ink| draw_viewport_icon(ui, rect, ink, dock))
}

pub(super) fn denoise_viewport_id(dock: bool) -> Id {
    Id::new(("raykit-denoise-toolbar-viewport", dock))
}

fn denoise_viewport_button(ui: &mut Ui, dock: bool) -> Response {
    let (_, rect) = ui.allocate_space(vec2(29., 28.));
    let response = ui.interact(rect, denoise_viewport_id(dock), Sense::click());
    let label = if dock { "Dock preview" } else { "Detach preview" };
    response.widget_info(|| egui::WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), label));
    if ui.is_rect_visible(rect) {
        let hover = motion::blend(ui.ctx(), response.id.with("hover"), response.hovered(), 0.11);
        if hover > 0. { ui.painter().rect_filled(rect, 5, SEL.gamma_multiply(hover)); }
        if response.has_focus() {
            ui.painter().rect_stroke(rect.shrink(1.), 5, Stroke::new(1., ACCENT), StrokeKind::Inside);
        }
        let ink = mix(SUB, INK, hover);
        draw_viewport_icon(ui, Rect::from_center_size(rect.center(), Vec2::splat(17.)), ink, dock);
    }
    response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(label)
}

pub(super) fn draw_viewport_icon(ui: &Ui, r: Rect, color: Color32, dock: bool) {
    let p = ui.painter();
    let rect = r.shrink(1.);
    let arrow = |x: f32, y: f32| rect.left_top() + vec2(x * rect.width(), y * rect.height());
    let stroke = Stroke::new(1.45, color);
    p.add(Shape::line(vec![
        arrow(0.43, 0.24), arrow(0.08, 0.24), arrow(0.08, 0.94),
        arrow(0.81, 0.94), arrow(0.81, 0.55),
    ], stroke));
    p.line_segment([arrow(0.40, 0.62), arrow(0.93, 0.09)], stroke);
    let tip = if dock {
        [(0.40, 0.31), (0.40, 0.62), (0.72, 0.62)]
    } else {
        [(0.60, 0.09), (0.93, 0.09), (0.93, 0.40)]
    };
    p.add(Shape::line(tip.iter().map(|&(x, y)| arrow(x, y)).collect(), stroke));
}

fn switch(ui: &mut Ui, value: &mut bool, text: &str) -> Response {
    render_controls::switch(ui, value, text)
}

pub(super) fn workbench_columns(width: f32) -> Option<(f32, f32, f32)> {
    if width < 880. { return None; }
    let gap = 18.;
    let right = ((width - gap) * 0.37).clamp(310., 520.);
    Some((width - right - gap, right, gap))
}

impl App {
    pub(super) fn denoise_workbench(&mut self, ui: &mut Ui) {
        let width = ui.available_width();
        if let Some((preview, controls, gap)) = workbench_columns(width) {
            let height = (ui.clip_rect().bottom() - ui.next_widget_position().y - 175.).clamp(230., 760.);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                ui.allocate_ui_with_layout(vec2(preview, 0.), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(preview);
                    self.denoise_preview_host(ui, height);
                });
                ui.allocate_ui_with_layout(vec2(controls, 0.), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(controls);
                    self.denoise_settings_column(ui);
                });
            });
        } else {
            self.denoise_settings_column(ui);
            ui.add_space(4.);
            self.denoise_preview_host(ui, (width * 0.55).clamp(185., 340.));
        }
    }

    fn denoise_settings_column(&mut self, ui: &mut Ui) {
        // Apply mode changes after this frame's preview is drawn; both views
        // reuse the same region and the same floating viewport next frame.
        self.denoise_mode_picker(ui);
        motion::replacing(ui, "denoise-form", self.sequence_mode as usize, |ui| {
            if self.sequence_mode {
                self.denoise_sequence_panel(ui);
                self.denoise_option_fields(ui, true);
                self.denoise_elements(ui);
            } else {
                self.denoise_controls(ui);
            }
        });
        let browse_config = frame(SIDE, 14).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            with_glyph(ui, Glyph::Tune, "Color Management", 17., INK);
            if self.sequence_mode { self.denoise_sequence.viewer().show_color_management_open(ui, true) }
            else { self.denoise.preview.show_color_management_open(ui, true) }
        }).inner;
        if browse_config { self.pick(ui.ctx(), Pick::DenoiseOcioConfig); }
        motion::reveal(ui, "sequence-activity", self.sequence_mode, |ui| {
            self.denoise_sequence.show_activity(ui, self.sequence_job.is_some());
        });
    }

    fn denoise_preview_host(&mut self, ui: &mut Ui, height: f32) {
        if self.denoise.detached {
            frame(SIDE, 14).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    with_glyph(ui, Glyph::Compare, "Preview is in its own window", 14., INK);
                    if viewport_button(ui, true).clicked() { self.denoise.detached = false; }
                });
            });
        } else {
            self.denoise_panel(ui, height, false);
        }
    }

    pub(super) fn denoise_engine_picker(&mut self, ui: &mut Ui) {
        use render_controls::Choice;
        let choices = ENGINES.map(|(value, label, desc, glyph)| {
            let unavailable = self.denoise_gate(value, false, false);
            Choice { value, label, icon: Some(glyph), enabled: unavailable.is_none(),
                hint: unavailable.unwrap_or(desc) }
        });
        ui.horizontal_wrapped(|ui| {
            label(ui, "Engine", 12., SUB);
            if let Some(engine) = render_controls::choices(ui, "single-denoise-engine", self.denoise.engine, &choices, None) {
                self.denoise.engine = engine;
            }
        });
        self.denoise_installation_note(ui);
    }

    fn denoise_installation_note(&mut self, ui: &mut Ui) {
        use crate::installation_check::ToolCheck;
        let verified = self
            .installation_probe_report
            .as_ref()
            .is_some_and(|report| matches!(report.denoiser, ToolCheck::Denoiser { .. }));
        let selected_blocked = self.denoise_gate(self.denoise.engine, false, false);
        let has_blocked = ENGINES
            .iter()
            .any(|(engine, ..)| self.denoise_gate(*engine, false, false).is_some());
        let (hint, tone) = if !verified {
            ("Denoiser options not verified.", SUB)
        } else if selected_blocked.is_some() {
            (
                "Selected engine is unavailable. Choose another engine or installation.",
                WARN,
            )
        } else if has_blocked {
            ("Some engines are not advertised by this installation.", SUB)
        } else {
            ("Options read from Denoiser help. No hardware test.", SUB)
        };
        ui.horizontal_wrapped(|ui| {
            let note = ui.label(RichText::new(hint).color(tone).size(11.5));
            if let Some(reason) = selected_blocked {
                note.on_hover_text(reason);
            }
            if ui
                .add(
                    Label::new(RichText::new("Installation check").size(11.5).color(ACCENT))
                        .sense(Sense::click()),
                )
                .on_hover_cursor(CursorIcon::PointingHand)
                .on_hover_text(
                    "Open Settings to run the check or choose another V-Ray installation.",
                )
                .clicked()
            {
                self.change(ui.ctx(), Page::Settings);
            }
        });
    }

    fn denoise_panel(&mut self, ui: &mut Ui, height: f32, floating: bool) {
        frame(SIDE, 14).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            let viewer = if self.sequence_mode { self.denoise_sequence.viewer() } else { &mut self.denoise.preview };
            let top = ui.next_widget_position().y;
            egui::Frame::NONE.fill(INSET).corner_radius(8).inner_margin(Margin::symmetric(8, 3)).show(ui, |ui| {
                let available = ui.available_width();
                ui.set_min_width(available);
                ui.horizontal_top(|ui| {
                    let end = 29.;
                    let fields = (available - end - ui.spacing().item_spacing.x).max(100.);
                    ui.allocate_ui_with_layout(vec2(fields, 34.), Layout::top_down(Align::Min), |ui| {
                        ui.set_width(fields);
                        ui.horizontal_wrapped(|ui| {
                            with_glyph(ui, Glyph::Compare, "Preview", 14., INK);
                            viewer.layer_controls(ui, true);
                            ui.add_space(8.);
                            viewer.compact_exposure(ui);
                            if viewer.loading() && btn(ui, "Cancel preview", Glyph::Stop, false).clicked() { viewer.cancel(); }
                        });
                    });
                    ui.allocate_ui_with_layout(vec2(end, 34.), Layout::right_to_left(Align::Center), |ui| {
                        if denoise_viewport_button(ui, floating).clicked() {
                            self.denoise.detached = !floating;
                            ui.ctx().request_repaint_of(ViewportId::ROOT);
                        }
                    });
                });
            });
            viewer.show_canvas(ui, (height - (ui.next_widget_position().y - top)).max(120.));
            ui.add_space(4.);
            if self.sequence_mode {
                self.denoise_sequence.show_timeline(ui, floating);
            } else {
                let frame = self.denoise.preview.has_image().then_some(1);
                let _ = sequence_timeline::show(ui, frame, 0, 0, false, self.denoise.preview.loading());
            }
        });
    }

    fn denoise_elements(&mut self, ui: &mut Ui) {
        let viewer = if self.sequence_mode { self.denoise_sequence.viewer() } else { &mut self.denoise.preview };
        let colors: Vec<_> = viewer.denoise_channel_names()
            .filter(|name| core::valid_denoise_element(name)).map(str::to_owned).collect();
        let supported = crate::installation_check::denoise_render_elements_ready(
            self.installation_probe_report.as_ref(),
        );
        let selected = &mut self.denoise.elements;
        let mode = &mut self.denoise.element_mode;
        let summary = match *mode {
            ElementMode::Default => "V-Ray defaults".to_owned(),
            ElementMode::All => "All color elements".to_owned(),
            ElementMode::Choose if selected.is_empty() => "None selected".to_owned(),
            ElementMode::Choose => format!("{} selected · Main: {}", selected.len(), selected[0]),
        };
        render_disclosure::show(ui, "denoise-elements", "Denoise elements", &summary, Glyph::FrameList, false, |ui| {
            use render_controls::Choice;
            let modes = [
                Choice::new(ElementMode::Default, "V-Ray defaults"),
                Choice { enabled: supported, ..Choice::new(ElementMode::All, "All color elements") },
                Choice { enabled: supported, ..Choice::new(ElementMode::Choose, "Choose elements") },
            ];
            if let Some(next) = render_controls::choices(ui, "denoise-elements-mode", *mode, &modes, None) {
                *mode = next;
            }
            if !supported {
                label(ui, "Run Installation check to verify element selection in this Denoiser.", 12., SUB);
            } else if *mode == ElementMode::All {
                label(ui, "V-Ray processes all color elements using Beauty as the main element.", 12., SUB);
            }
            motion::reveal(ui, "element-picker", supported && *mode == ElementMode::Choose, |ui| {
                if colors.is_empty() {
                    label(ui, "Open a VRIMG or OpenEXR with color render elements.", 12., SUB);
                    return;
                }
                label(ui, "Pick the main element first. This changes processing, not the viewed layer.", 12., SUB);
                ScrollArea::vertical().id_salt("denoise-named-elements").max_height(162.).show(ui, |ui| {
                    for name in colors {
                        let index = selected.iter().position(|n| n.eq_ignore_ascii_case(&name));
                        let mut checked = index.is_some();
                        let enabled = selected.len() < 32 || checked;
                        let caption = if index == Some(0) { format!("{name} (main)") } else { name.clone() };
                        let change = ui.add_enabled_ui(enabled, |ui| render_controls::check(ui, &mut checked, &caption)).inner;
                        if change.changed() {
                            if let Some(i) = index { selected.remove(i); }
                            else { selected.push(name.to_owned()); }
                        }
                    }
                });
            });
        });
    }

    fn denoise_option_fields(&mut self, ui: &mut Ui, sequence: bool) {
        let t = Tool::Denoise;
        let i = idx(t);
        let input_is_vrimg = matches_source_extension(&self.forms[i].source, "vrimg");
        let input_is_exr = matches_source_extension(&self.forms[i].source, "exr");
        let missing_vrimg_converter = self.tools[idx(Tool::Vrimg)].is_none();
        let engine = self.denoise.engine;
        let engine_blocked = self.denoise_gate(engine, false, false);
        let upscale_blocked = self.denoise_gate(DenoiserEngine::Nvidia, true, false);
        let prefilter_blocked = self.denoise_gate(DenoiserEngine::Intel, false, true);
        frame(SIDE,14).show(ui, |ui|{
            ui.set_min_width(ui.available_width());
            let engine=self.denoise.engine;
            if engine == DenoiserEngine::Nvidia && upscale_blocked.is_some()
                || engine == DenoiserEngine::Intel && prefilter_blocked.is_some()
            {
                ui.spacing_mut().item_spacing.y = 5.;
            }
            let title=match engine {DenoiserEngine::Vray=>"V-Ray controls",DenoiserEngine::Nvidia=>"NVIDIA AI controls",DenoiserEngine::Intel=>"Intel Open Image Denoise"};
            with_glyph(ui, Glyph::Tune, title, 17., INK);
            match engine {
                DenoiserEngine::Vray => {
                    use render_controls::Choice;
                    let presets = [
                        Choice::new("mild", "Mild"),
                        Choice::new("default", "Balanced"),
                        Choice::new("strong", "Strong"),
                        Choice::new("custom", "Custom"),
                    ];
                    if let Some(code) = render_controls::choices(ui, "denoise-preset", self.forms[i].preset.as_str(), &presets, Some(ui.available_width())) {
                        self.forms[i].preset = code.to_owned();
                    }
                    let hint = match self.forms[i].preset.as_str() {
                        "mild" => "0.5 strength · 5 px radius. Keeps fine texture when noise is already light.",
                        "strong" => "2 strength · 15 px radius. Smooths heavy noise but can soften small details.",
                        "custom" => "Raise strength to smooth noise; increase radius to sample a wider area.",
                        _ => "1 strength · 10 px radius. A balanced starting point for most stills.",
                    };
                    label(ui,hint,12.,SUB);
                    motion::reveal(ui, "denoise-custom", self.forms[i].preset == "custom", |ui| {
                        ui.horizontal_wrapped(|ui|{ ui.label("Strength");input_fields::number(ui, DragValue::new(&mut self.denoise.strength).speed(0.05).range(0.1..=4.)); });
                        ui.horizontal_wrapped(|ui|{ ui.label("Radius");input_fields::number(ui, DragValue::new(&mut self.denoise.radius).speed(1.).range(1..=50).suffix(" px")); });
                    });
                    switch(ui,&mut self.forms[i].cpu,"Use CPU only");
                }
                DenoiserEngine::Nvidia if sequence => {
                    label(ui, "NVIDIA denoises individual frames unless Temporal is selected.", 12., SUB);
                },
                DenoiserEngine::Nvidia => {
                    gated_switch(ui, &mut self.denoise.nvidia_upscale_2x, "Upscale result 2×", upscale_blocked)
                        .on_hover_text("Double width and height. The comparison fits both frames to the same view.");
                    if let Some(reason) = upscale_blocked {
                        blocked_hint(ui, engine_blocked, reason, self.denoise.nvidia_upscale_2x, "Turn off upscaling to continue.");
                    } else {
                    let hint = if !self.denoise.nvidia_upscale_2x {
                        "Denoise on a compatible NVIDIA GPU."
                    } else if input_is_vrimg && !missing_vrimg_converter {
                        "VRIMG is preferred for 2×. RayKit checks the output pixel area before saving."
                    } else if input_is_exr {
                        "Some V-Ray versions leave pixels missing in 2× EXR. RayKit refuses unverified results. Try VRIMG instead."
                    } else {
                        "Prefer VRIMG for 2×. Some V-Ray versions produce incomplete EXR output; RayKit refuses unverified results."
                    };
                    label(ui, hint, 12., SUB);
                    if self.denoise.nvidia_upscale_2x && input_is_vrimg && missing_vrimg_converter {
                        if self.scan.is_some() {
                            label(ui, "Looking for the VRIMG converter…", 12., QUIET);
                        } else {
                            label(ui, "2× VRIMG requires the VRIMG converter. Choose the installation in Settings.", 12., WARN);
                        }
                    }
                    }
                },
                DenoiserEngine::Intel => {
                    gated_switch(ui, &mut self.denoise.intel_prefilter, "Prefilter render guides", prefilter_blocked);
                    if let Some(reason) = prefilter_blocked {
                        blocked_hint(ui, engine_blocked, reason, self.denoise.intel_prefilter, "Turn off prefiltering to continue.");
                    } else {
                        label(ui,"Clean the guiding channels before denoising. Device selection is automatic.",12.,SUB);
                    }
                },
            }
        });
    }

    fn denoise_controls(&mut self, ui: &mut Ui) {
        let t = Tool::Denoise;
        let i = idx(t);
        let missing_vrimg_converter = self.tools[idx(Tool::Vrimg)].is_none();
        frame(SIDE, 14).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            with_glyph(ui, Glyph::Folder, "Files", 17., INK);
            with_glyph(ui, Glyph::Source, "Source frame", 12., SUB);
            let mut source = self.forms[i].source.clone();
            let mut browse = false;
            path_field(
                ui,
                "denoise-source",
                &mut source,
                "Choose a render…",
                "Browse",
                &mut browse,
            );
            if self.forms[i].source != source {
                self.set_source(t, source);
            }
            if browse {
                self.pick(ui.ctx(), Pick::Source(t));
            }
            with_glyph(ui, Glyph::Save, "Save result as", 12., SUB);
            let old = self.forms[i].out.clone();
            let mut pick = false;
            path_field(
                ui,
                "output",
                &mut self.forms[i].out,
                "Output file…",
                "Save as",
                &mut pick,
            );
            if self.forms[i].out != old {
                self.forms[i].auto_name = false;
            }
            if pick {
                self.pick(ui.ctx(), Pick::Output(t));
            }
            if switch(ui, &mut self.forms[i].auto_name, "Name from source").changed()
                && self.forms[i].auto_name
            {
                self.forms[i].out = suggested(t, &self.forms[i].source);
            }
        });
        self.denoise_option_fields(ui, false);
        self.denoise_elements(ui);
        let active = self
            .jobs
            .iter()
            .find(|j| Some(j.id) == self.denoise.current_job);
        let running = active.is_some_and(|j| j.job.is_some());
        let status = active.map(|j| (j.state, j.reason.clone()));
        let verification_blocked = self.denoise.engine == DenoiserEngine::Nvidia
            && self.denoise.nvidia_upscale_2x
            && matches_source_extension(&self.forms[i].source, "vrimg")
            && missing_vrimg_converter;
        let options_blocked = self.denoise_gate(
            self.denoise.engine,
            self.denoise.nvidia_upscale_2x,
            self.denoise.intel_prefilter,
        );
        let capability_blocked = self.denoise_run_gate();
        if let Some(reason) = capability_blocked.filter(|_| options_blocked != capability_blocked) {
            ui.add(Label::new(RichText::new(reason).size(11.5).color(WARN)).wrap());
        }
        let disabled_reason = capability_blocked
            .or(verification_blocked.then_some("Choose an installation with the VRIMG converter."))
            .unwrap_or(if running {
                "One denoise job is already running."
            } else {
                "Choose a source, an output file and a V-Ray installation to continue."
            });
        let ready = !self.forms[i].source.trim().is_empty()
            && !self.forms[i].out.trim().is_empty()
            && self.tools[i].is_some()
            && !verification_blocked
            && capability_blocked.is_none()
            && !running;
        ui.horizontal_wrapped(|ui| {
            use render_controls::ActionState;
            let (caption, state) = if status.as_ref().is_some_and(|(state, _)| *state == State::Stopping) {
                ("Stopping…", ActionState::Stopping)
            } else if running {
                ("Stop denoising", ActionState::Running)
            } else if ready {
                ("Denoise frame", ActionState::ReadyFrame)
            } else {
                ("Denoise frame", ActionState::Unavailable)
            };
            let action = if matches!(state, ActionState::Unavailable) {
                render_controls::action_sized(ui, caption, Glyph::Play, QUIET, false,
                    render_controls::ACTION_WIDTH, render_controls::ACTION_FILL)
            } else {
                render_controls::action(ui, caption, state)
            };
            if action.on_disabled_hover_text(disabled_reason).clicked() {
                if running {
                    if let Some(j) = self.jobs.iter_mut().find(|j| Some(j.id) == self.denoise.current_job)
                        && let Some(job) = &j.job
                    {
                        job.cancel.store(true, Ordering::Release);
                        j.state = State::Stopping;
                    }
                } else {
                    self.submit(ui.ctx(), t);
                }
            }
            if (self.tools[i].is_none() || verification_blocked || capability_blocked.is_some())
                && btn(ui, "V-Ray installations", Glyph::Chain, false).clicked()
            {
                self.change(ui.ctx(), Page::Settings);
            }
        });
        if let Some((state, reason)) = status {
            if let Some(reason) = reason {
                label(ui, &reason, 12., WARN);
            } else {
                let (text, col) = match state {
                    State::Running => ("Denoising your frame…", ACCENT),
                    State::Stopping => ("Stopping the job…", SUB),
                    State::Done => ("Result saved.", SUCCESS),
                    State::Cancelled => ("Job stopped.", SUB),
                    State::Failed => ("Could not finish the job.", WARN),
                };
                label(ui, text, 12., col);
            }
        } else if self.tools[i].is_none() {
            label(
                ui,
                "Connect your installed V-Ray denoiser to run this workflow.",
                12.,
                QUIET,
            );
        }
    }

    pub(super) fn denoise_window(&mut self, ctx: &Context) {
        if !self.denoise.detached || self.exiting { return; }
        let builder = ViewportBuilder::default()
            .with_title("RayKit · Denoise preview")
            .with_inner_size([940., 687.])
            .with_min_inner_size([460., 405.])
            .with_clamp_size_to_monitor_size(true)
            .with_resizable(true);
        ctx.show_viewport_immediate(ViewportId::from_hash_of("raykit-denoise-preview"), builder, |ctx, class| {
            if class == ViewportClass::Embedded {
                let mut open = true;
                Window::new("Denoise preview").open(&mut open).default_width(760.).resizable(true)
                    .show(ctx, |ui| self.denoise_panel(ui, (ctx.screen_rect().height() - 225.).clamp(175., 530.), true));
                if !open { self.denoise.detached = false; }
            } else if ctx.input(|i| i.viewport().close_requested()) {
                self.denoise.detached = false;
            } else {
                CentralPanel::default().frame(frame(BG, 0)).show(ctx, |ui| {
                    ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                        self.denoise_panel(ui, (ctx.screen_rect().height() - 180.).max(170.), true);
                    });
                });
            }
        });
    }
}

fn gated_switch(ui: &mut Ui, value: &mut bool, title: &str, blocked: Option<&str>) -> Response {
    ui.add_enabled_ui(blocked.is_none() || *value, |ui| switch(ui, value, title))
        .inner
        .on_disabled_hover_text(blocked.unwrap_or_default())
}

fn blocked_hint(ui: &mut Ui, engine: Option<&str>, reason: &str, checked: bool, turn_off: &str) {
    let hint = if engine.is_some() {
        "Choose another engine or installation to continue.".to_owned()
    } else if checked {
        format!("{reason} {turn_off}")
    } else {
        reason.to_owned()
    };
    ui.add(Label::new(RichText::new(hint).size(11.5).color(WARN)).wrap());
}

fn matches_source_extension(source: &str, expected: &str) -> bool {
    Path::new(source.trim())
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case(expected))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    fn probe(denoiser: crate::installation_check::ToolCheck) -> crate::installation_check::Report {
        crate::installation_check::Report {
            renderer: crate::installation_check::ToolCheck::Missing,
            denoiser,
        }
    }

    fn observed(engines: Vec<&'static str>) -> crate::installation_check::Report {
        probe(crate::installation_check::ToolCheck::Denoiser {
            engines,
            temporal: false,
            upscale: false,
            prefilter: false,
            hidden_preview: true,
            render_elements: false,
        })
    }

    fn at(out: &FullOutput, caption: &str) -> Pos2 {
        out.shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                Shape::Text(text)
                    if text.galley.text() == caption
                        && clipped.clip_rect.contains_rect(text.visual_bounding_rect()) =>
                {
                    Some(text.visual_bounding_rect().center())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing or clipped {caption}"))
    }

    fn click(pos: Pos2) -> Vec<egui::Event> {
        let event = |pressed| egui::Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
        };
        vec![egui::Event::PointerMoved(pos), event(true), event(false)]
    }

    #[test]
    fn verified_unavailable_cards_never_select_and_unknown_never_disables_at_minimum_width() {
        let ctx = Context::default();
        let mut app = App::new(&ctx);
        app.page = Page::Flow(Tool::Denoise);
        app.scan = None;
        let mut time = 0.;
        let mut draw = |app: &mut App, events| {
            time += 0.1;
            ctx.run(
                RawInput {
                    time: Some(time),
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(660., 470.))),
                    events,
                    ..Default::default()
                },
                |ctx| app.draw(ctx),
            )
        };
        for state in [
            None,
            Some(probe(crate::installation_check::ToolCheck::Error(
                "No help.".into(),
            ))),
        ] {
            app.installation_probe_report = state;
            app.denoise.engine = DenoiserEngine::Vray;
            let unknown = draw(&mut app, vec![egui::Event::PointerGone]);
            at(&unknown, "Denoiser options not verified.");
            let nvidia = at(&unknown, "NVIDIA AI");
            draw(&mut app, click(nvidia));
            assert_eq!(app.denoise.engine, DenoiserEngine::Nvidia);
        }
        app.installation_probe_report = Some(observed(vec!["vray"]));
        let gone = draw(&mut app, vec![egui::Event::PointerGone]);
        at(
            &gone,
            "Selected engine is unavailable. Choose another engine or installation.",
        );
        let intel = at(&gone, "Intel OIDN");
        draw(&mut app, click(intel));
        assert_eq!(app.denoise.engine, DenoiserEngine::Nvidia);
        let vray = at(&gone, "V-Ray");
        draw(&mut app, click(vray));
        assert_eq!(app.denoise.engine, DenoiserEngine::Vray);
        let gated = draw(&mut app, vec![egui::Event::PointerGone]);
        at(&gated, "Some engines are not advertised by this installation.");
        draw(&mut app, click(at(&gated, "NVIDIA AI")));
        assert_eq!(app.denoise.engine, DenoiserEngine::Vray);
    }

    #[test]
    fn checked_unsupported_flags_can_be_unchecked_but_prevent_start_and_cannot_be_reenabled() {
        for (engine, title) in [
            (DenoiserEngine::Nvidia, "Upscale result 2×"),
            (DenoiserEngine::Intel, "Prefilter render guides"),
        ] {
            let ctx = Context::default();
            let mut app = App::new(&ctx);
            app.scan = None;
            app.installation_probe_report = Some(observed(vec!["vray", "nvidia", "intel"]));
            let denoiser = idx(Tool::Denoise);
            app.tools[denoiser] = Some("never-a-real-denoiser.exe".into());
            app.forms[denoiser].source = "demonstration.exr".into();
            app.forms[denoiser].out = "demonstration_denoised.exr".into();
            app.denoise.engine = engine;
            app.denoise.nvidia_upscale_2x = true;
            app.denoise.intel_prefilter = true;
            let value = |app: &App| match engine {
                DenoiserEngine::Nvidia => app.denoise.nvidia_upscale_2x,
                _ => app.denoise.intel_prefilter,
            };
            let mut time = 0.;
            let mut draw = |app: &mut App, events| {
                time += 0.1;
                ctx.run(
                    RawInput {
                        time: Some(time),
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(660., 470.))),
                        events,
                        ..Default::default()
                    },
                    |ctx| {
                        CentralPanel::default().show(ctx, |ui| app.denoise_controls(ui));
                    },
                )
            };
            let blocked = draw(&mut app, vec![]);
            let start = at(&blocked, "Denoise frame");
            let switch = at(&blocked, title);
            draw(&mut app, click(start));
            assert!(app.jobs.is_empty() && app.notice.is_none());
            draw(&mut app, click(switch));
            assert!(!value(&app));
            let unchecked = draw(&mut app, vec![egui::Event::PointerGone]);
            draw(&mut app, click(at(&unchecked, title)));
            assert!(!value(&app));
            app.installation_probe_report = None;
            let unknown = draw(&mut app, vec![egui::Event::PointerGone]);
            draw(&mut app, click(at(&unknown, title)));
            assert!(value(&app), "unknown help must not disable a flag");
        }
    }

    #[test]
    fn hidden_preview_limit_blocks_running_without_disabling_engine_selection() {
        let ctx = Context::default();
        let mut app = App::new(&ctx);
        app.scan = None;
        app.denoise.engine = DenoiserEngine::Nvidia;
        app.installation_probe_report =
            Some(probe(crate::installation_check::ToolCheck::Denoiser {
                engines: vec!["vray", "nvidia"],
                temporal: false,
                upscale: true,
                prefilter: false,
                hidden_preview: false,
                render_elements: false,
            }));
        assert!(
            app.denoise_gate(DenoiserEngine::Nvidia, false, false)
                .is_none()
        );
        let expected = app.denoise_run_gate().expect("only Start is blocked");
        let output = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(660., 470.))),
                ..Default::default()
            },
            |ctx| {
                CentralPanel::default().show(ctx, |ui| app.denoise_controls(ui));
            },
        );
        at(&output, expected);
    }

    struct TestDirectory(PathBuf);
    impl TestDirectory {
        fn new() -> Self {
            let p = std::env::temp_dir().join(format!(
                "raykit-bench-{}-{}",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&p).unwrap();
            Self(p)
        }
        fn frame(&self, name: &str, size: u32) -> PathBuf {
            let file = self.0.join(name);
            image::Rgb32FImage::from_pixel(size, size, image::Rgb([0.12, 0.24, 0.48]))
                .save(&file)
                .unwrap();
            file
        }
    }
    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn result_event_populates_same_viewer_even_when_detached_without_switching_page() {
        let c = Context::default();
        c.set_embed_viewports(true);
        let t = TestDirectory::new();
        let a = t.frame("shot.exr", 4);
        let b = t.frame("shot-upscaled.exr", 8);
        let mut app = App::new(&c);
        app.change(&c, Page::Flow(Tool::Denoise));
        app.set_source(Tool::Denoise, a.to_string_lossy().into_owned());
        app.denoise.load_at = Some(Instant::now());
        app.denoise.detached = true;
        let (tx, rx) = mpsc::channel();
        let id = 41;
        app.denoise.begin(id);
        app.jobs.push(Record {
            extra: Default::default(),
            id,
            t: Tool::Denoise,
            input: a.clone(),
            output: b.clone(),
            at: Instant::now(),
            elapsed: None,
            state: State::Running,
            logs: VecDeque::new(),
            job: Some(Job {
                events: rx,
                telemetry: Default::default(),
                progress: Default::default(),
                timing: None,
                cancel: Default::default(),
            }),
            reason: None,
            vfb_requested: false,
            frame_queue: None,
            timing: None,
        });
        tx.send(Event::Done(Ok(b))).unwrap();
        let until = Instant::now() + Duration::from_secs(8);
        loop {
            app.tick(&c);
            if app.denoise.preview.has_result() {
                break;
            }
            assert!(
                app.denoise.preview.message.is_none(),
                "{:?}",
                app.denoise.preview.message
            );
            assert!(Instant::now() < until, "preview timed out");
            thread::sleep(Duration::from_millis(4));
        }
        assert!(app.page == Page::Flow(Tool::Denoise));
        let _ = c.run(RawInput::default(), |ctx| app.draw(ctx)); // backend-embedded child path
        app.denoise.detached = false;
        let _ = c.run(RawInput::default(), |ctx| app.draw(ctx));
        assert!(app.denoise.preview.has_result());
        assert!(!app.viewer.has_image());
        app.set_source(
            Tool::Denoise,
            t.0.join("different.exr").to_string_lossy().into_owned(),
        );
        assert!(!app.denoise.preview.has_result() && !app.denoise.preview.has_image());
        assert!(app.denoise.current_job.is_none());
    }

    #[test]
    fn nvidia_upscale_warns_for_exr_and_needs_converter_only_for_vrimg() {
        let ctx = Context::default();
        let mut app = App::new(&ctx);
        app.scan = None;
        app.denoise.engine = DenoiserEngine::Nvidia;
        let i = idx(Tool::Denoise);
        app.tools[i] = Some("vdenoise.exe".into());
        app.forms[i].out = "frame_denoised.vrimg".into();
        for (source, upscale, converter, hint, blocked) in [
            ("frame.VRIMG", false, false, "compatible NVIDIA GPU", false),
            (
                "frame.VRIMG",
                true,
                false,
                "requires the VRIMG converter",
                true,
            ),
            (
                "frame.VRIMG",
                true,
                true,
                "checks the output pixel area",
                false,
            ),
            (
                "frame.EXR",
                true,
                false,
                "refuses unverified results",
                false,
            ),
        ] {
            app.forms[i].source = source.into();
            app.denoise.nvidia_upscale_2x = upscale;
            app.tools[idx(Tool::Vrimg)] = converter.then(|| PathBuf::from("vrimg2exr.exe"));
            let frame = ctx.run(RawInput::default(), |ctx| {
                CentralPanel::default().show(ctx, |ui| app.denoise_controls(ui));
            });
            let captions: Vec<_> = frame
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) => Some(text.galley.text()),
                    _ => None,
                })
                .collect();
            assert!(captions.iter().any(|caption| caption.contains(hint)));
            assert_eq!(captions.contains(&"V-Ray installations"), blocked);
        }
    }

    #[test]
    fn selectors_and_applicable_controls_fit_across_three_window_sizes() {
        fn gather(shapes: &[egui::epaint::ClippedShape]) -> String {
            shapes
                .iter()
                .filter_map(|s| {
                    if let Shape::Text(t) = &s.shape {
                        Some(t.galley.job.text.as_str())
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>()
                .join(" ")
        }
        for size in [vec2(660., 470.), vec2(1100., 730.), vec2(1360., 830.)] {
            let c = Context::default();
            let mut app = App::new(&c);
            app.page = Page::Flow(Tool::Denoise);
            for (e, allow, exclude) in [
                (
                    DenoiserEngine::Vray,
                    "Use CPU only",
                    "Prefilter render guides",
                ),
                (DenoiserEngine::Nvidia, "Upscale result 2×", "Use CPU only"),
                (
                    DenoiserEngine::Intel,
                    "Prefilter render guides",
                    "Upscale result 2×",
                ),
            ] {
                app.denoise.engine = e;
                let out = c.run(
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                        ..Default::default()
                    },
                    |ctx| app.draw(ctx),
                );
                let text = gather(&out.shapes);
                for label in ["V-Ray", "NVIDIA AI", "Intel OIDN", "Processing mode"] {
                    assert!(text.contains(label), "{label}");
                }
                if size.x >= 1100. {
                    assert!(text.contains(allow), "{allow}");
                }
                assert!(!text.contains(exclude), "{exclude}");
                for clipped in out.shapes {
                    if let egui::Shape::Rect(r) = clipped.shape {
                        if r.fill == CARD {
                            assert!(r.rect.right() <= clipped.clip_rect.right() + 1.);
                        }
                    }
                }
            }
        }
    }
}

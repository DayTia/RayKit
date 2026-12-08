//! A live sampling grid and safe background export for manually authored lens maps.
mod straight_fit;
use super::*;
use crate::core::uv_map::{self, Recipe};
use straight_fit::StraightFit;

#[derive(Default)]
pub(super) struct LensMaps {
    recipe: Recipe,
    output: String,
    export: Option<uv_map::Job>,
    stopping: bool,
    job_marker: Option<Instant>,
    outcome: Option<Outcome>,
    fit_open: bool,
    fit: StraightFit,
    preview_mode: GridMode,
    uv_preview: Option<(Recipe, TextureHandle)>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum GridMode {
    #[default]
    Overlay,
    Warped,
    Channels,
}

enum Outcome {
    Saved(PathBuf),
    Failed(String),
    Stopped,
}

impl LensMaps {
    pub(super) fn job_observation(&self) -> Option<job_journal::Observation> {
        let marker = self.job_marker?;
        let (state, reason) = match &self.outcome {
            Some(Outcome::Saved(_)) => (State::Done, None),
            Some(Outcome::Failed(err)) => (State::Failed, Some(err.clone())),
            Some(Outcome::Stopped) => (State::Cancelled, None),
            None if self.busy() => (if self.stopping { State::Stopping } else { State::Running }, None),
            None => return None,
        };
        let output = match &self.outcome { Some(Outcome::Saved(path)) => path.clone(), _ => self.output_path() };
        Some(job_journal::Observation { kind: job_journal::Kind::Lens, marker, input: PathBuf::new(), output,
            state, reason, logs: VecDeque::new(), items: Vec::new() })
    }

    pub(super) fn busy(&self) -> bool {
        self.export.is_some()
    }

    pub(super) fn cancel(&mut self) {
        if let Some(job) = &self.export {
            job.cancel.store(true, Ordering::Release);
            self.stopping = true;
        }
    }

    pub(super) fn tick(&mut self) {
        self.fit.tick();
        let Some(job) = &self.export else { return };
        let result = match job.result.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err("UV map export ended without a result.".into())
            }
        };
        self.outcome = Some(match result {
            Ok(path) => Outcome::Saved(path),
            Err(_) if self.stopping => Outcome::Stopped,
            Err(reason) => Outcome::Failed(reason),
        });
        self.export = None;
        self.stopping = false;
    }

    pub(super) fn output_path(&self) -> PathBuf {
        PathBuf::from(self.output.trim())
    }

    pub(super) fn set_output(&mut self, path: PathBuf) {
        self.output = path.to_string_lossy().into_owned();
        self.outcome = None;
    }

    pub(super) fn reference_pick_requested(&mut self) -> bool {
        self.fit.take_pick_request()
    }

    pub(super) fn set_reference(&mut self, ctx: &Context, path: PathBuf) {
        self.fit.set_reference(ctx, path);
    }

    fn start(&mut self) {
        if self.busy() {
            return;
        }
        self.job_marker = Some(Instant::now());
        self.outcome = None;
        self.stopping = false;
        match uv_map::export(self.recipe, self.output_path()) {
            Ok(job) => self.export = Some(job),
            Err(reason) => self.outcome = Some(Outcome::Failed(reason)),
        }
    }

    /// Returns true when the shared Save As picker should open.
    fn show(&mut self, ui: &mut Ui, picker_busy: bool) -> bool {
        use render_controls::{Choice, choices};
        let short = ui.ctx().screen_rect().height() <= 585.;
        let can_switch = !self.busy() && !picker_busy;
        let modes = [
            Choice { value: false, label: "Manual map", icon: Some(Glyph::Tune), enabled: can_switch,
                hint: "Edit the radial warp and export a UV texture." },
            Choice { value: true, label: "Fit from photo", icon: Some(Glyph::Inspect), enabled: can_switch,
                hint: "Estimate K1 by marking straight edges in a reference image." },
        ];
        if let Some(fit) = choices(ui, "lens-workflow", self.fit_open, &modes, None) { self.fit_open = fit; }
        ui.add_space(if short { 3. } else { 8. });
        motion::replacing(ui, "lens-form", self.fit_open as usize, |ui| self.mode_content(ui, picker_busy, short))
    }

    fn mode_content(&mut self, ui: &mut Ui, picker_busy: bool, short: bool) -> bool {
        if self.fit_open {
            let locked = picker_busy || self.busy();
            if let Some(k1) = self.fit.show(ui, short, locked, self.recipe) && !self.busy() {
                self.apply_fit(k1);
                ui.ctx().request_repaint();
            }
            return false;
        }
        let width = ui.available_width();
        if width >= 590. {
            let gap = if short { 12. } else { 16. };
            let right = if short { (width * 0.51).clamp(310., 405.) } else { (width * 0.36).clamp(325., 425.) };
            let left = (width - right - gap).max(1.);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                ui.allocate_ui_with_layout(vec2(left, 0.), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(left);
                    self.preview(ui, short);
                });
                ui.allocate_ui_with_layout(vec2(right, 0.), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(right);
                    self.controls(ui, short);
                });
            });
        } else {
            self.preview(ui, short);
            ui.add_space(6.);
            self.controls(ui, short);
        }
        ui.add_space(if short { 2. } else { 7. });
        self.export_panel(ui, picker_busy, short)
    }

    fn apply_fit(&mut self, k1: f32) {
        self.recipe.k1 = k1;
        self.recipe.k2 = 0.;
        self.recipe.shift_x = 0.;
        self.recipe.shift_y = 0.;
        self.outcome = None;
        self.fit_open = false;
    }

    fn preview(&mut self, ui: &mut Ui, short: bool) {
        use render_controls::{Choice, choices};
        frame(SIDE, if short { 8 } else { 12 }).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            if short { ui.spacing_mut().item_spacing.y = 3.; }
            let locked = self.recipe.validate().is_err();
            frame(INSET, 5).corner_radius(8).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    if ui.available_width() >= 425. {
                        with_glyph(ui, Glyph::Inspect, "UV preview", 14., INK);
                    }
                    let modes = [
                        Choice::new(GridMode::Overlay, "Overlay"),
                        Choice::new(GridMode::Warped, "Warped"),
                        Choice::new(GridMode::Channels, "UV channels"),
                    ];
                    if let Some(mode) = choices(ui, "lens-preview-mode", self.preview_mode, &modes, None) { self.preview_mode = mode; }
                });
            });
            let width = ui.available_width();
            let height = if short { 104. } else {
                let max_height = if width < 540. { (width * 0.72).clamp(245., 410.) } else { 565. };
                (ui.clip_rect().bottom() - ui.next_widget_position().y - 126.).clamp(210., max_height)
            };
            let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, 8, Color32::from_rgb(14, 19, 26));
            let legend = if short { 0. } else { 22. };
            let inner = Rect::from_min_max(rect.min + vec2(10., 9.), rect.max - vec2(10., 9. + legend));
            let aspect = self.recipe.width.max(1) as f32 / self.recipe.height.max(1) as f32;
            let region = Rect::from_center_size(inner.center(), vec2(
                inner.width().min(inner.height() * aspect), inner.height().min(inner.width() / aspect),
            ));
            match self.preview_mode {
                GridMode::Overlay | GridMode::Warped => {
                    draw_grid(&painter, region, &self.recipe, self.preview_mode == GridMode::Overlay);
                }
                GridMode::Channels => {
                    if self.uv_preview.as_ref().is_none_or(|(recipe, _)| *recipe != self.recipe) {
                        let size = [144, 144];
                        let pixels = (0..size[1]).flat_map(|y| (0..size[0]).map(move |x| (x, y)))
                            .map(|(x,y)| {
                                uv_preview_color(self.recipe,
                                    (x as f32 + 0.5) / size[0] as f32,
                                    1. - (y as f32 + 0.5) / size[1] as f32)
                            }).collect();
                        let mut image = ColorImage::new(size, Color32::BLACK);
                        image.pixels = pixels;
                        self.uv_preview = Some((self.recipe, ui.ctx().load_texture("lens-uv-data", image, TextureOptions::LINEAR)));
                    }
                    if let Some((_, texture)) = &self.uv_preview {
                        painter.image(texture.id(), region, Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)), Color32::WHITE);
                        painter.rect_stroke(region, 1., Stroke::new(1., SEL), StrokeKind::Outside);
                    }
                }
            }
            let caption = if locked { "Invalid recipe · Export unavailable" } else { match self.preview_mode {
                GridMode::Overlay => "Gray: output grid   ·   Blue: source samples",
                GridMode::Warped => "Source sampling grid   ·   U →   V ↑",
                GridMode::Channels => "R = U   ·   G = V   ·   Magenta: outside source",
            }};
            if !short {
                painter.text(rect.left_bottom() + vec2(10., -7.), Align2::LEFT_BOTTOM,
                    caption, FontId::proportional(11.), if locked { WARN } else { SUB });
            } else {
                label(ui, "32-bit OpenEXR · R = U, G = V", 11., SUB);
            }
            let hover = response.hover_pos().filter(|p| region.contains(*p)).map(|point| {
                let (u, v) = ((point.x - region.left()) / region.width(), (region.bottom() - point.y) / region.height());
                let [s, t] = self.recipe.sample(u, v);
                format!("Output  U {u:.3}  V {v:.3}\nSource  U {s:.3}  V {t:.3}")
            });
            response.on_hover_text(hover.unwrap_or_else(|| caption.to_owned()));
        });
    }

    fn controls(&mut self, ui: &mut Ui, short: bool) {
        frame(SIDE, if short { 8 } else { 14 }).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            if short {
                ui.spacing_mut().item_spacing.y = 2.;
            }
            let disabled = self.busy();
            let before = self.recipe;
            ui.add_enabled_ui(!disabled, |ui| {
                ui.horizontal_wrapped(|ui| {
                    with_glyph(ui, Glyph::Tune, "Lens controls", 16., INK);
                    if ui.available_width() > 81. {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if export_controls::secondary_action(ui, "Reset", Glyph::Refresh, 84., true)
                                .on_hover_text("Restore a 1024 × 1024 identity map.")
                                .clicked()
                            {
                                self.recipe = Recipe::default();
                            }
                        });
                    }
                });
                ui.columns(2, |cols| {
                    float_field(
                        &mut cols[0],
                        "Radial K1",
                        &mut self.recipe.k1,
                        0.75,
                        "Primary radial distortion. Zero leaves straight lines unchanged when K2 is also zero.",
                    );
                    float_field(
                        &mut cols[1],
                        "Radial K2",
                        &mut self.recipe.k2,
                        0.75,
                        "Secondary radial distortion. Changes how quickly the distortion grows toward the corners.",
                    );
                });
                ui.columns(2, |cols| {
                    float_field(
                        &mut cols[0],
                        "Shift U",
                        &mut self.recipe.shift_x,
                        0.25,
                        "Offset sampling horizontally. Positive values sample farther to the right.",
                    );
                    float_field(
                        &mut cols[1],
                        "Shift V",
                        &mut self.recipe.shift_y,
                        0.25,
                        "Offset sampling vertically. Positive values sample farther up.",
                    );
                });
                ui.columns(2, |cols| {
                    size_field(&mut cols[0], "Width", &mut self.recipe.width);
                    size_field(&mut cols[1], "Height", &mut self.recipe.height);
                });
                render_controls::check(ui, &mut self.recipe.clamp, "Clamp UV to image edges")
                    .on_hover_text("Limit exported U and V values to 0–1. Turn off to preserve out-of-bounds samples.");
            });
            if before != self.recipe {
                self.outcome = None;
            }
        });
    }

    fn export_panel(&mut self, ui: &mut Ui, picker_busy: bool, short: bool) -> bool {
        let mut browse = false;
        frame(SIDE, if short { 7 } else { 14 }).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            if short {
                ui.spacing_mut().item_spacing.y = 2.;
            }
            let busy = self.busy();
            let complete_path = self
                .output_path()
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exr"));
            let validation = self.recipe.validate().err();
            let message = if let Some(reason) = validation.as_deref() {
                (reason.to_owned(), WARN)
            } else if busy {
                (
                    if self.stopping {
                        "Stopping export…".to_owned()
                    } else {
                        "Writing UV map…".to_owned()
                    },
                    ACCENT,
                )
            } else {
                match &self.outcome {
                    Some(Outcome::Saved(path)) => (
                        format!(
                            "Saved {}",
                            path.file_name().unwrap_or_default().to_string_lossy()
                        ),
                        SUCCESS,
                    ),
                    Some(Outcome::Stopped) => ("Export stopped.".into(), SUB),
                    Some(Outcome::Failed(reason)) => (reason.clone(), WARN),
                    None if !self.output.trim().is_empty() && !complete_path => {
                        ("Use an .exr filename.".to_owned(), WARN)
                    }
                    None => (
                        "32-bit OpenEXR · R = U, G = V. Existing files are kept.".into(),
                        SUB,
                    ),
                }
            };
            ui.horizontal_top(|ui| {
                const EXPORT_WIDTH: f32 = 190.;
                let gap = ui.spacing().item_spacing.x;
                let available = ui.available_width();
                let old = self.output.clone();
                ui.allocate_ui_with_layout(
                    vec2((available - EXPORT_WIDTH - gap).max(70.), 32.),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.set_width((available - EXPORT_WIDTH - gap).max(70.));
                        ui.add_enabled_ui(!busy && !picker_busy, |ui| {
                            path_field_with_button(ui, "output", &mut self.output, "Choose a new .exr file",
                                "Save as", &mut browse, 104.);
                        });
                    },
                );
                if old != self.output {
                    self.outcome = None;
                }
                if busy {
                    use render_controls::ActionState::{Running, Stopping};
                    let (name, state) = if self.stopping { ("Stopping…", Stopping) } else { ("Stop export", Running) };
                    if render_controls::action(ui, name, state).clicked() { self.cancel(); }
                } else if export_controls::export_action(ui, "Export UV map",
                    complete_path && validation.is_none() && !picker_busy).clicked()
                {
                    self.start();
                    ui.ctx().request_repaint();
                }
            });
            ui.add(Label::new(RichText::new(message.0).size(11.5).color(message.1)).wrap());
        });
        browse
    }
}

impl App {
    pub(super) fn lens_maps_workbench(&mut self, ui: &mut Ui, other_picker: bool) {
        let width = ui.available_width().min(1180.);
        let left = (ui.available_width() - width) * 0.5;
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.;
            ui.add_space(left);
            ui.allocate_ui_with_layout(vec2(width, 0.), Layout::top_down(Align::Min), |ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing.x = 9.;
                self.utility_workbench_title(ui, "lens", "Lens maps");
                if self.page != Page::LensMaps { return; }
                let choose = self.lens_maps.show(ui, other_picker);
                if choose { self.pick(ui.ctx(), Pick::LensOutput); }
                if self.lens_maps.reference_pick_requested() && !other_picker {
                    self.pick(ui.ctx(), Pick::LensReference);
                }
            });
        });
    }
}

fn float_field(ui: &mut Ui, title: &str, value: &mut f32, bound: f32, hint: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(title).size(12.).color(SUB))
            .on_hover_text(hint);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            input_fields::number(ui,
                DragValue::new(value)
                    .range(-bound..=bound)
                    .speed(0.002)
                    .fixed_decimals(3),
            )
            .on_hover_text(hint);
        });
    });
}
fn size_field(ui: &mut Ui, title: &str, value: &mut u32) {
    ui.horizontal(|ui| {
        label(ui, title, 12., SUB);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            input_fields::number(ui,
                DragValue::new(value)
                    .range(64..=4096)
                    .speed(2.)
                    .suffix(" px"),
            )
            .on_hover_text("64–4096 pixels per side; at most 8,388,608 pixels in total.");
        });
    });
}

fn uv_preview_color(recipe: Recipe, output_u: f32, output_v: f32) -> Color32 {
    let [u, v] = recipe.sample(output_u, output_v);
    if !(0. ..=1.).contains(&u) || !(0. ..=1.).contains(&v) {
        Color32::from_rgb(195, 100, 193)
    } else {
        Color32::from_rgb((u * 255.).round() as u8, (v * 255.).round() as u8, 0)
    }
}

#[cfg(test)]
impl LensMaps {
    pub(super) fn capture_recipe(&mut self, recipe: Recipe) { self.recipe = recipe; }
    pub(super) fn capture_recipe_current(&self) -> Recipe { self.recipe }
    pub(super) fn capture_reference_loaded(&self) -> bool { self.fit.capture_has_reference() }
}

fn uv_point(square: Rect, [u, v]: [f32; 2]) -> Pos2 {
    pos2(
        square.left() + square.width() * u,
        square.bottom() - square.height() * v,
    )
}

fn draw_grid(painter: &Painter, square: Rect, recipe: &Recipe, overlay: bool) {
    let inside = painter.with_clip_rect(square.intersect(painter.clip_rect()));
    let base = Stroke::new(1_f32, Color32::from_rgb(43, 55, 69));
    let stroke = Stroke::new(1.2_f32, Color32::from_rgb(94, 185, 239));
    let uv_at = |i: u32, vertical: bool, axis: f32| {
        let level = i as f32 / 8.;
        if vertical {
            [level, axis]
        } else {
            [axis, level]
        }
    };
    if overlay { for i in 0..=8 {
        for vertical in [false, true] {
            inside.line_segment(
                [
                    uv_point(square, uv_at(i, vertical, 0.)),
                    uv_point(square, uv_at(i, vertical, 1.)),
                ],
                base,
            );
        }
    } }
    for i in 0..=8 {
        for vertical in [false, true] {
            let points = (0..=24)
                .map(|j| {
                    let [u, v] = uv_at(i, vertical, j as f32 / 24.);
                    uv_point(square, recipe.sample(u, v))
                })
                .collect::<Vec<_>>();
            inside.add(Shape::line(points, stroke));
        }
    }
    painter.rect_stroke(square, 1., Stroke::new(1_f32, SEL), StrokeKind::Outside);
    let center = uv_point(square, recipe.sample(0.5, 0.5));
    inside.circle_filled(center, 3., ACCENT);
}

pub(super) fn icon(ui: &Ui, rect: Rect) {
    let edge = Stroke::new(
        (rect.width() / 23.).max(1.),
        Color32::from_rgb(111, 199, 242),
    );
    let ring = rect.width().min(rect.height()) * 0.34;
    let p = ui.painter();
    p.circle(rect.center(), ring, Color32::from_rgb(30, 61, 88), edge);
    p.circle_stroke(
        rect.center(),
        ring * 0.68,
        Stroke::new(1_f32, Color32::from_rgb(69, 136, 185)),
    );
    let cx = rect.center().x;
    let cy = rect.center().y;
    for i in [-1., 0., 1.] {
        let dy = i * ring * 0.38;
        p.add(Shape::line(
            vec![
                pos2(cx - ring * 0.60, cy + dy),
                pos2(cx, cy + dy * 1.26),
                pos2(cx + ring * 0.60, cy + dy),
            ],
            Stroke::new(1_f32, ACCENT),
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uv_preview_uses_the_same_coordinates_as_export_and_marks_outside() {
        let recipe = Recipe { width: 1280, height: 720, k1: 0.22, k2: 0.04, shift_x: 0.08,
            shift_y: -0.03, clamp: false };
        let [u, v] = recipe.sample(0.62, 0.39);
        let inside = uv_preview_color(recipe, 0.62, 0.39);
        assert_eq!(inside, Color32::from_rgb((u * 255.).round() as u8, (v * 255.).round() as u8, 0));
        assert_eq!(uv_preview_color(recipe, 1., 1.), Color32::from_rgb(195, 100, 193));
        assert_ne!(uv_preview_color(Recipe { clamp: true, ..recipe }, 1., 1.), Color32::from_rgb(195, 100, 193));
    }

    #[test]
    fn fitted_k1_changes_only_the_intended_recipe_inputs_without_starting_export() {
        let mut page = LensMaps {
            recipe: Recipe {
                width: 1008,
                height: 672,
                k1: 0.1,
                k2: 0.02,
                shift_x: 0.1,
                shift_y: -0.1,
                clamp: false,
            },
            fit_open: true,
            ..Default::default()
        };
        assert_eq!(page.recipe.k1, 0.1);
        page.apply_fit(0.22);
        assert_eq!(page.recipe.k1, 0.22);
        assert_eq!(
            (page.recipe.k2, page.recipe.shift_x, page.recipe.shift_y),
            (0., 0., 0.)
        );
        assert_eq!((page.recipe.width, page.recipe.height), (1008, 672));
        assert!(!page.recipe.clamp && !page.busy() && !page.fit_open);
    }

    #[test]
    fn bottom_left_uv_orientation_matches_native_preview() {
        let square = Rect::from_min_max(pos2(12., 22.), pos2(112., 122.));
        assert_eq!(uv_point(square, [0., 0.]), square.left_bottom());
        assert_eq!(uv_point(square, [1., 1.]), square.right_top());
        let identity = Recipe::default();
        let shifted = Recipe {
            shift_x: 0.2,
            shift_y: 0.1,
            ..identity
        };
        let origin = uv_point(square, identity.sample(0.5, 0.5));
        let shifted = uv_point(square, shifted.sample(0.5, 0.5));
        assert!(shifted.x > origin.x && shifted.y < origin.y);
    }

    #[test]
    fn owned_ui_export_saves_once_and_keeps_the_existing_file() {
        let dir = std::env::temp_dir().join(format!("raykit-uv-ui-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let output = dir.join("lens_uv.exr");
        let mut app = LensMaps {
            recipe: Recipe {
                width: 64,
                height: 64,
                ..Recipe::default()
            },
            ..Default::default()
        };
        app.set_output(output.clone());
        app.start();
        let deadline = Instant::now() + Duration::from_secs(8);
        while app.busy() {
            app.tick();
            assert!(Instant::now() < deadline, "UV export timed out");
            thread::yield_now();
        }
        assert!(matches!(&app.outcome, Some(Outcome::Saved(_))));
        let original = fs::read(&output).unwrap();
        assert_eq!(&original[..4], &[0x76, 0x2f, 0x31, 0x01]);
        app.start();
        assert!(matches!(&app.outcome, Some(Outcome::Failed(_))));
        assert_eq!(fs::read(&output).unwrap(), original);
        fs::remove_dir_all(dir).unwrap();
    }
}

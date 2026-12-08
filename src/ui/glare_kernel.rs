//! Workbench for locally authored bloom and glare filters.
use super::*;
use crate::core::glare_kernel::{self, Recipe};
use eframe::egui::{ColorImage, TextureHandle, TextureOptions};
use image::Rgb;

const PREVIEW_SIZE: usize = 129;
const FILTER_NOTE: &str = "Filter only · Apply the HDR to your render in V-Ray VFB.";
const EXPORT_NOTE: &str = "Radiance HDR · VFB Lens Effects → Filter Image";

#[derive(Default)]
pub(super) struct GlareKernel {
    recipe: Recipe,
    preview: Option<PreviewJob>,
    tile: Option<(Recipe, TextureHandle, TextureHandle)>,
    view: ViewMode,
    zoom: u8,
    pan: Vec2,
    preview_error: Option<(Recipe, String)>,
    output: PathBuf,
    export: Option<glare_kernel::Job<PathBuf>>,
    stopping: bool,
    job_marker: Option<Instant>,
    outcome: Option<Outcome>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum ViewMode {
    #[default]
    Halo,
    Linear,
}

struct PreviewJob {
    recipe: Recipe,
    job: glare_kernel::Job<Vec<Rgb<f32>>>,
    cancelled: bool,
}

enum Outcome {
    Saved(PathBuf),
    Failed(String),
    Stopped,
}

impl GlareKernel {
    fn preview_recipe(&self) -> Recipe {
        // Output size never changes the image shown on screen. Dormant ray
        // values are retained by the controls but do not change a round filter.
        let mut recipe = Recipe {
            side: PREVIEW_SIZE as u16,
            ..self.recipe
        };
        if recipe.rays == 0 {
            recipe.strength = 0.;
            recipe.angle_degrees = 0.;
        }
        recipe
    }

    #[cfg(test)]
    pub(super) fn capture_state(&self) -> (Recipe, Vec2) {
        (self.recipe, self.pan)
    }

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
        Some(job_journal::Observation { kind: job_journal::Kind::Glare, marker, input: PathBuf::new(), output,
            state, reason, logs: VecDeque::new(), items: Vec::new() })
    }

    pub(super) fn busy(&self) -> bool {
        self.export.is_some()
    }

    pub(super) fn output_path(&self) -> PathBuf {
        self.output.clone()
    }

    pub(super) fn suspend_preview(&mut self) {
        if let Some(preview) = &mut self.preview {
            preview.job.cancel();
            preview.cancelled = true;
        }
        self.preview_error = None;
    }

    pub(super) fn cancel(&mut self) {
        self.suspend_preview();
        self.cancel_export();
    }

    fn cancel_export(&mut self) {
        if let Some(job) = &self.export {
            job.cancel();
            self.stopping = true;
        }
    }

    pub(super) fn start_export(&mut self, ctx: &Context, output: PathBuf) {
        if self.busy() {
            return;
        }
        self.job_marker = Some(Instant::now());
        self.output = output;
        self.outcome = None;
        self.stopping = false;
        let wake = ctx.clone();
        match glare_kernel::begin_export(self.recipe, self.output.clone(), move || {
            wake.request_repaint()
        }) {
            Ok(job) => self.export = Some(job),
            Err(reason) => self.outcome = Some(Outcome::Failed(reason)),
        }
    }

    pub(super) fn tick(&mut self, ctx: &Context, visible: bool) {
        if let Some(job) = &self.export {
            let result = match job.result.try_recv() {
                Ok(outcome) => Some(outcome),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => {
                    Some(Err("The glare export ended without a result.".into()))
                }
            };
            if let Some(result) = result {
                self.outcome = Some(match result {
                    Ok(path) => Outcome::Saved(path),
                    Err(_) if self.stopping => Outcome::Stopped,
                    Err(reason) => Outcome::Failed(reason),
                });
                self.export = None;
                self.stopping = false;
            }
        }
        if let Some(preview) = &self.preview {
            let result = match preview.job.result.try_recv() {
                Ok(outcome) => Some(outcome),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => {
                    Some(Err("The filter preview ended without a result.".into()))
                }
            };
            if let Some(result) = result {
                let PreviewJob {
                    recipe, cancelled, ..
                } = *preview;
                self.preview = None;
                // Follow the latest controls, not whichever request returned first.
                if visible && !cancelled && recipe == self.preview_recipe() {
                    match result {
                        Ok(pixels) => {
                            let halo = preview_image(&pixels, ViewMode::Halo);
                            let linear = preview_image(&pixels, ViewMode::Linear);
                            self.tile = Some((
                                recipe,
                                ctx.load_texture(
                                    "raykit-glare-filter",
                                    halo,
                                    TextureOptions::LINEAR,
                                ),
                                ctx.load_texture(
                                    "raykit-glare-linear",
                                    linear,
                                    TextureOptions::LINEAR,
                                ),
                            ));
                        }
                        Err(reason) => self.preview_error = Some((recipe, reason)),
                    }
                }
            }
        }
        if visible {
            self.queue_preview(ctx);
        }
    }

    fn queue_preview(&mut self, ctx: &Context) {
        let recipe = self.preview_recipe();
        if self.preview.is_some()
            || self.tile.as_ref().is_some_and(|(key, ..)| *key == recipe)
            || self
                .preview_error
                .as_ref()
                .is_some_and(|(key, _)| *key == recipe)
        {
            return;
        }
        self.preview_error = None;
        let wake = ctx.clone();
        match glare_kernel::begin_preview(recipe, move || wake.request_repaint()) {
            Ok(job) => {
                self.preview = Some(PreviewJob {
                    recipe,
                    job,
                    cancelled: false,
                })
            }
            Err(reason) => self.preview_error = Some((recipe, reason)),
        }
    }

    /// Returns true when the shared Windows file picker should open.
    fn show(&mut self, ui: &mut Ui, picker_busy: bool) -> bool {
        let short = ui.ctx().screen_rect().height() < 575.;
        let width = ui.available_width();
        let choose = if width >= 580. {
            let gap = if short { 12. } else { 16. };
            let right = (width * 0.38).clamp(295., 414.);
            let left = width - gap - right;
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                ui.allocate_ui_with_layout(vec2(left, 0.), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(left);
                    self.canvas(ui, short);
                });
                ui.allocate_ui_with_layout(vec2(right, 0.), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(right);
                    if short {
                        let choose = self.export_bar(ui, picker_busy, true);
                        ui.add_space(6.);
                        self.controls(ui, true, picker_busy);
                        choose
                    } else {
                        self.controls(ui, false, picker_busy);
                        ui.add_space(10.);
                        self.export_bar(ui, picker_busy, false)
                    }
                })
                .inner
            })
            .inner
        } else if short {
            let choose = self.export_bar(ui, picker_busy, true);
            self.canvas(ui, true);
            self.controls(ui, true, picker_busy);
            choose
        } else {
            self.canvas(ui, true);
            self.controls(ui, false, picker_busy);
            self.export_bar(ui, picker_busy, false)
        };
        self.queue_preview(ui.ctx());
        choose
    }

    fn controls(&mut self, ui: &mut Ui, short: bool, picker_busy: bool) {
        use render_controls::{Choice, choices};
        frame(CARD, if short { 9 } else { 14 }).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = if short { 3. } else { 10. };
            ui.add_enabled_ui(!picker_busy && !self.busy(), |ui| {
                ui.horizontal(|ui| {
                    with_glyph(ui, Glyph::Tune, "Filter shape", 14., INK);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if btn(ui, "Reset", Glyph::Refresh, false)
                            .on_hover_text("Restore the original filter settings.")
                            .clicked()
                        {
                            self.recipe = Recipe::default();
                        }
                    });
                });
                let shape = [
                    Choice::new(0, "Round"),
                    Choice::new(4, "4 rays"),
                    Choice::new(6, "6 rays"),
                    Choice::new(8, "8 rays"),
                ];
                if let Some(rays) = choices(
                    ui,
                    "glare-shape",
                    self.recipe.rays,
                    &shape,
                    Some(ui.available_width()),
                ) {
                    self.recipe.rays = rays;
                }
                slider(
                    ui,
                    "Spread",
                    &mut self.recipe.spread,
                    0.06..=0.35,
                    2,
                    "",
                    "How far the halo extends from the center.",
                );
                let rays = self.recipe.rays > 0;
                ui.add_enabled_ui(rays, |ui| {
                    slider(
                        ui,
                        "Ray strength",
                        &mut self.recipe.strength,
                        0.0..=1.0,
                        2,
                        "",
                        "How much of the filter goes into the rays. Does not set VFB intensity.",
                    );
                    slider(
                        ui,
                        "Angle",
                        &mut self.recipe.angle_degrees,
                        -180.0..=180.0,
                        1,
                        "°",
                        "Rotates the rays around the center of the filter.",
                    );
                })
                .response
                .on_disabled_hover_text("Choose a ray shape to edit strength and angle.");
            });
        });
    }

    fn zoom_to(&mut self, step: u8) {
        if step == 0 {
            self.pan = Vec2::ZERO;
        } else {
            self.pan *= (1_u32 << step) as f32 / (1_u32 << self.zoom) as f32;
        }
        self.zoom = step;
    }

    fn zoom_tools(&mut self, ui: &mut Ui, reversed: bool) {
        let zoom = self.zoom;
        let steps = [
            ("−", zoom.saturating_sub(1), zoom > 0, "Zoom out"),
            ("Fit", 0, true, "Fit and center the filter"),
            ("+", (zoom + 1).min(3), zoom < 3, "Zoom in"),
        ];
        if reversed && zoom > 0 {
            label(ui, &format!("{}×", 1_u32 << zoom), 11.5, SUB);
        }
        for index in 0..steps.len() {
            let (caption, target, enabled, hint) = steps[if reversed {
                steps.len() - 1 - index
            } else {
                index
            }];
            if ui
                .add_enabled(
                    enabled,
                    Button::new(RichText::new(caption).size(12.))
                        .fill(INSET)
                        .stroke(Stroke::NONE)
                        .corner_radius(7)
                        .min_size(vec2(31., 28.)),
                )
                .on_hover_text(hint)
                .clicked()
            {
                self.zoom_to(target);
            }
        }
        if !reversed && zoom > 0 {
            label(ui, &format!("{}×", 1_u32 << zoom), 11.5, SUB);
        }
    }

    fn canvas(&mut self, ui: &mut Ui, short: bool) {
        use render_controls::{Choice, choices};
        frame(CARD, if short { 9 } else { 14 }).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                let modes = [
                    Choice { hint: "Brighten faint details so the halo and rays are easier to see.", ..Choice::new(ViewMode::Halo, "Halo detail") },
                    Choice { hint: "Inspect filter intensity without lifting faint detail. Peak is normalized for display.", ..Choice::new(ViewMode::Linear, "Linear") },
                ];
                if let Some(view) = choices(ui, "glare-view-mode", self.view, &modes, None) {
                    self.view = view;
                }
                if ui.available_width() >= 155. {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        self.zoom_tools(ui, true);
                    });
                } else {
                    self.zoom_tools(ui, false);
                }
            });
            let width = ui.available_width();
            let height = if short {
                width.clamp(120., 210.)
            } else {
                (ui.clip_rect().bottom() - ui.next_widget_position().y - 44.)
                    .min(width).clamp(160., 610.)
            };
            let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click_and_drag());
            if response.double_clicked() {
                self.zoom_to(0);
            } else if self.zoom > 0 && response.dragged() {
                self.pan += response.drag_delta();
            }
            let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
            p.rect_filled(rect, 8, INSET);
            let side = (rect.size().min_elem() - 12.).max(1.) * (1_u32 << self.zoom) as f32;
            let limits = ((Vec2::splat(side) - rect.size()) * 0.5).max(Vec2::ZERO);
            self.pan = self.pan.clamp(-limits, limits);
            let key = self.preview_recipe();
            if let Some((tile_key, halo, linear)) = &self.tile {
                let image_rect = Rect::from_center_size(rect.center() + self.pan, Vec2::splat(side));
                let tint = if *tile_key == key { Color32::WHITE } else { Color32::from_white_alpha(100) };
                p.image(
                    if self.view == ViewMode::Halo { halo.id() } else { linear.id() },
                    image_rect,
                    Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                    tint,
                );
            }
            if ui.is_rect_visible(rect) && self.zoom > 0 {
                let cursor = if response.dragged() { CursorIcon::Grabbing } else { CursorIcon::Grab };
                let _ = response.clone().on_hover_cursor(cursor);
            }
            if let Some((_, reason)) = self.preview_error.as_ref().filter(|(failed, _)| *failed == key) {
                response.on_hover_text(reason);
                p.text(rect.center(), Align2::CENTER_CENTER, "Preview unavailable", FontId::proportional(12.), WARN);
            } else if self.tile.as_ref().is_none_or(|(tile_key, ..)| *tile_key != key) {
                let text = if self.tile.is_some() { "Updating preview…" } else { "Preparing preview…" };
                p.text(rect.center_bottom() - vec2(0., 11.), Align2::CENTER_BOTTOM, text, FontId::proportional(12.), SUB);
            }
            label(ui, FILTER_NOTE, 11.5, SUB);
        });
    }

    fn export_bar(&mut self, ui: &mut Ui, picker_busy: bool, short: bool) -> bool {
        frame(CARD, if short { 9 } else { 14 })
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = if short { 3. } else { 9. };
                let exporting = self.busy();
                let (caption, glyph, accent, available) = if exporting {
                    (
                        "Cancel export",
                        Glyph::Stop,
                        Color32::from_rgb(255, 189, 187),
                        !self.stopping,
                    )
                } else {
                    ("Export HDR", Glyph::Save, ACCENT, !picker_busy)
                };
                let row_width = ui.available_width();
                let label_width = 49.;
                let action_width = 122.;
                let menu_width = (row_width - label_width - action_width - 18.).max(77.);
                ui.spacing_mut().interact_size.y = 36.;
                let clicked = ui
                    .horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.;
                        ui.allocate_ui_with_layout(
                            vec2(label_width, 36.),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.set_min_width(label_width);
                                ui.label(RichText::new("Output").size(13.).strong().color(INK));
                            },
                        );
                        ui.allocate_ui_with_layout(
                            vec2(menu_width, 36.),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.add_enabled_ui(!picker_busy && !exporting, |ui| {
                                    export_controls::option_menu(
                                        ui,
                                        "HDR size",
                                        "glare-output-size",
                                        &mut self.recipe.side,
                                        &[(129, "129 px"), (257, "257 px"), (513, "513 px")],
                                        vec2(menu_width, 36.),
                                    );
                                });
                            },
                        );
                        render_controls::action_sized(
                            ui,
                            caption,
                            glyph,
                            accent,
                            available,
                            action_width,
                            render_controls::ACTION_FILL,
                        )
                        .clicked()
                    })
                    .inner;
                if exporting {
                    if clicked {
                        self.cancel_export();
                    }
                    label(
                        ui,
                        if self.stopping {
                            "Cancelling…"
                        } else {
                            "Writing HDR…"
                        },
                        12.,
                        SUB,
                    );
                }
                let choose = clicked && !exporting;
                if !short {
                    label(ui, EXPORT_NOTE, 11., SUB);
                }
                match &self.outcome {
                    Some(Outcome::Saved(path)) => {
                        let file = path
                            .file_name()
                            .unwrap_or(path.as_os_str())
                            .to_string_lossy();
                        ui.add(
                            Label::new(
                                RichText::new(format!("Saved {file}"))
                                    .size(12.)
                                    .color(SUCCESS),
                            )
                            .truncate(),
                        )
                        .on_hover_text(path.display().to_string());
                    }
                    Some(Outcome::Failed(reason)) => label(ui, reason, 12., WARN),
                    Some(Outcome::Stopped) => label(ui, "Export cancelled.", 12., SUB),
                    None => {}
                }
                choose
            })
            .inner
    }
}

impl App {
    pub(super) fn glare_filter_workbench(&mut self, ui: &mut Ui, picker_busy: bool) {
        let width = ui.available_width().min(1180.);
        let left = (ui.available_width() - width) * 0.5;
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.;
            ui.add_space(left);
            ui.allocate_ui_with_layout(vec2(width, 0.), Layout::top_down(Align::Min), |ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing.x = 9.;
                self.utility_workbench_title(ui, "glare", "Glare filter");
                if self.page == Page::GlareKernel && self.glare_kernel.show(ui, picker_busy) {
                    self.pick(ui.ctx(), Pick::GlareOutput);
                }
            });
        });
    }
}

fn slider(
    ui: &mut Ui,
    name: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    decimals: usize,
    suffix: &str,
    tooltip: &str,
) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 10.;
        let caption = ui
            .allocate_ui_with_layout(vec2(82., 32.), Layout::left_to_right(Align::Center), |ui| {
                ui.set_min_width(82.);
                ui.label(RichText::new(name).size(12.).color(SUB))
            })
            .inner
            .on_hover_text(tooltip);
        let track = (ui.available_width() - 82.).max(28.);
        ui.allocate_ui_with_layout(
            vec2(track, 32.),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.spacing_mut().slider_width = track;
                ui.spacing_mut().slider_rail_height = 5.;
                ui.spacing_mut().interact_size.y = 22.;
                ui.spacing_mut().button_padding.y = 0.;
                let enabled = ui.is_enabled();
                let visual = ui.visuals_mut();
                visual.selection.bg_fill = if enabled {
                    Color32::from_rgb(73, 155, 202)
                } else {
                    QUIET
                };
                for (widget, color) in [
                    (&mut visual.widgets.inactive, Color32::from_rgb(50, 64, 80)),
                    (
                        &mut visual.widgets.hovered,
                        Color32::from_rgb(152, 221, 255),
                    ),
                    (&mut visual.widgets.active, Color32::from_rgb(195, 237, 255)),
                ] {
                    widget.bg_fill = color;
                    widget.fg_stroke = Stroke::new(2., if enabled { ACCENT } else { QUIET });
                    widget.corner_radius = 3.into();
                    widget.expansion = -1.;
                }
                // Native slider remains focusable and supports arrows; exact entry
                // is a separate, same-height field used elsewhere in RayKit.
                ui.add(
                    egui::Slider::new(value, range.clone())
                        .show_value(false)
                        .fixed_decimals(decimals)
                        .trailing_fill(true)
                        .handle_shape(egui::style::HandleShape::Rect { aspect_ratio: 0.34 }),
                )
                .labelled_by(caption.id)
                .on_hover_text(tooltip);
            },
        );
        input_fields::number(
            ui,
            DragValue::new(value)
                .range(range)
                .fixed_decimals(decimals)
                .speed(0.1_f32.powi(decimals as i32))
                .suffix(suffix),
        )
        .labelled_by(caption.id)
        .on_hover_text(tooltip);
    });
}

fn preview_image(values: &[Rgb<f32>], mode: ViewMode) -> ColorImage {
    let mut image = ColorImage::new([PREVIEW_SIZE; 2], Color32::BLACK);
    let peak = values.iter().map(|p| p.0[0]).fold(0., f32::max);
    if peak > 0. {
        for (pixel, value) in image.pixels.iter_mut().zip(values) {
            let normalized = (value.0[0] / peak).clamp(0., 1.);
            let light = if mode == ViewMode::Halo {
                normalized.powf(0.42)
            } else {
                normalized
            };
            *pixel = mix(INSET, Color32::from_rgb(201, 229, 255), light);
        }
    }
    image
}

/// A lens glint, distinct from the sampling-grid icon used for UV Lens Maps.
pub(super) fn icon(ui: &Ui, rect: Rect) {
    let p = ui.painter();
    let c = rect.center();
    let r = rect.size().min_elem() * 0.31;
    p.circle_filled(c, r * 1.52, Color32::from_rgb(28, 44, 63));
    p.circle_stroke(
        c,
        r * 1.12,
        Stroke::new(1.0_f32, Color32::from_rgb(76, 114, 145)),
    );
    p.add(egui::Shape::closed_line(
        vec![
            c - vec2(0., r),
            c + vec2(r * 0.21, -r * 0.21),
            c + vec2(r, 0.),
            c + vec2(r * 0.21, r * 0.21),
            c + vec2(0., r),
            c + vec2(-r * 0.21, r * 0.21),
            c - vec2(r, 0.),
            c + vec2(-r * 0.21, -r * 0.21),
        ],
        Stroke::new(1.4_f32, ACCENT),
    ));
    p.circle_filled(c, r * 0.13, Color32::from_rgb(226, 244, 255));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn wait_until(ctx: &Context, editor: &mut GlareKernel, check: impl Fn(&GlareKernel) -> bool) {
        let timeout = Instant::now() + Duration::from_secs(5);
        loop {
            let _ = ctx.run(Default::default(), |ctx| editor.tick(ctx, true));
            if check(editor) {
                return;
            }
            assert!(Instant::now() < timeout, "glare worker did not finish");
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn preview_coalesces_edits_and_ignores_export_size() {
        let ctx = Context::default();
        let mut editor = GlareKernel::default();
        let original = editor.preview_recipe();
        editor.queue_preview(&ctx);
        editor.recipe.angle_degrees = 30.;
        editor.recipe.strength = 0.75;
        editor.queue_preview(&ctx);
        assert_eq!(editor.preview.as_ref().unwrap().recipe, original);
        let latest = editor.preview_recipe();
        wait_until(&ctx, &mut editor, |edit| edit.tile.is_some());
        assert_eq!(editor.tile.as_ref().unwrap().0, latest);
        editor.recipe.side = 513;
        editor.queue_preview(&ctx);
        assert!(editor.preview.is_none());
        assert_eq!(editor.preview_recipe(), latest);
    }

    #[test]
    fn navigating_away_cancels_without_running_a_second_worker() {
        let ctx = Context::default();
        let mut editor = GlareKernel::default();
        let first = editor.preview_recipe();
        editor.queue_preview(&ctx);
        editor.suspend_preview();
        editor.recipe.angle_degrees = 25.;
        editor.queue_preview(&ctx);
        let worker = editor.preview.as_ref().unwrap();
        assert!(worker.cancelled);
        assert_eq!(worker.recipe, first);
        let latest = editor.preview_recipe();
        wait_until(&ctx, &mut editor, |edit| edit.tile.is_some());
        assert_eq!(editor.tile.as_ref().unwrap().0, latest);
        assert!(editor.preview_error.is_none());
    }

    #[test]
    fn round_filter_does_not_requeue_for_hidden_ray_settings() {
        let mut editor = GlareKernel::default();
        editor.recipe.rays = 0;
        let recipe = editor.preview_recipe();
        editor.recipe.angle_degrees = 47.;
        editor.recipe.strength = 0.8;
        assert_eq!(editor.preview_recipe(), recipe);
        editor.recipe.rays = 4;
        assert_eq!(editor.preview_recipe().angle_degrees, 47.);
    }

    #[test]
    fn export_uses_actual_output_size_and_preserves_existing_hdr() {
        use image::GenericImageView;
        let dir = std::env::temp_dir().join(format!(
            "raykit-glare-ui-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&dir).unwrap();
        struct Scratch(PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(self.0.join("filter.hdr"));
                let _ = std::fs::remove_dir(&self.0);
            }
        }
        let scratch = Scratch(dir);
        let path = scratch.0.join("filter.hdr");
        let ctx = Context::default();
        let mut editor = GlareKernel::default();
        editor.recipe.side = 129;
        editor.start_export(&ctx, path.clone());
        wait_until(&ctx, &mut editor, |edit| !edit.busy());
        assert!(matches!(&editor.outcome, Some(Outcome::Saved(saved)) if saved == &path));
        assert_eq!(image::open(&path).unwrap().dimensions(), (129, 129));
        let before = std::fs::read(&path).unwrap();
        editor.recipe.side = 257;
        editor.start_export(&ctx, path.clone());
        wait_until(&ctx, &mut editor, |edit| !edit.busy());
        assert!(matches!(&editor.outcome, Some(Outcome::Failed(_))));
        assert_eq!(before, std::fs::read(path).unwrap());
    }
}

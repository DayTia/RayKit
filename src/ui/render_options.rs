use super::*;
use crate::core::{
    CameraName, MAX_RENDER_EDGE, MAX_RENDER_THREADS, RenderArea, RenderAssetRemaps,
    RenderDenoiserMode, RenderEngine, RenderOverrides, RenderSamplerMode,
};

const DENOISER_SCOPE: &str = "Choose CPU explicitly to override the denoiser for a single render.";
const DENOISER_OUTPUT: &str = "Requires a Denoiser render element in the exported scene. When enabled, the result is a separate EXR layer. For existing images, use the Denoise workspace.";

const MAX_ASSET_PAIRS: usize = 4;
const ASSET_SCOPE: &str = "This render only. Scene and presets stay unchanged.";

#[derive(Clone)]
struct AssetRemapRow {
    id: u64,
    from: String,
    to: String,
}

impl AssetRemapRow {
    fn blank(id: u64) -> Self {
        Self {
            id,
            from: String::new(),
            to: String::new(),
        }
    }

    fn is_blank(&self) -> bool {
        self.from.trim().is_empty() && self.to.trim().is_empty()
    }
}

#[derive(Clone)]
pub(super) struct RenderOptions {
    custom_size: bool,
    size: [u32; 2],
    custom_threads: bool,
    threads: u16,
    area: usize,
    corners: [u32; 4],
    engine: RenderEngine,
    cpu_sampler: RenderSamplerMode,
    cpu_denoiser: RenderDenoiserMode,
    camera: String,
    asset_rows: Vec<AssetRemapRow>,
    next_asset_row_id: u64,
    pick_asset_folder: Option<u64>,
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self {
            custom_size: false,
            size: [1920, 1080],
            custom_threads: false,
            threads: 8,
            area: 0,
            corners: [0, 0, 320, 180],
            engine: RenderEngine::Scene,
            cpu_sampler: RenderSamplerMode::Scene,
            cpu_denoiser: RenderDenoiserMode::Scene,
            camera: String::new(),
            asset_rows: vec![AssetRemapRow::blank(0)],
            next_asset_row_id: 1,
            pick_asset_folder: None,
        }
    }
}

impl RenderOptions {
    pub(super) fn snapshot(&self) -> Self {
        let mut copy = self.clone();
        copy.pick_asset_folder = None;
        copy
    }

    pub(super) fn overrides(&self) -> RenderOverrides {
        RenderOverrides {
            size: self.custom_size.then_some(self.size),
            threads: self.custom_threads.then_some(self.threads),
            engine: self.engine,
            sampler: self.effective_sampler(),
            denoiser: self.effective_denoiser(),
            area: match self.area {
                1 => RenderArea::FullFrame,
                2 => RenderArea::Region(self.corners),
                3 => RenderArea::Crop(self.corners),
                _ => RenderArea::Scene,
            },
        }
    }

    fn effective_sampler(&self) -> RenderSamplerMode {
        if self.engine == RenderEngine::Cpu {
            self.cpu_sampler
        } else {
            RenderSamplerMode::Scene
        }
    }

    fn sampler_picker(&mut self, ui: &mut Ui) {
        const SAMPLERS: [RenderSamplerMode; 3] = [
            RenderSamplerMode::Scene,
            RenderSamplerMode::Bucket,
            RenderSamplerMode::Progressive,
        ];
        let enabled = self.engine == RenderEngine::Cpu;
        let current = self.effective_sampler();
        let hint = match self.engine {
            RenderEngine::Cpu => sampler_hint(current),
            RenderEngine::Scene => "Select CPU explicitly to override the scene’s image sampler.",
            RenderEngine::CpuRt => "CPU RT manages sampling. RayKit leaves it unchanged.",
            RenderEngine::Cuda | RenderEngine::Rtx => {
                "The GPU engine manages sampling. RayKit leaves it unchanged."
            }
        };
        frame(INSET, 8).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 4.;
            let options = SAMPLERS.map(|mode| render_controls::Choice {
                enabled,
                hint: if enabled { sampler_hint(mode) } else { hint },
                ..render_controls::Choice::new(mode, sampler_label(mode))
            });
            if let Some(next) = render_controls::labeled_choices(ui, 370., |ui|
                with_glyph(ui, Glyph::Tune, "Image sampler", 13., INK),
                "image-sampler", current, &options,
            ) {
                self.cpu_sampler = next;
            }
            ui.add(Label::new(RichText::new(hint).size(11.5).color(SUB)).wrap());
        });
    }

    fn effective_denoiser(&self) -> RenderDenoiserMode {
        if self.engine == RenderEngine::Cpu {
            self.cpu_denoiser
        } else {
            RenderDenoiserMode::Scene
        }
    }

    fn denoiser_picker(&mut self, ui: &mut Ui) {
        const MODES: [RenderDenoiserMode; 5] = [
            RenderDenoiserMode::Scene,
            RenderDenoiserMode::Off,
            RenderDenoiserMode::Vray,
            RenderDenoiserMode::Nvidia,
            RenderDenoiserMode::Intel,
        ];

        let enabled = self.engine == RenderEngine::Cpu;
        let current = self.effective_denoiser();
        let scope = if enabled {
            "Single renders only."
        } else {
            DENOISER_SCOPE
        };
        frame(INSET, 8).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 4.;
            ui.horizontal_wrapped(|ui| {
                with_glyph(ui, Glyph::Compare, "In-render denoiser", 13., INK);
                label(ui, scope, 11.5, SUB);
            });
            let options = MODES.map(|mode| render_controls::Choice {
                enabled,
                hint: if enabled { denoiser_hint(mode) } else { DENOISER_SCOPE },
                ..render_controls::Choice::new(mode, denoiser_label(mode))
            });
            if let Some(next) = render_controls::choices(ui, "denoiser", current, &options, None) {
                self.cpu_denoiser = next;
            }
            ui.add(Label::new(RichText::new(DENOISER_OUTPUT).size(11.5).color(SUB)).wrap());
        });
    }

    pub(super) fn camera(&self) -> Result<Option<CameraName>, String> {
        CameraName::parse(&self.camera)
    }

    pub(super) fn clear_camera(&mut self) {
        self.camera.clear();
    }

    pub(super) fn asset_remap(&self) -> Result<RenderAssetRemaps, String> {
        RenderAssetRemaps::parse(
            self.asset_rows
                .iter()
                .map(|row| (row.from.as_str(), row.to.as_str())),
        )
    }

    fn new_asset_row(&mut self) -> AssetRemapRow {
        let id = self.next_asset_row_id;
        self.next_asset_row_id = id.checked_add(1).expect("asset remap row ID exhausted");
        AssetRemapRow::blank(id)
    }

    fn add_asset_row(&mut self) {
        if self.asset_rows.len() < MAX_ASSET_PAIRS {
            let row = self.new_asset_row();
            self.asset_rows.push(row);
        }
    }

    fn remove_asset_row(&mut self, id: u64) {
        self.asset_rows.retain(|row| row.id != id);
        if self.pick_asset_folder == Some(id) {
            self.pick_asset_folder = None;
        }
        if self.asset_rows.is_empty() {
            self.add_asset_row();
        }
    }

    pub(super) fn clear_asset_remap(&mut self) {
        self.asset_rows.clear();
        self.pick_asset_folder = None;
        self.add_asset_row();
    }

    /// A picker completion can only edit the row that originally opened it.
    pub(super) fn set_asset_destination(&mut self, id: u64, path: PathBuf) -> bool {
        let Some(row) = self.asset_rows.iter_mut().find(|row| row.id == id) else {
            return false;
        };
        let path = path.to_string_lossy();
        if row.to == path {
            return false;
        }
        row.to = path.into_owned();
        true
    }

    pub(super) fn take_asset_folder_request(&mut self) -> Option<u64> {
        self.pick_asset_folder.take()
    }

    #[cfg(test)]
    pub(super) fn first_asset_row_id(&self) -> u64 {
        self.asset_rows[0].id
    }

    fn asset_panel(&mut self, ui: &mut Ui) {
        let summary = match self.asset_remap() {
            Ok(parsed) if parsed.is_empty() => "None set".to_owned(),
            Ok(parsed) => format!("{} set", parsed.len()),
            Err(_) => "Check paths".to_owned(),
        };
        render_disclosure::show(
            ui,
            "render-asset-remap",
            "Asset folder remaps",
            &summary,
            Glyph::Chain,
            false,
            |ui| {
                ui.spacing_mut().item_spacing.y = 5.;
                ui.add(Label::new(RichText::new(ASSET_SCOPE).size(11.5).color(SUB)).wrap());
                // Keep list actions above the rows. Appending a fourth mapping
                // must not push its Add/Clear controls below a short viewport.
                ui.horizontal_wrapped(|ui| {
                    let full = self.asset_rows.len() >= MAX_ASSET_PAIRS;
                    if ui
                        .add_enabled_ui(!full, |ui| btn(ui, "Add remap", Glyph::Chain, false))
                        .inner
                        .on_hover_text("Add another folder pair after the current mappings.")
                        .on_disabled_hover_text("Up to four folder pairs are allowed.")
                        .clicked()
                    {
                        self.add_asset_row();
                    }
                    let has_pairs = self.asset_rows.len() > 1
                        || self.asset_rows.iter().any(|row| !row.is_blank());
                    if ui
                        .add_enabled_ui(has_pairs, |ui| btn(ui, "Clear all", Glyph::Refresh, false))
                        .inner
                        .on_hover_text("Clear all folder pairs for this render.")
                        .clicked()
                    {
                        self.clear_asset_remap();
                    }
                    label(
                        ui,
                        &format!("{} of {MAX_ASSET_PAIRS} pairs", self.asset_rows.len()),
                        11.5,
                        SUB,
                    );
                });
                let count = self.asset_rows.len();
                let mut discard = None;
                for (index, row) in self.asset_rows.iter_mut().enumerate() {
                    let can_remove = count > 1 || !row.is_blank();
                    ui.push_id(row.id, |ui| {
                        let (choose, remove) = asset_pair(ui, index, row, can_remove);
                        if choose {
                            self.pick_asset_folder = Some(row.id);
                        }
                        if remove {
                            discard = Some(row.id);
                        }
                    });
                }
                if let Some(id) = discard {
                    self.remove_asset_row(id);
                }
            },
        );
    }

    pub(super) fn validate(&self) -> Result<(), String> {
        self.overrides().validate()?;
        self.camera()?;
        self.asset_remap()?;
        Ok(())
    }

    pub(super) fn show(&mut self, ui: &mut Ui) {
        let overrides = self.overrides();
        let mut settings = Vec::new();
        if let Some([w, h]) = overrides.size {
            settings.push(format!("{w} × {h}"));
        }
        if self.engine != RenderEngine::Scene {
            settings.push(self.engine.label().into());
        }
        if !self.camera.trim().is_empty() {
            settings.push(format!("Camera: {}", self.camera.trim()));
        }
        if let Some(n) = overrides.threads {
            settings.push(format!("{n} threads"));
        }
        if self.area != 0 {
            settings.push(
                match self.area {
                    1 => "Ignore scene region",
                    2 => "Region",
                    _ => "Crop",
                }
                .into(),
            );
        }
        if overrides.sampler != RenderSamplerMode::Scene {
            settings.push(sampler_label(overrides.sampler).into());
        }
        if overrides.denoiser != RenderDenoiserMode::Scene {
            settings.push(format!("Denoiser: {}", denoiser_label(overrides.denoiser)));
        }
        match self.asset_remap() {
            Ok(remaps) if !remaps.is_empty() => settings.push("Asset remaps".into()),
            Err(_) => settings.push("Check asset paths".into()),
            _ => {}
        }
        let summary = if settings.is_empty() {
            "Scene defaults".into()
        } else {
            settings.join(" · ")
        };
        render_disclosure::show(
            ui,
            "standalone-render-overrides",
            "Render overrides",
            &summary,
            Glyph::Tune,
            false,
            |ui| {
                ui.spacing_mut().item_spacing.y = 8.;
                let engines = RenderEngine::CHOICES.map(|engine| render_controls::Choice {
                    hint: match engine {
                        RenderEngine::Scene => "Use the V-Ray default and settings exported with the scene.",
                        RenderEngine::Cpu => "Use the standard V-Ray CPU engine.",
                        RenderEngine::CpuRt => "Use V-Ray's interactive CPU engine.",
                        RenderEngine::Cuda => "Use the CUDA rendering engine.",
                        RenderEngine::Rtx => "Use the RTX rendering engine on compatible hardware.",
                    },
                    ..render_controls::Choice::new(engine, engine.label())
                });
                if let Some(next) = render_controls::labeled_choices(ui, 365.,
                    |ui| setting_label(ui, Setting::Engine, "Engine"),
                    "render-engine", self.engine, &engines,
                ) {
                    self.engine = next;
                }
                ui.horizontal(|ui| {
                    setting_label(ui, Setting::Camera, "Camera");
                    let width = ui.available_width().clamp(32., 280.);
                    input_fields::text_sized(ui, width,
                        TextEdit::singleline(&mut self.camera)
                            .id_salt("render-camera-name")
                            .hint_text("Use scene camera")
                            .char_limit(128),
                    ).on_hover_text("Enter the exact camera name from the .vrscene, or leave blank to use its exported camera.");
                });
                ui.horizontal_wrapped(|ui| {
                    render_controls::check(ui, &mut self.custom_size, "Custom resolution");
                    ui.add_enabled_ui(self.custom_size, |ui| {
                        input_fields::number(ui, DragValue::new(&mut self.size[0]).range(1..=MAX_RENDER_EDGE))
                            .on_hover_text("Width in pixels");
                        label(ui, "×", 12., QUIET);
                        input_fields::number(ui, DragValue::new(&mut self.size[1]).range(1..=MAX_RENDER_EDGE))
                            .on_hover_text("Height in pixels");
                        label(ui, "px", 12., QUIET);
                    });
                });
                ui.horizontal_wrapped(|ui| {
                    render_controls::check(ui, &mut self.custom_threads, "Set render thread count");
                    ui.add_enabled_ui(self.custom_threads, |ui| {
                        input_fields::number(ui, DragValue::new(&mut self.threads).range(1..=MAX_RENDER_THREADS))
                    }).inner
                    .on_hover_text("V-Ray rendering threads, not a process-wide CPU limit");
                });
                let areas = ["From scene", "Ignore scene region", "Region", "Crop"];
                let options = std::array::from_fn::<_, 4, _>(|i| render_controls::Choice::new(i, areas[i]));
                if let Some(next) = render_controls::labeled_choices(ui, 420.,
                    |ui| with_glyph(ui, Glyph::Expand, "Render area", 13., INK),
                    "render-area", self.area, &options,
                ) {
                    self.area = next;
                }
                motion::reveal(ui, "area-coordinates", self.area >= 2, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for (index, (title, value)) in ["Left", "Top", "Right", "Bottom"]
                            .into_iter()
                            .zip(&mut self.corners)
                            .enumerate()
                        {
                            label(ui, title, 11.5, QUIET);
                            input_fields::number(ui, DragValue::new(value).range(
                                0..=if index < 2 {
                                    MAX_RENDER_EDGE - 1
                                } else {
                                    MAX_RENDER_EDGE
                                },
                            ));
                        }
                    });
                    ui.add(Label::new(RichText::new(if self.area == 2 {
                        "Render within the full canvas. Origin is top left; Right and Bottom are exclusive."
                    } else {
                        "Resize the canvas to this rectangle and ignore the saved scene region. Right and Bottom are exclusive."
                    }).size(11.5).color(QUIET)).wrap());
                });
                let sampling = if self.engine == RenderEngine::Cpu {
                    format!(
                        "{} · {}",
                        sampler_label(self.effective_sampler()),
                        denoiser_label(self.effective_denoiser())
                    )
                } else {
                    "Managed by engine".to_owned()
                };
                render_disclosure::show(
                    ui,
                    "render-sampling-and-denoising",
                    "Sampling & denoising",
                    &sampling,
                    Glyph::Compare,
                    false,
                    |ui| {
                        self.sampler_picker(ui);
                        self.denoiser_picker(ui);
                    },
                );
                self.asset_panel(ui);
                ui.add(
                    Label::new(
                        RichText::new(
                            "Overrides affect this render, not the scene file or presets.",
                        )
                        .size(11.5)
                        .color(QUIET),
                    )
                    .wrap(),
                );
            },
        );
        if let Err(error) = self.validate() {
            ui.add(Label::new(RichText::new(error).size(12.).color(WARN)).wrap());
        }
    }

    #[cfg(test)]
    pub(super) fn set_test_size(&mut self, size: [u32; 2]) {
        self.custom_size = true;
        self.size = size;
    }
}

#[derive(Clone, Copy)]
enum Setting {
    Engine,
    Camera,
}

// Small, literal marks for the two settings people look for first.
fn setting_label(ui: &mut Ui, setting: Setting, title: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.;
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(16.), Sense::hover());
        let pt = |x, y| rect.min + vec2(x, y);
        let pen = Stroke::new(1.3, SUB);
        let p = ui.painter();
        match setting {
            Setting::Engine => {
                p.rect_stroke(
                    Rect::from_min_max(pt(4., 4.), pt(12., 12.)),
                    2,
                    pen,
                    StrokeKind::Middle,
                );
                p.rect_filled(Rect::from_min_max(pt(6.4, 6.4), pt(9.6, 9.6)), 1, SUB);
                for i in [6., 10.] {
                    p.line_segment([pt(i, 1.5), pt(i, 3.5)], pen);
                    p.line_segment([pt(i, 12.5), pt(i, 14.5)], pen);
                    p.line_segment([pt(1.5, i), pt(3.5, i)], pen);
                    p.line_segment([pt(12.5, i), pt(14.5, i)], pen);
                }
            }
            Setting::Camera => {
                p.add(Shape::closed_line(
                    vec![
                        pt(1.5, 5.5),
                        pt(4.5, 5.5),
                        pt(5.8, 3.3),
                        pt(10.2, 3.3),
                        pt(11.5, 5.5),
                        pt(14.5, 5.5),
                        pt(14.5, 12.5),
                        pt(1.5, 12.5),
                    ],
                    pen,
                ));
                p.circle_stroke(pt(8., 8.7), 2.3, pen);
            }
        }
        label(ui, title, 13., INK);
    });
}

fn asset_pair(
    ui: &mut Ui,
    index: usize,
    row: &mut AssetRemapRow,
    can_remove: bool,
) -> (bool, bool) {
    const FROM_HELP: &str =
        "The exact folder prefix used in the scene. The old folder does not have to exist.";
    const TO_HELP: &str =
        "Choose an existing absolute folder on this computer. Network shares are not supported.";
    frame(CARD, 7)
        .show(ui, |ui| {
            let width = ui.available_width();
            ui.set_min_width(width);
            ui.spacing_mut().item_spacing.y = 3.;
            let remove = ui
                .horizontal(|ui| {
                    label(ui, &format!("Pair {}", index + 1), 12., INK);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_enabled_ui(can_remove, |ui| btn(ui, "Remove", Glyph::Trash, false))
                            .inner
                            .on_hover_text("Remove this remap. Nothing is deleted from disk.")
                            .clicked()
                    })
                    .inner
                })
                .inner;

            let from = |ui: &mut Ui, value: &mut String| {
                asset_field(
                    ui,
                    "from",
                    "Original folder",
                    value,
                    "Folder path in scene",
                    FROM_HELP,
                    false,
                )
            };
            let to = |ui: &mut Ui, value: &mut String| {
                asset_field(
                    ui,
                    "to",
                    "New local folder",
                    value,
                    "Folder path",
                    TO_HELP,
                    true,
                )
            };
            let choose = if width >= 400. {
                ui.columns(2, |cols| {
                    from(&mut cols[0], &mut row.from);
                    to(&mut cols[1], &mut row.to)
                })
            } else {
                from(ui, &mut row.from);
                to(ui, &mut row.to)
            };
            (choose, remove)
        })
        .inner
}

fn asset_field(
    ui: &mut Ui,
    id: &'static str,
    title: &'static str,
    value: &mut String,
    placeholder: &'static str,
    hint: &'static str,
    browse: bool,
) -> bool {
    label(ui, title, 11.5, SUB);
    ui.horizontal(|ui| {
        let reserve = if browse {
            ui.fonts(|fonts| {
                fonts
                    .layout_no_wrap("Browse".into(), FontId::proportional(13.), INK)
                    .size()
                    .x
            }) + 21.
                + 2. * ui.spacing().button_padding.x
                + ui.spacing().item_spacing.x
                + 2.
        } else {
            0.
        };
        let outer_width = (ui.available_width() - reserve).max(32.);
        let response = input_fields::text_field(ui,
            TextEdit::singleline(value)
                .id_salt(id)
                .hint_text(placeholder)
                .desired_width(outer_width - 16.),
        );
        if value.is_empty() {
            response.on_hover_text(hint);
        } else {
            response.on_hover_text(value.as_str());
        }
        browse
            && btn(ui, "Browse", Glyph::Folder, false)
                .on_hover_text(hint)
                .clicked()
    })
    .inner
}

fn sampler_label(mode: RenderSamplerMode) -> &'static str {
    match mode {
        RenderSamplerMode::Scene => "From scene",
        RenderSamplerMode::Bucket => "Bucket",
        RenderSamplerMode::Progressive => "Progressive",
    }
}

fn sampler_hint(mode: RenderSamplerMode) -> &'static str {
    match mode {
        RenderSamplerMode::Scene => "Keep the image sampler configured in the scene.",
        RenderSamplerMode::Bucket => {
            "Render the frame in tiles, completing each tile individually."
        }
        RenderSamplerMode::Progressive => "Refine the entire frame in successive passes.",
    }
}

fn denoiser_label(mode: RenderDenoiserMode) -> &'static str {
    match mode {
        RenderDenoiserMode::Scene => "From scene",
        RenderDenoiserMode::Off => "Off",
        RenderDenoiserMode::Vray => "V-Ray",
        RenderDenoiserMode::Nvidia => "NVIDIA AI",
        RenderDenoiserMode::Intel => "Intel OIDN",
    }
}

fn denoiser_hint(mode: RenderDenoiserMode) -> &'static str {
    match mode {
        RenderDenoiserMode::Scene => "Keep the denoiser configured in the exported scene.",
        RenderDenoiserMode::Off => "Turn off denoising for this render.",
        RenderDenoiserMode::Vray => "Use the V-Ray denoiser during this render.",
        RenderDenoiserMode::Nvidia => "Use the NVIDIA AI denoiser during this render.",
        RenderDenoiserMode::Intel => "Use the Intel Open Image Denoise engine during this render.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn optional_asset_remap_accepts_two_paths_clears_and_does_not_live_in_presets() {
        let ctx = Context::default();
        let mut app = App::new(&ctx);
        let old = r"C:\Previous assets\Textures";
        let new = r"D:\Shared work\Textures";
        assert!(app.render_options.asset_remap().unwrap().is_empty());
        app.render_options.asset_rows[0].from = old.to_owned();
        assert!(app.render_options.validate().is_err());
        assert!(
            app.render_options
                .set_asset_destination(0, PathBuf::from(new))
        );
        assert!(
            !app.render_options
                .set_asset_destination(0, PathBuf::from(new))
        );
        let expected = RenderAssetRemaps::parse([(old, new)]).unwrap();
        assert_eq!(app.render_options.asset_remap().unwrap(), expected);
        assert!(app.render_options.validate().is_ok());
        app.apply_render_preset(crate::presets::Preset {
            name: "Existing preset".into(),
            frame: 18,
            vfb: false,
            auto_output: false,
        });
        assert_eq!(app.render_options.asset_remap().unwrap(), expected);
        app.render_options.pick_asset_folder = Some(0);
        app.render_options.clear_asset_remap();
        assert!(app.render_options.asset_remap().unwrap().is_empty());
        assert_eq!(app.render_options.take_asset_folder_request(), None);
    }

    #[test]
    fn asset_disclosure_fields_actions_and_scope_note_fit_both_layouts() {
        for (screen, column) in [(vec2(660., 730.), 244.), (vec2(1100., 730.), 465.)] {
            let ctx = Context::default();
            let mut options = RenderOptions::default();
            options.asset_rows[0].from = "C:/Old assets/Textures".into();
            options.asset_rows[0].to = "D:/Moved assets/Textures".into();
            let mut t = 0.;
            let mut frame = |options: &mut RenderOptions, events| {
                t += 0.04;
                ctx.run(
                    RawInput {
                        time: Some(t),
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, screen)),
                        events,
                        ..Default::default()
                    },
                    |ctx| {
                        CentralPanel::default().show(ctx, |ui| {
                            let bounds = Rect::from_min_size(
                                ui.next_widget_position(),
                                vec2(column, ui.available_height()),
                            );
                            let mut layout = ui.new_child(
                                UiBuilder::new()
                                    .max_rect(bounds)
                                    .layout(Layout::top_down(Align::Min)),
                            );
                            layout.set_clip_rect(bounds.intersect(ui.clip_rect()));
                            options.asset_panel(&mut layout);
                        });
                    },
                )
            };
            let locate = |frame: &egui::FullOutput, title: &str| {
                frame
                    .shapes
                    .iter()
                    .find_map(|shape| {
                        if let Shape::Text(text) = &shape.shape
                            && text.galley.text().starts_with(title)
                            && shape.clip_rect.contains_rect(text.visual_bounding_rect())
                        {
                            let bounds = text.visual_bounding_rect();
                            assert!(
                                bounds.right() <= column + 8.,
                                "{title} crossed a {column}px column: {bounds:?}"
                            );
                            return Some(bounds.center());
                        }
                        None
                    })
                    .unwrap_or_else(|| panic!("missing or clipped {title} on {screen:?}"))
            };
            let click = |pos| {
                let press = |pressed| egui::Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                };
                vec![egui::Event::PointerMoved(pos), press(true), press(false)]
            };
            let collapsed = frame(&mut options, vec![]);
            let header = locate(&collapsed, "Asset folder remap");
            frame(&mut options, click(header));
            let mut open = frame(&mut options, vec![egui::Event::PointerGone]);
            for _ in 0..6 {
                open = frame(&mut options, vec![]);
            }
            for caption in [
                "Pair 1",
                "Original folder",
                "New local folder",
                "Remove",
                ASSET_SCOPE,
            ] {
                locate(&open, caption);
            }
            let browse = locate(&open, "Browse");
            frame(&mut options, click(browse));
            assert_eq!(options.take_asset_folder_request(), Some(0));
            assert_eq!(options.take_asset_folder_request(), None);
            for expected in 2..=MAX_ASSET_PAIRS {
                let ready = frame(&mut options, vec![]);
                let add = locate(&ready, "Add remap");
                frame(&mut options, click(add));
                assert_eq!(options.asset_rows.len(), expected);
            }
            let ready = frame(&mut options, vec![]);
            let add = locate(&ready, "Add remap");
            frame(&mut options, click(add));
            assert_eq!(options.asset_rows.len(), MAX_ASSET_PAIRS);
            let ready = frame(&mut options, vec![]);
            // The first pair's Remove button must remove only that pair.
            frame(&mut options, click(locate(&ready, "Remove")));
            assert_eq!(options.first_asset_row_id(), 1);
            assert_eq!(options.asset_rows.len(), 3);
            let ready = frame(&mut options, vec![]);
            let clear = locate(&ready, "Clear all");
            frame(&mut options, click(clear));
            assert!(options.asset_remap().unwrap().is_empty());
            assert_ne!(options.first_asset_row_id(), 0);
        }
    }

    #[test]
    fn removing_and_clearing_invalidate_old_pickers_without_reordering_survivors() {
        let mut options = RenderOptions::default();
        assert_eq!(options.first_asset_row_id(), 0);
        options.add_asset_row();
        options.add_asset_row();
        options.asset_rows[0].from = "C:/Paint".into();
        options.asset_rows[2].from = "C:/Sky".into();
        assert!(options.set_asset_destination(0, PathBuf::from("D:/Paint")));
        assert!(options.set_asset_destination(2, PathBuf::from("D:/Sky")));
        options.pick_asset_folder = Some(1);
        assert_eq!(options.take_asset_folder_request(), Some(1));
        options.remove_asset_row(1);
        options.add_asset_row();
        assert!(!options.set_asset_destination(1, PathBuf::from("D:/Late")));
        assert_eq!(
            options
                .asset_rows
                .iter()
                .map(|row| row.id)
                .collect::<Vec<_>>(),
            [0, 2, 3]
        );
        assert_eq!(
            options.asset_remap().unwrap(),
            RenderAssetRemaps::parse([("C:/Paint", "D:/Paint"), ("C:/Sky", "D:/Sky")]).unwrap()
        );
        options.clear_asset_remap();
        assert_eq!(options.first_asset_row_id(), 4);
        assert!(!options.set_asset_destination(0, PathBuf::from("D:/Late")));
        options.remove_asset_row(4);
        assert_eq!(options.first_asset_row_id(), 5);
        assert!(options.asset_remap().unwrap().is_empty());
    }

    #[test]
    fn non_cpu_engines_ignore_the_sampler_without_forgetting_the_cpu_choice() {
        let mut options = RenderOptions::default();
        assert_eq!(options.overrides().sampler, RenderSamplerMode::Scene);
        options.cpu_sampler = RenderSamplerMode::Progressive;
        for engine in [
            RenderEngine::Scene,
            RenderEngine::CpuRt,
            RenderEngine::Cuda,
            RenderEngine::Rtx,
        ] {
            options.engine = engine;
            let sent = options.overrides();
            assert_eq!(sent.engine, engine);
            assert_eq!(sent.sampler, RenderSamplerMode::Scene);
        }
        options.engine = RenderEngine::Cpu;
        assert_eq!(options.overrides().sampler, RenderSamplerMode::Progressive);
    }

    #[test]
    fn old_preset_only_applies_its_existing_fields() {
        let ctx = Context::default();
        let mut app = App::new(&ctx);
        app.render_options.engine = RenderEngine::Cpu;
        app.render_options.cpu_sampler = RenderSamplerMode::Bucket;
        app.render_options.cpu_denoiser = RenderDenoiserMode::Nvidia;
        app.apply_render_preset(crate::presets::Preset {
            name: "Existing preset".into(),
            frame: 57,
            vfb: false,
            auto_output: true,
        });
        assert_eq!(app.render_frame, 57);
        assert_eq!(app.render_options.overrides().engine, RenderEngine::Cpu);
        assert_eq!(
            app.render_options.overrides().denoiser,
            RenderDenoiserMode::Nvidia
        );
        assert_eq!(
            app.render_options.overrides().sampler,
            RenderSamplerMode::Bucket
        );
    }

    #[test]
    fn denoiser_choices_fit_and_only_apply_to_explicit_cpu() {
        let modes = [
            ("From scene", RenderDenoiserMode::Scene),
            ("Off", RenderDenoiserMode::Off),
            ("V-Ray", RenderDenoiserMode::Vray),
            ("NVIDIA AI", RenderDenoiserMode::Nvidia),
            ("Intel OIDN", RenderDenoiserMode::Intel),
        ];
        for (screen, column_width) in [(vec2(660., 470.), 568.), (vec2(1100., 730.), 400.)] {
            let ctx = Context::default();
            let mut options = RenderOptions::default();
            let mut time = 1.;
            let mut paint = |options: &mut RenderOptions, events: Vec<egui::Event>| {
                time += 0.05;
                ctx.run(
                    RawInput {
                        time: Some(time),
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, screen)),
                        events,
                        ..Default::default()
                    },
                    |ctx| {
                        CentralPanel::default().show(ctx, |ui| {
                            ui.set_width(column_width);
                            options.denoiser_picker(ui);
                        });
                    },
                )
            };
            let find = |frame: &egui::FullOutput, expected: &str| {
                frame
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        Shape::Text(text)
                            if text.galley.text() == expected
                                && shape.clip_rect.contains_rect(text.visual_bounding_rect()) =>
                        {
                            Some(text.visual_bounding_rect())
                        }
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("missing or clipped {expected} at {screen:?}"))
            };
            let click = |pos| {
                let button = |pressed| egui::Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                };
                vec![egui::Event::PointerMoved(pos), button(true), button(false)]
            };
            let from_scene = paint(&mut options, vec![]);
            find(&from_scene, DENOISER_SCOPE);
            paint(&mut options, click(find(&from_scene, "Off").center()));
            assert_eq!(options.overrides().denoiser, RenderDenoiserMode::Scene);
            options.engine = RenderEngine::Cpu;
            for (title, mode) in modes {
                let ready = paint(&mut options, vec![]);
                find(&ready, "In-render denoiser");
                find(&ready, DENOISER_OUTPUT);
                let choice = find(&ready, title);
                assert!(
                    choice.right() < column_width,
                    "{title}, {choice:?}, column {column_width} at {screen:?}"
                );
                paint(&mut options, click(choice.center()));
                assert_eq!(options.overrides().denoiser, mode);
            }
            for engine in [
                RenderEngine::Scene,
                RenderEngine::CpuRt,
                RenderEngine::Cuda,
                RenderEngine::Rtx,
            ] {
                options.engine = engine;
                assert_eq!(options.overrides().denoiser, RenderDenoiserMode::Scene);
            }
            options.engine = RenderEngine::Cpu;
            assert_eq!(options.overrides().denoiser, RenderDenoiserMode::Intel);
        }
    }

    #[test]
    fn sampler_controls_fit_at_minimum_size_and_in_the_normal_settings_column() {
        for (screen, column_width) in [(vec2(660., 470.), 568.), (vec2(1100., 730.), 465.)] {
            let ctx = Context::default();
            let mut options = RenderOptions {
                engine: RenderEngine::Cpu,
                ..Default::default()
            };
            let draw = |ctx: &Context, options: &mut RenderOptions| {
                CentralPanel::default().show(ctx, |ui| {
                    ui.set_width(column_width);
                    options.sampler_picker(ui);
                });
            };
            let raw = |time, events| RawInput {
                time: Some(time),
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, screen)),
                events,
                ..Default::default()
            };
            let frame = ctx.run(raw(1., vec![]), |ctx| draw(ctx, &mut options));
            let find = |frame: &egui::FullOutput, expected: &str| {
                frame
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        Shape::Text(text)
                            if text.galley.text() == expected
                                && shape.clip_rect.contains_rect(text.visual_bounding_rect()) =>
                        {
                            Some(text.visual_bounding_rect())
                        }
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("missing or clipped {expected} at {screen:?}"))
            };
            let row = find(&frame, "Image sampler");
            for expected in ["From scene", "Bucket", "Progressive"] {
                let rect = find(&frame, expected);
                assert!(
                    (rect.center().y - row.center().y).abs() < 8.,
                    "sampler control {expected} wrapped at {screen:?}"
                );
                assert!(rect.right() < column_width);
            }
            let p = find(&frame, "Bucket").center();
            let click = || {
                let event = |pressed| egui::Event::PointerButton {
                    pos: p,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                };
                vec![egui::Event::PointerMoved(p), event(true), event(false)]
            };
            let _ = ctx.run(raw(1.08, click()), |ctx| draw(ctx, &mut options));
            assert_eq!(options.overrides().sampler, RenderSamplerMode::Bucket);
            options.engine = RenderEngine::Rtx;
            let rtx = ctx.run(raw(2., vec![egui::Event::PointerGone]), |ctx| {
                draw(ctx, &mut options)
            });
            find(
                &rtx,
                "The GPU engine manages sampling. RayKit leaves it unchanged.",
            );
            let _ = ctx.run(raw(2.1, click()), |ctx| draw(ctx, &mut options));
            assert_eq!(options.overrides().sampler, RenderSamplerMode::Scene);
            assert_eq!(options.cpu_sampler, RenderSamplerMode::Bucket);
        }
    }
}

//! Shared Single/Batch workspace for tiled OpenEXR conversion.
use super::*;
use super::export_controls::{export_action, file_row, option_row, secondary_action};
use crate::{tiled_export::{ColorTreatment, Precision}, vrimg_export::Compression};

const CARD_HEIGHT: f32 = 246.;
const TILES: [(Option<u32>, &str); 8] = [
    (None, "Automatic"),
    (Some(16), "16 × 16"), (Some(32), "32 × 32"), (Some(64), "64 × 64"),
    (Some(128), "128 × 128"), (Some(256), "256 × 256"),
    (Some(512), "512 × 512"), (Some(1024), "1024 × 1024"),
];

pub(super) fn supported_input(path: &Path) -> bool {
    path.extension().is_some_and(|ext|
        Tool::Tiled.input_extensions().iter().any(|fmt| ext.eq_ignore_ascii_case(fmt)))
}

impl App {
    pub(super) fn tiled_workbench(&mut self, ui: &mut Ui) {
        let width = ui.available_width().min(1056.);
        let inset = (ui.available_width() - width) * 0.5;
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.;
            ui.add_space(inset);
            ui.allocate_ui_with_layout(vec2(width, 0.), Layout::top_down(Align::Min), |ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing.x = 9.;
                self.utility_workbench_title(ui, "tiled", "Tiled OpenEXR");
                if self.page != Page::Flow(Tool::Tiled) { return; }
                let other_dialog = self.core_picker_busy() || self.render_productivity.is_exporting()
                    || self.server.is_exporting() || self.gi_maps.picking();
                let single = Path::new(self.forms[idx(Tool::Tiled)].source.trim());
                let batch_mode = self.texture_batch.choose_mode(ui, single, other_dialog);
                ui.add_space(7.);
                if width >= 780. {
                    let gap = 16.;
                    let col = (width - gap) * 0.5;
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        ui.allocate_ui_with_layout(vec2(col, 0.), Layout::top_down(Align::Min), |ui| {
                            ui.set_width(col);
                            self.tiled_files(ui, batch_mode, other_dialog);
                        });
                        ui.allocate_ui_with_layout(vec2(col, 0.), Layout::top_down(Align::Min), |ui| {
                            ui.set_width(col);
                            self.tiled_encoding_card(ui);
                        });
                    });
                } else {
                    self.tiled_files(ui, batch_mode, other_dialog);
                    ui.add_space(8.);
                    self.tiled_encoding_card(ui);
                }
                ui.add_space(7.);
                self.tiled_export_bar(ui, batch_mode, other_dialog);
                motion::reveal(ui, "batch-queue", batch_mode && self.page == Page::Flow(Tool::Tiled), |ui| {
                    ui.add_space(7.);
                    self.texture_batch.queue(ui, other_dialog);
                });
            });
        });
    }

    fn tiled_files(&mut self, ui: &mut Ui, batch: bool, other_dialog: bool) {
        let tool = Tool::Tiled;
        let i = idx(tool);
        frame(SIDE, 16).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.set_min_height(CARD_HEIGHT);
            with_glyph(ui, Glyph::Folder, "Files", 17., INK);
            ui.add_space(7.);
            let enabled = !other_dialog && !self.texture_batch.picking() && !self.texture_batch.busy();
            with_glyph(ui, Glyph::Source, "Source", 12., SUB);
            let mut source = if batch { self.texture_batch.source_summary() } else { self.forms[i].source.clone() };
            let hint = if batch { "Choose or drop images…" } else { "Choose or drop an image…" };
            if file_row(ui, "tiled-source", &mut source, hint, !batch, enabled, Glyph::Folder) {
                if batch { self.texture_batch.pick(ui.ctx(), true); } else { self.pick(ui.ctx(), Pick::Source(tool)); }
            }
            if !batch && self.forms[i].source != source { self.set_source(tool, source); }

            ui.add_space(7.);
            with_glyph(ui, Glyph::Save, "Output", 12., SUB);
            let mut output = if batch { self.texture_batch.output_summary() } else { self.forms[i].out.clone() };
            let hint = if batch { "Choose an output folder…" } else { "Choose an .exr output…" };
            if file_row(ui, "tiled-output", &mut output, hint, !batch, enabled, if batch { Glyph::Folder } else { Glyph::Save }) {
                if batch { self.texture_batch.pick(ui.ctx(), false); } else { self.pick(ui.ctx(), Pick::Output(tool)); }
            }
            if batch {
                label(ui, "Each image keeps its name with an .exr extension.", 11.5, QUIET);
            } else {
                if self.forms[i].out != output {
                    self.forms[i].out = output;
                    self.forms[i].auto_name = false;
                }
                if render_controls::check(ui, &mut self.forms[i].auto_name, "Name from source").changed()
                    && self.forms[i].auto_name
                {
                    self.forms[i].out = suggested(tool, &self.forms[i].source);
                }
            }
        });
    }

    fn tiled_encoding_card(&mut self, ui: &mut Ui) {
        frame(SIDE, 16).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.set_min_height(CARD_HEIGHT);
            with_glyph(ui, Glyph::Tune, "Texture encoding", 17., INK);
            ui.add_space(5.);
            let compression = Compression::CHOICES.map(|v| (v, v.label()));
            let precision = Precision::CHOICES.map(|v| (v, v.label()));
            let color = ColorTreatment::CHOICES.map(|v| (v, v.label()));
            let i = idx(Tool::Tiled);
            ui.add_enabled_ui(!self.texture_batch.busy(), |ui| {
                option_row(ui, "Tile size", "tiled-size", &mut self.forms[i].tile, &TILES);
                option_row(ui, "Compression", "tiled-compression", &mut self.tiled_encoding.compression, &compression);
                option_row(ui, "Precision", "tiled-precision", &mut self.tiled_encoding.precision, &precision);
                option_row(ui, "Color treatment", "tiled-color", &mut self.tiled_encoding.color, &color);
            });
            ui.add_space(4.);
            ui.add(Label::new(RichText::new(self.tiled_encoding.color.description()).size(11.5).color(QUIET)).wrap());
        });
    }

    fn tiled_export_bar(&mut self, ui: &mut Ui, batch: bool, other_dialog: bool) {
        let i = idx(Tool::Tiled);
        let source = if batch { self.texture_batch.first_input().map(Path::to_owned) }
            else { Some(PathBuf::from(self.forms[i].source.trim())) };
        let can_preview = source.as_deref().is_some_and(supported_input);
        let converter = self.tools[i].clone();
        let running = self.texture_batch.busy();
        let reason = if batch {
            self.texture_batch.blocked(converter.is_some(), self.jobs.iter().any(|r| r.t == Tool::Tiled && r.job.is_some()), other_dialog)
        } else if converter.is_none() {
            Some("Choose a V-Ray installation with the texture converter.")
        } else if !can_preview || self.forms[i].out.trim().is_empty() {
            Some("Choose a source image and a new output filename.")
        } else if other_dialog || self.texture_batch.picking() {
            Some("Finish choosing a file.")
        } else { None };
        let mut convert = false;
        let mut preview = false;
        let mut settings = false;
        frame(SIDE, 16).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            let actions = |ui: &mut Ui| {
                ui.spacing_mut().item_spacing = vec2(12., 8.);
                if running {
                    use render_controls::ActionState::{Running, Stopping};
                    let (caption, state) = if self.texture_batch.stopping() { ("Cancelling…", Stopping) }
                        else { ("Cancel batch", Running) };
                    if render_controls::action(ui, caption, state).clicked() { self.texture_batch.cancel(); }
                } else {
                    convert = export_action(ui, "Convert", reason.is_none()).clicked();
                }
                preview = secondary_action(ui, "Preview image", Glyph::Inspect, 143.,
                    can_preview && !running && !other_dialog && !self.texture_batch.picking())
                    .on_hover_text(if batch { "Preview the first image in the queue without converting." }
                        else { "Open the source in Viewer without converting." }).clicked();
                if converter.is_none() {
                    settings = secondary_action(ui, "V-Ray installations", Glyph::Chain, 172., true).clicked();
                }
            };
            if ui.available_width() >= if converter.is_some() { 345. } else { 529. } {
                ui.horizontal(actions);
            } else {
                ui.vertical(actions);
            }
            let hint = if running { "Converting queued textures. See progress below." }
                else { reason.unwrap_or("Creates tiled EXRs with mip levels. Original files stay unchanged.") };
            ui.add(Label::new(RichText::new(hint).size(11.5).color(SUB)).wrap());
        });
        if convert {
            if batch {
                if let Some(exe) = converter.as_deref() {
                    self.texture_batch.start(exe, &Options {
                        tile_size: self.forms[i].tile,
                        tiled_encoding: self.tiled_encoding,
                        ..Options::default()
                    });
                }
            } else { self.submit(ui.ctx(), Tool::Tiled); }
        }
        if preview && let Some(source) = source { self.load_viewer(ui.ctx(), Slot::Source, source); }
        if settings { self.change(ui.ctx(), Page::Settings); }
    }
}

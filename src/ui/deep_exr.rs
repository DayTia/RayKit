//! A depth-preserving export workspace, independent of the flat image viewer.
use super::*;
use super::export_controls::{export_action, file_row, option_row, secondary_action};
use crate::deep_exr::Compression;

const CARD_BODY: f32 = 214.;
const CODECS: [(Compression, &str); 3] = [
    (Compression::Zips, "ZIPS"),
    (Compression::Rle, "RLE"),
    (Compression::Uncompressed, "Uncompressed"),
];

impl App {
    pub(super) fn deep_exr(&mut self, ui: &mut Ui) {
        let width = ui.available_width().min(1056.);
        let left_inset = (ui.available_width() - width) * 0.5;
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.;
            ui.add_space(left_inset);
            ui.allocate_ui_with_layout(vec2(width, 0.), Layout::top_down(Align::Min), |ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing.x = 9.;
                self.utility_workbench_title(ui, "deep", "Deep EXR");
                if self.page != Page::Flow(Tool::Deep) { return; }
                let compact = ui.ctx().screen_rect().height() < 545.;
                let body = CARD_BODY;
                if width >= 600. {
                    let gap = 16.;
                    let column = (width - gap) * 0.5;
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        ui.allocate_ui_with_layout(vec2(column, 0.), Layout::top_down(Align::Min), |ui| {
                            ui.set_width(column);
                            self.deep_files(ui, body);
                        });
                        ui.allocate_ui_with_layout(vec2(column, 0.), Layout::top_down(Align::Min), |ui| {
                            ui.set_width(column);
                            self.deep_encoding(ui, body);
                        });
                    });
                } else {
                    self.deep_files(ui, body);
                    ui.add_space(7.);
                    self.deep_encoding(ui, body);
                }
                ui.add_space(if compact { 2. } else { 7. });
                self.deep_export_actions(ui);
            });
        });
    }

    fn deep_files(&mut self, ui: &mut Ui, body: f32) {
        let tool = Tool::Deep;
        let i = idx(tool);
        let ready = !self.core_picker_busy();
        frame(SIDE, 16).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.set_min_height(body);
            ui.spacing_mut().item_spacing = vec2(9., 3.);
            with_glyph(ui, Glyph::Folder, "Files", 17., INK);
            ui.add_space(5.);
            with_glyph(ui, Glyph::Source, "Source", 12., SUB);
            let mut source = self.forms[i].source.clone();
            if file_row(ui, "deep-source", &mut source, "Choose or drop a .vrst…", true, ready, Glyph::Folder) {
                self.pick(ui.ctx(), Pick::Source(tool));
            }
            if source != self.forms[i].source {
                self.set_source(tool, source);
            }
            ui.add_space(4.);
            with_glyph(ui, Glyph::Save, "Output", 12., SUB);
            let mut output = self.forms[i].out.clone();
            if file_row(ui, "deep-output", &mut output, "Choose an .exr file…", true, ready, Glyph::Save) {
                self.pick(ui.ctx(), Pick::Output(tool));
            }
            if output != self.forms[i].out {
                self.forms[i].out = output;
                self.forms[i].auto_name = false;
            }
            if render_controls::check(ui, &mut self.forms[i].auto_name, "Name from source")
                .on_hover_text("Suggest the source name with _deep.exr.")
                .changed() && self.forms[i].auto_name
            {
                self.forms[i].out = suggested(tool, &self.forms[i].source);
            }
        });
    }

    fn deep_encoding(&mut self, ui: &mut Ui, body: f32) {
        frame(SIDE, 16).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.set_min_height(body);
            ui.spacing_mut().item_spacing = vec2(9., 3.);
            with_glyph(ui, Glyph::Tune, "Deep EXR options", 17., INK);
            ui.add_space(5.);
            option_row(ui, "Compression", "deep-compression", &mut self.deep_compression, &CODECS);
            ui.add_space(4.);
            ui.add(Label::new(RichText::new(compression_help(self.deep_compression)).size(11.5).color(SUB)).wrap());
            ui.add_space(8.);
            ui.separator();
            ui.add_space(6.);
            with_glyph(ui, Glyph::Info, "Deep samples preserved", 12., INK);
            ui.add(Label::new(RichText::new("The result stays a deep scanline EXR. Open it in a deep-compositing app.").size(11.5).color(QUIET)).wrap());
        });
    }

    fn deep_export_actions(&mut self, ui: &mut Ui) {
        let i = idx(Tool::Deep);
        let found = self.tools[i].is_some();
        let checking = self.scan.is_some();
        let ready = found && !self.core_picker_busy() && has_extension(&self.forms[i].source, "vrst")
            && has_extension(&self.forms[i].out, "exr");
        let mut convert = false;
        let mut settings = false;
        let compact = ui.ctx().screen_rect().height() < 545.;
        frame(SIDE, if compact { 9 } else { 16 }).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            let actions = |ui: &mut Ui| {
                ui.spacing_mut().item_spacing.x = 12.;
                convert = export_action(ui, "Convert to Deep EXR", ready).clicked();
                if !found && !checking {
                    settings = secondary_action(ui, "V-Ray installations", Glyph::Chain, 172., true).clicked();
                }
            };
            if ui.available_width() >= 374. || found || checking { ui.horizontal(actions); }
            else { ui.vertical(actions); }
            let hint = if !found && checking {
                "Looking for the V-Ray converter…"
            } else if !found {
                "Choose a V-Ray installation that includes the legacy VRST converter."
            } else if !self.forms[i].source.trim().is_empty() && !has_extension(&self.forms[i].source, "vrst") {
                "Use a V-Ray .vrst source file."
            } else if !self.forms[i].out.trim().is_empty() && !has_extension(&self.forms[i].out, "exr") {
                "The new output filename must end in .exr."
            } else if ready {
                "The source stays unchanged."
            } else {
                "Choose a VRST source and a new EXR filename."
            };
            ui.add(Label::new(RichText::new(hint).size(11.5).color(SUB)).wrap());
        });
        if convert { self.submit(ui.ctx(), Tool::Deep); }
        if settings { self.change(ui.ctx(), Page::Settings); }
    }
}

fn has_extension(path: &str, expected: &str) -> bool {
    Path::new(path.trim())
        .extension()
        .and_then(|value| value.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case(expected))
}

fn compression_help(compression: Compression) -> &'static str {
    match compression {
        Compression::Zips => "ZIP per scanline. Lossless and recommended for most files.",
        Compression::Rle => "Run-length encoding. Lossless and best for repeated values.",
        Compression::Uncompressed => "No compression. Lossless and creates larger files.",
    }
}

/// Three offset planes with a sample on each, in the existing RayKit icon palette.
pub(super) fn icon(ui: &Ui, rect: Rect) {
    let s = rect.size().min_elem();
    let c = rect.center();
    let p = ui.painter();
    let pt = |x, y| c + Vec2::new(x * s, y * s);
    for (i, (y, fill, edge)) in [
        (
            -0.16,
            Color32::from_rgb(25, 48, 69),
            Color32::from_rgb(65, 107, 139),
        ),
        (
            0.,
            Color32::from_rgb(32, 66, 94),
            Color32::from_rgb(76, 146, 186),
        ),
        (0.16, Color32::from_rgb(38, 87, 116), ACCENT),
    ]
    .into_iter()
    .enumerate()
    {
        let plane = vec![
            pt(-0.34, y - 0.05),
            pt(0.11, y - 0.22),
            pt(0.34, y + 0.05),
            pt(-0.11, y + 0.22),
        ];
        p.add(egui::Shape::convex_polygon(
            plane,
            fill,
            Stroke::new((s / 28.).max(1.), edge),
        ));
        let x = (i as f32 - 1.) * 0.13;
        p.circle_filled(pt(x, y), (s * 0.036).max(0.9), ACCENT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deep_input_and_output_extensions_are_distinct_and_case_insensitive() {
        assert!(has_extension(" /shot/render.VRST ", "vrst"));
        assert!(has_extension("/shot/render.EXR", "exr"));
        assert!(!has_extension("/shot/render.vrimg", "vrst"));
        assert!(!has_extension("/shot/render", "exr"));
    }
}

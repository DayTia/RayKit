//! Export-first workspace for single-file VRIMG conversion.
use super::*;
use crate::vrimg_export::Compression;

const CARD_BODY: f32 = 204.;
const FILE_BUTTON: f32 = 104.;

fn vrimg_compression_choices(ui: &mut Ui, current: &mut Compression) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(7., 6.);
        let indicator = motion::Indicator::new(ui, "vrimg-compression", ui.next_widget_position());
        let selected = *current;
        for (index, option) in Compression::CHOICES.into_iter().enumerate() {
            let active = selected == option;
            let caption = option.label();
            let text = RichText::new(caption).size(12.5).color(if active { INK } else { SUB });
            let response = ui.add(Button::new(text).selected(active).wrap_mode(TextWrapMode::Extend)
                .min_size(vec2(41., 29.)).corner_radius(7).stroke(Stroke::NONE).fill(Color32::TRANSPARENT));
            if active { indicator.paint(ui, index, response.rect, 7, SEL); }
            response.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, ui.is_enabled(), active, caption));
            let hover = motion::blend(ui.ctx(), response.id.with("hover"), response.hovered(), 0.11);
            if hover > 0. { ui.painter().rect_filled(response.rect, 7, Color32::from_white_alpha((10. * hover) as u8)); }
            if response.has_focus() {
                ui.painter().rect_stroke(response.rect, 7, Stroke::new(1_f32, ACCENT), StrokeKind::Inside);
            }
            if response.on_hover_cursor(CursorIcon::PointingHand).clicked() { *current = option; }
        }
    });
}

fn secondary_action(ui: &mut Ui, caption: &str, icon: Glyph, width: f32, enabled: bool) -> Response {
    render_controls::action_sized(ui, caption, icon,
        if enabled { ACCENT } else { QUIET }, enabled, width, INSET)
}

impl App {
    pub(super) fn vrimg_workbench(&mut self, ui: &mut Ui) {
        let width = ui.available_width().min(1056.);
        let inset = (ui.available_width() - width) * 0.5;
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.;
            ui.add_space(inset);
            ui.allocate_ui_with_layout(vec2(width, 0.), Layout::top_down(Align::Min), |ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing.x = 9.;
                self.utility_workbench_title(ui, "vrimg", "VRIMG to OpenEXR");
                if self.page != Page::Flow(Tool::Vrimg) { return; }
                if width >= 790. {
                    let gap = 16.;
                    let column = (width - gap) * 0.5;
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        ui.allocate_ui_with_layout(vec2(column, 0.), Layout::top_down(Align::Min), |ui| {
                            ui.set_width(column);
                            self.vrimg_files(ui);
                        });
                        ui.allocate_ui_with_layout(vec2(column, 0.), Layout::top_down(Align::Min), |ui| {
                            ui.set_width(column);
                            self.vrimg_encoding(ui);
                        });
                    });
                } else {
                    self.vrimg_files(ui);
                    ui.add_space(8.);
                    self.vrimg_encoding(ui);
                }
                ui.add_space(7.);
                self.vrimg_channel_report(ui, idx(Tool::Vrimg));
                self.vrimg_export_bar(ui);
            });
        });
    }

    fn vrimg_files(&mut self, ui: &mut Ui) {
        let tool = Tool::Vrimg;
        let i = idx(tool);
        frame(SIDE, 16).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.set_min_height(CARD_BODY);
            with_glyph(ui, Glyph::Folder, "Files", 17., INK);
            ui.add_space(6.);
            with_glyph(ui, Glyph::Source, "Source VRIMG", 12., SUB);
            let mut source = self.forms[i].source.clone();
            let mut browse = false;
            path_field_with_button(ui, "vrimg-source", &mut source, "Choose or drop a .vrimg file…",
                "Browse", &mut browse, FILE_BUTTON);
            if self.forms[i].source != source {
                self.set_source(tool, source);
            }
            if browse {
                self.pick(ui.ctx(), Pick::Source(tool));
            }
            ui.add_space(6.);
            with_glyph(ui, Glyph::Save, "Output OpenEXR", 12., SUB);
            let old = self.forms[i].out.clone();
            let mut save = false;
            path_field_with_button(ui, "output", &mut self.forms[i].out, "Choose an .exr output…",
                "Save as", &mut save, FILE_BUTTON);
            if self.forms[i].out != old {
                self.forms[i].auto_name = false;
            }
            if save {
                self.pick(ui.ctx(), Pick::Output(tool));
            }
            if render_controls::check(ui, &mut self.forms[i].auto_name, "Name from source").changed()
                && self.forms[i].auto_name
            {
                self.forms[i].out = suggested(tool, &self.forms[i].source);
            }
        });
    }

    fn vrimg_encoding(&mut self, ui: &mut Ui) {
        frame(SIDE, 16).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.set_min_height(CARD_BODY);
            with_glyph(ui, Glyph::Tune, "OpenEXR options", 17., INK);
            ui.add_space(6.);
            label(ui, "Compression", 12., SUB);
            vrimg_compression_choices(ui, &mut self.vrimg_compression);
            render_controls::check(ui, &mut self.vrimg_half, "16-bit float")
                .on_hover_text("Smaller files at reduced precision. Off leaves precision to the converter.");
            ui.add_space(6.);
            ui.separator();
            ui.add_space(3.);
            with_glyph(ui, Glyph::Compare, "Render channels", 12., SUB);
            ui.horizontal_wrapped(|ui| {
                self.vrimg_inspect_button(ui, idx(Tool::Vrimg));
                // The long channel name stays in the report and tooltip, not in the card layout.
                let source = self.forms[idx(Tool::Vrimg)].source.trim();
                if let Some((_, pass)) = self.vrimg_pass.as_ref().filter(|(path, _)| path == source) {
                    ui.label(RichText::new("1 channel selected").size(12.).color(SUB)).on_hover_text(pass.text());
                } else {
                    label(ui, "All channels", 12., SUB);
                }
            });
        });
    }

    fn vrimg_export_bar(&mut self, ui: &mut Ui) {
        let tool = Tool::Vrimg;
        let i = idx(tool);
        let source = PathBuf::from(self.forms[i].source.trim());
        let has_converter = self.tools[i].is_some();
        let has_source = source.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("vrimg"));
        let has_output = !self.forms[i].out.trim().is_empty();
        let ready = has_converter && has_source && has_output;
        let mut convert = false;
        let mut preview = false;
        let mut settings = false;
        frame(SIDE, 16).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            let actions = |ui: &mut Ui| {
                ui.spacing_mut().item_spacing = vec2(12., 8.);
                convert = render_controls::action_sized(ui, "Convert to OpenEXR",
                    if ready { Glyph::Convert } else { Glyph::Lock },
                    if ready { Color32::from_rgb(163, 250, 204) } else { SUB },
                    ready, 192., render_controls::ACTION_FILL).clicked();
                preview = secondary_action(ui, "Preview image", Glyph::Inspect, 143., has_converter && has_source)
                    .on_hover_text("Open the original in Viewer. Does not export a file.").clicked();
                if !has_converter {
                    settings = secondary_action(ui, "V-Ray installations", Glyph::Chain, 170., true).clicked();
                }
            };
            let row_width = if has_converter { 347. } else { 529. };
            if ui.available_width() >= row_width {
                ui.horizontal(actions);
            } else {
                ui.vertical(actions);
            }
            let hint = if !has_converter {
                "Choose a V-Ray installation that includes the VRIMG converter."
            } else if !has_source || !has_output {
                "Choose a VRIMG and a new output filename."
            } else {
                "Exports a new file. The original VRIMG stays unchanged."
            };
            ui.add(Label::new(RichText::new(hint).size(11.5).color(SUB)).wrap());
        });
        if convert {
            self.submit(ui.ctx(), tool);
        }
        if preview {
            self.load_viewer(ui.ctx(), Slot::Source, source);
        }
        if settings {
            self.change(ui.ctx(), Page::Settings);
        }
    }
}

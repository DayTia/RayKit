//! Stateless scene defaults plus local, explicit export of the current render transcript.
use super::{
    input_fields,
    ACCENT, INK, INSET, QUIET, SIDE, SUB, SUCCESS, WARN, btn, frame, label, with_glyph,
};
use crate::{
    art::Glyph,
    presets::{Preset, Store},
};
use eframe::egui::*;
use super::transcript_export::TranscriptExport;
use std::{collections::VecDeque, path::PathBuf};

#[derive(Clone, Copy)]
pub(super) struct Defaults {
    pub(super) frame: u32,
    pub(super) auto_output: bool,
}

pub(super) struct Productivity {
    presets: Store,
    open: bool,
    name: String,
    selection: Option<String>,
    confirm_remove: Option<String>,
    preset_notice: Option<(String, bool)>,
    transcript_job: Option<u64>,
    filter: String,
    export: TranscriptExport,
}

impl Productivity {
    pub(super) fn new(path: Option<PathBuf>) -> Self {
        Self {
            presets: Store::load(path),
            open: false,
            name: String::new(),
            selection: None,
            confirm_remove: None,
            preset_notice: None,
            transcript_job: None,
            filter: String::new(),
            export: TranscriptExport::default(),
        }
    }
    pub(super) fn open_presets(&mut self) {
        self.open = true;
        self.preset_notice = None;
        self.confirm_remove = None;
    }
    pub(super) fn set_job(&mut self, id: Option<u64>) {
        if self.transcript_job != id {
            self.transcript_job = id;
            self.filter.clear();
            self.export.clear_notice();
        }
    }
    pub(super) fn is_exporting(&self) -> bool {
        self.export.is_busy()
    }
    pub(super) fn tick(&mut self) {
        self.export.tick();
    }
    pub(super) fn presets_modal(
        &mut self,
        ctx: &Context,
        choices: Defaults,
        can_apply: bool,
    ) -> Option<Preset> {
        let id = Id::new("render-presets-modal");
        let reveal = super::motion::visibility(ctx, id.with("visibility"), self.open, 0.15);
        if !self.open && reveal <= 0. { return None; }
        let mut applied = None;
        let width = (ctx.screen_rect().width() - 72.).clamp(265., 510.);
        let list_h = (ctx.screen_rect().height() - 310.).clamp(95., 280.);
        let response = Modal::new(id)
            .area(Modal::default_area(id).fade_in(false))
            .backdrop_color(Color32::from_black_alpha((100. * reveal).round() as u8))
            .frame(frame(SIDE.gamma_multiply(reveal), 17))
            .show(ctx, |ui| {
                if !self.open { ui.disable(); }
                ui.multiply_opacity(reveal);
                ui.set_width(width);
                ui.spacing_mut().item_spacing.y = 8.;
                ui.horizontal(|ui| {
                    super::with_glyph(ui, Glyph::Tune, "Render presets", 21., INK);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if btn(ui, "Done", Glyph::Check, false).clicked() {
                            self.open = false;
                        }
                    });
                });
                ui.add(Label::new(RichText::new(
                    "Reuse a frame number and filename mode. The scene, trust and V-Ray Frame Buffer never change here."
                ).size(12.).color(SUB)).wrap());
                if let Some(warning) = &self.presets.warning {
                    ui.add(Label::new(RichText::new(warning).color(WARN)).wrap());
                }
                let mut remove = None;
                frame(INSET, 10).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    if self.presets.entries.is_empty() {
                        super::with_glyph(ui, Glyph::Save, "No saved presets", 14., INK);
                        label(ui, "Give the current settings a name below.", 12., SUB);
                    } else {
                        ScrollArea::vertical().id_salt("saved-render-presets")
                            .max_height(list_h).auto_shrink([false, true]).show(ui, |ui| {
                                for (index, preset) in self.presets.entries.iter().enumerate() {
                                    ui.push_id(index, |ui| {
                                        let selected = self.selection.as_ref() == Some(&preset.name);
                                        let row_width = ui.available_width();
                                        ui.horizontal(|ui| {
                                            let name_width = (row_width - 164.).max(40.);
                                            let name = Button::new(RichText::new(&preset.name).size(13.).color(INK))
                                                .selected(selected).truncate();
                                            if ui.add_sized([name_width, 29.], name)
                                                .on_hover_text(&preset.name).clicked() {
                                                self.selection = Some(preset.name.clone());
                                                self.name.clone_from(&preset.name);
                                                self.confirm_remove = None;
                                            }
                                            ui.add_enabled_ui(can_apply, |ui| {
                                                if btn(ui, "Apply", Glyph::Check, false).clicked() {
                                                    applied = Some(preset.clone());
                                                }
                                            });
                                            if self.confirm_remove.as_ref() == Some(&preset.name) {
                                                if btn(ui, "Remove", Glyph::Trash, false)
                                                    .on_hover_text("Confirm removal of this preset").clicked() {
                                                    remove = Some(preset.name.clone());
                                                }
                                            } else if btn(ui, "Delete", Glyph::Trash, false).clicked() {
                                                self.confirm_remove = Some(preset.name.clone());
                                            }
                                        });
                                        label(ui, &format!("Frame {} · {} filename", preset.frame,
                                            if preset.auto_output { "automatic" } else { "manual" }), 11.5, SUB);
                                        if index + 1 < self.presets.entries.len() { ui.separator(); }
                                    });
                                }
                            });
                    }
                });
                if self.confirm_remove.is_some() {
                    ui.horizontal_wrapped(|ui| {
                        label(ui, "Confirm removal in the preset row.", 11.5, WARN);
                        if btn(ui, "Keep preset", Glyph::Check, false).clicked() {
                            self.confirm_remove = None;
                        }
                    });
                }
                ui.separator();
                label(ui, "Save current settings", 13., INK);
                let name = self.name.trim().to_lowercase();
                let updating = self.presets.entries.iter().any(|p| p.name.to_lowercase() == name);
                let saving = ui.horizontal(|ui| {
                    let field_width = (ui.available_width() - 141.).max(70.);
                    input_fields::text_field(ui, TextEdit::singleline(&mut self.name).id_salt("preset-name")
                        .hint_text("Preset name").desired_width(field_width).char_limit(48));
                    ui.add_enabled_ui(can_apply && !name.is_empty(), |ui| {
                        btn(ui, if updating { "Update preset" } else { "Save preset" }, Glyph::Save, true)
                    }).inner.clicked()
                }).inner;
                if saving {
                    let preset = Preset { name: self.name.trim().to_owned(), frame: choices.frame,
                        vfb: false, auto_output: choices.auto_output };
                    let name = preset.name.clone();
                    match self.presets.upsert(preset) {
                        Ok(()) => {
                            self.selection = Some(name);
                            self.confirm_remove = None;
                            self.preset_notice = Some(("Preset saved.".into(), false));
                        }
                        Err(error) => self.preset_notice = Some((error, true)),
                    }
                }
                if let Some(name) = remove {
                    match self.presets.remove(&name) {
                        Ok(()) => {
                            if self.selection.as_ref() == Some(&name) {
                                self.selection = None;
                                self.name.clear();
                            }
                            self.confirm_remove = None;
                            self.preset_notice = Some(("Preset removed.".into(), false));
                        }
                        Err(error) => self.preset_notice = Some((error, true)),
                    }
                }
                if let Some((message, error)) = &self.preset_notice {
                    ui.add(Label::new(RichText::new(message).color(if *error { WARN } else { SUCCESS })).wrap());
                }
            });
        if response.should_close() || applied.is_some() {
            self.open = false;
        }
        applied
    }
    pub(super) fn transcript(
        &mut self,
        ui: &mut Ui,
        job: u64,
        logs: &VecDeque<String>,
        dialog_busy: bool,
        has_result: bool,
    ) -> bool {
        self.set_job(Some(job));
        ui.horizontal(|ui| {
            with_glyph(ui, Glyph::Inspect, "Search", 12., SUB);
            let clear_text = ui.fonts(|f| {
                f.layout_no_wrap("Clear".into(), FontId::proportional(13.), INK)
                    .size()
                    .x
            });
            let clear_width = clear_text + 21. + ui.spacing().button_padding.x * 2.;
            let width =
                (ui.available_width() - clear_width - ui.spacing().item_spacing.x - 15.).max(40.);
            input_fields::text_field(ui,
                TextEdit::singleline(&mut self.filter)
                    .id_salt(("render-transcript-search", job))
                    .hint_text("Filter messages")
                    .desired_width(width)
                    .char_limit(160),
            );
            ui.add_enabled_ui(!self.filter.is_empty(), |ui| {
                if super::drawn_button(ui, "Clear", false, |ui, rect, color| {
                    super::glyph(ui, rect, "close", color)
                })
                .clicked()
                {
                    self.filter.clear();
                }
            });
        });
        let shown = filtered(logs, &self.filter);
        if !self.filter.trim().is_empty() {
            label(
                ui,
                &format!("Showing {} of {} lines", shown.len(), logs.len()),
                11.5,
                QUIET,
            );
        }
        let height = (ui.ctx().screen_rect().height() - 610.).clamp(100., 255.);
        frame(INSET, 9).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ScrollArea::vertical()
                .id_salt(("render-transcript-lines", job))
                .max_height(height)
                .min_scrolled_height(height)
                .auto_shrink([false, false])
                .stick_to_bottom(self.filter.trim().is_empty())
                .show(ui, |ui| {
                    if logs.is_empty() {
                        label(ui, "No V-Ray messages yet.", 12., QUIET);
                    } else if shown.is_empty() {
                        label(ui, "No messages match this search.", 12., QUIET);
                    } else {
                        for line in &shown {
                            ui.add(
                                Label::new(RichText::new(*line).size(11.8).color(SUB).monospace())
                                    .wrap(),
                            );
                        }
                    }
                });
        });
        let mut open_result = false;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.;
            if has_result {
                open_result = btn(ui, "Open result", Glyph::Inspect, true).clicked();
            }
            ui.add_enabled_ui(!shown.is_empty(), |ui| {
                if btn(ui, "Copy shown", Glyph::Log, false).clicked() {
                    ui.ctx().copy_text(shown.join("\n"));
                }
            });
            ui.add_enabled_ui(
                !shown.is_empty() && !dialog_busy && !self.is_exporting(),
                |ui| {
                    if btn(ui, "Export .txt…", Glyph::Save, false).clicked() {
                        self.export.start(ui.ctx(), "Export the shown render messages", "RayKit-render-log.txt", shown.join("\n"));
                    }
                },
            );
            if self.is_exporting() {
                ui.spinner();
            }
        });
        if let Some((message, is_error)) = self.export.notice() {
            ui.add(
                Label::new(
                    RichText::new(message)
                        .color(if is_error { WARN } else { ACCENT })
                        .size(11.5),
                )
                .wrap(),
            );
        }
        open_result
    }

}

fn filtered<'a>(lines: &'a VecDeque<String>, filter: &str) -> Vec<&'a str> {
    let needle = filter.trim().to_lowercase();
    lines
        .iter()
        .map(String::as_str)
        .filter(|line| needle.is_empty() || line.to_lowercase().contains(&needle))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn search_filters_case_insensitively_in_original_order() {
        let lines = VecDeque::from([
            "start V-Ray".into(),
            "Warn: mesh".into(),
            "finished".into(),
            "WARNING: assets".into(),
        ]);
        assert_eq!(
            filtered(&lines, " wArN "),
            ["Warn: mesh", "WARNING: assets"]
        );
        assert_eq!(filtered(&lines, "").len(), 4);
        assert!(filtered(&lines, "error").is_empty());
    }
    #[test]
    fn export_never_overwrites_and_only_creates_txt() {
        let root = std::env::temp_dir().join(format!(
            "raykit-log-fixture-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        let path = root.join("shown.txt");
        crate::core::publish_transcript(&path, "one\ntwo").unwrap();
        assert!(crate::core::publish_transcript(&path, "replacement").is_err());
        assert!(crate::core::publish_transcript(&root.join("different.exr"), "must not create").is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "one\ntwo\n");
        assert!(!root.join("different.exr").exists());
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
}

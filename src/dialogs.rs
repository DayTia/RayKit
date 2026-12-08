//! RayKit's in-app confirmations. No native MessageBox or second window.
use crate::art::{self, Glyph};
use eframe::egui::{
    self, Align, Color32, Context, Frame, Id, Layout, Margin, Modal, RichText, Stroke, Vec2,
};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ExitChoice {
    #[default]
    None,
    KeepWorking,
    StopAndClose,
}

/// Closing is the only destructive action here, and only when work is owned by
/// this process. Kept as a pure view so the UI can test the confirmation without
/// launching any vendor executable.
pub fn active_exit(ctx: &Context, shutting_down: bool, server_active: bool, open: bool, opacity: f32) -> ExitChoice {
    let dialog_frame = Frame::new()
        .fill(Color32::from_rgb(25, 32, 41).gamma_multiply(opacity))
        .inner_margin(Margin::same(21))
        .corner_radius(17)
        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(53, 66, 81).gamma_multiply(opacity)));
    let id = Id::new("raykit.confirm.active_exit");
    let choices = Modal::new(id)
        .area(Modal::default_area(id).fade_in(false))
        .backdrop_color(Color32::from_black_alpha((100. * opacity) as u8))
        .frame(dialog_frame)
        .show(ctx, |ui| {
            if !open { ui.disable(); }
            ui.multiply_opacity(opacity);
            ui.set_width((ctx.screen_rect().width() - 72.0).clamp(244.0, 435.0));
            let mut action = ExitChoice::None;
            let icon_fill = Color32::from_rgb(58, 44, 28);
            let warning = Color32::from_rgb(243, 178, 101);
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(45.0), egui::Sense::hover());
                ui.painter().rect_filled(rect, 11, icon_fill);
                art::glyph(ui, Glyph::Warning, rect.shrink(9.0), warning);
                ui.add_space(4.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(RichText::new("ACTIVE WORK").size(10.5).strong().color(warning));
                    ui.label(RichText::new(if shutting_down { "Finishing shutdown…" } else { "Close RayKit?" })
                        .size(22.0).color(Color32::from_rgb(231, 237, 242)));
                });
            });
            ui.add_space(12.0);
            ui.label(RichText::new(if shutting_down {
                "Waiting for active jobs or preview work to stop safely. Finished files will stay where you saved them."
            } else {
                "Active jobs and preview work will stop. Files from completed jobs will stay where you saved them."
            }).size(13.0).color(Color32::from_rgb(166, 181, 197)));
            if server_active {
                ui.add_space(5.0);
                ui.label(RichText::new("This RayKit-owned Render Server will also stop. Connected clients may lose their session.").size(13.0).color(warning));
            }
            ui.add_space(16.0);
            if shutting_down {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new("Stopping active work").size(12.0));
                });
            } else {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(egui::Button::new(RichText::new("Stop and close").strong().color(Color32::from_rgb(34, 23, 13)))
                        .min_size(egui::vec2(121.0, 34.0)).fill(warning).corner_radius(8).stroke(Stroke::NONE))
                        .on_hover_text("Stop active jobs and exit RayKit").clicked()
                    {
                        action = ExitChoice::StopAndClose;
                    }
                    if ui.add(egui::Button::new(RichText::new("Keep working").color(Color32::from_rgb(229, 236, 243)))
                        .min_size(egui::vec2(118.0, 34.0)).fill(Color32::from_rgb(39, 52, 66)).corner_radius(8).stroke(Stroke::NONE))
                        .on_hover_text("Dismiss this warning and keep the jobs running").clicked()
                    {
                        action = ExitChoice::KeepWorking;
                    }
                });
            }
            action
        });
    if open && !shutting_down && choices.should_close() {
        ExitChoice::KeepWorking
    } else {
        choices.inner
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_dialog_paints_without_a_vendor_process_at_both_viewport_sizes() {
        let ctx = Context::default();
        for [w, h] in [[660.0, 470.0], [1100.0, 730.0]] {
            let out = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(w, h),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    assert_eq!(active_exit(ctx, false, false, true, 1.), ExitChoice::None);
                },
            );
            assert!(!out.shapes.is_empty());
        }
    }
}

//! A flush footer for image navigation, shared by the docked and floating canvases.
use eframe::egui::{self, *};

const FOOTER: Color32 = Color32::from_rgb(17, 24, 32);
const KEY_HOVER: Color32 = Color32::from_rgb(42, 54, 67);
const DIVIDER: Color32 = Color32::from_rgb(49, 61, 75);
const INK: Color32 = Color32::from_rgb(231, 237, 242);
const MUTED: Color32 = Color32::from_rgb(166, 178, 193);
const ACCENT: Color32 = Color32::from_rgb(137, 213, 255);
const GESTURES: &str = "Scroll to zoom at the pointer. Drag with the middle or right button to pan. In a comparison, drag with the left button to move the split.";
const ACTUAL: &str = "Show each decoded preview pixel at one display pixel. A reduced preview isn’t the full-resolution source.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action { ZoomIn, ZoomOut, Fit, Actual }

pub(super) fn controls(ui: &mut Ui, percent: u32, can_zoom_in: bool, can_zoom_out: bool) -> Option<Action> {
    let mut action = None;
    let footer_width = ui.available_width();
    Frame::NONE.fill(FOOTER)
        .corner_radius(CornerRadius { nw: 0, ne: 0, sw: 10, se: 10 })
        .inner_margin(Margin::symmetric(9, 3))
        .show(ui, |ui| {
            let width = ui.available_width();
            ui.set_min_width((footer_width - 18.).max(1.));
            ui.spacing_mut().item_spacing.x = 0.;
            ui.horizontal_wrapped(|ui| {
                if key(ui, "−", "Zoom out", can_zoom_out, 34.) { action = Some(Action::ZoomOut); }
                let (r, response) = ui.allocate_exact_size(vec2(59., 29.), Sense::hover());
                let value = format!("{percent}%");
                ui.painter().text(r.center(), Align2::CENTER_CENTER, &value, FontId::monospace(12.5), ACCENT);
                response.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, format!("Preview zoom: {value}")));
                response.on_hover_text(GESTURES);
                if key(ui, "+", "Zoom in", can_zoom_in, 34.) { action = Some(Action::ZoomIn); }
                let (split, _) = ui.allocate_exact_size(vec2(14., 29.), Sense::hover());
                ui.painter().line_segment([split.center_top() + vec2(0., 6.), split.center_bottom() - vec2(0., 6.)], Stroke::new(1., DIVIDER));
                if key(ui, "Fit", "Fit the whole image and recenter it", true, 39.) { action = Some(Action::Fit); }
                if key(ui, "1:1", ACTUAL, true, 39.) { action = Some(Action::Actual); }
                if width >= 460. {
                    ui.add_space(10.);
                    ui.label(RichText::new("Scroll to zoom").size(11.5).color(MUTED)).on_hover_text(GESTURES);
                }
            });
        });
    action
}

fn key(ui: &mut Ui, caption: &str, hint: &str, enabled: bool, width: f32) -> bool {
    ui.add_enabled_ui(enabled, |ui| {
        let (r, response) = ui.allocate_exact_size(vec2(width, 29.), Sense::click());
        let p = ui.painter_at(r);
        if enabled && (response.hovered() || response.is_pointer_button_down_on()) {
            p.rect_filled(r.shrink(1.), 5, KEY_HOVER);
        }
        if response.has_focus() { p.rect_stroke(r.shrink(1.), 5, Stroke::new(1., ACCENT), StrokeKind::Inside); }
        let tone = if enabled { INK } else { MUTED.gamma_multiply(0.55) };
        if matches!(caption, "−" | "+") {
            let c = r.center();
            let stroke = Stroke::new(1.6, tone);
            p.line_segment([c - vec2(5., 0.), c + vec2(5., 0.)], stroke);
            if caption == "+" { p.line_segment([c - vec2(0., 5.), c + vec2(0., 5.)], stroke); }
        } else {
            p.text(r.center(), Align2::CENTER_CENTER, caption, FontId::proportional(12.5), tone);
        }
        response.widget_info(|| egui::WidgetInfo::labeled(WidgetType::Button, enabled, hint));
        response.on_hover_text(hint).on_disabled_hover_text(hint).clicked()
    }).inner
}

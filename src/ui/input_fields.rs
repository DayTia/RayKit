//! Shared text and numeric appearance, with native edit and focus behavior.
use super::*;

const HEIGHT: f32 = 32.;
const FIELD: Color32 = Color32::from_rgb(20, 26, 34);
const EDGE: Color32 = Color32::from_rgb(64, 76, 90);
const TRACK: Color32 = Color32::from_rgb(18, 23, 31);

/// A fixed-width number field with the native typing, arrow-key and drag behavior.
pub(super) fn number(ui: &mut Ui, value: DragValue<'_>) -> Response {
    number_sized(ui, 72., value)
}

pub(super) fn number_sized(ui: &mut Ui, width: f32, value: DragValue<'_>) -> Response {
    let size = vec2(width, HEIGHT);
    ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
        ui.set_width(size.x);
        ui.spacing_mut().interact_size = size;
        ui.spacing_mut().button_padding = vec2(7., 4.);
        field_style(ui);
        ui.add(value)
    }).inner
}

fn field_style(ui: &mut Ui) {
    let visuals = ui.visuals_mut();
    visuals.extreme_bg_color = FIELD;
    let widgets = &mut visuals.widgets;
    for (widget, stroke, fill) in [
        (&mut widgets.inactive, EDGE, FIELD),
        (&mut widgets.hovered, SUB, TRACK),
        (&mut widgets.active, ACCENT, TRACK),
        (&mut widgets.noninteractive, EDGE, INSET),
    ] {
        widget.corner_radius = 7.into();
        widget.expansion = 0.;
        widget.bg_stroke = Stroke::new(1., stroke);
        widget.bg_fill = fill;
        widget.weak_bg_fill = fill;
    }
}

pub(super) fn text_field(ui: &mut Ui, edit: TextEdit<'_>) -> Response {
    ui.scope(|ui| {
        field_style(ui);
        // A minimum field height does not change egui's top-aligned default.
        // Center the actual text and the placeholder within the same frame.
        ui.add(edit
            .min_size(vec2(0., HEIGHT))
            .margin(Margin::symmetric(8, 6))
            .vertical_align(Align::Center))
    }).inner
}

pub(crate) fn text_sized(ui: &mut Ui, width: f32, edit: TextEdit<'_>) -> Response {
    text_field(ui, edit.desired_width((width - 16.).max(1.)))
}

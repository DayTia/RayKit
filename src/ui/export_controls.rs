//! Shared styling for export controls.
use super::*;

const FILE_BUTTON: f32 = 104.;

pub(super) fn export_action(ui: &mut Ui, caption: &str, ready: bool) -> Response {
    render_controls::action_sized(ui, caption,
        if ready { Glyph::Convert } else { Glyph::Lock },
        if ready { Color32::from_rgb(163, 250, 204) } else { SUB },
        ready, 190., render_controls::ACTION_FILL)
}

pub(super) fn secondary_action(ui: &mut Ui, caption: &str, icon: Glyph, width: f32, enabled: bool) -> Response {
    render_controls::action_sized(ui, caption, icon,
        if enabled { ACCENT } else { QUIET }, enabled, width, INSET)
}

pub(super) fn file_row(ui: &mut Ui, field: &'static str, display: &mut String, hint: &str,
    editable: bool, enabled: bool, icon: Glyph) -> bool
{
    ui.horizontal(|ui| {
        // Reserve space for the control, not the filename. Both modes use identical geometry.
        let width = (ui.available_width() - FILE_BUTTON - ui.spacing().item_spacing.x - 17.).max(1.);
        input_fields::text_field(ui, TextEdit::singleline(display).id_salt(field)
            .desired_width(width).hint_text(hint).interactive(editable && enabled));
        secondary_action(ui, "Browse", icon, FILE_BUTTON, enabled).clicked()
    }).inner
}

pub(super) fn option_row<M: Copy + Eq>(ui: &mut Ui, title: &str, id: &'static str, value: &mut M, choices: &[(M, &str)]) {
    ui.horizontal(|ui| {
        let width = ui.available_width();
        let menu = (width * 0.56).min(240.);
        let caption = (width - menu - ui.spacing().item_spacing.x - 3.).max(1.);
        ui.allocate_ui_with_layout(vec2(caption, 30.), Layout::left_to_right(Align::Center), |ui| {
            ui.set_min_width(caption);
            ui.add(Label::new(RichText::new(title).size(12.5).color(SUB)).truncate())
                .on_hover_text(title);
        });
        option_menu(ui, title, id, value, choices, vec2(menu, 30.));
    });
}

pub(super) fn option_menu<M: Copy + Eq>(
    ui: &mut Ui, title: &str, id: &'static str, value: &mut M, choices: &[(M, &str)], size: Vec2,
) -> Response {
    let value_label = choices.iter().find_map(|(v, title)| (*v == *value).then_some(*title)).unwrap_or("");
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = size.y;
        if size.y >= 36. {
            ui.spacing_mut().button_padding.y = 10.;
        }
        let vs = ui.visuals_mut();
        vs.widgets.inactive.weak_bg_fill = INSET;
        vs.widgets.inactive.bg_stroke = Stroke::new(1., Color32::from_rgb(57, 70, 85));
        vs.widgets.hovered.weak_bg_fill = SEL;
        vs.widgets.inactive.corner_radius = CornerRadius::same(7);
        vs.widgets.hovered.corner_radius = CornerRadius::same(7);
        let menu = egui::ComboBox::from_id_salt(id).width(size.x).height(265.)
            .selected_text(RichText::new(value_label).size(13.).color(INK));
        let response = motion::combo(ui, menu, |ui| {
                for &(candidate, title) in choices {
                    ui.selectable_value(value, candidate, title);
                }
            });
        response.on_hover_text(title)
    }).inner
}

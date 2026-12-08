use super::*;

const TRACK: Color32 = Color32::from_rgb(18, 23, 31);
const SELECTED: Color32 = Color32::from_rgb(47, 58, 72);
const FIELD: Color32 = Color32::from_rgb(20, 26, 34);
const EDGE: Color32 = Color32::from_rgb(64, 76, 90);
pub(super) const ACTION_FILL: Color32 = Color32::from_rgb(56, 86, 111);
const MINT: Color32 = Color32::from_rgb(134, 223, 186);

#[derive(Clone, Copy)]
pub(super) enum ActionState {
    ReadyFrame,
    ReadyQueue,
    Unavailable,
    Running,
    Stopping,
}

impl ActionState {
    fn glyph(self) -> Glyph {
        match self {
            Self::ReadyFrame | Self::ReadyQueue => Glyph::Play,
            Self::Unavailable => Glyph::Lock,
            Self::Running => Glyph::Stop,
            Self::Stopping => Glyph::Refresh,
        }
    }

    fn icon_color(self) -> Color32 {
        match self {
            Self::ReadyFrame => Color32::from_rgb(163, 250, 204),
            Self::ReadyQueue => Color32::from_rgb(163, 228, 255),
            Self::Unavailable => Color32::from_rgb(201, 216, 229),
            Self::Running => Color32::from_rgb(255, 189, 187),
            Self::Stopping => Color32::from_rgb(255, 225, 151),
        }
    }

    fn enabled(self) -> bool {
        !matches!(self, Self::Unavailable | Self::Stopping)
    }
}

pub(super) const ACTION_WIDTH: f32 = 178.;
pub(super) const ACTION_HEIGHT: f32 = 36.;

pub(super) fn action(ui: &mut Ui, caption: &str, state: ActionState) -> Response {
    action_sized(ui, caption, state.glyph(), state.icon_color(), state.enabled(), ACTION_WIDTH, ACTION_FILL)
}

pub(super) fn action_sized(
    ui: &mut Ui,
    caption: &str,
    glyph: Glyph,
    accent: Color32,
    interactive: bool,
    target_width: f32,
    fill: Color32,
) -> Response {
    ui.add_enabled_ui(interactive, |ui| {
        let width = ui.available_width().clamp(1., target_width);
        let (rect, response) = ui.allocate_exact_size(vec2(width, ACTION_HEIGHT), Sense::click());
        let enabled = ui.is_enabled();
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, caption));
        let foreground = INK;
        let hover = super::motion::blend(ui.ctx(), response.id, response.hovered() && enabled, 0.12);
        let press = motion::blend(ui.ctx(), response.id.with("press"), response.is_pointer_button_down_on() && enabled, 0.065);
        let overlay = Color32::from_white_alpha((hover * 16.) as u8);
        let mut p = ui.painter_at(rect);
        // Disabled states still suppress input, but use the same button color.
        p.set_fade_to_color(None);
        p.rect_filled(rect, 10, fill);
        p.rect_filled(rect, 10, overlay);
        if press > 0. { p.rect_filled(rect, 10, Color32::from_black_alpha((24. * press) as u8)); }
        if response.has_focus() {
            p.rect_stroke(rect.shrink(2.), 8, Stroke::new(1.5, foreground), egui::StrokeKind::Inside);
        }
        let galley = p.layout_no_wrap(caption.to_owned(), FontId::proportional(14.), foreground);
        let left = rect.center().x - (galley.size().x + 22.) * 0.5;
        art::glyph_on(&p, glyph, Rect::from_center_size(pos2(left + 8., rect.center().y), Vec2::splat(16.)), accent);
        p.galley(pos2(left + 22., rect.center().y - galley.size().y * 0.5), galley, foreground);
        if enabled { response.on_hover_cursor(CursorIcon::PointingHand) } else { response }
    }).inner
}

pub(super) fn check(ui: &mut Ui, on: &mut bool, caption: &str) -> Response {
    boolean(ui, on, caption, false)
}

pub(super) fn switch(ui: &mut Ui, on: &mut bool, caption: &str) -> Response {
    boolean(ui, on, caption, true)
}

fn boolean(ui: &mut Ui, on: &mut bool, caption: &str, switch: bool) -> Response {
    let leading = if switch { 38. } else { 28. };
    let enabled = ui.is_enabled();
    let layout = egui::text::LayoutJob::simple(
        caption.to_owned(), FontId::proportional(13.), if enabled { INK } else { SUB },
        (ui.available_width() - leading).max(1.),
    );
    let galley = ui.painter().layout_job(layout);
    let (rect, mut response) = ui.allocate_exact_size(
        vec2(galley.size().x + leading, (galley.size().y + 4.).max(25.)),
        Sense::click(),
    );
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    response.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Checkbox, enabled, *on, caption));
    let box_rect = if switch {
        Rect::from_min_size(pos2(rect.left(), rect.center().y - 7.5), vec2(28., 15.))
    } else { Rect::from_center_size(pos2(rect.left() + 9., rect.center().y), Vec2::splat(17.)) };
    let rounding = if switch { 8 } else { 5 };
    let hover = super::motion::blend(ui.ctx(), response.id, response.hovered() && enabled, 0.12);
    let p = ui.painter();
    // State and accessibility update immediately; the paint follows smoothly.
    let amount = super::motion::blend(ui.ctx(), response.id.with("check-state"), *on, 0.16);
    let selected_fill = if enabled { MINT } else { SELECTED };
    let fill = mix(FIELD, selected_fill, amount);
    p.rect_filled(box_rect, rounding, fill);
    let idle_border = mix(EDGE, ACCENT, hover * 0.62);
    let border = if response.has_focus() { ACCENT } else {
        mix(idle_border, if enabled { MINT } else { EDGE }, amount)
    };
    p.rect_stroke(box_rect, rounding, Stroke::new(1_f32, border), egui::StrokeKind::Inside);
    if switch {
        let x = egui::lerp(box_rect.left() + 7.5..=box_rect.right() - 7.5, amount);
        p.circle_filled(pos2(x, box_rect.center().y), 4.5, mix(SUB, FIELD, amount));
    } else if amount > 0. {
        let [start, elbow, end] = super::motion::check_points(box_rect.center(), amount);
        let tint = if enabled { FIELD } else { SUB };
        let alpha = (amount * 3.).min(1.);
        let points = if amount <= 0.345 { vec![start, elbow] } else { vec![start, elbow, end] };
        p.add(egui::Shape::line(points, Stroke::new(1.6, tint.gamma_multiply(alpha))));
    }
    p.galley(
        pos2(rect.left() + leading - 3., rect.center().y - galley.size().y * 0.5),
        galley, INK,
    );
    if enabled { response.on_hover_cursor(CursorIcon::PointingHand) } else { response }
}

pub(crate) struct Choice<M> {
    pub value: M,
    pub label: &'static str,
    pub icon: Option<Glyph>,
    pub enabled: bool,
    pub hint: &'static str,
}

impl<M> Choice<M> {
    pub(crate) fn new(value: M, label: &'static str) -> Self {
        Self { value, label, icon: None, enabled: true, hint: "" }
    }
}

/// Shared segmented rail. On compact layouts the options stay inside the
/// same track and wrap as complete cells rather than truncating their labels.
pub(crate) fn choices<M: Copy + Eq>(
    ui: &mut Ui,
    id: &'static str,
    current: M,
    choices: &[Choice<M>],
    equal_width: Option<f32>,
) -> Option<M> {
    if choices.is_empty() { return None; }
    let max_width = ui.available_width().max(12.);
    let equal_width = equal_width.map(|width| (width.min(max_width) - 6.) / choices.len() as f32);
    let mut cells = Vec::with_capacity(choices.len());
    let (mut x, mut y, mut row_height, mut width) = (3_f32, 3_f32, 28_f32, 0_f32);
    for (index, choice) in choices.iter().enumerate() {
        let font = FontId::proportional(12.5);
        let mut galley = ui.painter().layout_no_wrap(choice.label.to_owned(), font.clone(), INK);
        let full_width = galley.size().x + 16. + if choice.icon.is_some() { 19. } else { 0. };
        let cell_width = equal_width
            .map(|size| size - if index == choices.len() - 1 { 0. } else { 2. })
            .unwrap_or(full_width.max(38.))
            .clamp(1., max_width - 6.);
        if galley.size().x + 12. > cell_width {
            galley = ui.painter().layout(choice.label.to_owned(), font, INK, (cell_width - 12.).max(1.));
        }
        let cell_height = (galley.size().y + 8.).max(28.);
        if x > 3. && x + cell_width + 3. > max_width + 0.01 {
            x = 3.;
            y += row_height + 2.;
            row_height = 28.;
        }
        cells.push((vec2(x, y), vec2(cell_width, cell_height), galley));
        row_height = row_height.max(cell_height);
        width = width.max(x + cell_width + 3.);
        x += cell_width + 2.;
    }
    let (track, _) = ui.allocate_exact_size(vec2(width, y + row_height + 3.), Sense::hover());
    ui.painter().rect_filled(track, 9, TRACK);
    let indicator = motion::Indicator::new(ui, id, track.min);
    let mut changed = None;
    for (index, (choice, (offset, size, galley))) in choices.iter().zip(cells).enumerate() {
        let selected = current == choice.value;
        let rect = Rect::from_min_size(track.min + offset, size);
        let enabled = ui.is_enabled() && choice.enabled;
        let response = ui.interact(
            rect, ui.id().with(("segmented-choice", id, index)),
            if enabled { Sense::click() } else { Sense::hover() },
        );
        response.widget_info(|| egui::WidgetInfo::selected(
            egui::WidgetType::SelectableLabel, enabled, selected, choice.label,
        ));
        if enabled && response.clicked() {
            changed = Some(choice.value);
            ui.ctx().request_repaint();
        }
        let hover = super::motion::blend(ui.ctx(), response.id, response.hovered() && enabled, 0.12);
        let p = ui.painter_at(rect);
        if selected {
            let fill = if enabled { SELECTED } else { Color32::from_rgb(33, 40, 51) };
            indicator.paint(ui, index, rect, 7, fill);
        } else if hover > 0. {
            p.rect_filled(rect, 7, Color32::from_white_alpha((hover * 15.) as u8));
        }
        if response.has_focus() {
            p.rect_stroke(rect, 7, Stroke::new(1.5, ACCENT), egui::StrokeKind::Inside);
        }
        let color = if !enabled { QUIET } else if selected { INK } else { SUB };
        let icon = choice.icon.filter(|_| rect.width() >= galley.size().x + 30.);
        let extra = if icon.is_some() { 19. } else { 0. };
        let left = rect.center().x - (galley.size().x + extra) * 0.5;
        if let Some(icon) = icon {
            art::glyph_on(&p, icon, Rect::from_center_size(
                pos2(left + 7., rect.center().y), Vec2::splat(14.),
            ), if selected && enabled { ACCENT } else { color });
        }
        // A placeholder galley color lets each segment choose a text tint
        // without computing its layout twice.
        p.galley_with_override_text_color(
            pos2(left + extra, rect.center().y - galley.size().y * 0.5), galley, color,
        );
        let response = if enabled { response.on_hover_cursor(CursorIcon::PointingHand) } else { response };
        if !choice.hint.is_empty() {
            let _ = response.on_hover_text(choice.hint);
        }
    }
    changed
}

pub(super) fn labeled_choices<M: Copy + Eq>(
    ui: &mut Ui,
    min_inline: f32,
    label: impl FnOnce(&mut Ui),
    id: &'static str,
    current: M,
    options: &[Choice<M>],
) -> Option<M> {
    if ui.available_width() >= min_inline {
        ui.horizontal(|ui| {
            ui.allocate_ui_with_layout(vec2(0., 34.), Layout::left_to_right(Align::Center), label);
            choices(ui, id, current, options, None)
        }).inner
    } else {
        label(ui);
        choices(ui, id, current, options, None)
    }
}

pub(super) fn frame_modes<M: Copy + Eq>(ui: &mut Ui, current: &mut M, modes: [(M, &'static str, Glyph); 3]) {
    let options = modes.map(|(value, label, icon)| Choice { icon: Some(icon), ..Choice::new(value, label) });
    if let Some(next) = choices(ui, "frame-mode", *current, &options, Some(414.)) {
        *current = next;
    }
}

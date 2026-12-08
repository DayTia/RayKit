//! Shared frame ruler and transport for still and sequence previews.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Seek(u32),
    TogglePlay,
}

#[derive(Clone, Copy)]
enum Icon { First, Previous, Play, Pause, Next, Last }

fn transport(ui: &mut Ui, caption: &str, icon: Icon, enabled: bool, primary: bool) -> bool {
    ui.add_enabled_ui(enabled, |ui| {
        let (rect, response) = ui.allocate_exact_size(vec2(if primary { 42. } else { 32. }, 31.), Sense::click());
        let selected = response.is_pointer_button_down_on() || response.hovered();
        let p = ui.painter_at(rect);
        p.rect_filled(rect, 6, if primary && enabled { if selected { ACCENT } else { SEL } }
            else if enabled && selected { SEL } else { Color32::TRANSPARENT });
        let ink = if !enabled { QUIET } else if primary && selected { INSET } else { INK };
        let stroke = Stroke::new(1.45, ink);
        let c = rect.center();
        let point = |x, y| c + vec2(x, y);
        match icon {
            Icon::Play => p.add(Shape::convex_polygon(vec![point(-3., -6.), point(6., 0.), point(-3., 6.)], ink, Stroke::NONE)),
            Icon::Pause => {
                p.line_segment([point(-2.5, -5.), point(-2.5, 5.)], Stroke::new(2.2, ink));
                p.line_segment([point(2.5, -5.), point(2.5, 5.)], Stroke::new(2.2, ink))
            }
            Icon::First | Icon::Previous | Icon::Next | Icon::Last => {
                let dir = if matches!(icon, Icon::Next | Icon::Last) { 1. } else { -1. };
                if matches!(icon, Icon::First | Icon::Last) {
                    p.line_segment([point(6. * dir, -5.), point(6. * dir, 5.)], stroke);
                }
                p.add(Shape::line(vec![point(-2. * dir, -5.), point(3. * dir, 0.), point(-2. * dir, 5.)], stroke))
            }
        };
        if response.has_focus() {
            p.rect_stroke(rect.shrink(1.), 5, Stroke::new(1., ACCENT), StrokeKind::Inside);
        }
        response.widget_info(|| egui::WidgetInfo::labeled(WidgetType::Button, enabled, caption));
        response.on_hover_text(caption).clicked()
    }).inner
}

pub(super) fn show(
    ui: &mut Ui,
    start: Option<u32>,
    last: u32,
    frame: u32,
    playing: bool,
    loading: bool,
) -> Option<Action> {
    let frame = frame.min(last);
    let enabled = start.is_some() && last > 0;
    let mut action = None;
    let width = ui.available_width();
    let transport_bar = |ui: &mut Ui, action: &mut Option<Action>| {
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 1.;
                if transport(ui, "First frame", Icon::First, enabled && frame > 0, false) { *action = Some(Action::Seek(0)); }
                if transport(ui, "Previous frame", Icon::Previous, enabled && frame > 0, false) { *action = Some(Action::Seek(frame - 1)); }
                if transport(ui, if playing { "Pause" } else { "Play" }, if playing { Icon::Pause } else { Icon::Play }, enabled, true) {
                    *action = Some(Action::TogglePlay);
                }
                if transport(ui, "Next frame", Icon::Next, enabled && frame < last, false) { *action = Some(Action::Seek(frame + 1)); }
                if transport(ui, "Last frame", Icon::Last, enabled && frame < last, false) { *action = Some(Action::Seek(last)); }
            });
            let counter = start.map_or_else(|| "—".into(), |first| format!("{}  /  {}", first + frame, first + last));
            let info = if loading { format!("{counter}  ·  Loading…") } else { counter };
            ui.label(RichText::new(info).font(FontId::monospace(11.)).color(SUB));
        });
    };
    egui::Frame::NONE.fill(INSET).corner_radius(8).show(ui, |ui| {
        ui.set_min_width(width);
        if width >= 320. {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 5.;
                ui.add_space(9.);
                let left = 180.;
                ui.allocate_ui_with_layout(vec2(left, 52.), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(left);
                    transport_bar(ui, &mut action);
                });
                let remaining = ui.available_width();
                frame_ruler(ui, start, last, frame, remaining, &mut action);
            });
        } else {
            transport_bar(ui, &mut action);
            frame_ruler(ui, start, last, frame, width, &mut action);
        }
    });
    action
}

fn frame_ruler(ui: &mut Ui, start: Option<u32>, last: u32, offset: u32, width: f32, action: &mut Option<Action>) {
    let enabled = start.is_some() && last > 0;
    let (r, response) = ui.allocate_exact_size(vec2(width, 52.), if enabled { Sense::click_and_drag() } else { Sense::hover() });
    let left = r.left() + 18.;
    let right = (r.right() - 18.).max(left + 1.);
    let frame_x = |i: u32| egui::lerp(left..=right, i as f32 / last.max(1) as f32);
    let p = ui.painter_at(r);
    let track_y = r.bottom() - 13.;
    p.rect_filled(Rect::from_min_max(pos2(left, track_y - 2.5), pos2(right, track_y + 2.5)), 2, CARD);
    if let Some(first) = start {
        p.rect_filled(Rect::from_min_max(pos2(left, track_y - 2.5), pos2(frame_x(offset).max(left + 1.), track_y + 2.5)), 2, SEL);
        let max_labels = ((right - left) / 60.).floor().max(1.) as u32;
        let units = last.div_ceil(max_labels).max(1);
        let major = [1, 2, 5, 10, 15, 20, 25, 30, 50, 60, 100, 120].into_iter()
            .find(|n| *n >= units).unwrap_or(120);
        let label_y = r.top() + 8.;
        let minor = ((last as f32 * 4. / (right - left)).ceil() as u32).max(1);
        for i in 0..=last {
            let is_major = i == last || i % major == 0;
            if !is_major && i % minor != 0 { continue; }
            let x = frame_x(i);
            p.line_segment([pos2(x, track_y - if is_major { 9. } else { 5. }), pos2(x, track_y - 3.)],
                Stroke::new(1., if is_major { SUB } else { QUIET }));
            if is_major && (i == last || frame_x(last) - x >= 47.) {
                p.text(pos2(x, label_y), Align2::CENTER_TOP, (first + i).to_string(), FontId::monospace(11.), SUB);
            }
        }
        let x = frame_x(offset);
        let cursor = if enabled { Color32::from_rgb(132, 211, 253) } else { SUB };
        p.add(Shape::convex_polygon(
            vec![pos2(x - 5., r.top() + 2.), pos2(x + 5., r.top() + 2.), pos2(x, r.top() + 7.)],
            cursor, Stroke::NONE,
        ));
        p.line_segment([pos2(x, r.top() + 7.), pos2(x, r.bottom() - 4.)], Stroke::new(1.5, cursor));
        if enabled && (response.clicked() || response.is_pointer_button_down_on())
            && let Some(pos) = response.interact_pointer_pos() {
            let seek = (((pos.x - left) / (right - left)).clamp(0., 1.) * last as f32).round() as u32;
            if seek != offset { *action = Some(Action::Seek(seek)); }
        }
        if enabled && response.has_focus() {
            let key = |k| ui.input_mut(|i| i.consume_key(Modifiers::NONE, k));
            let seek = if key(Key::Home) { Some(0) }
                else if key(Key::End) { Some(last) }
                else if key(Key::ArrowLeft) { Some(offset.saturating_sub(1)) }
                else if key(Key::ArrowRight) { Some((offset + 1).min(last)) }
                else { None };
            if let Some(seek) = seek.filter(|target| *target != offset) { *action = Some(Action::Seek(seek)); }
        }
    } else {
        p.text(r.center_top() + vec2(0., 9.), Align2::CENTER_TOP, "No frames loaded", FontId::proportional(11.), QUIET);
    }
    response.widget_info(|| egui::WidgetInfo::labeled(WidgetType::Slider, enabled, "Playhead"));
    if enabled { response.on_hover_cursor(CursorIcon::ResizeHorizontal).on_hover_text("Drag to scrub. Arrow keys step; Home and End jump."); }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ruler_steps_and_seeks_in_actual_frame_range() {
        let ctx = Context::default();
        let draw = |events| {
            let mut action = None;
            let mut ruler = Rect::NOTHING;
            let _ = ctx.run(RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800., 160.))),
                events, ..Default::default() }, |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    let top = ui.cursor().top();
                    ruler = Rect::from_min_size(pos2(ui.cursor().left(), top), vec2(ui.available_width(), 52.));
                    frame_ruler(ui, Some(1001), 48, 0, ui.available_width(), &mut action);
                });
            });
            (ruler, action)
        };
        let (r, _) = draw(vec![]);
        let target = r.center();
        let click = |p| vec![
            egui::Event::PointerMoved(p),
            egui::Event::PointerButton { pos: p, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
            egui::Event::PointerButton { pos: p, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE },
        ];
        assert_eq!(draw(click(target)).1, Some(Action::Seek(24)));
        assert_eq!(draw(click(pos2(r.right() - 2., target.y))).1, Some(Action::Seek(48)));
    }
}

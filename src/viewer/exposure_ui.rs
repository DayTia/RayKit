//! Compact, display-only exposure controls for linear HDR previews.
use eframe::egui::{self, *};

const MIN_EV: i8 = -6;
const MAX_EV: i8 = 6;
const CARD: Color32 = Color32::from_rgb(22, 28, 36);
const CHIP: Color32 = Color32::from_rgb(44, 61, 76);
const INK: Color32 = Color32::from_rgb(231, 237, 242);
const MUTED: Color32 = Color32::from_rgb(166, 178, 193);
const ACCENT: Color32 = Color32::from_rgb(137, 213, 255);
const HINT: &str = "Each stop doubles or halves the preview brightness. Your files aren’t changed.";

fn readout(value: i8) -> String {
    if value == 0 {
        "0 EV".into()
    } else {
        format!("{value:+} EV")
    }
}

/// Return a new request only after user input; an earlier applied value can
/// stay on the canvas while the newest selection is prepared.
pub(super) fn controls(ui: &mut egui::Ui, selected: i8, applied: i8, updating: bool) -> Option<i8> {
    let selected = selected.clamp(MIN_EV, MAX_EV);
    let mut next = selected;
    let waiting = updating || selected != applied;
    egui::Frame::NONE
        .fill(CARD)
        .corner_radius(9)
        .inner_margin(Margin::symmetric(10, 5))
        .show(ui, |ui| {
            let width = ui.available_width();
            ui.set_min_width(width);
            ui.spacing_mut().item_spacing = vec2(8., 4.);
            ui.horizontal_wrapped(|ui| {
                let caption = ui.label(RichText::new("Exposure").size(13.5).strong().color(INK));
                caption.on_hover_text(HINT);
                ui.label(RichText::new("Preview only").size(11.5).color(MUTED));
                if width >= 560. {
                    adjustment(ui, &mut next, 135.);
                    status(ui, applied, waiting || next != applied);
                } else if width >= 320. {
                    // Above the controls, retain enough room for either status.
                    status(ui, applied, waiting);
                }
            });
            if width < 560. {
                ui.horizontal_wrapped(|ui| {
                    let track = (width - 148.).clamp(69., 170.);
                    adjustment(ui, &mut next, track);
                });
                // Keep the compact layout height stable as the preview catches up.
                if width < 320. {
                    ui.horizontal(|ui| status(ui, applied, waiting || next != applied));
                }
            }
        });
    (next != selected).then_some(next)
}

pub(super) fn compact(ui: &mut Ui, selected: i8, applied: i8, busy: bool) -> Option<i8> {
    let mut next = selected.clamp(MIN_EV, MAX_EV);
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Exposure").size(12.).color(INK)).on_hover_text(HINT);
        adjustment(ui, &mut next, 114.);
        if busy || next != applied {
            ui.add(Spinner::new().size(11.)).on_hover_text(format!("Showing {}", readout(applied)));
        }
    });
    (next != selected).then_some(next)
}

fn adjustment(ui: &mut Ui, value: &mut i8, track: f32) {
    let (ruler, response) = ui.allocate_exact_size(vec2(track, 34.), Sense::click_and_drag());
    let p = ui.painter_at(ruler);
    p.rect_filled(ruler, 5, Color32::from_rgb(16, 22, 30));
    let (left, right) = (ruler.left() + 10., ruler.right() - 10.);
    let x = |ev: i8| lerp(left..=right, (ev - MIN_EV) as f32 / (MAX_EV - MIN_EV) as f32);
    let y = ruler.bottom() - 8.;
    p.line_segment([pos2(left, y), pos2(right, y)], Stroke::new(1., MUTED.gamma_multiply(0.6)));
    for ev in MIN_EV..=MAX_EV {
        let major = ev % 3 == 0;
        let tick = if major { 5. } else { 2.5 };
        p.line_segment([pos2(x(ev), y - tick), pos2(x(ev), y + 2.)], Stroke::new(1., MUTED));
        if major && (track > 112. || ev == 0 || ev.abs() == 6) {
            let label = if ev > 0 { format!("+{ev}") } else { ev.to_string() };
            p.text(pos2(x(ev), ruler.top() + 4.), Align2::CENTER_TOP, label, FontId::monospace(9.), MUTED);
        }
    }
    if (response.clicked() || response.is_pointer_button_down_on()) && let Some(pos) = response.interact_pointer_pos() {
        let t = ((pos.x - left) / (right - left)).clamp(0., 1.);
        *value = (MIN_EV as f32 + t * (MAX_EV - MIN_EV) as f32).round() as i8;
    }
    if response.has_focus() {
        if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowLeft)) { *value = (*value - 1).max(MIN_EV); }
        if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowRight)) { *value = (*value + 1).min(MAX_EV); }
        if ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Home)) { *value = 0; }
        p.rect_stroke(ruler.shrink(1.), 4, Stroke::new(1., ACCENT), StrokeKind::Inside);
    }
    let marker = x(*value);
    p.add(Shape::convex_polygon(vec![pos2(marker - 4., y - 10.), pos2(marker + 4., y - 10.), pos2(marker, y - 6.)], ACCENT, Stroke::NONE));
    p.line_segment([pos2(marker, y - 6.), pos2(marker, y + 5.)], Stroke::new(1.4, ACCENT));
    response.widget_info(|| WidgetInfo::slider(true, f64::from(*value), "Preview exposure"));
    response.on_hover_cursor(CursorIcon::ResizeHorizontal).on_hover_text(HINT);
    let (r, _) = ui.allocate_exact_size(vec2(57., 25.), Sense::hover());
    ui.painter().rect_filled(r, 6, CHIP);
    ui.painter().text(
        r.center(),
        Align2::CENTER_CENTER,
        readout(*value),
        FontId::proportional(12.5),
        ACCENT,
    );
    let reset = Button::new(RichText::new("Reset").size(12.).color(INK))
        .corner_radius(6)
        .stroke(Stroke::NONE)
        .min_size(vec2(49., 25.));
    if ui
        .add_enabled(*value != 0, reset)
        .on_hover_text("Reset preview to 0 EV")
        .clicked()
    {
        *value = 0;
    }
}

fn status(ui: &mut Ui, applied: i8, waiting: bool) {
    // Retain the same occupied space when idle so surrounding tools don't jump.
    let (r, _) = ui.allocate_exact_size(vec2(148., 18.), Sense::hover());
    if waiting {
        ui.painter()
            .with_clip_rect(r.intersect(ui.clip_rect()))
            .text(
                r.left_center(),
                Align2::LEFT_CENTER,
                format!(
                    "Applying… showing {}",
                    readout(applied.clamp(MIN_EV, MAX_EV))
                ),
                FontId::proportional(11.5),
                MUTED,
            );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exposure_ruler_picks_exact_stops_without_changing_idle_value() {
        let ctx = Context::default();
        let draw = |events| {
            let mut next = None;
            let mut origin = Pos2::ZERO;
            let _ = ctx.run(RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(350., 120.))),
                events, ..Default::default()
            }, |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        origin = ui.next_widget_position();
                        let mut value = 0_i8;
                        adjustment(ui, &mut value, 140.);
                        next = Some(value);
                    });
                });
            });
            (origin, next.unwrap())
        };
        let (first, idle) = draw(vec![]);
        assert_eq!(idle, 0);
        let pos = first + vec2(100., 15.);
        let events = vec![egui::Event::PointerMoved(pos),
            egui::Event::PointerButton { pos, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
            egui::Event::PointerButton { pos, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE }];
        assert_eq!(draw(events).1, 3);
    }
}

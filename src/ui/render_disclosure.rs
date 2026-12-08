//! One disclosure pattern for the Render workbench. The complete row is the
//! control; the value and the visible Show/Hide affordance have separate roles.
use super::{ACCENT, INK, SIDE, SUB, mix};
use crate::art::{self, Glyph};
use eframe::egui::{
    self, Color32, CursorIcon, FontId, Frame, Id, Key, Margin, Modifiers, Rect, Sense, Shape,
    Stroke, StrokeKind, Ui, WidgetInfo, WidgetType, collapsing_header::CollapsingState, pos2, vec2,
};

pub(super) fn show<R>(
    ui: &mut Ui,
    id: &str,
    title: &str,
    summary: &str,
    icon: Glyph,
    default_open: bool,
    body: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    // Use the same key derivation as CollapsingHeader::id_salt so changing a
    // selection never changes the disclosure state or its keyboard identity.
    let id = ui.make_persistent_id(Id::new(id));
    let mut state = CollapsingState::load_with_default_open(ui.ctx(), id, default_open);
    let width = ui.available_width().max(1.);
    let width = if width.is_finite() { width } else { 340. };
    // Small nested panes keep a visible chevron chip without sacrificing the
    // title and editable options to make space for a repeated word.
    let compact_action = width < 218.;
    let action_width = if compact_action { 24. } else { 62. };
    let action_space = action_width + 16.;
    let content = (width - 36. - action_space).max(1.);
    let title_font = FontId::proportional(13.5);
    let value_font = FontId::proportional(12.);
    let title_galley = ui
        .painter()
        .layout_no_wrap(title.to_owned(), title_font.clone(), INK);
    let value_galley = ui
        .painter()
        .layout_no_wrap(summary.to_owned(), value_font.clone(), SUB);
    let title_w = title_galley.size().x;
    let value_w = value_galley.size().x;
    // Keep even short status values legible. Stack on a narrow pane rather than
    // cropping the title to make room for the status or forcing a wider window.
    let stacked = !summary.is_empty() && content < title_w + 14. + value_w.min(100.);
    let (_, rect) = ui.allocate_space(vec2(width, if stacked { 43. } else { 34. }));
    let mut response = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);

    let was_open = state.is_open();
    if response.clicked() {
        state.toggle(ui);
    } else if response.has_focus() && response.enabled() {
        let expand = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowRight));
        let collapse = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowLeft));
        if expand || collapse {
            state.set_open(expand);
        }
    }
    if was_open != state.is_open() {
        response.mark_changed();
        ui.ctx().request_repaint();
    }
    response.widget_info(|| {
        let label = if summary.is_empty() {
            title.to_string()
        } else {
            format!("{title}: {summary}")
        };
        WidgetInfo::selected(
            WidgetType::CollapsingHeader,
            response.enabled(),
            state.is_open(),
            label,
        )
    });

    let openness = if super::native_live_resize() {
        super::motion::blend(ui.ctx(), id, state.is_open(), 0.)
    } else { state.openness(ui.ctx()) };
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let focus = response.has_focus();
        let hover = super::motion::blend(ui.ctx(), id.with("disclosure-hover"), response.hovered(), 0.13);
        let press = super::motion::blend(ui.ctx(), id.with("disclosure-press"), response.is_pointer_button_down_on(), 0.08);
        let emphasis = if focus { 1. } else { hover.max(press) };
        let fill = mix(SIDE, INK, 0.025 * openness + 0.045 * hover + 0.038 * press);
        p.rect_filled(rect, 7, fill);
        if focus {
            p.rect_stroke(
                rect.shrink(0.5),
                6,
                Stroke::new(1., ACCENT),
                StrokeKind::Inside,
            );
        }
        let clip_text = |text: &str, font: FontId, color, max_width: f32| {
            let mut job = egui::text::LayoutJob::simple_singleline(text.into(), font, color);
            job.wrap.max_width = max_width.max(1.);
            job.wrap.max_rows = 1;
            job.wrap.break_anywhere = true;
            ui.fonts(|fonts| fonts.layout_job(job))
        };
        let x = rect.left() + 36.;
        let right = rect.right() - action_space;
        let title_capacity = if stacked || summary.is_empty() {
            content
        } else {
            (content - 14. - value_w.min(100.)).max(1.)
        };
        let title_galley = if title_w > title_capacity {
            clip_text(title, title_font, INK, title_capacity)
        } else {
            title_galley
        };
        let title_y = if stacked {
            rect.top() + 4.
        } else {
            rect.center().y - title_galley.size().y / 2.
        };
        let mut elided = title_galley.elided;
        p.galley(pos2(x, title_y), title_galley.clone(), INK);
        if !summary.is_empty() {
            let value_capacity = if stacked {
                (rect.right() - 10. - x).max(1.)
            } else {
                (right - x - title_galley.size().x - 14.).max(1.)
            };
            let value = if value_w > value_capacity {
                clip_text(summary, value_font, SUB, value_capacity)
            } else {
                value_galley
            };
            elided |= value.elided;
            let pos = if stacked {
                pos2(x, rect.bottom() - 5. - value.size().y)
            } else {
                pos2(
                    right - value.size().x,
                    rect.center().y - value.size().y / 2.,
                )
            };
            p.galley(pos, value, SUB);
        }
        let center_y = if stacked { rect.top() + 14. } else { rect.center().y };
        let center = pos2(rect.left() + 18., center_y);
        mark(ui, Rect::from_center_size(center, vec2(19., 19.)), icon);

        let badge = Rect::from_center_size(
            pos2(rect.right() - 7. - action_width * 0.5, center_y),
            vec2(action_width, 23.),
        );
        let open = state.is_open();
        let action_tint = mix(INK, ACCENT, openness);
        let badge_fill = mix(Color32::from_rgb(39, 50, 63), ACCENT,
            0.08 * emphasis * (1. - openness) + 0.13 * openness);
        p.rect_filled(badge, 6, badge_fill);
        if !compact_action {
            let label = p.layout_no_wrap(if open { "Hide" } else { "Show" }.into(),
                FontId::proportional(11.5), action_tint);
            p.galley(
                pos2(badge.left() + 9., badge.center().y - label.size().y * 0.5),
                label, action_tint,
            );
        }
        let arrow = pos2(if compact_action { badge.center().x } else { badge.right() - 12. }, center_y);
        let (sin, cos) = (openness * std::f32::consts::PI).sin_cos();
        let point = |x, y| arrow + vec2(x * cos - y * sin, x * sin + y * cos);
        p.add(Shape::line(
            vec![point(-3.5, -1.5), point(0., 2.), point(3.5, -1.5)],
            Stroke::new(1.45, action_tint),
        ));
        if elided {
            response.on_hover_text(if summary.is_empty() {
                title.to_owned()
            } else {
                format!("{title}\n{summary}")
            });
        }
    }

    let open = state.is_open();
    state
        .show_body_unindented(ui, |ui| {
            Frame::NONE
                .inner_margin(Margin {
                    left: 9,
                    right: 9,
                    top: 1,
                    bottom: 6,
                })
                .show(ui, |ui| {
                    if !open {
                        // Do not activate an action that is already on its way out.
                        ui.disable();
                    }
                    if openness < 1. { ui.multiply_opacity(0.58 + 0.42 * openness); }
                    body(ui)
                })
                .inner
        })
        .map(|r| r.inner)
}

fn mark(ui: &Ui, rect: Rect, icon: Glyph) {
    let p = ui.painter();
    let unit = rect.width() / 20.;
    let pt = |x, y| rect.min + vec2(x * unit, y * unit);
    let tint = match icon {
        Glyph::Tune => Color32::from_rgb(182, 169, 244),
        Glyph::Folder | Glyph::Source => Color32::from_rgb(247, 189, 124),
        Glyph::Chain | Glyph::Convert => Color32::from_rgb(121, 214, 192),
        Glyph::Log | Glyph::Pulse | Glyph::Inspect => Color32::from_rgb(132, 202, 236),
        _ => ACCENT,
    };
    let stroke = Stroke::new(1.45 * unit, tint);
    match icon {
        Glyph::Tune => {
            for (y, knob) in [(4.8, 7.), (10., 13.), (15.2, 8.5)] {
                p.line_segment([pt(2.4, y), pt(17.6, y)], stroke);
                let cap = Rect::from_min_max(pt(knob - 1.7, y - 2.), pt(knob + 1.7, y + 2.));
                p.rect_filled(cap, 1, SIDE);
                p.rect_stroke(cap, 1, stroke, StrokeKind::Middle);
            }
        }
        Glyph::Folder => {
            let edge = [
                (2.4, 6.4),
                (2.4, 4.),
                (7.7, 4.),
                (9.8, 6.2),
                (16.6, 6.2),
                (16.6, 8.),
            ];
            p.add(Shape::line(edge.map(|(x, y)| pt(x, y)).to_vec(), stroke));
            let face = [pt(2.5, 8.2), pt(18.3, 8.2), pt(16.7, 16.), pt(3.2, 16.)];
            p.add(Shape::convex_polygon(
                face.to_vec(),
                tint.gamma_multiply(0.19),
                stroke,
            ));
        }
        Glyph::Chain => {
            // Two folder locations linked by an elbow arrow.
            for (x, y) in [(1.8, 3.1), (10.9, 10.8)] {
                let edge = [
                    (0., 0.8),
                    (2.2, 0.8),
                    (3.3, 1.9),
                    (6.4, 1.9),
                    (6.4, 5.7),
                    (0., 5.7),
                ];
                let path = edge.map(|(xx, yy)| pt(x + xx, y + yy));
                p.add(Shape::closed_line(path.to_vec(), stroke));
            }
            p.add(Shape::line(
                vec![pt(4.1, 10.1), pt(4.1, 14.9), pt(8.4, 14.9)],
                stroke,
            ));
            p.add(Shape::line(
                vec![pt(6.9, 13.3), pt(8.5, 14.9), pt(6.9, 16.5)],
                stroke,
            ));
        }
        _ => art::glyph(ui, icon, rect, tint),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{CentralPanel, Context, Event, FullOutput, PointerButton, Pos2, RawInput};

    fn row(ctx: &Context, width: f32, value: &str, events: Vec<Event>) -> FullOutput {
        ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 180.))),
                events,
                ..Default::default()
            },
            |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    show(
                        ui,
                        "test-disclosure",
                        "Asset folders",
                        value,
                        Glyph::Folder,
                        false,
                        |ui| {
                            ui.label("Folder editor");
                        },
                    );
                });
            },
        )
    }

    fn text_rect(output: &FullOutput, label: &str) -> Option<Rect> {
        output.shapes.iter().find_map(|s| match &s.shape {
            Shape::Text(text)
                if text.galley.text() == label
                    && s.clip_rect.contains_rect(text.visual_bounding_rect()) =>
            {
                Some(text.visual_bounding_rect())
            }
            _ => None,
        })
    }

    fn click(pos: Pos2) -> Vec<Event> {
        let button = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        vec![Event::PointerMoved(pos), button(true), button(false)]
    }

    fn key(key: Key) -> Vec<Event> {
        let event = |pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        vec![event(true), event(false)]
    }

    #[test]
    fn click_in_empty_space_toggles_whole_row_and_changing_value_keeps_state() {
        let ctx = Context::default();
        ctx.style_mut(|s| s.animation_time = 0.);
        let first = row(&ctx, 600., "None added", vec![]);
        let title = text_rect(&first, "Asset folders").unwrap();
        let value = text_rect(&first, "None added").unwrap();
        assert!(title.right() < 250. && 250. < value.left());
        let show = text_rect(&first, "Show").unwrap();
        assert!(show.left() > value.right(), "summary and action must be separate");
        assert!(text_rect(&first, "Folder editor").is_none());
        row(
            &ctx,
            600.,
            "None added",
            click(pos2(250., title.center().y)),
        );
        let changed = row(&ctx, 600., "1 folder", vec![]);
        assert!(text_rect(&changed, "Folder editor").is_some());
        assert!(text_rect(&changed, "Hide").is_some());
        let saved = text_rect(&changed, "1 folder").unwrap();
        row(&ctx, 600., "1 folder", click(saved.center()));
        let closed = row(&ctx, 600., "1 folder", vec![]);
        assert!(text_rect(&closed, "Folder editor").is_none());
        row(&ctx, 600., "1 folder", click(text_rect(&closed, "Show").unwrap().center()));
        let reopened = row(&ctx, 600., "1 folder", vec![]);
        assert!(text_rect(&reopened, "Hide").is_some());
        assert!(text_rect(&reopened, "Folder editor").is_some());
    }

    #[test]
    fn narrow_disclosure_stacks_without_clipping_and_obeys_arrow_keys() {
        let ctx = Context::default();
        ctx.style_mut(|s| s.animation_time = 0.);
        let first = row(&ctx, 191., "2 folders selected", vec![]);
        let title = text_rect(&first, "Asset folders").unwrap();
        let value = text_rect(&first, "2 folders selected").unwrap();
        assert!(value.top() > title.bottom() && (value.left() - title.left()).abs() < 2.);
        row(&ctx, 191., "2 folders selected", key(Key::Tab));
        row(&ctx, 191., "2 folders selected", key(Key::ArrowRight));
        assert!(
            text_rect(
                &row(&ctx, 191., "2 folders selected", vec![]),
                "Folder editor"
            )
            .is_some()
        );
        row(&ctx, 191., "2 folders selected", key(Key::ArrowLeft));
        assert!(
            text_rect(
                &row(&ctx, 191., "2 folders selected", vec![]),
                "Folder editor"
            )
            .is_none()
        );
    }
}

//! Detached presentation of the same Viewer state used by the main workspace.
use super::viewer_sequence::Playback;
use super::{
    BG, Glyph, INK, QUIET, SEL, art, btn, frame, glyph, mix, resize_handles, viewport_button,
};
use crate::viewer::Viewer;
use eframe::egui::{
    self, Align, Align2, CentralPanel, Context, CursorIcon, FontId, Id, Layout, Rect, ScrollArea,
    Sense, Ui, UiBuilder, ViewportCommand, WidgetInfo, WidgetType, Window, pos2, vec2,
};

/// Paint the floating viewer. The owning App docks it when this returns true.
pub(super) fn contents(
    ctx: &Context,
    viewer: &mut Viewer,
    playback: &mut Playback,
    native: bool,
) -> bool {
    if !native {
        let dock = embedded(ctx, viewer, playback);
        if dock { super::motion::viewer_docked(ctx); }
        return dock;
    }
    if ctx.input(|i| i.viewport().close_requested()) {
        super::motion::viewer_docked(ctx);
        return true;
    }

    CentralPanel::default()
        .frame(egui::Frame::NONE)
        .show(ctx, |ui| {
            let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
            let bounds = if maximized {
                ui.max_rect()
            } else {
                ui.max_rect().shrink(1.)
            };
            ui.painter()
                .rect_filled(bounds, if maximized { 0 } else { 13 }, BG);
            let bar = Rect::from_min_max(bounds.min, pos2(bounds.right(), bounds.top() + 49.));
            let dock = titlebar(ui, bar, maximized);
            let body = Rect::from_min_max(
                pos2(bounds.left() + 12., bar.bottom() + 1.),
                bounds.right_bottom() - vec2(12., 12.),
            );
            let mut view = ui.new_child(
                UiBuilder::new()
                    .id_salt("detached-viewer-surface")
                    .max_rect(body),
            );
            view.set_clip_rect(body.intersect(ui.clip_rect()));
            let materialize = (!dock).then(|| super::motion::viewer_detached_surface(&mut view, body));
            surface(&mut view, viewer, playback, body.height());
            drop(materialize);
            resize_handles(ui, bounds);
            if dock { super::motion::viewer_docked(ctx); }
            dock
        })
        .inner
}

fn titlebar(ui: &mut Ui, bar: Rect, maximized: bool) -> bool {
    let ctx = ui.ctx().clone();
    let y = bar.center().y;
    art::icon(
        ui,
        "brand",
        Rect::from_center_size(pos2(bar.left() + 26., y), vec2(28., 28.)),
    );
    ui.painter().text(
        pos2(bar.left() + 48., y),
        Align2::LEFT_CENTER,
        "RayKit",
        FontId::proportional(19.),
        INK,
    );
    let compact = bar.width() < 475.;
    let viewer_x = if compact { 121. } else { 133. };
    ui.painter().text(
        pos2(bar.left() + if compact { 104. } else { 112. }, y + 1.),
        Align2::LEFT_CENTER,
        "/",
        FontId::proportional(12.5),
        QUIET,
    );
    art::icon(ui, "viewer-heading", Rect::from_center_size(pos2(bar.left() + viewer_x, y), vec2(22., 22.)));
    ui.painter().text(
        pos2(bar.left() + viewer_x + 15., y + 1.),
        Align2::LEFT_CENTER,
        "Viewer",
        FontId::proportional(12.5),
        QUIET,
    );
    // Reserve room for three standard controls and the explicit dock action.
    let dock_width = if compact { 84. } else { 133. };
    let dock_zone = Rect::from_min_max(
        pos2(bar.right() - 133. - dock_width, bar.top() + 8.),
        pos2(bar.right() - 133., bar.bottom() - 8.),
    );
    let title_drag = ui.interact(
        Rect::from_min_max(
            bar.left_top() + vec2(6., 5.),
            pos2(dock_zone.left() - 4., bar.bottom() - 1.),
        ),
        Id::new("detached-viewer-drag"),
        Sense::click_and_drag(),
    );
    if title_drag.double_clicked() {
        ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
    } else if title_drag.drag_started() {
        ctx.send_viewport_cmd(ViewportCommand::StartDrag);
    }
    let mut dock_ui = ui.new_child(
        UiBuilder::new()
            .id_salt("detached-viewer-dock")
            .max_rect(dock_zone)
            .layout(Layout::right_to_left(Align::Center)),
    );
    let dock_button = if compact {
        btn(&mut dock_ui, "Dock", Glyph::Source, false)
    } else {
        viewport_button(&mut dock_ui, true)
    };
    let mut dock = dock_button
        .on_hover_text("Return the Viewer to the main RayKit window")
        .clicked();
    for (i, (name, caption)) in [
        ("close", "Dock viewer"),
        (
            "max",
            if maximized {
                "Restore window"
            } else {
                "Maximize window"
            },
        ),
        ("min", "Minimize window"),
    ]
    .into_iter()
    .enumerate()
    {
        let rect =
            Rect::from_center_size(pos2(bar.right() - 25. - i as f32 * 39., y), vec2(35., 29.));
        let response = ui.interact(
            rect,
            Id::new(("detached-viewer-chrome", name)),
            Sense::click(),
        );
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, caption));
        let hover = super::motion::blend(&ctx, response.id, response.hovered(), 0.12);
        if hover > 0. {
            ui.painter().rect_filled(rect, 7, mix(BG, SEL, hover));
        }
        glyph(
            ui,
            Rect::from_center_size(rect.center(), vec2(17., 17.)),
            name,
            INK,
        );
        if response
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text(caption)
            .clicked()
        {
            match name {
                "min" => ctx.send_viewport_cmd(ViewportCommand::Minimized(true)),
                "max" => ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized)),
                _ => dock = true,
            }
        }
    }
    dock
}

fn embedded(ctx: &Context, viewer: &mut Viewer, playback: &mut Playback) -> bool {
    let mut open = true;
    let mut dock = false;
    let screen = ctx.screen_rect();
    let default_width = (screen.width() - 34.).clamp(300., 750.);
    Window::new("Viewer")
        .id(Id::new("detached-viewer-embedded"))
        .open(&mut open)
        .frame(frame(BG, 12))
        .resizable(true)
        .min_width(275.)
        .default_width(default_width)
        .show(ctx, |ui| {
            dock = viewport_button(ui, true)
                .on_hover_text("Return the Viewer to the main RayKit window")
                .clicked();
            let height = ui
                .available_height()
                .clamp(160., (screen.height() - 98.).max(160.));
            let bounds = ui.clip_rect();
            let _materialize = (!dock).then(|| super::motion::viewer_detached_surface(ui, bounds));
            surface(ui, viewer, playback, height);
        });
    dock || !open
}

fn surface(ui: &mut Ui, viewer: &mut Viewer, playback: &mut Playback, height: f32) {
    let geometry = viewer.has_mesh();
    let content = viewer.has_image() || geometry;
    // Viewer reserves exposure and zoom internally for images. Leave room for
    // file names/status here, and for mode controls and mesh counts in geometry.
    // In short windows prioritize the picture; filenames can scroll below it.
    let reserve = if geometry {
        76.
    } else if !content {
        10.
    } else {
        let filenames = if viewer.has_result() { 47. } else { 29. };
        (8. + (height - 245.) * 0.55).clamp(8., filenames)
    } + if viewer.loading() { 46. } else { 0. };
    ScrollArea::vertical()
        .id_salt("detached-viewer-content")
        .max_height(height)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let timeline = playback.active();
            let canvas = (height
                - reserve
                - if timeline {
                    if ui.available_width() >= 320. {
                        58.
                    } else {
                        114.
                    }
                } else {
                    0.
                })
            .max(96.);
            if geometry {
                viewer.show_geometry(ui, canvas);
            } else {
                viewer.show(ui, canvas);
                if timeline {
                    playback.timeline(ui, viewer);
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Event, Modifiers, PointerButton, Pos2, RawInput, ViewportEvent};

    #[test]
    fn compact_native_chrome_docks_on_close_and_stays_separate_from_title() {
        let ctx = Context::default();
        ctx.set_fonts(super::super::ui_font_definitions());
        let mut viewer = Viewer::default();
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(400., 310.));
        let raw = |time, events| {
            let mut input = RawInput {
                time: Some(time),
                screen_rect: Some(screen),
                events,
                ..Default::default()
            };
            input
                .viewports
                .get_mut(&input.viewport_id)
                .unwrap()
                .native_pixels_per_point = Some(1.25);
            input
        };
        let out = ctx.run(raw(1., vec![]), |ctx| {
            assert!(!contents(ctx, &mut viewer, &mut Playback::default(), true));
        });
        let text_bounds = |target| {
            out.shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == target => {
                        Some(text.visual_bounding_rect())
                    }
                    _ => None,
                })
                .expect("visible titlebar label")
        };
        assert!(text_bounds("Viewer").right() + 10. < text_bounds("Dock").left());
        let point = pos2(374., 25.5);
        let event = |pressed| Event::PointerButton {
            pos: point,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let _ = ctx.run(
            raw(
                1.1,
                vec![Event::PointerMoved(point), event(true), event(false)],
            ),
            |ctx| assert!(contents(ctx, &mut viewer, &mut Playback::default(), true)),
        );
    }

    #[test]
    fn platform_close_requests_dock_without_opening_a_second_viewer() {
        let ctx = Context::default();
        let mut viewer = Viewer::default();
        let mut input = RawInput::default();
        input
            .viewports
            .get_mut(&input.viewport_id)
            .unwrap()
            .events
            .push(ViewportEvent::Close);
        let _ = ctx.run(input, |ctx| assert!(contents(ctx, &mut viewer, &mut Playback::default(), true)));
    }
}

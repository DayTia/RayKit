//! A display-only viewport for a single RayKit-rendered proxy image.
use super::{ACCENT, INK, INSET, SUB, WARN, btn, frame, with_glyph};
use crate::art::Glyph;
use eframe::egui::{
    Align2, Color32, FontId, Label, Pos2, Rect, RichText, Sense, Spinner, TextureHandle, Ui, Vec2,
    WidgetInfo, WidgetType, pos2, vec2,
};

const TITLE: &str = "Static proxy preview";
const HELP: &str =
    "Render one static frame with a neutral material. The result is an image, not interactive 3D.";
const FAILED: &str =
    "Couldn’t render a preview. Check the selected V-Ray installation and try again.";
const CANVAS: Color32 = Color32::from_rgb(14, 19, 26);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Render,
    Cancel,
}

#[derive(Clone, Copy)]
pub(super) enum Status<'a> {
    /// A short app-authored explanation, not a file path or vendor error.
    Unavailable(&'a str),
    Idle,
    Rendering,
    Ready(&'a TextureHandle),
    Failed(&'a str),
}

pub(super) fn show(ui: &mut Ui, status: Status<'_>) -> Option<Action> {
    frame(INSET, 9)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.;
            with_glyph(ui, Glyph::Result, TITLE, 15., INK);
            note(ui, HELP, SUB);
            viewport(ui, status);

            match status {
                Status::Rendering => btn(ui, "Cancel render", Glyph::Stop, false)
                    .on_hover_text("Stop the preview render.")
                    .clicked()
                    .then_some(Action::Cancel),
                Status::Unavailable(reason) => {
                    ui.add_enabled_ui(false, |ui| btn(ui, "Render preview", Glyph::Play, true))
                        .inner
                        .on_disabled_hover_text(reason);
                    note(ui, reason, SUB);
                    None
                }
                _ => {
                    let action = btn(ui, "Render preview", Glyph::Play, true)
                        .on_hover_text("Start a single V-Ray preview render.")
                        .clicked()
                        .then_some(Action::Render);
                    if let Status::Failed(_detail) = status {
                        // Renderer diagnostics can contain personal paths. Do not surface raw text here.
                        note(ui, FAILED, WARN);
                    }
                    action
                }
            }
        })
        .inner
}

fn note(ui: &mut Ui, text: &str, tint: Color32) {
    ui.add(Label::new(RichText::new(text).size(11.5).color(tint)).wrap());
}

fn fit(rect: Rect, size: Vec2) -> Rect {
    if size.x <= 0. || size.y <= 0. {
        return Rect::from_center_size(rect.center(), Vec2::ZERO);
    }
    let scale = (rect.width() / size.x).min(rect.height() / size.y).max(0.);
    Rect::from_center_size(rect.center(), size * scale)
}

fn viewport(ui: &mut Ui, status: Status<'_>) {
    let width = ui.available_width();
    let height = (width * 0.64).clamp(132., 220.);
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    painter.rect_filled(rect, 9, CANVAS);
    if let Status::Ready(texture) = status {
        let image = fit(rect.shrink(6.), texture.size_vec2());
        painter.image(
            texture.id(),
            image,
            Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
            Color32::WHITE,
        );
        response.widget_info(|| {
            WidgetInfo::labeled(WidgetType::Image, true, "Rendered proxy preview image")
        });
    } else {
        let (caption, offset) = match status {
            Status::Unavailable(_) => ("Preview unavailable", Vec2::ZERO),
            Status::Idle => ("No preview rendered", Vec2::ZERO),
            Status::Rendering => {
                let spinner = Rect::from_center_size(rect.center() - vec2(0., 12.), vec2(14., 14.));
                Spinner::new().color(ACCENT).paint_at(ui, spinner);
                ("Rendering one frame…", vec2(0., 11.))
            }
            Status::Failed(_) => ("Preview not rendered", Vec2::ZERO),
            Status::Ready(_) => unreachable!(),
        };
        painter.text(
            rect.center() + offset,
            Align2::CENTER_CENTER,
            caption,
            FontId::proportional(12.5),
            SUB,
        );
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, caption));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{
        CentralPanel, ColorImage, Context, Event, FullOutput, Modifiers, PointerButton, RawInput,
        Shape, TextureOptions,
    };

    fn paint(
        ctx: &Context,
        status: Status<'_>,
        events: Vec<Event>,
    ) -> (FullOutput, Option<Action>) {
        let mut action = None;
        let output = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(260., 480.))),
                events,
                ..Default::default()
            },
            |ctx| {
                CentralPanel::default().show(ctx, |ui| action = show(ui, status));
            },
        );
        (output, action)
    }

    fn caption(output: &FullOutput, name: &str) -> Rect {
        output
            .shapes
            .iter()
            .find_map(|part| match &part.shape {
                Shape::Text(text)
                    if text.galley.text() == name
                        && !text.galley.elided
                        && part.clip_rect.contains_rect(text.visual_bounding_rect()) =>
                {
                    Some(text.visual_bounding_rect())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("caption missing or clipped: {name}"))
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

    #[test]
    fn render_is_explicit_and_cancel_replaces_render_without_moving_the_viewport() {
        let ctx = Context::default();
        let (idle, action) = paint(&ctx, Status::Idle, vec![]);
        assert_eq!(action, None);
        caption(&idle, TITLE);
        caption(&idle, HELP);
        caption(&idle, "No preview rendered");
        let render = caption(&idle, "Render preview").center();
        assert_eq!(
            paint(&ctx, Status::Idle, click(render)).1,
            Some(Action::Render)
        );

        let (blocked, action) = paint(
            &ctx,
            Status::Unavailable("Inspect a supported single-frame proxy first."),
            click(render),
        );
        assert_eq!(action, None);
        caption(&blocked, "Inspect a supported single-frame proxy first.");
        assert_eq!(caption(&blocked, "Render preview").center(), render);

        let (busy, action) = paint(&ctx, Status::Rendering, vec![]);
        assert_eq!(action, None);
        caption(&busy, "Rendering one frame…");
        let cancel = caption(&busy, "Cancel render").center();
        assert!((cancel.y - render.y).abs() < 2.);
        assert_eq!(
            paint(&ctx, Status::Rendering, click(cancel)).1,
            Some(Action::Cancel)
        );
    }

    #[test]
    fn ready_texture_is_shown_and_aspect_fit_in_the_narrow_viewport() {
        let ctx = Context::default();
        for size in [[64, 24], [24, 64]] {
            let texture = ctx.load_texture(
                "proxy-test",
                ColorImage::new(size, Color32::GRAY),
                TextureOptions::LINEAR,
            );
            let (ready, action) = paint(&ctx, Status::Ready(&texture), vec![]);
            assert_eq!(action, None);
            caption(&ready, "Render preview");
            let image = ready
                .shapes
                .iter()
                .find_map(|part| match &part.shape {
                    Shape::Mesh(mesh) if mesh.texture_id == texture.id() => {
                        Some(mesh.calc_bounds())
                    }
                    _ => None,
                })
                .expect("actual texture image is painted");
            let ratio = size[0] as f32 / size[1] as f32;
            assert!((image.width() / image.height() - ratio).abs() < 0.01);
            assert!(image.left() > 8. && image.right() < 252.);
        }
    }

    #[test]
    fn failed_status_hides_raw_renderer_details() {
        let ctx = Context::default();
        let (failed, action) = paint(
            &ctx,
            Status::Failed("V-Ray stderr: C:/Users/PrivateFolder/mesh.vrmesh"),
            vec![],
        );
        assert_eq!(action, None);
        caption(&failed, FAILED);
        assert!(!failed.shapes.iter().any(|part| {
            matches!(&part.shape, Shape::Text(text) if text.galley.text().contains("PrivateFolder"))
        }));
    }
}

//! Display-only EXR layer switch shared by the docked and detached viewers.
use eframe::egui::{
    self, Color32, Margin, RichText, SelectableLabel, Spinner, Stroke, Ui, WidgetInfo, WidgetType,
    vec2,
};

const CARD: Color32 = Color32::from_rgb(22, 28, 36);
const CHIP: Color32 = Color32::from_rgb(44, 61, 76);
const HOVER: Color32 = Color32::from_rgb(34, 46, 57);
const FOCUS: Color32 = Color32::from_rgb(53, 70, 87);
const INK: Color32 = Color32::from_rgb(231, 237, 242);
const MUTED: Color32 = Color32::from_rgb(166, 178, 193);
const ACCENT: Color32 = Color32::from_rgb(137, 213, 255);
const PREVIEW_ONLY: &str = "Switch the layer shown in the Viewer. The EXR file stays unchanged.";

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum PreviewLayer {
    #[default]
    Beauty,
    Denoiser,
    Effects,
    Vrimg(usize),
    Exr(usize),
}

impl PreviewLayer {
    fn label(self) -> &'static str {
        match self {
            Self::Beauty => "Beauty",
            Self::Denoiser => "Denoiser",
            Self::Effects => "Effects",
            Self::Vrimg(_) | Self::Exr(_) => "Render element",
        }
    }

    fn hint(self) -> &'static str {
        match self {
            Self::Beauty => "Show the original beauty layer.",
            Self::Denoiser => "Show the denoised layer stored in this EXR.",
            Self::Vrimg(_) | Self::Exr(_) => "Show a saved render element.",
            Self::Effects => {
                "Show V-Ray’s saved combined effectsResult layer. The Viewer does not apply new effects."
            }
        }
    }
}

/// Returns an explicit layer change, not a repeat or a request made while loading.
pub(super) fn controls(
    ui: &mut Ui,
    current: PreviewLayer,
    loading: Option<PreviewLayer>,
    has_denoiser: bool,
    has_effects: bool,
) -> Option<PreviewLayer> {
    let choices = [
        Some(PreviewLayer::Beauty),
        has_denoiser.then_some(PreviewLayer::Denoiser),
        has_effects.then_some(PreviewLayer::Effects),
    ];
    let pending = loading.map(|target| {
        format!(
            "Loading {}. Still showing {}.",
            target.label(),
            current.label()
        )
    });
    egui::Frame::NONE
        .fill(CARD)
        .corner_radius(9)
        .inner_margin(Margin::symmetric(10, 5))
        .show(ui, |ui| {
            let width = ui.available_width();
            // Leave room for the third segment before showing the optional chrome.
            let third_segment = if has_denoiser && has_effects { 64. } else { 0. };
            ui.set_min_width(width);
            ui.spacing_mut().button_padding = vec2(8., 2.);
            ui.spacing_mut().item_spacing = vec2(4., 4.);
            ui.spacing_mut().interact_size.y = 26.;
            let visuals = ui.visuals_mut();
            visuals.selection.bg_fill = Color32::TRANSPARENT;
            visuals.selection.stroke.color = ACCENT;
            visuals.widgets.hovered.weak_bg_fill = HOVER;
            // Native keyboard focus and press both use the active fill, not a border.
            visuals.widgets.active.weak_bg_fill = FOCUS;
            for widget in [
                &mut visuals.widgets.inactive,
                &mut visuals.widgets.hovered,
                &mut visuals.widgets.active,
                &mut visuals.widgets.noninteractive,
            ] {
                widget.bg_stroke = Stroke::NONE;
                widget.corner_radius = 6.into();
                widget.expansion = 0.;
            }

            ui.horizontal_wrapped(|ui| {
                let mut action = None;
                if width >= 244. + third_segment {
                    ui.label(RichText::new("Layer").size(13.5).strong().color(INK))
                        .on_hover_text(PREVIEW_ONLY);
                    ui.add_space(3.);
                }
                let indicator = crate::ui::motion::Indicator::new(ui, "image-layers", ui.next_widget_position());
                for (index, layer) in choices.into_iter().flatten().enumerate() {
                    let selected = layer == current;
                    let text = RichText::new(layer.label()).size(12.5).color(if selected {
                        ACCENT
                    } else {
                        INK
                    });
                    let response = ui
                        .add_enabled(pending.is_none(), SelectableLabel::new(selected, text))
                        .on_hover_text(layer.hint())
                        .on_disabled_hover_text(pending.as_deref().unwrap_or(PREVIEW_ONLY));
                    if selected { indicator.paint(ui, index, response.rect, 6, CHIP); }
                    if response.clicked() && !selected {
                        action = Some(layer);
                    }
                }
                // Reserve the same footprint while idle so the canvas and buttons never jump.
                let spinner =
                    ui.add_visible(pending.is_some(), Spinner::new().size(13.).color(ACCENT));
                if let Some(hint) = &pending {
                    spinner.widget_info(|| {
                        WidgetInfo::labeled(WidgetType::ProgressIndicator, true, hint)
                    });
                    spinner.on_hover_text(hint);
                }
                if width >= 195. + third_segment {
                    let status = ui.add_visible(
                        pending.is_some(),
                        egui::Label::new(RichText::new("Loading…").size(11.5).color(MUTED)),
                    );
                    if let Some(hint) = &pending {
                        status.on_hover_text(hint);
                    }
                }
                action
            })
            .inner
        })
        .inner
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{
        CentralPanel, Context, Event, FullOutput, Key, Modifiers, PointerButton, Pos2, RawInput,
        Rect, Shape,
    };

    type Paint = (FullOutput, Option<PreviewLayer>, Rect);

    fn render(
        ctx: &Context,
        width: f32,
        current: PreviewLayer,
        pending: Option<PreviewLayer>,
        events: Vec<Event>,
    ) -> Paint {
        render_available(ctx, width, current, pending, (true, false), events)
    }

    fn render_available(
        ctx: &Context,
        width: f32,
        current: PreviewLayer,
        pending: Option<PreviewLayer>,
        available: (bool, bool),
        events: Vec<Event>,
    ) -> Paint {
        let mut result = None;
        let mut after = Rect::ZERO;
        let output = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 160.))),
                events,
                ..Default::default()
            },
            |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    result = controls(ui, current, pending, available.0, available.1);
                    // Verify the size allocated for tools below the switcher as well.
                    after = ui.allocate_exact_size(vec2(8., 8.), egui::Sense::hover()).0;
                });
            },
        );
        (output, result, after)
    }

    fn caption(output: &FullOutput, name: &str) -> Option<Rect> {
        output.shapes.iter().find_map(|shape| match &shape.shape {
            Shape::Text(text)
                if text.galley.text() == name
                    && shape.clip_rect.contains_rect(text.visual_bounding_rect()) =>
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
        let press = |pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        vec![press(true), press(false)]
    }

    #[test]
    fn pointer_switches_once_and_loading_preserves_compact_geometry() {
        use PreviewLayer::{Beauty, Denoiser};
        assert_eq!(PreviewLayer::default(), Beauty);
        for width in [180., 260., 560.] {
            let ctx = Context::default();
            let (idle, _, below) = render(&ctx, width, Beauty, None, vec![]);
            let beauty = caption(&idle, "Beauty").unwrap();
            let denoiser = caption(&idle, "Denoiser").unwrap();
            assert!(
                (beauty.center().y - denoiser.center().y).abs() < 3.,
                "choices must share a row at {width}: {beauty:?}, {denoiser:?}"
            );
            assert!(denoiser.right() < width - 8.);
            assert!(caption(&idle, "Loading…").is_none());
            assert_eq!(
                render(&ctx, width, Beauty, None, click(beauty.center())).1,
                None
            );
            assert_eq!(
                render(&ctx, width, Beauty, None, click(denoiser.center())).1,
                Some(Denoiser)
            );
            let (pending, request, next) = render(&ctx, width, Beauty, Some(Denoiser), vec![]);
            assert_eq!(request, None);
            assert_eq!(caption(&pending, "Beauty"), Some(beauty));
            assert_eq!(caption(&pending, "Denoiser"), Some(denoiser));
            assert_eq!(below, next);
            assert_eq!(caption(&pending, "Loading…").is_some(), width > 230.);
            for target in [beauty, denoiser] {
                assert_eq!(
                    render(&ctx, width, Beauty, Some(Denoiser), click(target.center())).1,
                    None
                );
            }
            render(&ctx, width, Denoiser, None, vec![]);
            assert_eq!(
                render(&ctx, width, Denoiser, None, click(beauty.center())).1,
                Some(Beauty)
            );
        }
    }

    #[test]
    fn only_available_passes_appear_and_effects_loading_keeps_the_layout() {
        use PreviewLayer::{Beauty, Effects};
        for width in [180., 260., 560.] {
            for available in [(false, false), (true, false), (false, true), (true, true)] {
                let ctx = Context::default();
                let paint = |current, pending, events| {
                    render_available(&ctx, width, current, pending, available, events)
                };
                let (idle, _, below) = paint(Beauty, None, vec![]);
                let beauty = caption(&idle, "Beauty").unwrap();
                assert_eq!(caption(&idle, "Denoiser").is_some(), available.0);
                let effects = caption(&idle, "Effects");
                assert_eq!(effects.is_some(), available.1);

                if let Some(effects) = effects {
                    assert!(effects.right() < width - 8.);
                    if width >= 260. {
                        assert!(
                            (beauty.center().y - effects.center().y).abs() < 3.,
                            "choices must share a row at {width}: {beauty:?}, {effects:?}"
                        );
                    }
                    assert_eq!(
                        paint(Beauty, None, click(effects.center())).1,
                        Some(Effects)
                    );
                    let (loading, request, next) =
                        paint(Beauty, Some(Effects), click(effects.center()));
                    assert!(request.is_none());
                    assert_eq!(caption(&loading, "Effects"), Some(effects));
                    assert_eq!(below, next);
                    paint(Effects, None, vec![]);
                    assert_eq!(paint(Effects, None, click(beauty.center())).1, Some(Beauty));
                }
            }
        }
    }

    #[test]
    fn native_tab_enter_and_space_activate_alternate_layer() {
        use PreviewLayer::{Beauty, Denoiser};
        let ctx = Context::default();
        let width = 320.;
        render(&ctx, width, Beauty, None, vec![]);
        // Tab selects Beauty, Tab again selects Denoiser. The focused button is activated natively.
        render(&ctx, width, Beauty, None, key(Key::Tab));
        assert_eq!(render(&ctx, width, Beauty, None, key(Key::Enter)).1, None);
        render(&ctx, width, Beauty, None, key(Key::Tab));
        assert_eq!(
            render(&ctx, width, Beauty, None, key(Key::Space)).1,
            Some(Denoiser)
        );
        assert_eq!(
            render(&ctx, width, Beauty, Some(Denoiser), key(Key::Enter)).1,
            None
        );
    }
}

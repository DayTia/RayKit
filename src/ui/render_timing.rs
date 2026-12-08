//! Display-only diagnostics reported by V-Ray for a single CPU frame.
use super::{ACCENT, INK, INSET, SUB, frame, label, render_controls, with_glyph};
use crate::{
    art::Glyph,
    render_timing::{RenderTiming, TimingStage},
};
use eframe::egui::{Align, FontId, Label, Layout, RichText, Ui, vec2};

const CONTROL: &str = "Detailed timing";
const CONTROL_HELP: &str = "Record V-Ray’s stage timings for a single CPU frame.";
const CONTROL_DISABLED: &str =
    "Select CPU and render a single frame to collect timing. Your preference is kept.";
const TITLE: &str = "V-Ray timing";
const LEGEND: &str = "Stage times from the V-Ray log, not an end-to-end runtime. Don’t add the stages together. A reported 0.000 s may be rounded.";

pub(super) fn controls(ui: &mut Ui, enabled: &mut bool, eligible: bool) {
    ui.add_enabled_ui(eligible, |ui| render_controls::check(ui, enabled, CONTROL))
    .inner
    .on_hover_text(CONTROL_HELP)
    .on_disabled_hover_text(CONTROL_DISABLED);
}

pub(super) fn show(ui: &mut Ui, report: &RenderTiming) {
    let rows: Vec<_> = report
        .rows
        .iter()
        .map(|(stage, elapsed)| (stage, format!("{:.3} s", elapsed.as_secs_f64())))
        .collect();

    frame(INSET, 8).show(ui, |ui| {
        let width = ui.available_width();
        ui.set_min_width(width);
        ui.spacing_mut().item_spacing = vec2(8., 4.);
        ui.horizontal_wrapped(|ui| {
            with_glyph(ui, Glyph::Log, TITLE, 14., INK);
            label(ui, &format!("Frame {}", report.frame), 11.5, SUB);
        });

        if rows.is_empty() {
            label(ui, "No stage timing was reported.", 11.5, SUB);
            return;
        }

        // Keep the readouts aligned without forcing long stage names off-screen.
        let value_width = ui
            .fonts(|fonts| {
                rows.iter()
                    .map(|(_, value)| {
                        fonts
                            .layout_no_wrap(value.clone(), FontId::monospace(12.), INK)
                            .size()
                            .x
                    })
                    .fold(55., f32::max)
            })
            .min(width * 0.5);
        for (stage, value) in rows {
            ui.horizontal_top(|ui| {
                let name_width = (ui.available_width() - value_width - 8.).max(0.);
                ui.allocate_ui_with_layout(
                    vec2(name_width, 0.),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.set_width(name_width);
                        ui.add(
                            Label::new(RichText::new(stage.label()).size(12.).color(INK)).wrap(),
                        );
                    },
                );
                ui.allocate_ui_with_layout(
                    vec2(value_width, 0.),
                    Layout::right_to_left(Align::Center),
                    |ui| {
                        ui.set_width(value_width);
                        let tint = if matches!(stage, TimingStage::RenderImage) {
                            ACCENT
                        } else {
                            INK
                        };
                        ui.add(
                            Label::new(RichText::new(&value).monospace().size(12.).color(tint))
                                .truncate(),
                        )
                        .on_hover_text(value.as_str());
                    },
                );
            });
        }
        ui.add_space(2.);
        ui.add(Label::new(RichText::new(LEGEND).size(11.5).color(SUB)).wrap());
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{
        CentralPanel, Context, Event, FullOutput, Modifiers, PointerButton, Pos2, RawInput, Rect,
        Shape,
    };
    use std::time::Duration;

    fn paint(
        ctx: &Context,
        width: f32,
        events: Vec<Event>,
        mut contents: impl FnMut(&mut Ui),
    ) -> FullOutput {
        ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 380.))),
                events,
                ..Default::default()
            },
            |ctx| {
                CentralPanel::default().show(ctx, &mut contents);
            },
        )
    }

    fn caption(output: &FullOutput, expected: &str) -> Rect {
        output
            .shapes
            .iter()
            .find_map(|part| match &part.shape {
                Shape::Text(text)
                    if text.galley.text() == expected
                        && part.clip_rect.contains_rect(text.visual_bounding_rect()) =>
                {
                    Some(text.visual_bounding_rect())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("caption missing or clipped: {expected}"))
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
    fn disabled_control_keeps_the_preference() {
        let ctx = Context::default();
        let mut enabled = false;
        let idle = paint(&ctx, 260., vec![], |ui| controls(ui, &mut enabled, true));
        let point = caption(&idle, CONTROL).center();
        paint(&ctx, 260., click(point), |ui| {
            controls(ui, &mut enabled, true)
        });
        assert!(enabled);

        let disabled = paint(&ctx, 260., vec![], |ui| controls(ui, &mut enabled, false));
        assert_eq!(caption(&disabled, CONTROL).center(), point);
        paint(&ctx, 260., click(point), |ui| {
            controls(ui, &mut enabled, false)
        });
        assert!(enabled);

        paint(&ctx, 260., vec![], |ui| controls(ui, &mut enabled, true));
        paint(&ctx, 260., click(point), |ui| {
            controls(ui, &mut enabled, true)
        });
        assert!(!enabled);
    }

    #[test]
    fn frame_and_every_logged_stage_remain_readable_in_a_244px_column() {
        let stages = [
            TimingStage::SceneRead,
            TimingStage::SceneSetup,
            TimingStage::FrameSetup,
            TimingStage::CompileGeometry,
            TimingStage::BuildAccelerator,
            TimingStage::RenderImage,
            TimingStage::ClearGeometry,
        ];
        let report = RenderTiming {
            frame: 27,
            rows: stages
                .into_iter()
                .zip([1, 20, 300, 4_000, 0, 12_345, 6])
                .map(|(stage, ms)| (stage, Duration::from_millis(ms)))
                .collect(),
        };
        for width in [260., 480., 760.] {
            let ctx = Context::default();
            let output = paint(&ctx, width, vec![], |ui| show(ui, &report));
            caption(&output, TITLE);
            caption(&output, "Frame 27");
            caption(&output, LEGEND);
            let mut previous = 0.;
            let reference_right = caption(&output, "0.000 s").right();
            for (stage, time) in stages.into_iter().zip([
                "0.001 s", "0.020 s", "0.300 s", "4.000 s", "0.000 s", "12.345 s", "0.006 s",
            ]) {
                let name = caption(&output, stage.label());
                let seconds = caption(&output, time);
                assert!(name.top() > previous);
                assert!(
                    name.right() < seconds.left(),
                    "{} crossed the readout",
                    stage.label()
                );
                assert!((seconds.right() - reference_right).abs() < 2.);
                previous = name.bottom();
            }
        }
    }

    #[test]
    fn empty_report_does_not_synthesize_an_elapsed_time() {
        let report = RenderTiming {
            frame: 0,
            rows: Vec::new(),
        };
        let output = paint(&Context::default(), 260., vec![], |ui| show(ui, &report));
        caption(&output, "Frame 0");
        caption(&output, "No stage timing was reported.");
    }
}

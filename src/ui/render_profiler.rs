//! The local-render profiler selector; it does not launch work or open the trace.
use super::{Glyph, INK, INSET, SUB, WARN, frame, render_controls, with_glyph};
use crate::core::RenderProfiler;
use eframe::egui::{Label, RichText, Ui};

#[cfg(test)]
use eframe::egui::vec2;

const MODES: [RenderProfiler; 3] = [
    RenderProfiler::Off,
    RenderProfiler::System,
    RenderProfiler::All,
];

pub(super) fn show(ui: &mut Ui, mode: &mut RenderProfiler, single_frame: bool, cpu_selected: bool) {
    let allowed = single_frame && cpu_selected;
    frame(INSET, 8).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 4.;
        let options = MODES.map(|option| {
            let enabled = allowed || option == RenderProfiler::Off;
            render_controls::Choice {
                enabled,
                hint: if enabled { mode_help(option) } else { gate_hint(single_frame, cpu_selected, false) },
                ..render_controls::Choice::new(option, mode_label(option))
            }
        });
        if let Some(next) = render_controls::labeled_choices(ui, 240.,
            |ui| with_glyph(ui, Glyph::Pulse, "Render profiler", 13., INK),
            "render-profiler", *mode, &options,
        ) {
            *mode = next;
        }
        let blocked = !allowed && *mode != RenderProfiler::Off;
        ui.add(
            Label::new(
                RichText::new(gate_hint(single_frame, cpu_selected, blocked))
                    .size(11.5)
                    .color(if blocked { WARN } else { SUB }),
            )
            .wrap(),
        );
        ui.add(
            Label::new(
                RichText::new(
                    "Saves <name>.profile.json beside the EXR, without replacing an existing file.",
                )
                .size(11.5)
                .color(SUB),
            )
            .wrap(),
        );
    });
}

fn mode_label(mode: RenderProfiler) -> &'static str {
    match mode {
        RenderProfiler::Off => "Off",
        RenderProfiler::System => "System",
        RenderProfiler::All => "All",
    }
}

fn mode_help(mode: RenderProfiler) -> &'static str {
    match mode {
        RenderProfiler::Off => "Render without recording a trace.",
        RenderProfiler::System => "Record system events in a JSON trace.",
        RenderProfiler::All => "Record all supported events in a JSON trace.",
    }
}

fn gate_hint(single_frame: bool, cpu_selected: bool, blocked: bool) -> &'static str {
    match (single_frame, cpu_selected, blocked) {
        (true, true, _) => "CPU profiling can slow a render.",
        (true, false, false) => "Select CPU explicitly to enable profiling.",
        (true, false, true) => "Select CPU or turn profiling Off before rendering.",
        (false, true, false) => "Profiling is available for single-frame renders only.",
        (false, true, true) => "Select a single frame or turn profiling Off before rendering.",
        (false, false, false) => "Select CPU and a single frame to enable profiling.",
        (false, false, true) => "Select CPU and a single frame, or turn profiling Off.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{
        CentralPanel, Context, Event, FullOutput, Modifiers, PointerButton, Pos2, RawInput, Rect,
        Shape,
    };

    fn render(
        ctx: &Context,
        width: f32,
        mode: &mut RenderProfiler,
        single: bool,
        cpu: bool,
        events: Vec<Event>,
    ) -> FullOutput {
        ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 180.))),
                events,
                ..Default::default()
            },
            |ctx| {
                CentralPanel::default().show(ctx, |ui| show(ui, mode, single, cpu));
            },
        )
    }

    fn caption(output: &FullOutput, needle: &str) -> Rect {
        output
            .shapes
            .iter()
            .find_map(|clipped| {
                let Shape::Text(text) = &clipped.shape else {
                    return None;
                };
                let bounds = text.visual_bounding_rect();
                (text.galley.text() == needle && clipped.clip_rect.contains_rect(bounds))
                    .then_some(bounds)
            })
            .unwrap_or_else(|| panic!("fully visible caption missing: {needle}"))
    }

    fn click(pos: Pos2) -> Vec<Event> {
        let event = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        vec![Event::PointerMoved(pos), event(true), event(false)]
    }

    #[test]
    fn profiler_stays_readable_at_compact_and_normal_widths() {
        for width in [300., 480., 900.] {
            let ctx = Context::default();
            let mut mode = RenderProfiler::System;
            for (single, cpu) in [(true, true), (true, false), (false, true), (false, false)] {
                let output = render(&ctx, width, &mut mode, single, cpu, Vec::new());
                let title = caption(&output, "Render profiler");
                for label in ["Off", "System", "All"] {
                    let bounds = caption(&output, label);
                    assert!(
                        (bounds.center().y - title.center().y).abs() < 3.,
                        "{label} {bounds:?} vs title {title:?} at width {width}"
                    );
                }
                caption(&output, gate_hint(single, cpu, !single || !cpu));
                caption(
                    &output,
                    "Saves <name>.profile.json beside the EXR, without replacing an existing file.",
                );
                assert_eq!(mode, RenderProfiler::System);
            }
        }
    }

    #[test]
    fn ineligible_modes_do_not_activate_but_off_is_always_reachable() {
        for (single, cpu) in [(true, false), (false, true), (false, false)] {
            let ctx = Context::default();
            let mut mode = RenderProfiler::System;
            let first = render(&ctx, 330., &mut mode, single, cpu, Vec::new());
            let all = caption(&first, "All").center();
            let next = render(&ctx, 330., &mut mode, single, cpu, click(all));
            assert_eq!(mode, RenderProfiler::System);
            let off = caption(&next, "Off").center();
            render(&ctx, 330., &mut mode, single, cpu, click(off));
            assert_eq!(mode, RenderProfiler::Off);
        }
    }

    #[test]
    fn explicit_cpu_single_frame_can_choose_system_or_all() {
        let ctx = Context::default();
        let mut mode = RenderProfiler::Off;
        let first = render(&ctx, 330., &mut mode, true, true, Vec::new());
        let system = caption(&first, "System").center();
        let next = render(&ctx, 330., &mut mode, true, true, click(system));
        assert_eq!(mode, RenderProfiler::System);
        let all = caption(&next, "All").center();
        render(&ctx, 330., &mut mode, true, true, click(all));
        assert_eq!(mode, RenderProfiler::All);
    }
}

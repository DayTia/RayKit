//! Last recognized V-Ray server log activity, not render progress or throughput.
use super::{ACCENT, INK, INSET, SUB, frame, with_glyph};
use crate::{art::Glyph, server::ServerActivity};
use eframe::egui::{Label, RichText, Ui, vec2};
use std::time::Duration;

const TITLE: &str = "Last confirmed activity";
const SOURCE_HELP: &str = "The last recognized message in the V-Ray server log. This is not a live progress or transfer-speed measurement.";
const OFFLINE_HELP: &str = "Look in the transcript for earlier V-Ray messages.";
const AWAITING_HELP: &str = "RayKit has not recognized an activity message in the server log yet.";

fn event_copy(event: &ServerActivity) -> (&'static str, &'static str) {
    match event {
        ServerActivity::Waiting => (
            "Waiting for a render job",
            "V-Ray reported it was waiting for a job.",
        ),
        ServerActivity::ReceivingScene => (
            "Scene transfer reported",
            "V-Ray reported receiving scene data. The log does not measure speed or confirm the transfer has finished.",
        ),
        ServerActivity::PreparingScene => (
            "Scene preparation",
            "V-Ray reported preparing the scene. The log does not confirm preparation has finished.",
        ),
        ServerActivity::FrameStarted => (
            "Frame started",
            "V-Ray logged the start of a frame. It does not mean any buckets have finished.",
        ),
        ServerActivity::RaysReported => (
            "Render work reported",
            "V-Ray reported a positive ray count. This does not say how far the render has progressed.",
        ),
    }
}

/// The next repaint lands at the next displayed age boundary, even if the log is quiet.
fn age_readout(age: Duration) -> (String, Duration) {
    let seconds = age.as_secs();
    let (unit, suffix) = match seconds {
        0..=59 => (1, "s"),
        60..=3599 => (60, "min"),
        3600..=86399 => (3600, "h"),
        _ => (86400, "d"),
    };
    let text = if seconds == 0 {
        "Just logged".into()
    } else {
        format!("{} {suffix} ago", seconds / unit)
    };
    let until_next = Duration::from_secs(unit - seconds % unit)
        - Duration::from_nanos(age.subsec_nanos().into());
    (text, until_next)
}

pub(super) fn show(ui: &mut Ui, activity: Option<(ServerActivity, Duration)>, online: bool) {
    let event = activity.as_ref().map(|(event, _)| event_copy(event));
    let (status, help, tint) = match (online, event) {
        (false, _) => ("Server offline", OFFLINE_HELP, SUB),
        (true, None) => ("Awaiting server log", AWAITING_HELP, SUB),
        (true, Some((title, hint))) => (title, hint, ACCENT),
    };

    frame(INSET, 8).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.spacing_mut().item_spacing = vec2(8., 4.);
        ui.horizontal_wrapped(|ui| {
            with_glyph(ui, Glyph::Log, TITLE, 13., INK);
            ui.add(Label::new(RichText::new(status).size(13.).color(tint)).extend())
                .on_hover_text(help);

            if !online {
                if let Some((title, hint)) = event {
                    ui.add(
                        Label::new(
                            RichText::new(format!("Last logged: {title}"))
                                .size(11.5)
                                .color(SUB),
                        )
                        .wrap(),
                    )
                    .on_hover_text(hint);
                }
            }
            if let Some((_, age)) = activity {
                let (text, refresh_after) = age_readout(age);
                let age = ui
                    .add(Label::new(RichText::new(text).size(11.5).color(SUB)).extend())
                    .on_hover_text("Time since this message was logged.");
                if ui.is_rect_visible(age.rect) {
                    ui.ctx().request_repaint_after(refresh_after);
                }
            }
        })
        .response
        .on_hover_text(SOURCE_HELP);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{CentralPanel, Context, FullOutput, Pos2, RawInput, Rect, Shape};

    #[test]
    fn age_readout_updates_at_displayed_boundaries() {
        for (elapsed, label, next_ms) in [
            (0, "Just logged", 1000),
            (1500, "1 s ago", 500),
            (59999, "59 s ago", 1),
            (60000, "1 min ago", 60000),
            (3599999, "59 min ago", 1),
            (3600000, "1 h ago", 3600000),
            (86400000, "1 d ago", 86400000),
        ] {
            let (actual_label, next) = age_readout(Duration::from_millis(elapsed));
            assert_eq!(actual_label, label);
            assert_eq!(next, Duration::from_millis(next_ms));
        }
    }

    fn paint(width: f32, activity: Option<(ServerActivity, Duration)>, online: bool) -> FullOutput {
        let ctx = Context::default();
        ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 200.))),
                ..Default::default()
            },
            |ctx| {
                CentralPanel::default().show(ctx, |ui| show(ui, activity, online));
            },
        )
    }

    fn caption(output: &FullOutput, expected: &str) -> Option<Rect> {
        output.shapes.iter().find_map(|part| match &part.shape {
            Shape::Text(text)
                if text.galley.text() == expected
                    && part.clip_rect.contains_rect(text.visual_bounding_rect()) =>
            {
                Some(text.visual_bounding_rect())
            }
            _ => None,
        })
    }

    #[test]
    fn age_and_all_confirmed_events_fit_in_a_compact_strip() {
        use ServerActivity::*;
        for width in [220., 420., 660., 1100.] {
            for (event, name) in [
                (Waiting, "Waiting for a render job"),
                (ReceivingScene, "Scene transfer reported"),
                (PreparingScene, "Scene preparation"),
                (FrameStarted, "Frame started"),
                (RaysReported, "Render work reported"),
            ] {
                let output = paint(width, Some((event, Duration::from_secs(62))), true);
                let bounds = [TITLE, name, "1 min ago"].map(|text| {
                    caption(&output, text)
                        .unwrap_or_else(|| panic!("{text} is clipped at width {width}"))
                });
                if width >= 420. {
                    assert!(
                        (bounds[2].center().y - bounds[0].center().y).abs() < 4.,
                        "at width {width}, {name}: {bounds:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn offline_history_never_looks_like_a_current_render() {
        let output = paint(
            420.,
            Some((ServerActivity::FrameStarted, Duration::from_secs(9))),
            false,
        );
        assert!(caption(&output, "Server offline").is_some());
        assert!(caption(&output, "Last logged: Frame started").is_some());
        assert!(caption(&output, "9 s ago").is_some());
        assert!(caption(&output, "Frame started").is_none());
        let empty = paint(420., None, true);
        assert!(caption(&empty, "Awaiting server log").is_some());
        assert!(caption(&empty, "Just logged").is_none());
        let offline = paint(420., None, false);
        assert!(caption(&offline, "Server offline").is_some());
        assert!(caption(&offline, "Awaiting server log").is_none());
    }
}

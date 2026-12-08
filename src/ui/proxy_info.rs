//! Read-only VRMesh metadata presentation. The caller owns file and job handling.
use super::{ACCENT, INK, INSET, SUB, WARN, btn, frame, label, with_glyph};
use crate::{art::Glyph, proxy_info::Info};
use eframe::egui::{Align, Label, Layout, RichText, Spinner, Ui, vec2};
use std::path::Path;

const TITLE: &str = "Inspect VRMesh";
const HINT: &str = "Read metadata from one .vrmesh using the selected V-Ray installation. The file stays unchanged.";
const PREVIEW_HINT: &str =
    "Preview triangles are listed as a count. This inspector doesn’t display a 3D preview.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Browse,
    Inspect,
}

#[derive(Clone, Copy)]
pub(super) enum Status<'a> {
    Idle,
    Reading,
    Ready(&'a Info),
    Failed(&'a str),
}

pub(super) fn show(
    ui: &mut Ui,
    file: Option<&Path>,
    status: Status<'_>,
    available: bool,
) -> Option<Action> {
    let reading = matches!(status, Status::Reading);
    let valid_source = file
        .and_then(Path::extension)
        .is_some_and(|ext| ext.eq_ignore_ascii_case("vrmesh"));
    let name = file.and_then(Path::file_name).map(|name| {
        name.to_string_lossy()
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or_default()
            .to_owned()
    });

    frame(INSET, 9)
        .show(ui, |ui| {
            let mut action = None;
            ui.set_min_width(ui.available_width());
            ui.spacing_mut().item_spacing = vec2(8., 5.);
            with_glyph(ui, Glyph::Inspect, TITLE, 15., INK);
            note(ui, HINT);
            ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add_enabled_ui(!reading, |ui| btn(ui, "Browse", Glyph::Folder, false))
                    .inner
                    .on_hover_text("Choose one .vrmesh file.")
                    .on_disabled_hover_text("Wait for the current inspection to finish.")
                    .clicked()
                {
                    action = Some(Action::Browse);
                }
                let caption = name.as_deref().unwrap_or("Choose a .vrmesh file");
                ui.allocate_ui_with_layout(
                    vec2(ui.available_width().max(0.), 27.),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.add(
                            Label::new(RichText::new(caption).size(12.5).color(if name.is_some() {
                                INK
                            } else {
                                SUB
                            }))
                            .truncate(),
                        )
                        .on_hover_text(caption);
                    },
                );
            });
            });

            let blocked = if reading {
                Some("Wait for the current inspection to finish.")
            } else if !available {
                Some("Select a V-Ray installation with VRMesh inspection support.")
            } else if !valid_source {
                Some("Choose a .vrmesh file before inspecting.")
            } else {
                None
            };
            ui.horizontal_wrapped(|ui| {
                if ui.add_enabled_ui(blocked.is_none(), |ui| {
                    btn(ui, "Inspect", Glyph::Inspect, true)
                })
                .inner
                .on_hover_text("Read the file’s metadata without opening a V-Ray window.")
                .on_disabled_hover_text(blocked.unwrap_or_default())
                .clicked()
                {
                    action = Some(Action::Inspect);
                }
                if reading {
                    ui.add(Spinner::new().size(13.).color(ACCENT));
                    label(ui, "Reading metadata…", 11.5, SUB);
                }
            });

            match status {
                Status::Idle if !available => {
                    note(ui, "Select a V-Ray installation with VRMesh inspection support.");
                }
                Status::Idle | Status::Reading => {}
                Status::Ready(info) => show_info(ui, info),
                Status::Failed(_detail) => {
                    // The adapter's error may contain vendor output or a local path.
                    ui.add(
                        Label::new(
                            RichText::new("Could not read VRMesh metadata. Check the file and the selected V-Ray installation.")
                                .size(12.)
                                .color(WARN),
                        ).wrap(),
                    );
                }
            }
            action
        })
        .inner
}

fn note(ui: &mut Ui, text: &str) {
    ui.add(Label::new(RichText::new(text).size(11.5).color(SUB)).wrap());
}

fn show_info(ui: &mut Ui, info: &Info) {
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = 19.;
        ui.spacing_mut().item_spacing.y = 4.;
        ui.add_space(3.);
        label(ui, "Mesh metadata", 13., INK);
        for (name, count) in [
            ("Frames", Some(info.frames)),
            ("Voxels", Some(info.voxels)),
            ("Triangles", Some(info.triangles)),
            ("Preview triangles", info.preview_triangles),
        ] {
            count_row(ui, name, count);
        }
        note(ui, PREVIEW_HINT);

        ui.add_space(3.);
        if let Some((min, max)) = info.bounds {
            label(ui, "Bounds", 13., INK);
            bound_row(ui, "Axis", "Min", "Max", true);
            for (index, axis) in ["X", "Y", "Z"].into_iter().enumerate() {
                let min = format_bound(min[index]);
                let max = format_bound(max[index]);
                bound_row(ui, axis, &min, &max, false);
            }
        } else {
            note(ui, "Bounds not reported.");
        }
    });
}

fn grouped(value: u64) -> String {
    let digits = value.to_string();
    let mut groups = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, digit) in digits.chars().enumerate() {
        if i != 0 && (digits.len() - i).is_multiple_of(3) {
            groups.push(',');
        }
        groups.push(digit);
    }
    groups
}

fn count_row(ui: &mut Ui, name: &str, value: Option<u64>) {
    let text = value.map(grouped).unwrap_or_else(|| "Not reported".into());
    let show_value = |ui: &mut Ui| {
        ui.label(
            RichText::new(&text)
                .size(12.)
                .color(if value.is_some() { INK } else { SUB }),
        );
    };
    let font = eframe::egui::FontId::proportional(12.);
    let both_widths = ui.fonts(|fonts| {
        fonts
            .layout_no_wrap(name.into(), font.clone(), SUB)
            .size()
            .x
            + fonts.layout_no_wrap(text.clone(), font, INK).size().x
    });
    if ui.available_width() >= both_widths + 12. {
        ui.horizontal(|ui| {
            label(ui, name, 12., SUB);
            ui.with_layout(Layout::right_to_left(Align::Center), show_value);
        });
    } else {
        label(ui, name, 12., SUB);
        ui.horizontal(|ui| ui.with_layout(Layout::right_to_left(Align::Center), show_value));
    }
}

fn format_bound(value: f64) -> String {
    if !value.is_finite() {
        return "Unavailable".into();
    }
    if value == 0.0 {
        return "0".into();
    }
    if value.abs() >= 1e6 || value.abs() < 0.001 {
        format!("{value:.3e}")
    } else {
        format!("{value:.3}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_owned()
    }
}

fn bound_row(ui: &mut Ui, axis: &str, min: &str, max: &str, heading: bool) {
    ui.horizontal(|ui| {
        let gap = ui.spacing().item_spacing.x;
        let axis_width = 33.;
        let value_width = ((ui.available_width() - axis_width - gap * 2.) * 0.5).max(0.);
        ui.allocate_ui_with_layout(
            vec2(axis_width, 0.),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.set_width(axis_width);
                label(ui, axis, 11.5, SUB);
            },
        );
        for value in [min, max] {
            ui.allocate_ui_with_layout(
                vec2(value_width, 0.),
                Layout::right_to_left(Align::Center),
                |ui| {
                    ui.set_width(value_width);
                    let text = RichText::new(value).size(11.5);
                    let text = if heading {
                        text.color(SUB)
                    } else {
                        text.monospace().color(INK)
                    };
                    ui.add(Label::new(text).truncate()).on_hover_text(value);
                },
            );
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{
        CentralPanel, Context, Event, FullOutput, Modifiers, PointerButton, Pos2, RawInput, Rect,
        Shape,
    };

    fn paint(
        ctx: &Context,
        file: Option<&Path>,
        status: Status<'_>,
        available: bool,
        events: Vec<Event>,
    ) -> (FullOutput, Option<Action>) {
        let mut action = None;
        let output = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(260., 590.))),
                events,
                ..Default::default()
            },
            |ctx| {
                CentralPanel::default().show(ctx, |ui| action = show(ui, file, status, available));
            },
        );
        (output, action)
    }

    fn caption(output: &FullOutput, name: &str) -> Rect {
        output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                Shape::Text(text)
                    if text.galley.text() == name
                        && shape.clip_rect.contains_rect(text.visual_bounding_rect()) =>
                {
                    Some(text.visual_bounding_rect())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("Caption missing or clipped: {name}"))
    }

    fn elided(output: &FullOutput, text: &str) -> bool {
        output.shapes.iter().any(|shape| {
            matches!(&shape.shape, Shape::Text(shape) if shape.galley.text() == text && shape.galley.elided)
        })
    }

    fn avoids(output: &FullOutput, text: &str) -> bool {
        !output.shapes.iter().any(|shape| {
            matches!(&shape.shape, Shape::Text(shape) if shape.galley.text().contains(text))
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

    #[test]
    fn chooser_and_inspector_require_explicit_clicks_and_obey_readiness() {
        let ctx = Context::default();
        let (idle, action) = paint(&ctx, None, Status::Idle, true, vec![]);
        assert_eq!(action, None);
        let browse = caption(&idle, "Browse").center();
        let inspect = caption(&idle, "Inspect").center();
        assert_eq!(
            paint(&ctx, None, Status::Idle, true, click(browse)).1,
            Some(Action::Browse)
        );
        assert_eq!(
            paint(&ctx, None, Status::Idle, true, click(inspect)).1,
            None
        );

        let file = Some(Path::new("D:/Studio/surface.VRMESH"));
        let (idle, action) = paint(&ctx, file, Status::Idle, true, vec![]);
        assert_eq!(action, None);
        let inspect = caption(&idle, "Inspect").center();
        assert_eq!(
            paint(&ctx, file, Status::Idle, true, click(inspect)).1,
            Some(Action::Inspect)
        );
        assert_eq!(
            paint(&ctx, file, Status::Idle, false, click(inspect)).1,
            None
        );
        let wrong = Some(Path::new("D:/Studio/surface.obj"));
        assert_eq!(
            paint(&ctx, wrong, Status::Idle, true, click(inspect)).1,
            None
        );
        let (reading, request) = paint(&ctx, file, Status::Reading, true, click(inspect));
        caption(&reading, "Reading metadata…");
        assert_eq!(request, None);
        assert_eq!(
            paint(&ctx, file, Status::Reading, true, click(browse)).1,
            None
        );
    }

    #[test]
    fn narrow_panel_fits_counts_bounds_and_basename_without_personal_paths() {
        let ctx = Context::default();
        let name = "furniture-with-a-very-long-client-specific-proxy-filename.vrmesh";
        let path = format!(r"C:\Users\PrivateFolder\{name}");
        let info = Info {
            frames: 2,
            voxels: 44,
            triangles: 12_345,
            preview_triangles: Some(156),
            bounds: Some(([-2.0, -0.75, -1e-308], [0.0, 2.125, 1e308])),
        };
        let (visible, _) = paint(
            &ctx,
            Some(Path::new(&path)),
            Status::Ready(&info),
            true,
            vec![],
        );
        assert!(caption(&visible, name).right() < caption(&visible, "Browse").left());
        assert!(elided(&visible, name));
        for text in [
            TITLE,
            "Frames",
            "Voxels",
            "Triangles",
            "12,345",
            "Preview triangles",
            "156",
            "Bounds",
            "Min",
            "Max",
            "X",
            "Y",
            "Z",
            "-0.75",
            "2.125",
            "1.000e308",
            PREVIEW_HINT,
        ] {
            caption(&visible, text);
            assert!(!elided(&visible, text), "{text} should not be truncated");
        }
        assert!(avoids(&visible, "PrivateFolder"));
    }

    #[test]
    fn unknown_metadata_is_not_zero_and_failures_hide_vendor_details() {
        let ctx = Context::default();
        let info = Info {
            frames: 1,
            voxels: 1,
            triangles: u64::MAX,
            preview_triangles: None,
            bounds: None,
        };
        let (output, _) = paint(&ctx, None, Status::Ready(&info), true, vec![]);
        caption(&output, "18,446,744,073,709,551,615");
        caption(&output, "Not reported");
        caption(&output, "Bounds not reported.");
        let (failed, _) = paint(
            &ctx,
            None,
            Status::Failed("Vendor trace C:/Users/PrivateFolder/object.vrmesh"),
            true,
            vec![],
        );
        caption(
            &failed,
            "Could not read VRMesh metadata. Check the file and the selected V-Ray installation.",
        );
        assert!(avoids(&failed, "PrivateFolder"));
    }
}

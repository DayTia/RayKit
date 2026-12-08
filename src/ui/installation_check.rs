//! An explicit tool availability check for the selected V-Ray installation.
use super::{
    ACCENT, CARD, INK, INSET, QUIET, SEL, SUB, SUCCESS, WARN, btn, frame, label, with_glyph,
};
use crate::{
    art::{self, Glyph},
    installation_check::{Report, ToolCheck},
};
use eframe::egui::*;

pub(super) enum InstallCheckState<'a> {
    Idle,
    Running,
    Done(&'a Report),
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum InstallAction {
    #[default]
    None,
    Run,
    Copy,
    Save,
}

/// Paint both tool checkpoints and offer report actions only after a check returns.
pub(super) fn show(
    ui: &mut Ui,
    state: &InstallCheckState<'_>,
    ready: bool,
    export_busy: bool,
    dialog_busy: bool,
) -> InstallAction {
    let running = matches!(state, InstallCheckState::Running);
    frame(CARD, 12)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.;
            let run = ui
                .horizontal(|ui| {
                    with_glyph(ui, Glyph::Inspect, "Installation check", 17., INK);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_enabled_ui(ready && !running, |ui| {
                            btn(ui, "Run check", Glyph::Check, false)
                        })
                        .inner
                        .on_hover_text("Read the selected tools' version and help output.")
                        .on_disabled_hover_text(if running {
                            "This installation check is already running."
                        } else {
                            "Choose a V-Ray installation first."
                        })
                        .clicked()
                    })
                    .inner
                })
                .inner;
            label(
                ui,
                "Version and advertised options only. No license, GPU, or render test.",
                11.5,
                SUB,
            );
            checkpoint(ui, "V-Ray Standalone", "render", describe(state, true));
            checkpoint(ui, "Denoiser", "denoise", describe(state, false));
            let report_action = if matches!(state, InstallCheckState::Done(_)) {
                report_controls(ui, export_busy, dialog_busy)
            } else {
                InstallAction::None
            };
            if run {
                InstallAction::Run
            } else {
                report_action
            }
        })
        .inner
}

fn report_controls(ui: &mut Ui, export_busy: bool, dialog_busy: bool) -> InstallAction {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 8.;
        let copy = super::drawn_button(ui, "Copy report", false, |ui, rect, color| {
            let painter = ui.painter();
            let stroke = Stroke::new(1.35_f32, color);
            let front = Rect::from_center_size(rect.center() + vec2(2., 2.), vec2(8., 9.));
            let rear = front.translate(vec2(-4., -4.));
            painter.add(Shape::line(
                vec![
                    rear.left_bottom(),
                    rear.left_top(),
                    rear.right_top(),
                    rear.right_top() + vec2(0., 2.),
                ],
                stroke,
            ));
            painter.rect_stroke(front, 1.5, stroke, StrokeKind::Inside);
        })
        .on_hover_text("Copy the short version and options report.")
        .clicked();
        let save = ui
            .add_enabled_ui(!export_busy && !dialog_busy, |ui| {
                btn(ui, "Save TXT", Glyph::Save, false)
            })
            .inner
            .on_hover_text("Save the same report as a plain-text file.")
            .on_disabled_hover_text(if export_busy {
                "A report is already being saved."
            } else {
                "Close the other file dialog before saving."
            })
            .clicked();
        label(ui, "No installation paths or raw tool output.", 11.5, SUB);
        if copy {
            InstallAction::Copy
        } else if save {
            InstallAction::Save
        } else {
            InstallAction::None
        }
    })
    .inner
}

struct Checkpoint {
    state: &'static str,
    detail: String,
    tone: Color32,
}

fn describe(state: &InstallCheckState<'_>, renderer: bool) -> Checkpoint {
    fn result(state: &'static str, detail: impl Into<String>, tone: Color32) -> Checkpoint {
        Checkpoint {
            state,
            detail: detail.into(),
            tone,
        }
    }

    use InstallCheckState::*;
    match state {
        Idle => result(
            "Not checked",
            if renderer {
                "Version not read."
            } else {
                "Help options not read."
            },
            QUIET,
        ),
        Running => result(
            "Checking…",
            if renderer {
                "Reading the version reported by the executable."
            } else {
                "Reading the options listed by the executable."
            },
            ACCENT,
        ),
        Done(report) => match if renderer {
            &report.renderer
        } else {
            &report.denoiser
        } {
            ToolCheck::Missing => result(
                "Not found",
                "Executable not found in the selected installation.",
                QUIET,
            ),
            ToolCheck::Error(reason) => result("Check failed", reason.as_str(), WARN),
            ToolCheck::Renderer { version } if version.trim().is_empty() => result(
                "Responded",
                "The executable responded but did not report a version.",
                SUB,
            ),
            ToolCheck::Renderer { version } => {
                result("Version read", format!("Version {version}"), SUCCESS)
            }
            ToolCheck::Denoiser {
                engines,
                temporal,
                upscale,
                prefilter,
                hidden_preview,
                render_elements,
            } => {
                let mut flags = engines
                    .iter()
                    .map(|&name| match name {
                        "vray" => "V-Ray",
                        "nvidia" => "NVIDIA AI",
                        "intel" => "Intel OIDN",
                        other => other,
                    })
                    .collect::<Vec<_>>();
                for (enabled, title) in [
                    (*temporal, "Temporal"),
                    (*upscale, "Upscale"),
                    (*prefilter, "Prefilter"),
                    (*hidden_preview, "Hide preview"),
                    (*render_elements, "Select elements"),
                ] {
                    if enabled {
                        flags.push(title);
                    }
                }
                let advertised = if flags.is_empty() {
                    "Help responded. No known options were advertised.".to_owned()
                } else {
                    format!("Advertised: {}", flags.join(" · "))
                };
                result("Help read", advertised, SUCCESS)
            }
        },
    }
}

fn checkpoint(ui: &mut Ui, title: &str, icon: &str, row: Checkpoint) {
    frame(INSET, 7).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 2.;
        ui.horizontal(|ui| {
            let (plate, _) = ui.allocate_exact_size(vec2(25., 25.), Sense::hover());
            if icon == "denoise" {
                super::utility_library::utility_icon(ui.painter(), icon, plate);
            } else {
                ui.painter().rect_filled(plate, 6, super::mix(INSET, ACCENT, 0.20));
                art::glyph(ui, Glyph::Frame, plate.shrink(5.), ACCENT);
            }
            label(ui, title, 14., INK);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let (slot, response) = ui.allocate_exact_size(vec2(100., 23.), Sense::hover());
                ui.painter().rect_filled(slot, 6, SEL);
                ui.painter().text(
                    slot.center(),
                    Align2::CENTER_CENTER,
                    row.state,
                    FontId::proportional(11.5),
                    row.tone,
                );
                response.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, row.state));
            });
        });
        ui.scope(|ui| {
            ui.indent("installation-check-detail", |ui| {
                ui.add(Label::new(RichText::new(&row.detail).size(11.5).color(SUB)).truncate())
                    .on_hover_text(&row.detail);
            });
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report() -> Report {
        Report {
            renderer: ToolCheck::Renderer {
                version: "7.10.45".into(),
            },
            denoiser: ToolCheck::Denoiser {
                engines: vec!["vray", "nvidia", "intel"],
                temporal: true,
                upscale: true,
                prefilter: true,
                hidden_preview: true,
                render_elements: false,
            },
        }
    }

    #[test]
    fn checkpoint_details_reflect_observed_outputs_and_options() {
        let report = report();
        assert_eq!(
            describe(&InstallCheckState::Done(&report), true).state,
            "Version read"
        );
        assert!(
            describe(&InstallCheckState::Done(&report), false)
                .detail
                .contains("NVIDIA AI")
        );
        let limited = Report {
            renderer: ToolCheck::Missing,
            denoiser: ToolCheck::Denoiser {
                engines: vec!["Intel OIDN"],
                temporal: false,
                upscale: false,
                prefilter: true,
                hidden_preview: false,
                render_elements: false,
            },
        };
        assert_eq!(
            describe(&InstallCheckState::Done(&limited), true).state,
            "Not found"
        );
        assert_eq!(
            describe(&InstallCheckState::Done(&limited), false).detail,
            "Advertised: Intel OIDN · Prefilter"
        );
        let failed = Report {
            renderer: ToolCheck::Error("The tool did not respond.".into()),
            denoiser: ToolCheck::Missing,
        };
        assert_eq!(
            describe(&InstallCheckState::Done(&failed), true).detail,
            "The tool did not respond."
        );
        assert_eq!(
            describe(&InstallCheckState::Done(&failed), false).state,
            "Not found"
        );
    }

    #[test]
    fn shows_both_checkpoint_rows_and_only_accepts_an_explicit_ready_click() {
        for size in [vec2(660., 470.), vec2(1100., 730.)] {
            let ctx = Context::default();
            let report = report();
            let mut t = 0.;
            let mut draw =
                |state: InstallCheckState<'_>, ready, export_busy, dialog_busy, events| {
                    t += 0.04;
                    let mut action = InstallAction::None;
                    let output = ctx.run(
                        RawInput {
                            time: Some(t),
                            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                            events,
                            ..Default::default()
                        },
                        |ctx| {
                            CentralPanel::default().show(ctx, |ui| {
                                action = show(ui, &state, ready, export_busy, dialog_busy);
                            });
                        },
                    );
                    (output, action)
                };
            let find = |frame: &FullOutput, sought: &str| {
                frame
                    .shapes
                    .iter()
                    .find_map(|clipped| match &clipped.shape {
                        Shape::Text(text)
                            if text.galley.text().contains(sought)
                                && clipped.clip_rect.contains_rect(text.visual_bounding_rect()) =>
                        {
                            Some(text.visual_bounding_rect())
                        }
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("missing or clipped '{sought}' at {size:?}"))
            };
            let (initial, clicked) = draw(InstallCheckState::Idle, true, false, false, vec![]);
            assert_eq!(clicked, InstallAction::None);
            for label in [
                "Installation check",
                "V-Ray Standalone",
                "Denoiser",
                "Not checked",
                "No license, GPU, or render test.",
            ] {
                find(&initial, label);
            }
            let run = find(&initial, "Run check").center();
            let click = |pos| {
                let event = |pressed| Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                };
                vec![Event::PointerMoved(pos), event(true), event(false)]
            };
            let (_, ready_clicked) = draw(InstallCheckState::Idle, true, false, false, click(run));
            assert_eq!(ready_clicked, InstallAction::Run);
            draw(
                InstallCheckState::Running,
                true,
                false,
                false,
                vec![Event::PointerGone],
            );
            let (checking, running_clicked) =
                draw(InstallCheckState::Running, true, false, false, click(run));
            find(&checking, "Checking…");
            assert_eq!(running_clicked, InstallAction::None);
            for frame in [&initial, &checking] {
                assert!(!frame.shapes.iter().any(|clipped| matches!(&clipped.shape,
                    Shape::Text(text) if ["Copy report", "Save TXT"].contains(&text.galley.text())
                )));
            }
            draw(
                InstallCheckState::Idle,
                false,
                false,
                false,
                vec![Event::PointerGone],
            );
            let (_, no_root_clicked) =
                draw(InstallCheckState::Idle, false, false, false, click(run));
            assert_eq!(no_root_clicked, InstallAction::None);
            let (done, started) = draw(
                InstallCheckState::Done(&report),
                true,
                false,
                false,
                vec![Event::PointerGone],
            );
            assert_eq!(started, InstallAction::None);
            for caption in [
                "Version 7.10.45",
                "Version read",
                "Help read",
                "NVIDIA AI",
                "Intel OIDN",
                "Temporal",
                "Upscale",
                "Prefilter",
                "Hide preview",
                "No installation paths or raw tool output.",
            ] {
                find(&done, caption);
            }
            assert_eq!(find(&initial, "Denoiser"), find(&done, "Denoiser"));
            let copy = find(&done, "Copy report").center();
            let save = find(&done, "Save TXT").center();
            for (export_busy, dialog_busy) in [(false, false), (true, false), (false, true)] {
                draw(
                    InstallCheckState::Done(&report),
                    true,
                    export_busy,
                    dialog_busy,
                    vec![Event::PointerGone],
                );
                let (_, copy_clicked) = draw(
                    InstallCheckState::Done(&report),
                    true,
                    export_busy,
                    dialog_busy,
                    click(copy),
                );
                assert_eq!(copy_clicked, InstallAction::Copy);
                let (_, save_clicked) = draw(
                    InstallCheckState::Done(&report),
                    true,
                    export_busy,
                    dialog_busy,
                    click(save),
                );
                assert_eq!(
                    save_clicked,
                    if export_busy || dialog_busy {
                        InstallAction::None
                    } else {
                        InstallAction::Save
                    }
                );
            }
            let failed = Report {
                renderer: ToolCheck::Error("Check could not complete.".into()),
                denoiser: ToolCheck::Missing,
            };
            let (failed_frame, _) = draw(
                InstallCheckState::Done(&failed),
                false,
                false,
                false,
                vec![Event::PointerGone],
            );
            find(&failed_frame, "Check failed");
            find(&failed_frame, "Not found");
            let (_, action) = draw(
                InstallCheckState::Done(&failed),
                false,
                false,
                false,
                click(find(&failed_frame, "Copy report").center()),
            );
            assert_eq!(action, InstallAction::Copy);
            let (_, action) = draw(
                InstallCheckState::Done(&failed),
                false,
                false,
                false,
                click(find(&failed_frame, "Save TXT").center()),
            );
            assert_eq!(action, InstallAction::Save);
        }
    }
}

//! Clear setup, testing, and capability boundaries for the selected installation.
use super::*;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Section {
    #[default]
    Installation,
    Diagnostics,
    Utilities,
    Compatibility,
    #[cfg(all(windows, not(feature = "raykit-setup")))]
    Updates,
}

impl Section {
    const ALL: &'static [Self] = &[
        Self::Installation,
        Self::Diagnostics,
        Self::Utilities,
        Self::Compatibility,
        #[cfg(all(windows, not(feature = "raykit-setup")))]
        Self::Updates,
    ];
    fn info(self) -> (&'static str, &'static str, Glyph, Color32) {
        match self {
            Self::Installation => (
                "Installation",
                "Choose a V-Ray folder",
                Glyph::Folder,
                Color32::from_rgb(116, 202, 255),
            ),
            Self::Diagnostics => (
                "Diagnostics",
                "Check tools and share a report",
                Glyph::Pulse,
                Color32::from_rgb(141, 226, 184),
            ),
            Self::Utilities => (
                "Utilities",
                "Found executables and paths",
                Glyph::FrameList,
                Color32::from_rgb(190, 158, 255),
            ),
            #[cfg(all(windows, not(feature = "raykit-setup")))]
            Self::Updates => (
                "Updates",
                "Check RayKit releases",
                Glyph::Refresh,
                Color32::from_rgb(143, 207, 233),
            ),
            Self::Compatibility => (
                "Compatibility",
                "What RayKit can preview",
                Glyph::Info,
                Color32::from_rgb(250, 192, 124),
            ),
        }
    }
}

impl App {
    pub(super) fn settings(&mut self, ui: &mut Ui) {
        let width = ui.available_width().min(1130.);
        let margin = ((ui.available_width() - width) * 0.5).max(0.);
        let id = Id::new("raykit-settings-section");
        let mut section = ui
            .ctx()
            .data(|data| data.get_temp::<Section>(id).unwrap_or_default());
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.;
            ui.add_space(margin);
            let available_height =
                (ui.clip_rect().bottom() - ui.next_widget_position().y).max(140.);
            ui.allocate_ui_with_layout(
                vec2(width, available_height),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.set_width(width);
                    ui.spacing_mut().item_spacing = vec2(10., 9.);
                    ui.horizontal(|ui| {
                        let (rect, _) = ui.allocate_exact_size(Vec2::splat(36.), Sense::hover());
                        let tint = Color32::from_rgb(131, 199, 252);
                        ui.painter().rect_filled(rect, 9, mix(INSET, tint, 0.20));
                        art::glyph(ui, Glyph::Tune, rect.shrink(8.), tint);
                        label(ui, "Settings", 28., INK);
                    });
                    if width >= 760. {
                        let sidebar = 228.;
                        let gap = 17.;
                        let content = width - sidebar - gap;
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = gap;
                            ui.allocate_ui_with_layout(
                                vec2(sidebar, 0.),
                                Layout::top_down(Align::Min),
                                |ui| {
                                    ui.set_width(sidebar);
                                    settings_nav(ui, &mut section);
                                },
                            );
                            ui.allocate_ui_with_layout(
                                vec2(content, available_height - 46.),
                                Layout::top_down(Align::Min),
                                |ui| {
                                    ui.set_width(content);
                                    self.settings_section_scroll(ui, section);
                                },
                            );
                        });
                    } else {
                        use render_controls::{Choice, choices};
                        let segments: Vec<_> = Section::ALL.iter().copied()
                            .map(|key| Choice::new(key, key.info().0)).collect();
                        if let Some(next) = choices(
                            ui,
                            "settings-section-compact",
                            section,
                            &segments,
                            Some(ui.available_width()),
                        ) {
                            section = next;
                        }
                        self.settings_section_scroll(ui, section);
                    }
                },
            );
        });
        ui.ctx().data_mut(|data| data.insert_temp(id, section));
    }

    fn settings_section_scroll(&mut self, ui: &mut Ui, section: Section) {
        let available = (ui.clip_rect().bottom() - ui.next_widget_position().y - 4.).max(84.);
        let ctx = ui.ctx().clone();
        let time = ctx.input(|i| i.time);
        let motion_id = Id::new("raykit-settings-pane-motion");
        let (direction, started) = ctx.data_mut(|d| {
            let (last, direction, started) =
                d.get_temp::<(Section, f32, f64)>(motion_id).unwrap_or((section, 0., -1.));
            let rank = |value| Section::ALL.iter().position(|s| *s == value).unwrap_or(0) as i32;
            let (direction, started) = if last != section {
                ((rank(section) - rank(last)).signum() as f32, time)
            } else {
                (direction, started)
            };
            d.insert_temp(motion_id, (section, direction, started));
            (direction, started)
        });
        ScrollArea::vertical()
            .id_salt(("settings-pane", section.info().0))
            .max_height(available)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let bounds = ui.clip_rect();
                let _transition = motion::panel(ui, bounds, direction, ((time - started) / 0.34).clamp(0., 1.) as f32);
                if let Some((message, bad)) = &self.notice {
                    ui.add(
                        Label::new(
                            RichText::new(message)
                                .color(if *bad { WARN } else { ACCENT })
                                .size(12.),
                        )
                        .wrap(),
                    );
                }
                self.settings_section(ui, section);
                ui.add_space(8.);
            });
    }

    fn settings_section(&mut self, ui: &mut Ui, section: Section) {
        match section {
            Section::Installation => self.settings_installation(ui),
            Section::Diagnostics => self.settings_diagnostics(ui),
            Section::Utilities => self.settings_utilities(ui),
            Section::Compatibility => settings_compatibility(ui),
            #[cfg(all(windows, not(feature = "raykit-setup")))]
            Section::Updates => self.settings_updates(ui),
        }
    }

    #[cfg(all(windows, not(feature = "raykit-setup")))]
    fn settings_updates(&mut self, ui: &mut Ui) {
        use crate::app_update::{CURRENT, RELEASES, ui::State};
        let working = self.work_in_progress();
        let portable = cfg!(feature = "standalone-portable");
        let busy = matches!(&self.updater.state, State::Checking(_) | State::Downloading(..));
        let ctx = ui.ctx().clone();
        let mut close = false;
        frame(CARD, 15).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            with_glyph(ui, Glyph::Refresh, "RayKit updates", 17., INK);
            label(ui, &format!("Version {CURRENT}  ·  {}", if portable { "Portable" } else { "Windows setup" }), 12., SUB);
            ui.add_space(4.);
            let (message, tint) = match &self.updater.state {
                State::Idle => ("Check GitHub for a newer release.".into(), SUB),
                State::Checking(_) => ("Checking GitHub…".into(), ACCENT),
                State::Current => ("You're up to date.".into(), SUCCESS),
                State::Available(offer) => (format!("RayKit {} is available.", offer.version), ACCENT),
                State::Downloading(..) => ("Downloading and verifying SHA-256…".into(), ACCENT),
                State::Ready(..) if portable => ("Verified portable EXE ready. The running copy won't be replaced.".into(), SUCCESS),
                State::Ready(..) if working => ("Download verified. Finish active work before opening the installer.".into(), SUB),
                State::Ready(..) => ("Download verified. Setup will keep your settings.".into(), SUCCESS),
                State::Error(error) => (settings_update_error(error).to_owned(), WARN),
            };
            ui.add(Label::new(RichText::new(message).color(tint).size(13.)).wrap());
            ui.add_space(5.);
            ui.horizontal_wrapped(|ui| {
                if settings_action(ui, "Check for updates", Glyph::Refresh, ACCENT, !busy).clicked() {
                    self.updater.check(&ctx);
                }
                if settings_action(ui, "Releases", Glyph::Chain, SUB, true).clicked() {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(RELEASES));
                }
                match &self.updater.state {
                    State::Available(offer) => {
                        if settings_action(ui, if portable { "Download Portable" } else { "Download update" },
                            Glyph::Save, ACCENT, true).clicked() {
                            self.updater.fetch(offer.clone(), &ctx);
                        }
                    }
                    State::Ready(file, offer) => {
                        if settings_action(ui, if portable { "Show download" } else { "Install update" },
                            Glyph::Check, SUCCESS, portable || !working).clicked() {
                            let (file, offer) = (file.clone(), offer.clone());
                            close = self.updater.launch(&file, &offer);
                        }
                    }
                    _ => {}
                }
            });
        });
        if close { self.close(&ctx); }
    }

    fn settings_installation(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let auto = self.saved_root.is_empty();
        let scanning = self.scan.is_some();
        let guard = self.installation_guard();
        let editable = guard.is_none();
        let count = self.tools.iter().flatten().count() + usize::from(self.gi_utility.is_some());
        let root = self.resolved_root.clone();
        let profile = self
            .profiles
            .iter()
            .find(|profile| Some(&profile.root) == root.as_ref());
        let title = if let Some(profile) = profile {
            profile.label.clone()
        } else if root.is_some() && count > 0 {
            "Selected V-Ray installation".to_owned()
        } else if !auto {
            "Saved folder needs attention".to_owned()
        } else {
            "No installation detected".to_owned()
        };
        let mut action = None;
        frame(CARD, 15).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                icon_label(ui, Glyph::Folder, "V-Ray installations", 16., ACCENT);
                badge(ui, if auto { "Automatic" } else { "Manual selection" }, ACCENT);
            });
            label(ui, &title, 19., INK);
            if let Some(path) = root.as_ref() {
                copyable_path(ui, "Installation path", path);
            }
            if count > 0 {
                label(ui, &format!("{count} of {} executables found", TOOLS.len() + 1), 12., SUB);
            } else if !scanning {
                label(ui, if auto { "Rescan or choose a V-Ray folder manually." }
                    else { "The saved folder has no supported executables. Choose a different folder or use automatic discovery." },
                    12., SUB);
            }
            ui.horizontal_wrapped(|ui| {
                if settings_action(ui, "Rescan installations", Glyph::Refresh, ACCENT, editable)
                    .on_disabled_hover_text(guard.unwrap_or_default()).clicked()
                {
                    action = Some(None);
                }
                if !auto && settings_action(ui, "Use automatic", Glyph::Tune, ACCENT, editable)
                    .on_disabled_hover_text(guard.unwrap_or_default()).clicked()
                {
                    action = Some(Some(String::new()));
                }
                let caption = if self.manual_open { "Hide manual folder" } else { "Manual folder" };
                if settings_action(ui, caption, Glyph::Folder, Color32::from_rgb(250, 192, 124), true).clicked() {
                    self.manual_open = !self.manual_open;
                }
                if scanning {
                    ui.spinner();
                    label(ui, "Scanning…", 12., SUB);
                }
            });
            motion::reveal(ui, "manual-folder", self.manual_open, |ui| {
                ui.add_space(3.);
                let blocked = self.core_picker_busy() || scanning;
                frame(INSET, 10).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    label(ui, "V-Ray installation folder", 13., INK);
                    let mut browse = false;
                    ui.add_enabled_ui(!blocked, |ui| path_field(ui,"settings-manual-root",&mut self.root,
                        "Choose one installation or plug-in folder", "Browse", &mut browse));
                    if browse { self.pick(&ctx, Pick::Root); }
                    if settings_action(ui, "Use this folder", Glyph::Check, SUCCESS,
                        editable && !blocked && !self.root.trim().is_empty()).clicked() {
                        action = Some(Some(self.root.clone()));
                    }
                });
            });
        });

        frame(CARD, 12).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            icon_label(
                ui,
                Glyph::Chain,
                "Detected installations",
                15.,
                Color32::from_rgb(190, 158, 255),
            );
            if self.profiles.is_empty() {
                label(
                    ui,
                    if scanning {
                        "Looking for installations…"
                    } else {
                        "No folders found automatically."
                    },
                    12.,
                    SUB,
                );
            }
            for (i, profile) in self.profiles.iter().enumerate() {
                ui.push_id(("settings-profile", i), |ui| {
                    let is_current = Some(&profile.root) == root.as_ref();
                    if profile_row(ui, profile, is_current, auto, editable) {
                        action = Some(Some(profile.root.to_string_lossy().into_owned()));
                    }
                });
            }
        });
        match action {
            Some(None) => self.scan(&ctx),
            Some(Some(root)) => self.use_installation(&ctx, &root),
            None => {}
        }
    }

    pub(super) fn settings_diagnostics(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let probe_state = if self.installation_probe.is_some() {
            installation_check::InstallCheckState::Running
        } else if let Some(report) = &self.installation_probe_report {
            installation_check::InstallCheckState::Done(report)
        } else {
            installation_check::InstallCheckState::Idle
        };
        let renderer = self.tools[idx(Tool::Render)].clone();
        let denoiser = self.tools[idx(Tool::Denoise)].clone();
        let ready = self.scan.is_none()
            && self.resolved_root.is_some()
            && (renderer.is_some() || denoiser.is_some());
        let export_busy = self.installation_report_export.is_busy();
        let dialog_busy = self.picker.is_some()
            || self.render_productivity.is_exporting()
            || self.server.is_exporting()
            || self.texture_batch.picking()
            || self.gi_maps.picking();
        use installation_check::InstallAction;
        match installation_check::show(ui, &probe_state, ready, export_busy, dialog_busy) {
            InstallAction::Run if ready && self.installation_probe.is_none() => {
                self.installation_probe_report = None;
                self.installation_report_export.clear_notice();
                let repaint = ctx.clone();
                match crate::installation_check::begin(renderer, denoiser, move || {
                    repaint.request_repaint()
                }) {
                    Ok(job) => self.installation_probe = Some(job),
                    Err(message) => self.issue(message),
                }
            }
            InstallAction::Copy => {
                if let Some(report) = &self.installation_probe_report {
                    self.installation_report_export
                        .copy_report(&ctx, report.shareable_text());
                }
            }
            InstallAction::Save if !dialog_busy && !export_busy => {
                if let Some(report) = &self.installation_probe_report {
                    self.installation_report_export.start(
                        &ctx,
                        "Save a RayKit installation report",
                        "raykit-installation.txt",
                        report.shareable_text(),
                    );
                }
            }
            _ => {}
        }
        if let Some((notice, error)) = self.installation_report_export.notice() {
            ui.colored_label(if error { WARN } else { ACCENT }, notice);
        }
    }

    fn settings_utilities(&self, ui: &mut Ui) {
        let count = self.tools.iter().flatten().count() + usize::from(self.gi_utility.is_some());
        frame(CARD, 13).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                icon_label(
                    ui,
                    Glyph::FrameList,
                    "Detected utilities",
                    16.,
                    Color32::from_rgb(190, 158, 255),
                );
                badge(ui, &format!("{count} / {} found", TOOLS.len() + 1), ACCENT);
            });
            label(
                ui,
                "Detection checks for executable files, not licenses or runtime health.",
                12.,
                SUB,
            );
            let rows = TOOLS
                .into_iter()
                .map(|t| (meta(t).key, meta(t).title, self.tools[idx(t)].as_deref()))
                .chain(std::iter::once((
                    "gi",
                    "GI Maps",
                    self.gi_utility.as_deref(),
                )));
            for (key, title, path) in rows {
                frame(INSET, 8).show(ui, |ui| {
                    let width = ui.available_width();
                    ui.set_min_width(width);
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(Vec2::splat(26.), Sense::hover());
                        if key == "render" {
                            art::glyph(ui, Glyph::Frame, r.shrink(3.), ACCENT);
                        } else {
                            utility_library::utility_icon(ui.painter(), key, r);
                        }
                        ui.label(RichText::new(title).size(13.).color(INK));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let (text, tint) = if self.scan.is_some() {
                                ("Scanning…", SUB)
                            } else if path.is_some() {
                                ("Found", SUCCESS)
                            } else if self.resolved_root.is_none() {
                                ("Not configured", QUIET)
                            } else {
                                ("Missing", WARN)
                            };
                            badge(ui, text, tint);
                        });
                    });
                    if let Some(path) = path {
                        copyable_path(ui, "Executable path", path);
                    }
                });
            }
        });
    }
}

fn settings_nav(ui: &mut Ui, section: &mut Section) {
    frame(SIDE, 10).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        label(ui, "V-Ray workspace", 12., SUB);
        let indicator = motion::Indicator::new(ui, "category", ui.next_widget_position());
        let selected = *section;
        for (index, key) in Section::ALL.iter().copied().enumerate() {
            let (title, hint, glyph, tint) = key.info();
            let (rect, hit) =
                ui.allocate_exact_size(vec2(ui.available_width(), 47.), Sense::click());
            let active = key == selected;
            let p = ui.painter_at(rect);
            if active { indicator.paint(ui, index, rect, 8, SEL); }
            let hover = motion::blend(ui.ctx(), hit.id.with("settings-hover"), hit.hovered(), 0.12);
            if hover > 0. { p.rect_filled(rect, 8, Color32::from_white_alpha((12. * hover) as u8)); }
            if hit.has_focus() {
                p.rect_stroke(
                    rect.shrink(1.),
                    7,
                    Stroke::new(1., ACCENT),
                    egui::StrokeKind::Inside,
                );
            }
            let icon =
                Rect::from_center_size(pos2(rect.left() + 19., rect.center().y), Vec2::splat(24.));
            p.rect_filled(icon, 7, mix(INSET, tint, 0.20));
            art::glyph_on(&p, glyph, icon.shrink(4.), tint);
            let x = rect.left() + 38.;
            p.text(
                pos2(x, rect.top() + 7.),
                Align2::LEFT_TOP,
                title,
                FontId::proportional(13.),
                INK,
            );
            p.text(
                pos2(x, rect.top() + 24.),
                Align2::LEFT_TOP,
                hint,
                FontId::proportional(10.5),
                SUB,
            );
            hit.widget_info(|| {
                WidgetInfo::selected(WidgetType::SelectableLabel, true, active, title)
            });
            if hit.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                *section = key;
            }
        }
        ui.add_space(7.);
        let stable = env!("CARGO_PKG_VERSION_MAJOR") != "0";
        let suffix = if stable { "" } else { " Preview" };
        label(
            ui,
            &format!("RayKit {}{suffix}", env!("CARGO_PKG_VERSION")),
            11.,
            SUB,
        );
        label(
            ui,
            if stable { "Stable release" } else if include_str!("../../BUILD_REVISION").trim() == "0" { "Private prerelease" } else { "Development preview" },
            11.,
            QUIET,
        );
    });
}

fn settings_compatibility(ui: &mut Ui) {
    frame(CARD, 14).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        icon_label(ui, Glyph::Info, "Compatibility", 17., Color32::from_rgb(250, 192, 124));
        for (icon, title, text) in [
            ("lens", "Lens maps", "Fit a centered radial term and export a UV map. This is not a full camera calibration or a Chaos lens profile reader."),
            ("glare", "Lens effects", "Create a glare HDR filter here; apply it to a render in the V-Ray Frame Buffer."),
            ("render", "GPU device selection", "RayKit does not change system-wide V-Ray device selection."),
            ("mesh", "VRMesh previews", "The Viewer displays a matching PLY or OBJ companion, or you can open either format directly. It does not decode VRMesh geometry."),
        ] {
            frame(INSET, 9).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    let (r,_) = ui.allocate_exact_size(Vec2::splat(27.),Sense::hover());
                    if icon == "render" { art::glyph(ui, Glyph::Tune,r.shrink(4.),ACCENT); }
                    else { utility_library::utility_icon(ui.painter(),icon,r); }
                    label(ui,title,14.,INK);
                });
                ui.add(Label::new(RichText::new(text).size(12.).color(SUB)).wrap());
            });
        }
    });
}

fn profile_row(
    ui: &mut Ui,
    profile: &InstallProfile,
    current: bool,
    auto: bool,
    enabled: bool,
) -> bool {
    frame(INSET, 8)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            let title_width = (ui.available_width() - SETTINGS_PATH_ACTION_WIDTH - 12.).max(40.);
            let chosen = ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(
                    vec2(title_width, 36.),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.set_width(title_width);
                        let (rect, _) = ui.allocate_exact_size(Vec2::splat(22.), Sense::hover());
                        ui.painter().rect_filled(rect, 6, mix(INSET, ACCENT, 0.20));
                        art::glyph(ui, Glyph::Folder, rect.shrink(4.), ACCENT);
                        ui.add(Label::new(RichText::new(profile.label.as_str()).size(14.).color(INK)).truncate())
                            .on_hover_text(profile.label.as_str());
                    },
                );
                (!current || auto)
                    && render_controls::action_sized(
                        ui,
                        if current { "Pin" } else { "Use" },
                        Glyph::Check,
                        if enabled { SUCCESS } else { QUIET },
                        enabled,
                        SETTINGS_PATH_ACTION_WIDTH,
                        if enabled { SEL } else { INSET },
                    )
                    .on_hover_text("Choose this installation instead of automatic discovery")
                    .clicked()
            }).inner;
            let detail = profile.version.as_ref().map_or_else(
                || format!("{} tools", profile.tool_count),
                |v| format!("{v} · {} tools", profile.tool_count),
            );
            ui.horizontal_wrapped(|ui| {
                label(ui, &detail, 11.5, SUB);
                if current { badge(ui, "In use", SUCCESS); }
            });
            copyable_path(ui, "Installation path", &profile.root);
            chosen
        })
        .inner
}

const SETTINGS_PATH_ACTION_WIDTH: f32 = 116.;

fn copyable_path(ui: &mut Ui, title: &str, path: &Path) {
    let text = path.to_string_lossy();
    let right = SETTINGS_PATH_ACTION_WIDTH;
    let available = (ui.available_width() - right - 12.).max(40.);
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(
            vec2(available, 36.),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.set_width(available);
                ui.add(Label::new(RichText::new(text.as_ref()).size(11.5).color(SUB)).truncate())
                    .on_hover_text(text.as_ref());
            },
        );
        if render_controls::action_sized(ui, "Copy path", Glyph::Copy, ACCENT, true, right, INSET)
            .on_hover_text(title)
            .clicked()
        {
            ui.ctx().copy_text(text.into_owned());
        }
    });
}

#[cfg(any(test, all(windows, not(feature = "raykit-setup"))))]
fn settings_update_error(error: &str) -> &str {
    match error {
        "Invalid HTTPS status" | "Missing HTTPS status" => {
            "Couldn't read GitHub's response. Try again or open Releases."
        }
        _ => error,
    }
}

#[cfg(test)]
mod tests {
    use super::settings_update_error;

    #[test]
    fn update_status_errors_are_readable_without_hiding_other_errors() {
        let expected = "Couldn't read GitHub's response. Try again or open Releases.";
        assert_eq!(settings_update_error("Invalid HTTPS status"), expected);
        assert_eq!(settings_update_error("Missing HTTPS status"), expected);
        assert_eq!(settings_update_error("Download checksum mismatch"), "Download checksum mismatch");
    }
}

fn icon_label(ui: &mut Ui, glyph: Glyph, text: &str, size: f32, tint: Color32) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(22.), Sense::hover());
        ui.painter().rect_filled(rect, 6, mix(INSET, tint, 0.20));
        art::glyph(ui, glyph, rect.shrink(4.), tint);
        label(ui, text, size, INK);
    });
}

fn badge(ui: &mut Ui, text: &str, tint: Color32) {
    egui::Frame::NONE
        .fill(mix(INSET, tint, 0.13))
        .corner_radius(6)
        .inner_margin(Margin::symmetric(8, 4))
        .show(ui, |ui| label(ui, text, 11., tint));
}

fn settings_action(
    ui: &mut Ui,
    caption: &str,
    icon: Glyph,
    tint: Color32,
    enabled: bool,
) -> Response {
    let width = ui.fonts(|f| {
        f.layout_no_wrap(caption.into(), FontId::proportional(14.), INK)
            .size()
            .x
    }) + 42.;
    render_controls::action_sized(
        ui,
        caption,
        icon,
        if enabled { tint } else { QUIET },
        enabled,
        width,
        if enabled { SEL } else { INSET },
    )
}
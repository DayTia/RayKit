//! Dedicated RayKit-owned V-Ray DR lifecycle. Local observation, not connectivity setup.
use super::{
    ACCENT, INK, INSET, QUIET, SEL, SIDE, SUB, SUCCESS, WARN, btn, frame, label,
    input_fields, render_controls, render_disclosure, top_navigation,
    transcript_export::TranscriptExport, with_glyph,
};
use crate::{
    art::{self, Glyph},
    server::{
        DEFAULT_PORT, MAX_IDLE_CLOSE_MINUTES, SERVER_EXPOSURE_NOTICE, SERVER_STOP_NOTICE,
        ServerConfig, ServerController, ServerPhase, ServerSnapshot,
    },
};
use eframe::egui::*;
use std::{path::Path, time::Duration};

const DEFAULT_IDLE_LIMIT_MINUTES: u16 = 15;
const IDLE_HELP: &str = "Ask V-Ray to shut down after being idle. A normal idle shutdown does not trigger automatic restart.";
const NEXT_START_HELP: &str =
    "Stop, then Start to apply changes. Restart uses the current launch settings.";

pub(super) struct ServerPanel {
    manager: ServerController,
    next_port: u16,
    recover: bool,
    idle_close: bool,
    idle_minutes: u16,
    notice: Option<String>,
    log_revision: u64,
    logs: Vec<String>,
    transcript_ui: TranscriptUi,
    resources: super::ResourceHistory,
}

impl Default for ServerPanel {
    fn default() -> Self {
        Self {
            manager: ServerController::new(),
            next_port: DEFAULT_PORT,
            recover: false,
            idle_close: false,
            idle_minutes: DEFAULT_IDLE_LIMIT_MINUTES,
            notice: None,
            log_revision: 0,
            logs: Vec::new(),
            transcript_ui: TranscriptUi::default(),
            resources: super::ResourceHistory::default(),
        }
    }
}

struct TranscriptUi {
    query: String,
    index: Option<(u64, String)>,
    matches: Vec<usize>,
    follow: bool,
    copied_until: f64,
    export: TranscriptExport,
}

impl Default for TranscriptUi {
    fn default() -> Self {
        Self {
            query: String::new(),
            index: None,
            matches: Vec::new(),
            follow: true,
            copied_until: 0.,
            export: TranscriptExport::default(),
        }
    }
}

impl TranscriptUi {
    /// Index the entire bounded transcript. Lowercase only on a new query or log snapshot.
    fn refresh(&mut self, revision: u64, logs: &[String]) -> (bool, bool) {
        let needle = self.query.trim().to_lowercase();
        let query_changed = self.index.as_ref().is_none_or(|(_, old)| *old != needle);
        let lines_changed = self.index.as_ref().is_none_or(|(old, _)| *old != revision);
        if query_changed || lines_changed {
            self.matches.clear();
            self.matches
                .extend(logs.iter().enumerate().filter_map(|(i, line)| {
                    (needle.is_empty() || line.to_lowercase().contains(&needle)).then_some(i)
                }));
            self.index = Some((revision, needle));
        }
        (query_changed, lines_changed)
    }

    fn shown_text(&self, logs: &[String]) -> String {
        let mut output = String::new();
        for (i, &index) in self.matches.iter().enumerate() {
            if i > 0 {
                output.push('\n');
            }
            output.push_str(&logs[index]);
        }
        output
    }
}

fn busy(phase: ServerPhase) -> bool {
    matches!(
        phase,
        ServerPhase::Starting
            | ServerPhase::Running
            | ServerPhase::Listening
            | ServerPhase::Stopping
            | ServerPhase::RestartWait
    )
}

fn transcript_search(ui: &mut Ui, query: &mut String) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.;
        let (icon, _) = ui.allocate_exact_size(Vec2::splat(17.), Sense::hover());
        art::glyph(ui, Glyph::Inspect, icon, QUIET);
        let clear_text_width = ui.fonts(|fonts| {
            fonts
                .layout_no_wrap("Clear".into(), FontId::proportional(13.), INK)
                .size()
                .x
        });
        let clear_width = clear_text_width + 21. + 2. * ui.spacing().button_padding.x;
        let width =
            (ui.available_width() - clear_width - ui.spacing().item_spacing.x - 15.).max(65.);
        input_fields::text_field(ui,
            TextEdit::singleline(query)
                .id_salt("server-transcript-query")
                .hint_text("Search transcript")
                .desired_width(width)
                .char_limit(160),
        )
        .on_hover_text("Match plain text anywhere in each line, ignoring case.");
        ui.add_enabled_ui(!query.is_empty(), |ui| {
            if super::drawn_button(ui, "Clear", false, |ui, rect, color| {
                super::glyph(ui, rect, "close", color);
            })
            .on_hover_text("Show the full transcript")
            .clicked()
            {
                query.clear();
            }
        });
    });
}

fn state_caption(phase: ServerPhase) -> (&'static str, &'static str, Color32, Glyph) {
    match phase {
        ServerPhase::Stopped => (
            "Server stopped",
            "No RayKit-owned server process.",
            SUB,
            Glyph::Stop,
        ),
        ServerPhase::Starting => (
            "Starting server",
            "Waiting for the V-Ray process.",
            ACCENT,
            Glyph::Pulse,
        ),
        ServerPhase::Running => (
            "Process running",
            "The process is alive. Its TCP listener has not been verified.",
            ACCENT,
            Glyph::Pulse,
        ),
        ServerPhase::Listening => (
            "Listening locally",
            "Windows verified a TCP listener belonging to this process.",
            SUCCESS,
            Glyph::Check,
        ),
        ServerPhase::Stopping => (
            "Stopping server",
            "Waiting for the owned V-Ray process to exit.",
            QUIET,
            Glyph::Stop,
        ),
        ServerPhase::RestartWait => (
            "Waiting to restart",
            "RayKit is waiting before attempting recovery.",
            ACCENT,
            Glyph::Refresh,
        ),
        ServerPhase::Failed => (
            "Server failed",
            "See the transcript for details before trying again.",
            WARN,
            Glyph::Warning,
        ),
    }
}

impl ServerPanel {
    pub(super) fn is_exporting(&self) -> bool {
        self.transcript_ui.export.is_busy()
    }

    pub(super) fn tick_export(&mut self) {
        self.transcript_ui.export.tick();
    }

    pub(super) fn active(&self) -> bool {
        busy(self.manager.snapshot().phase)
    }
    pub(super) fn close_owned(&mut self) {
        if self.active() {
            if let Err(error) = self.manager.stop() {
                self.notice = Some(error);
            }
        }
    }
    fn next_config(&self, executable: &Path) -> ServerConfig {
        ServerConfig {
            executable: executable.to_owned(),
            port: self.next_port,
            auto_restart: self.recover,
            assets_cache: std::env::current_exe()
                .ok()
                .as_deref()
                .and_then(super::portable_settings_dir)
                .map(|data| data.join("render-server-cache")),
            idle_close_minutes: if self.idle_close {
                self.idle_minutes.clamp(1, MAX_IDLE_CLOSE_MINUTES)
            } else {
                0
            },
        }
    }
    fn start(&mut self, executable: &Path) {
        self.notice = self.manager.start(self.next_config(executable)).err();
    }
    fn stop(&mut self) {
        self.notice = self.manager.stop().err();
    }
    fn restart(&mut self) {
        self.notice = self.manager.restart().err();
    }

    fn controls(&mut self, ui: &mut Ui, snapshot: &ServerSnapshot, executable: Option<&Path>) {
        let playing = matches!(snapshot.phase, ServerPhase::Running | ServerPhase::Listening);
        let start_enabled = !busy(snapshot.phase) && executable.is_some() && self.next_port > 0;
        let stop_enabled = busy(snapshot.phase) && snapshot.phase != ServerPhase::Stopping;
        let stopping = snapshot.phase == ServerPhase::Stopping;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.;
            let button = |ui: &mut Ui, caption, glyph, color, enabled, width| {
                let fill = if enabled { render_controls::ACTION_FILL } else { SEL };
                let accent = if enabled || (stopping && matches!(glyph, Glyph::Refresh) && caption == "Stopping…") { color } else { QUIET };
                render_controls::action_sized(ui, caption, glyph, accent, enabled, width, fill)
            };
            if button(ui, "Start", Glyph::Play,
                Color32::from_rgb(163, 250, 204), start_enabled, 83.)
                .on_hover_text("Start a local V-Ray render server with the next-start settings.")
                .on_disabled_hover_text("Choose V-Ray in Settings and a valid TCP port. The server must be stopped.")
                .clicked()
                && let Some(executable) = executable
            {
                self.start(executable);
                ui.ctx().request_repaint_after(Duration::from_millis(120));
            }
            if button(ui, if stopping { "Stopping…" } else { "Stop" },
                if stopping { Glyph::Refresh } else { Glyph::Stop },
                if stopping { Color32::from_rgb(255, 225, 151) } else { Color32::from_rgb(255, 189, 187) },
                stop_enabled, 102.)
                .on_hover_text(SERVER_STOP_NOTICE)
                .clicked()
            {
                self.stop();
                ui.ctx().request_repaint_after(Duration::from_millis(120));
            }
            if button(ui, "Restart", Glyph::Refresh, ACCENT, playing, 94.)
                .on_hover_text("Restart the owned server using its current launch settings. Active renders may be interrupted.")
                .clicked()
            {
                self.restart();
                ui.ctx().request_repaint_after(Duration::from_millis(120));
            }
        });
    }

    fn action_row(&mut self, ui: &mut Ui, snapshot: &ServerSnapshot, executable: Option<&Path>, docked: bool) {
        let (name, _, color, _) = state_caption(snapshot.phase);
        if ui.available_width() >= 455. {
            ui.horizontal(|ui| {
                if docked {
                    label(ui, name, 12., color);
                } else if executable.is_none() {
                    label(ui, "Set up V-Ray to start.", 12., SUB);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    // Keep Start / Stop / Restart in reading order inside the
                    // trailing group, even though its container is right aligned.
                    ui.allocate_ui_with_layout(vec2(291., 36.), Layout::left_to_right(Align::Center), |ui| {
                        self.controls(ui, snapshot, executable);
                    });
                });
            });
        } else {
            self.controls(ui, snapshot, executable);
        }
    }

    pub(super) fn dock(&mut self, ui: &mut Ui, executable: Option<&Path>) {
        self.action_row(ui, &self.manager.snapshot(), executable, true);
    }

    pub(super) fn show(
        &mut self, ui: &mut Ui, executable: Option<&Path>, docked: bool, dialog_busy: bool,
    ) -> bool {
        let snapshot = self.manager.snapshot();
        let compact = ui.ctx().screen_rect().height() < 620.;
        let width = (ui.clip_rect().right() - ui.cursor().left()).min(ui.available_width()).max(1.);
        ui.set_width(width);
        let mut go_settings = false;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.;
            let (icon, _) = ui.allocate_exact_size(vec2(36., 36.), Sense::hover());
            ui.painter().rect_filled(icon, 9, SEL);
            top_navigation::server_icon(ui.painter(), icon.shrink(8.), ACCENT);
            label(ui, "Render Server", 28., INK);
            ui.add_space(8.);
            if executable.is_some() {
                with_glyph(ui, Glyph::Check, "V-Ray ready", 12., SUB);
            } else {
                go_settings = btn(ui, "Set up V-Ray", Glyph::Folder, false)
                    .on_hover_text("Choose a V-Ray Standalone installation in Settings.")
                    .clicked();
            }
        });
        ui.add_space(if compact { 8. } else { 15. });
        if width >= 880. {
            super::workbench_split(ui, width,
                |panel, ui| panel.connection(ui, &snapshot, executable, docked, compact),
                |panel, ui| panel.monitoring(ui, &snapshot, dialog_busy), self);
        } else {
            self.connection(ui, &snapshot, executable, docked, compact);
            ui.add_space(12.);
            self.monitoring(ui, &snapshot, dialog_busy);
        }
        go_settings
    }

    fn monitoring(&mut self, ui: &mut Ui, snapshot: &ServerSnapshot, dialog_busy: bool) {
        let online = matches!(snapshot.phase, ServerPhase::Starting | ServerPhase::Running | ServerPhase::Listening);
        let pid = snapshot.pid.filter(|_| online);
        let sample = self.manager.telemetry().filter(|sample| Some(sample.pid) == pid);
        self.resources.observe(pid.map(u64::from), sample);
        self.transcript(ui, snapshot, dialog_busy);
        ui.add_space(8.);
        super::resource_panel(ui, "server-resources", "Server resources", &self.resources,
            online, "Starts sampling with this RayKit server.");
        ui.add_space(8.);
        let activity = if online && snapshot.pid.is_some() { self.manager.activity() } else { None };
        render_disclosure::show(ui, "server-activity", "Server activity",
            if online { "Last confirmed event" } else { "Server offline" }, Glyph::Pulse, false,
            |ui| super::server_activity::show(ui, activity, online));
    }

    fn connection(
        &mut self, ui: &mut Ui, snapshot: &ServerSnapshot, executable: Option<&Path>,
        docked: bool, compact: bool,
    ) {
        let (name, detail, color, icon) = state_caption(snapshot.phase);
        let listening = snapshot.phase == ServerPhase::Listening;
        frame(SIDE, if compact { 11 } else { 15 }).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = if compact { 4. } else { 7. };
            if compact {
                ui.horizontal_wrapped(|ui| {
                    with_glyph(ui, Glyph::Chain, "Connection", 17., INK);
                    ui.add_space(6.);
                    with_glyph(ui, icon, name, 13., color);
                });
            } else {
                with_glyph(ui, Glyph::Chain, "Connection", 17., INK);
                with_glyph(ui, icon, name, 14., color);
            }
            let status_detail = snapshot.message.as_deref()
                .filter(|_| matches!(snapshot.phase, ServerPhase::Stopped | ServerPhase::Failed))
                .unwrap_or(detail);
            ui.add(Label::new(RichText::new(status_detail).size(12.)
                .color(if snapshot.phase == ServerPhase::Failed { WARN } else { SUB })).wrap());
            if !compact { ui.add_space(3.); }
            ui.columns(2, |cols| {
                let actual_port = listening.then(|| snapshot.port.to_string());
                super::resource_metric(&mut cols[0], "Verified TCP port",
                    actual_port.as_deref(), "Local listener");
                let pid = snapshot.pid.map(|id| format!("PID {id}"));
                let process_detail = if busy(snapshot.phase) && !listening {
                    format!("Requested TCP {}", snapshot.port)
                } else {
                    "RayKit-owned process".into()
                };
                super::resource_metric(&mut cols[1], "V-Ray process", pid.as_deref(), &process_detail);
            });
            ui.separator();
            self.next_port(ui);
            ui.add(Label::new(RichText::new(SERVER_EXPOSURE_NOTICE).size(11.5).color(QUIET)).wrap());
            if !docked {
                ui.separator();
                self.action_row(ui, snapshot, executable, false);
            }
        });
        if let Some(message) = &self.notice {
            ui.add(Label::new(RichText::new(message).size(12.).color(WARN)).wrap());
        }
        ui.add_space(8.);
        let summary = match (self.recover, self.idle_close) {
            (false, false) => "Recovery and idle shutdown off".into(),
            (true, false) => "Auto-restart on".into(),
            (false, true) => format!("Idle shutdown after {} min", self.idle_minutes),
            (true, true) => format!("Auto-restart · Idle {} min", self.idle_minutes),
        };
        render_disclosure::show(ui, "server-next-start", "Launch behavior", &summary, Glyph::Tune,
            false, |ui| self.next_start(ui));
    }

    fn next_port(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            with_glyph(ui, Glyph::Tune, "TCP port for next start", 13., INK);
            input_fields::number_sized(ui, 72., DragValue::new(&mut self.next_port).range(1..=u16::MAX).speed(1.0))
                .on_hover_text(NEXT_START_HELP);
            ui.add_enabled_ui(self.next_port != DEFAULT_PORT, |ui| {
                if btn(ui, "Default", Glyph::Refresh, false).clicked() {
                    self.next_port = DEFAULT_PORT;
                }
            });
        });
    }

    fn next_start(&mut self, ui: &mut Ui) {
        render_controls::switch(ui, &mut self.recover, "Restart after an unexpected exit")
            .on_hover_text("Enable automatic crash recovery. Selecting Stop cancels recovery.");
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.;
            render_controls::switch(ui, &mut self.idle_close, "Auto-close when idle")
                .on_hover_text(IDLE_HELP);
            ui.add_enabled_ui(self.idle_close, |ui| {
                input_fields::number_sized(ui, 82., DragValue::new(&mut self.idle_minutes)
                    .range(1..=MAX_IDLE_CLOSE_MINUTES).speed(0.25).suffix(" min"))
            }).inner.on_hover_text("Idle limit (1–240 minutes).");
        });
        ui.add(Label::new(RichText::new(NEXT_START_HELP).size(11.5).color(QUIET)).wrap());
    }

    fn transcript(&mut self, ui: &mut Ui, snapshot: &ServerSnapshot, dialog_busy: bool) {
        let revision = self.manager.log_revision();
        if revision != self.log_revision {
            self.log_revision = revision;
            self.logs = self.manager.recent_logs();
        }
        let logs = &self.logs;
        let state = &mut self.transcript_ui;
        let short = ui.ctx().screen_rect().height() < 595.;
        let height = if logs.is_empty() { 68. }
            else { (ui.ctx().screen_rect().height() - 505.).clamp(102., 332.) };
        frame(SIDE, if short { 11 } else { 15 }).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            if short {
                ui.spacing_mut().item_spacing.y = 5.;
            }
            with_glyph(ui, Glyph::Log, "Server transcript", 17., INK);
            transcript_search(ui, &mut state.query);
            let (query_changed, lines_changed) = state.refresh(self.log_revision, logs);
            let mut switched = false;
            ui.horizontal_wrapped(|ui| {
                switched = render_controls::check(ui, &mut state.follow, "Follow latest")
                    .on_hover_text(
                        "Jump to the newest visible line when new matching output arrives.",
                    )
                    .changed();
                let counter = format!("Showing {} of {} lines", state.matches.len(), logs.len());
                if ui.available_width() > 128. {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        label(ui, &counter, 11.5, SUB);
                    });
                } else {
                    label(ui, &counter, 11.5, SUB);
                }
            });
            frame(INSET, 9).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                let mut scroll = ScrollArea::vertical()
                    .id_salt("server-transcript")
                    .max_height(height)
                    .min_scrolled_height(height)
                    .auto_shrink([false, false])
                    .animated(false)
                    .stick_to_bottom(state.follow);
                if query_changed && !state.follow {
                    scroll = scroll.vertical_scroll_offset(0.);
                }
                scroll.show(ui, |ui| {
                    if logs.is_empty() {
                        label(
                            ui,
                            if busy(snapshot.phase) {
                                "Waiting for server output…"
                            } else {
                                "No server output yet."
                            },
                            12.,
                            QUIET,
                        );
                    } else if state.matches.is_empty() {
                        label(ui, "No lines match this search.", 12., QUIET);
                    } else {
                        for &index in &state.matches {
                            ui.add(
                                Label::new(
                                    RichText::new(&logs[index])
                                        .monospace()
                                        .color(SUB)
                                        .size(11.5),
                                )
                                .wrap(),
                            );
                        }
                        if state.follow && (switched || query_changed || lines_changed) {
                            ui.scroll_to_cursor(Some(Align::Max));
                        }
                    }
                });
            });
            ui.horizontal_wrapped(|ui| {
                let any = !state.matches.is_empty();
                let now = ui.input(|input| input.time);
                ui.add_enabled_ui(any, |ui| {
                    if btn(ui, "Copy shown", Glyph::Log, false)
                        .on_hover_text(
                            "Copy all matching lines, even those outside the visible scroll area.",
                        )
                        .clicked()
                    {
                        ui.ctx().copy_text(state.shown_text(logs));
                        state.copied_until = now + 2.;
                        ui.ctx().request_repaint_after(Duration::from_secs(2));
                    }
                });
                ui.add_enabled_ui(any && !dialog_busy && !state.export.is_busy(), |ui| {
                    if btn(ui, "Export .txt", Glyph::Save, false)
                        .on_hover_text("Save the same matching lines to a text file.")
                        .clicked()
                    {
                        let content = state.shown_text(logs);
                        state.export.start(
                            ui.ctx(),
                            "Export server transcript",
                            "raykit-server-transcript.txt",
                            content,
                        );
                    }
                });
                if state.export.is_busy() {
                    ui.spinner();
                } else if state.copied_until > now {
                    label(ui, "Copied", 11.5, SUCCESS);
                }
            });
            if let Some((message, failed)) = state.export.notice() {
                ui.add(
                    Label::new(RichText::new(message).size(11.5).color(if failed {
                        WARN
                    } else {
                        SUCCESS
                    }))
                    .wrap(),
                );
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_covers_the_entire_ring_and_shares_the_ordered_text() {
        let mut logs = (0..240).map(|i| format!("line {i}")).collect::<Vec<_>>();
        logs[0] = "VrAy started [ready]".into();
        logs[239] = "Idle shutdown [READY]".into();
        let mut transcript = TranscriptUi::default();
        assert!(transcript.follow);
        assert_eq!(transcript.refresh(1, &logs), (true, true));
        assert_eq!(transcript.matches.len(), 240);
        transcript.query = " [rEaDy] ".into();
        assert_eq!(transcript.refresh(1, &logs), (true, false));
        assert_eq!(transcript.matches, [0, 239]);
        assert_eq!(
            transcript.shown_text(&logs),
            "VrAy started [ready]\nIdle shutdown [READY]"
        );
        assert_eq!(transcript.refresh(1, &logs), (false, false));
        logs[239] = "changed".into();
        assert_eq!(transcript.refresh(2, &logs), (false, true));
        assert_eq!(transcript.matches, [0]);
        transcript.query = ".*ready.*".into();
        transcript.refresh(2, &logs);
        assert!(transcript.shown_text(&logs).is_empty());
    }

    #[test]
    fn transcript_tools_and_empty_states_fit_both_layouts_and_copy_only_matches() {
        for (screen, width) in [(vec2(660., 470.), 604.), (vec2(1100., 730.), 488.)] {
            let ctx = Context::default();
            let mut panel = ServerPanel::default();
            let snapshot = ServerSnapshot::default();
            let mut t = 0.;
            let mut draw = |panel: &mut ServerPanel, events| {
                t += 0.04;
                ctx.run(
                    RawInput {
                        time: Some(t),
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, screen)),
                        events,
                        ..Default::default()
                    },
                    |ctx| {
                        CentralPanel::default().show(ctx, |ui| {
                            ui.allocate_ui_with_layout(
                                vec2(width, 0.),
                                Layout::top_down(Align::Min),
                                |ui| {
                                    ui.set_width(width);
                                    panel.transcript(ui, &snapshot, true);
                                },
                            );
                        });
                    },
                )
            };
            let shape = |out: &FullOutput, expected: &str| {
                out.shapes
                    .iter()
                    .find_map(|clipped| match &clipped.shape {
                        Shape::Text(text)
                            if text.galley.text() == expected
                                && clipped.clip_rect.contains_rect(text.visual_bounding_rect())
                                && text.visual_bounding_rect().right() <= width + 8. =>
                        {
                            Some(text.visual_bounding_rect())
                        }
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("missing or clipped {expected} at {screen:?}"))
            };
            let click = |pos| {
                let button = |pressed| Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::NONE,
                };
                vec![Event::PointerMoved(pos), button(true), button(false)]
            };
            let empty = draw(&mut panel, vec![]);
            for expected in [
                "Search transcript",
                "Clear",
                "Follow latest",
                "Copy shown",
                "Export .txt",
                "No server output yet.",
            ] {
                shape(&empty, expected);
            }
            panel.logs = vec![
                "Client joined".into(),
                "Mapped a texture".into(),
                "CLIENT disconnected".into(),
            ];
            panel.transcript_ui.query = "zzzzz".into();
            let unmatched = draw(&mut panel, vec![]);
            shape(&unmatched, "No lines match this search.");
            panel.transcript_ui.query = "cLiEnT".into();
            let shown = draw(&mut panel, vec![]);
            shape(&shown, "Showing 2 of 3 lines");
            let toggle = shape(&shown, "Follow latest").center();
            draw(&mut panel, click(toggle));
            assert!(!panel.transcript_ui.follow);
            let copy = shape(&shown, "Copy shown").center();
            let copied = draw(&mut panel, click(copy));
            assert!(copied.platform_output.commands.iter().any(|command| {
                matches!(command, OutputCommand::CopyText(data) if data == "Client joined\nCLIENT disconnected")
            }));
            let export = shape(&shown, "Export .txt").center();
            draw(&mut panel, click(export));
            assert!(
                !panel.is_exporting(),
                "another native picker must block export"
            );
        }
    }

    #[test]
    fn idle_shutdown_is_off_by_default_has_whole_minute_bounds_and_is_independent() {
        let exe = Path::new("vray.exe");
        let mut panel = ServerPanel::default();
        assert_eq!(panel.next_config(exe).idle_close_minutes, 0);
        panel.recover = true;
        assert!(panel.next_config(exe).auto_restart);
        assert_eq!(panel.next_config(exe).idle_close_minutes, 0);
        panel.idle_close = true;
        assert_eq!(
            panel.next_config(exe).idle_close_minutes,
            DEFAULT_IDLE_LIMIT_MINUTES
        );
        panel.idle_minutes = MAX_IDLE_CLOSE_MINUTES + 1;
        assert_eq!(
            panel.next_config(exe).idle_close_minutes,
            MAX_IDLE_CLOSE_MINUTES
        );
        panel.idle_minutes = 0;
        assert_eq!(panel.next_config(exe).idle_close_minutes, 1);
        panel.recover = false;
        panel.idle_minutes = 42;
        assert_eq!(panel.next_config(exe).idle_close_minutes, 42);
        assert!(!panel.next_config(exe).auto_restart);
        panel.idle_close = false;
        assert_eq!(panel.next_config(exe).idle_close_minutes, 0);
        assert_eq!(panel.idle_minutes, 42);
    }

    #[test]
    fn idle_controls_keep_their_row_and_edit_value_when_open() {
        for width in [310., 570., 980.] {
            let ctx = Context::default();
            let mut panel = ServerPanel::default();
            let input = || RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 260.))),
                ..Default::default()
            };
            let find = |out: &FullOutput, expected| -> Rect {
                out.shapes.iter().find_map(|shape| match &shape.shape {
                    Shape::Text(t) if t.galley.text() == expected
                        && shape.clip_rect.contains_rect(t.visual_bounding_rect()) =>
                        Some(t.visual_bounding_rect()),
                    _ => None,
                }).unwrap_or_else(|| panic!("missing or clipped {expected} at {width}"))
            };
            let draw = |panel: &mut ServerPanel| ctx.run(input(), |ctx| {
                CentralPanel::default().show(ctx, |ui| panel.next_start(ui));
            });
            let off = draw(&mut panel);
            let checkbox = find(&off, "Auto-close when idle");
            find(&off, "Restart after an unexpected exit");
            let limit = find(&off, "15 min");
            panel.idle_close = true;
            panel.idle_minutes = 240;
            let on = draw(&mut panel);
            let changed = find(&on, "240 min");
            assert_eq!(checkbox, find(&on, "Auto-close when idle"));
            assert!((limit.center().y - changed.center().y).abs() < 2.);
        }
    }
    #[test]
    fn process_alive_is_not_listener_confirmed() {
        assert_eq!(state_caption(ServerPhase::Running).0, "Process running");
        assert_eq!(state_caption(ServerPhase::Listening).0, "Listening locally");
        assert!(busy(ServerPhase::RestartWait));
        assert!(!busy(ServerPhase::Failed));
    }
}

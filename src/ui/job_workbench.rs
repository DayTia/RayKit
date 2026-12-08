//! Jobs workspace. The queue is a fixed-density list; only the selected
//! job gets a log, paths and actions. Selection doesn't affect the worker.
use super::*;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Filter {
    #[default]
    All,
    Active,
    Finished,
}

impl Filter {
    fn matches(self, job: &Record) -> bool {
        match self {
            Self::All => true,
            Self::Active => job.active(),
            Self::Finished => !job.active(),
        }
    }
}

#[derive(Default)]
enum Action {
    #[default]
    None,
    ClearFinished,
    Stop,
    Preview(PathBuf),
    OpenFolder(PathBuf),
    PrepareRender,
    Compare(u64, PathBuf, PathBuf),
}

impl App {
    pub(super) fn jobs(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(36.), Sense::hover());
            let cyan = Color32::from_rgb(96, 214, 250);
            ui.painter()
                .rect_filled(rect.shrink(2.), 8, mix(INSET, cyan, 0.24));
            art::glyph(ui, Glyph::FrameList, rect.shrink(8.), cyan);
            label(ui, "Jobs", 28., INK);
        });
        ui.add_space(8.);
        if self.jobs.is_empty() {
            frame(CARD, 18).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                with_glyph(ui, Glyph::FrameList, "No jobs yet", 16., INK);
                label(
                    ui,
                    "Run a render or a tool to see its status and log here.",
                    13.,
                    SUB,
                );
                if btn(ui, "Open Studio", Glyph::Play, true).clicked() {
                    self.change(ui.ctx(), Page::Studio);
                }
            });
            return;
        }

        let key = Id::new("raykit-jobs-filter");
        let mut filter = ui
            .ctx()
            .data(|d| d.get_temp::<Filter>(key).unwrap_or_default());
        let mut selected = self.opened_job;
        let active = self.jobs.iter().filter(|job| job.active()).count();
        let finished = self.jobs.len() - active;
        if let Some(error) = &self.job_journal.error {
            label(ui, error, 12., WARN);
        }
        let width = ui.available_width();
        let height = (ui.clip_rect().bottom() - ui.next_widget_position().y - 24.).max(228.);
        let mut action = Action::None;
        if width >= 770. {
            let gap = 14.;
            let left = (width * 0.34).clamp(295., 390.);
            let right = width - left - gap;
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                ui.allocate_ui_with_layout(
                    vec2(left, height),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.set_width(left);
                        action = queue(
                            ui,
                            &self.jobs,
                            &mut filter,
                            &mut selected,
                            active,
                            finished,
                            (height - 122.).max(112.),
                        );
                    },
                );
                ui.allocate_ui_with_layout(
                    vec2(right, height),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.set_width(right);
                        let details = details(
                            ui,
                            self.jobs.iter().find(|j| Some(j.id) == selected),
                            height,
                        );
                        if matches!(action, Action::None) {
                            action = details;
                        }
                    },
                );
            });
        } else {
            action = queue(
                ui,
                &self.jobs,
                &mut filter,
                &mut selected,
                active,
                finished,
                144.,
            );
            ui.add_space(8.);
            let detail_action = details(
                ui,
                self.jobs.iter().find(|j| Some(j.id) == selected),
                (height - 130.).max(280.),
            );
            if matches!(action, Action::None) {
                action = detail_action;
            }
        }
        self.opened_job = selected;
        ui.ctx().data_mut(|d| d.insert_temp(key, filter));
        match action {
            Action::None => {}
            Action::ClearFinished => {
                self.jobs
                    .retain(|j| j.active() || j.state == State::Failed || j.reason.is_some());
                self.job_journal.dirty();
                self.job_journal.flush(&self.jobs, true);
                self.opened_job = self
                    .opened_job
                    .filter(|id| self.jobs.iter().any(|j| j.id == *id));
            }
            Action::Stop => {
                let mut aux = None;
                if let Some(r) = self.jobs.iter_mut().find(|r| Some(r.id) == selected)
                    && r.state == State::Running
                    && r.active()
                {
                    if let Some(job) = &r.job {
                        job.cancel.store(true, Ordering::Release);
                    }
                    aux = r.extra.kind;
                    r.state = State::Stopping;
                    self.job_journal.dirty();
                }
                if let Some(kind) = aux {
                    self.stop_job_observation(kind);
                }
            }
            Action::PrepareRender => {
                let draft = self
                    .jobs
                    .iter()
                    .find(|r| Some(r.id) == selected)
                    .and_then(|r| r.extra.draft.clone());
                if let Some(draft) = draft {
                    self.change(ui.ctx(), Page::Flow(Tool::Render));
                    self.set_source(Tool::Render, draft.input.to_string_lossy().into_owned());
                    let form = &mut self.forms[idx(Tool::Render)];
                    form.out = draft.output.to_string_lossy().into_owned();
                    form.auto_name = false;
                    self.render_frame = draft.frame;
                    self.render_queue = draft.queue;
                    self.render_options = draft.options;
                    self.render_includes = draft.includes;
                    self.render_profiler = draft.profiler;
                    self.render_detailed_timing = draft.detailed;
                    self.render_vfb = draft.vfb;
                    self.render_trust = false;
                    self.notice = Some((
                        "Settings restored for review. No render was started.".into(),
                        false,
                    ));
                }
            }
            Action::OpenFolder(path) => {
                if let Err(e) = open_folder(&path) {
                    self.issue(e);
                }
            }
            Action::Compare(id, a, b) => {
                self.change(ui.ctx(), Page::Flow(Tool::Denoise));
                self.set_source(Tool::Denoise, a.to_string_lossy().into_owned());
                self.denoise.begin(id);
                self.denoise.publish(b);
            }
            Action::Preview(path) => self.load_viewer(ui.ctx(), Slot::Source, path),
        }
    }
}

fn queue(
    ui: &mut Ui,
    jobs: &[Record],
    filter: &mut Filter,
    selected: &mut Option<u64>,
    active: usize,
    finished: usize,
    max_height: f32,
) -> Action {
    use render_controls::{Choice, choices};
    frame(CARD, 12)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                with_glyph(ui, Glyph::FrameList, "Job list", 14., INK);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    label(
                        ui,
                        &format!("{active} active · {finished} finished"),
                        11.5,
                        SUB,
                    );
                });
            });
            let filters = [
                Choice::new(Filter::All, "All"),
                Choice::new(Filter::Active, "Active"),
                Choice::new(Filter::Finished, "Finished"),
            ];
            if let Some(next) = choices(
                ui,
                "jobs-filter",
                *filter,
                &filters,
                Some(ui.available_width()),
            ) {
                *filter = next;
            }
            if !jobs
                .iter()
                .any(|j| filter.matches(j) && Some(j.id) == *selected)
            {
                *selected = jobs
                    .iter()
                    .find(|j| filter.matches(j) && j.active())
                    .or_else(|| jobs.iter().find(|j| filter.matches(j)))
                    .map(|j| j.id);
            }
            ScrollArea::vertical()
                .id_salt("job-list-scroll")
                .max_height(max_height)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    for job in jobs.iter().filter(|j| filter.matches(j)) {
                        if ui
                            .push_id(job.id, |ui| job_row(ui, job, Some(job.id) == *selected))
                            .inner
                            .clicked()
                        {
                            *selected = Some(job.id);
                        }
                    }
                    if selected.is_none() {
                        label(
                            ui,
                            if *filter == Filter::Active {
                                "No active jobs"
                            } else {
                                "No finished jobs"
                            },
                            12.,
                            SUB,
                        );
                    }
                });
            if ui
                .add_enabled_ui(jobs.iter().any(|j| !j.active() && j.state != State::Failed && j.reason.is_none()), |ui| {
                    btn(ui, "Clear finished jobs", Glyph::Trash, false)
                })
                .inner
                .on_hover_text("Clear successful and cancelled records. Errors and warnings stay. No files are deleted.")
                .clicked()
            {
                Action::ClearFinished
            } else {
                Action::None
            }
        })
        .inner
}

fn status(job: &Record) -> (&'static str, Color32) {
    match job.state {
        State::Done if job.reason.is_some() => ("Saved with warning", WARN),
        State::Done => ("Complete", SUCCESS),
        State::Failed => ("Failed", WARN),
        State::Running => ("Running", ACCENT),
        State::Stopping => ("Stopping", SUB),
        State::Cancelled => ("Cancelled", SUB),
    }
}

fn job_row(ui: &mut Ui, job: &Record, selected: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 56.), Sense::click());
    response.widget_info(|| {
        WidgetInfo::selected(
            WidgetType::SelectableLabel,
            true,
            selected,
            format!(
                "{}: {}",
                job.title(),
                job.input.file_name().unwrap_or_default().to_string_lossy()
            ),
        )
    });
    let p = ui.painter_at(rect);
    let active = motion::blend(ui.ctx(), response.id.with("selected"), selected, 0.15);
    let hover = motion::blend(ui.ctx(), response.id.with("hover"), response.hovered(), 0.10);
    p.rect_filled(rect, 8, mix(INSET, SEL, active.max(hover * 0.55)));
    if response.has_focus() {
        p.rect_stroke(
            rect.shrink(1.),
            7,
            Stroke::new(1., ACCENT),
            egui::StrokeKind::Inside,
        );
    }
    job_icon(
        ui,
        job.icon_key(),
        Rect::from_center_size(pos2(rect.left() + 22., rect.center().y), Vec2::splat(27.)),
    );
    let x = rect.left() + 44.;
    let (caption, tint) = status(job);
    let time = human_duration(job.elapsed.unwrap_or_else(|| job.at.elapsed()));
    let status_galley = p.layout_no_wrap(caption.into(), FontId::proportional(11.), tint);
    let time_galley = p.layout_no_wrap(time, FontId::proportional(11.), SUB);
    let right = rect.right() - 10.;
    let state_left = right - status_galley.size().x;
    let time_left = right - time_galley.size().x;
    let file = job_name(job);
    let draw = |text: &str, size, y, right: f32, color| {
        let mut job = egui::text::LayoutJob::simple_singleline(
            text.to_owned(),
            FontId::proportional(size),
            color,
        );
        job.wrap.max_width = (right - x - 9.).max(1.);
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        p.galley(pos2(x, y), p.layout_job(job), color);
    };
    draw(&file, 13., rect.top() + 10., state_left, INK);
    draw(job.title(), 11.5, rect.top() + 30., time_left, SUB);
    p.galley(pos2(state_left, rect.top() + 11.), status_galley, tint);
    p.galley(pos2(time_left, rect.top() + 31.), time_galley, SUB);
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(job.input.display().to_string())
}

fn job_name(job: &Record) -> String {
    job.input
        .file_name()
        .or_else(|| job.output.file_name())
        .map_or_else(
            || job.title().into(),
            |name| name.to_string_lossy().into_owned(),
        )
}

fn job_icon(ui: &Ui, key: &str, rect: Rect) {
    if key != "render" {
        utility_library::utility_icon(ui.painter(), key, rect);
        return;
    }
    let tint = Color32::from_rgb(115, 216, 253);
    ui.painter()
        .rect_filled(rect.shrink(1.), 7, mix(INSET, tint, 0.22));
    art::glyph(ui, Glyph::Frame, rect.shrink(4.), tint);
    art::glyph(
        ui,
        Glyph::Play,
        rect.shrink(8.),
        Color32::from_rgb(170, 245, 215),
    );
}

fn action_button(
    ui: &mut Ui,
    caption: &str,
    icon: Glyph,
    accent: Color32,
    enabled: bool,
) -> Response {
    let width = ui.fonts(|f| {
        f.layout_no_wrap(caption.to_owned(), FontId::proportional(14.), INK)
            .size()
            .x
    }) + 42.;
    render_controls::action_sized(
        ui,
        caption,
        icon,
        if enabled { accent } else { QUIET },
        enabled,
        width,
        if enabled {
            mix(SEL, accent, 0.11)
        } else {
            INSET
        },
    )
}

fn output_folder(path: &Path) -> Option<PathBuf> {
    if path.is_dir() {
        return Some(path.to_owned());
    }
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty() && parent.is_dir())
        .map(Path::to_owned)
}

fn open_folder(path: &Path) -> Result<(), String> {
    let folder = output_folder(path).ok_or("The output folder is no longer accessible.")?;
    let folder = folder.canonicalize().map_err(|e| e.to_string())?;
    #[cfg(target_os = "windows")]
    let program = "explorer.exe";
    #[cfg(target_os = "macos")]
    let program = "open";
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let program = "xdg-open";
    std::process::Command::new(program)
        .arg(folder)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Can't open the output folder: {e}"))
}

fn details(ui: &mut Ui, job: Option<&Record>, height: f32) -> Action {
    frame(CARD, 13)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            let Some(job) = job else {
                with_glyph(ui, Glyph::Inspect, "Job details", 14., INK);
                label(
                    ui,
                    "Select a job to see its files and process log.",
                    12.,
                    SUB,
                );
                return Action::None;
            };
            let at = ui.next_widget_position().y;
            let mut action = Action::None;
            ui.horizontal_wrapped(|ui| {
                let (icon, _) = ui.allocate_exact_size(Vec2::splat(29.), Sense::hover());
                job_icon(ui, job.icon_key(), icon);
                ui.add(
                    Label::new(RichText::new(job_name(job)).size(16.).strong().color(INK))
                        .truncate(),
                );
                let (caption, tint) = status(job);
                let status_icon = match job.state {
                    State::Done if job.reason.is_none() => Glyph::Check,
                    State::Done | State::Failed => Glyph::Warning,
                    State::Running => Glyph::Pulse,
                    State::Stopping | State::Cancelled => Glyph::JobStop,
                };
                with_glyph(ui, status_icon, caption, 12., tint);
            });
            label(
                ui,
                &format!(
                    "{} · {}",
                    job.title(),
                    job_journal::started_label(job.extra.start)
                ),
                11.5,
                SUB,
            );
            ui.horizontal_wrapped(|ui| {
                if job.state == State::Running
                    && job.active()
                    && action_button(
                        ui,
                        "Stop job",
                        Glyph::JobStop,
                        Color32::from_rgb(254, 153, 153),
                        true,
                    )
                    .clicked()
                {
                    action = Action::Stop;
                }
                if job.state == State::Stopping {
                    action_button(
                        ui,
                        "Stopping…",
                        Glyph::JobStop,
                        Color32::from_rgb(254, 153, 153),
                        false,
                    );
                }
                if job.state == State::Done {
                    if job.t == Tool::Denoise && job.extra.kind.is_none() {
                        if action_button(ui, "Compare before / after", Glyph::Compare, ACCENT, true)
                            .clicked()
                        {
                            action = Action::Compare(job.id, job.input.clone(), job.output.clone());
                        }
                    } else if job.t != Tool::Deep
                        && job
                            .output
                            .extension()
                            .and_then(|ext| ext.to_str())
                            .is_some_and(|ext| {
                                [
                                    "exr", "vrimg", "png", "jpg", "jpeg", "tif", "tiff", "bmp",
                                    "hdr", "tga", "ply", "obj", "vrmesh",
                                ]
                                .iter()
                                .any(|v| ext.eq_ignore_ascii_case(v))
                            })
                    {
                        if action_button(ui, "View result", Glyph::Inspect, ACCENT, true)
                            .on_hover_text(job.output.to_string_lossy())
                            .clicked()
                        {
                            action = Action::Preview(job.output.clone());
                        }
                    }
                }
                if !job.active()
                    && job.extra.draft.is_some()
                    && action_button(ui, "Review in Render", Glyph::Refresh, ACCENT, true)
                        .on_hover_text(
                            "Load the original settings into Render without starting a worker",
                        )
                        .clicked()
                {
                    action = Action::PrepareRender;
                }
                if !job.output.as_os_str().is_empty()
                    && action_button(
                        ui,
                        "Open folder",
                        Glyph::Folder,
                        Color32::from_rgb(242, 192, 125),
                        true,
                    )
                    .clicked()
                {
                    action = Action::OpenFolder(job.output.clone());
                }
            });
            if let Some(reason) = &job.reason {
                ui.add(Label::new(RichText::new(reason).color(WARN).size(12.)).wrap());
            }
            if let Some(progress) = job
                .job
                .as_ref()
                .and_then(|job| *job.progress.try_lock().ok()?)
            {
                ui.horizontal_wrapped(|ui| {
                    label(
                        ui,
                        &format!("{} · #{}", progress.phase.label(), progress.frame),
                        12.,
                        SUB,
                    );
                    if let Some(eta) = progress.eta {
                        label(ui, &format!("ETA {}", human_duration(eta)), 11.5, SUB);
                    }
                });
                if let Some(percent) = progress.percent {
                    ui.add(ProgressBar::new((percent / 100.).clamp(0., 1.)).show_percentage());
                }
            }
            let items = job_journal::frame_items(job);
            if !items.is_empty() {
                render_disclosure::show(
                    ui,
                    "job-frame-items",
                    "Frames / files",
                    &items.len().to_string(),
                    Glyph::FrameRange,
                    false,
                    |ui| {
                        ScrollArea::vertical()
                            .id_salt(("job-frame-list", job.id))
                            .max_height(160.)
                            .show(ui, |ui| {
                                for (name, state) in &items {
                                    ui.horizontal_wrapped(|ui| {
                                        label(ui, name, 12., INK);
                                        label(
                                            ui,
                                            state,
                                            11.5,
                                            if state.starts_with("Failed") {
                                                WARN
                                            } else {
                                                SUB
                                            },
                                        );
                                    });
                                }
                            });
                    },
                );
            }
            ui.add_space(3.);
            let copied_id = ui.id().with(("jobs-log-copied", job.id));
            let now = ui.input(|i| i.time);
            let copied = ui
                .ctx()
                .data(|d| d.get_temp::<f64>(copied_id))
                .is_some_and(|at| now - at < 1.4);
            let mut jump = false;
            ui.horizontal_wrapped(|ui| {
                with_glyph(ui, Glyph::Log, "Process log", 14., INK);
                let count = job.logs.len();
                if count > 0 {
                    label(ui, &format!("Last {count} lines"), 11., QUIET);
                }
                if action_button(
                    ui,
                    if copied { "Copied" } else { "Copy log" },
                    Glyph::Copy,
                    Color32::from_rgb(171, 204, 255),
                    count > 0,
                )
                .clicked()
                {
                    ui.ctx()
                        .copy_text(job.logs.iter().cloned().collect::<Vec<_>>().join(
                            "
",
                        ));
                    ui.ctx().data_mut(|d| d.insert_temp(copied_id, now));
                    ui.ctx().request_repaint_after(Duration::from_millis(1400));
                }
                jump = action_button(ui, "Latest", Glyph::Collapse, ACCENT, count > 0)
                    .on_hover_text("Jump to the last retained line")
                    .clicked();
            });
            let max_height = (height - (ui.next_widget_position().y - at) - 90.).max(107.);
            frame(INSET, 10).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.set_min_height(max_height.min(155.));
                if job.logs.is_empty() {
                    label(ui, "No output received yet.", 12., QUIET);
                } else {
                    let scroll = ScrollArea::vertical()
                        .id_salt(("job-details-log", job.id))
                        .max_height(max_height)
                        .auto_shrink([false, true])
                        .stick_to_bottom(true);
                    let scroll = if jump {
                        scroll.vertical_scroll_offset(1_000_000.)
                    } else {
                        scroll
                    };
                    scroll.show(ui, |ui| {
                        for line in &job.logs {
                            ui.add(
                                Label::new(RichText::new(line).size(11.5).monospace().color(SUB))
                                    .wrap(),
                            );
                        }
                    });
                }
            });
            if !job.input.as_os_str().is_empty() || !job.output.as_os_str().is_empty() {
                render_disclosure::show(
                    ui,
                    "job-paths",
                    "Files and paths",
                    "",
                    Glyph::Folder,
                    false,
                    |ui| {
                        if !job.input.as_os_str().is_empty() {
                            path_row(ui, "Source", &job.input);
                        }
                        if !job.output.as_os_str().is_empty() {
                            path_row(ui, "Output", &job.output);
                        }
                    },
                );
            }
            if !job.extra.settings.is_empty() {
                render_disclosure::show(
                    ui,
                    "job-run-settings",
                    "Run settings",
                    "",
                    Glyph::Tune,
                    false,
                    |ui| {
                        if btn(ui, "Copy settings", Glyph::Copy, false).clicked() {
                            ui.ctx().copy_text(job.extra.settings.clone());
                        }
                        ScrollArea::vertical()
                            .id_salt(("job-copy-settings", job.id))
                            .max_height(145.)
                            .show(ui, |ui| {
                                ui.add(
                                    Label::new(
                                        RichText::new(&job.extra.settings)
                                            .monospace()
                                            .size(11.5)
                                            .color(SUB),
                                    )
                                    .wrap(),
                                );
                            });
                    },
                );
            }
            action
        })
        .inner
}

fn path_row(ui: &mut Ui, heading: &str, path: &Path) {
    frame(INSET, 7).show(ui, |ui| {
        let width = ui.available_width();
        ui.set_min_width(width);
        let caption = 55.;
        let button = 112.;
        let file = (width - caption - button - 18.).max(32.);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.;
            ui.allocate_ui_with_layout(
                vec2(caption, 36.),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_min_width(caption);
                    label(ui, heading, 11.5, SUB);
                },
            );
            ui.allocate_ui_with_layout(
                vec2(file, 36.),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_width(file);
                    let name = path.to_string_lossy();
                    ui.add(Label::new(RichText::new(name).size(12.).color(INK)).truncate())
                        .on_hover_text(path.display().to_string());
                },
            );
            if export_controls::secondary_action(ui, "Copy path", Glyph::Copy, button, true)
                .on_hover_text(format!("Copy {} path", heading.to_lowercase()))
                .clicked()
            {
                ui.ctx().copy_text(path.display().to_string());
            }
        });
    });
}

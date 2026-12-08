use super::*;

enum Selection {
    Files(Vec<PathBuf>),
    Destination(PathBuf),
}

#[derive(Default)]
pub(super) struct TextureBatch {
    inputs: Vec<PathBuf>,
    batch_mode: bool,
    destination: Option<PathBuf>,
    selection: Option<mpsc::Receiver<Option<Selection>>>,
    active: Option<core::texture_batch::Batch>,
    job_marker: Option<Instant>,
    logs: VecDeque<String>,
    error: Option<String>,
    stopping: bool,
}

impl TextureBatch {
    pub(super) fn job_observation(&self) -> Option<job_journal::Observation> {
        use crate::core::texture_batch::FileState::*;
        let marker = self.job_marker?;
        let status = self.active.as_ref()?.status();
        let failure = status.files.iter().any(|r| matches!(r.state, Failed(_)));
        let state = if status.finished {
            if status.cancelled { State::Cancelled } else if failure { State::Failed } else { State::Done }
        } else if self.stopping { State::Stopping } else { State::Running };
        let items = status.files.into_iter().map(|r| {
            let name = short_name(&r.input).to_string();
            let summary = match r.state { Pending => "Pending".into(), Running => "Converting".into(),
                Written => "Saved".into(), Failed(e) => format!("Failed: {e}"), Cancelled => "Cancelled".into() };
            (name, summary)
        }).collect();
        Some(job_journal::Observation { kind: job_journal::Kind::TextureBatch, marker,
            input: self.first_input()?.to_owned(), output: self.destination.clone().unwrap_or_default(),
            state, reason: None, logs: self.logs.clone(), items })
    }

    pub(super) fn busy(&self) -> bool {
        self.active.as_ref().is_some_and(|b| !b.status().finished)
    }

    pub(super) fn picking(&self) -> bool {
        self.selection.is_some()
    }

    pub(super) fn cancel(&mut self) {
        if let Some(batch) = &self.active {
            batch.cancel();
            self.stopping = true;
        }
    }

    pub(super) fn tick(&mut self) {
        if let Some(rx) = &self.selection {
            match rx.try_recv() {
                Ok(selection) => {
                    self.selection = None;
                    self.error = None;
                    match selection {
                        Some(Selection::Files(files)) => self.add_inputs(files),
                        Some(Selection::Destination(folder)) => {
                            if self.destination.as_ref() != Some(&folder) {
                                self.destination = Some(folder);
                                self.active = None;
                                self.logs.clear();
                            }
                        }
                        None => {}
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => self.selection = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if let Some(batch) = &self.active {
            for event in batch.logs.try_iter().take(256) {
                if let Event::Log(line) = event {
                    if self.logs.len() == 64 {
                        self.logs.pop_front();
                    }
                    self.logs.push_back(line);
                }
            }
        }
    }

    fn add_inputs(&mut self, files: Vec<PathBuf>) {
        if let Some(file) = files.iter().find(|p| !tiled_workbench::supported_input(p)) {
            self.error = Some(format!("‘{}’ isn't a supported texture. Choose image files, not folders.", short_name(file)));
            return;
        }
        let mut selection = self.inputs.clone();
        for file in files {
            if !selection.contains(&file) { selection.push(file); }
        }
        let limit = core::texture_batch::MAX_FILES;
        if selection.len() > limit {
            self.error = Some(format!("Choose at most {limit} textures."));
        } else if selection != self.inputs {
            self.inputs = selection;
            self.reset_results();
        }
    }

    fn reset_results(&mut self) {
        self.active = None;
        self.logs.clear();
        self.error = None;
    }

    fn include_single(&mut self, source: &Path) {
        if !tiled_workbench::supported_input(source) || self.inputs.first().is_some_and(|p| p == source) {
            return;
        }
        if let Some(index) = self.inputs.iter().position(|p| p == source) {
            if self.active.is_none() { self.inputs[..=index].rotate_right(1); }
        } else if self.inputs.len() < core::texture_batch::MAX_FILES {
            self.inputs.insert(0, source.to_owned());
            self.reset_results();
        } else {
            self.error = Some("The batch is full. Remove files before adding the single source.".into());
        }
    }

    pub(super) fn first_input(&self) -> Option<&Path> {
        self.inputs.first().map(PathBuf::as_path)
    }

    pub(super) fn source_summary(&self) -> String {
        match self.inputs.as_slice() {
            [] => String::new(),
            [first] => first.display().to_string(),
            [first, rest @ ..] => format!("{}  +{}", short_name(first), rest.len()),
        }
    }

    pub(super) fn output_summary(&self) -> String {
        self.destination.as_ref().map(|p| p.display().to_string()).unwrap_or_default()
    }

    /// Handle multi-file drops here rather than replacing the hidden single-image source.
    pub(super) fn accept_drop(&mut self, files: &[egui::DroppedFile], other_dialog: bool) -> bool {
        if !self.batch_mode || files.is_empty() {
            return false;
        }
        if self.busy() || self.picking() || other_dialog {
            self.error =
                Some("Finish the current batch or file selection before dropping files.".into());
        } else {
            let paths = files
                .iter()
                .filter_map(|file| file.path.clone())
                .collect::<Vec<_>>();
            if paths.is_empty() {
                self.error = Some("Choose files from a local folder.".into());
            } else {
                self.add_inputs(paths);
            }
        }
        true
    }

    pub(super) fn pick(&mut self, ctx: &Context, files: bool) {
        let (tx, rx) = mpsc::channel();
        self.selection = Some(rx);
        let ctx = ctx.clone();
        thread::spawn(move || {
            let dialog = rfd::FileDialog::new();
            let selected = if files {
                dialog
                    .set_title("Choose textures for the batch")
                    .add_filter("Texture images", Tool::Tiled.input_extensions())
                    .pick_files()
                    .map(Selection::Files)
            } else {
                dialog
                    .set_title("Choose a new output folder for the batch")
                    .pick_folder()
                    .map(Selection::Destination)
            };
            let _ = tx.send(selected);
            ctx.request_repaint();
        });
    }

    pub(super) fn choose_mode(&mut self, ui: &mut Ui, single: &Path, other_dialog: bool) -> bool {
        use render_controls::{Choice, choices};
        let available = !self.busy() && !self.picking() && !other_dialog;
        let items = [
            Choice { value: false, label: "Single image", icon: Some(Glyph::Frame), enabled: available, hint: "Convert one file." },
            Choice { value: true, label: "Batch textures", icon: Some(Glyph::FrameList), enabled: available, hint: "Convert multiple files to one folder." },
        ];
        if let Some(batch) = choices(ui, "tiled-source-mode", self.batch_mode, &items, None) {
            if batch && !self.batch_mode { self.include_single(single); }
            self.batch_mode = batch;
        }
        self.batch_mode
    }

    pub(super) fn blocked(&self, installed: bool, single_active: bool, other_dialog: bool) -> Option<&'static str> {
        if self.picking() || other_dialog { Some("Finish choosing files or a folder.") }
        else if !installed { Some("Choose a V-Ray installation with the texture converter.") }
        else if single_active { Some("Wait for the single-image conversion to finish.") }
        else if self.inputs.is_empty() { Some("Choose the files to convert.") }
        else if self.active.as_ref().is_some_and(|b| {
            let s = b.status();
            s.finished && s.files.iter().any(|row| matches!(row.state, core::texture_batch::FileState::Written))
        }) { Some("Change the files or output folder to start another batch.") }
        else if self.destination.is_none() { Some("Choose where to save the EXRs.") }
        else { None }
    }

    pub(super) fn start(&mut self, exe: &Path, options: &Options) {
        if let Some(folder) = self.destination.as_deref() {
            self.error = None;
            self.stopping = false;
            match core::texture_batch::start(exe, &self.inputs, folder, options) {
                Ok(batch) => {
                    self.job_marker = Some(Instant::now());
                    self.active = Some(batch);
                    self.logs.clear();
                }
                Err(e) => self.error = Some(e),
            }
        }
    }

    pub(super) fn stopping(&self) -> bool {
        self.stopping
    }

    pub(super) fn queue(&mut self, ui: &mut Ui, other_dialog: bool) {
        let snapshot = self.active.as_ref().map(|batch| batch.status());
        let editable = !self.picking() && !other_dialog && !self.busy();
        let mut remove = None;
        let mut clear = false;
        frame(SIDE, 16).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                with_glyph(ui, Glyph::FrameList, "Conversion queue", 17., INK);
                if editable && !self.inputs.is_empty() {
                    clear = ui.add(Button::new(RichText::new("Clear list").size(12.).color(SUB)).frame(false))
                        .on_hover_text("Remove entries from this list. No files are deleted.").clicked();
                }
            });
            if let Some(snapshot) = snapshot.as_ref() {
                draw_results(ui, snapshot);
            } else if self.inputs.is_empty() {
                label(ui, "No textures queued.", 12., QUIET);
            } else {
                ui.add_space(4.);
                batch_list(ui, "batch-chosen", self.inputs.len(), |ui| {
                    for (i, path) in self.inputs.iter().enumerate() {
                        if editable {
                            ui.horizontal(|ui| {
                                let width = (ui.available_width() - 36.).max(1.);
                                ui.allocate_ui_with_layout(vec2(width, 24.), Layout::top_down(Align::Min), |ui| {
                                    ui.set_width(width);
                                    draw_row(ui, i, path, None, None);
                                });
                                let hit = ui.add(Button::new(RichText::new("×").size(16.).color(SUB))
                                    .min_size(vec2(26., 24.)).frame(false)).on_hover_text(format!("Remove {}", short_name(path)));
                                hit.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, format!("Remove {}", short_name(path))));
                                if hit.clicked() { remove = Some(i); }
                            });
                        } else {
                            draw_row(ui, i, path, None, None);
                        }
                    }
                });
            }
            if let Some(e) = self.error.as_deref() {
                ui.add(Label::new(RichText::new(e).size(13.).color(WARN)).wrap());
            }
            if !self.logs.is_empty() {
                ui.collapsing("Converter log", |ui| {
                    ScrollArea::vertical().id_salt("batch-log").max_height(104.).stick_to_bottom(true)
                        .show(ui, |ui| for line in &self.logs {
                            ui.add(Label::new(RichText::new(line).size(11.5).color(SUB)).wrap());
                        });
                });
            }
        });
        if clear {
            self.inputs.clear();
            self.reset_results();
        } else if let Some(index) = remove {
            self.inputs.remove(index);
            self.reset_results();
        }
    }
}

fn short_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

fn draw_results(ui: &mut Ui, status: &crate::core::texture_batch::Status) {
    use crate::core::texture_batch::FileState as S;
    let total = status.files.len();
    let written = status
        .files
        .iter()
        .filter(|r| matches!(r.state, S::Written))
        .count();
    let failed = status
        .files
        .iter()
        .filter(|r| matches!(r.state, S::Failed(_)))
        .count();
    let cancelled = status
        .files
        .iter()
        .filter(|r| matches!(r.state, S::Cancelled))
        .count();
    let title = if status.cancelled {
        "Cancelled"
    } else if status.finished && failed > 0 {
        "Finished with errors"
    } else if status.finished {
        "Complete"
    } else {
        "Converting"
    };
    ui.add_space(6.);
    ui.horizontal_wrapped(|ui| {
        label(
            ui,
            title,
            14.,
            if failed > 0 {
                WARN
            } else if status.finished && !status.cancelled {
                SUCCESS
            } else {
                INK
            },
        );
        label(ui, &format!("{written} of {total} saved"), 12., SUB);
        if failed > 0 {
            label(ui, &format!("{failed} failed"), 12., WARN);
        }
        if cancelled > 0 {
            label(ui, &format!("{cancelled} cancelled"), 12., SUB);
        }
    });
    // Only file outcomes advance this bar, never elapsed time. On cancel,
    // leave its unprocessed portion empty rather than showing a full bar.
    let actual = (written + failed) as f32 / total.max(1) as f32;
    let fill = ui
        .ctx()
        .animate_value_with_time(ui.id().with("batch-completed"), actual, if motion::instant(ui.ctx()) { 0. } else { 0.16 });
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 4.), Sense::hover());
    ui.painter().rect_filled(r, 2, INSET);
    if fill > 0. {
        let end = pos2(r.left() + r.width() * fill.clamp(0., 1.), r.bottom());
        ui.painter().rect_filled(
            Rect::from_min_max(r.min, end),
            2,
            if failed > 0 { WARN } else { ACCENT },
        );
    }
    ui.add_space(6.);
    batch_list(ui, "batch-results", total, |ui| {
        for (i, row) in status.files.iter().enumerate() {
            draw_row(ui, i, &row.input, Some(&row.output), Some(&row.state));
        }
    });
}

fn batch_list(ui: &mut Ui, id: &str, count: usize, rows: impl FnOnce(&mut Ui)) {
    // Small batches fit naturally, including wrapped reasons; don't shave a few
    // pixels off the last file just to give a four-item list its own scrollbar.
    if count <= 5 {
        rows(ui);
    } else {
        let height = (24. + ui.spacing().item_spacing.y) * 5. - ui.spacing().item_spacing.y;
        ScrollArea::vertical()
            .id_salt(id)
            .max_height(height)
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
            .auto_shrink([false, true])
            .show(ui, rows);
    }
}

fn draw_row(
    ui: &mut Ui,
    i: usize,
    path: &Path,
    output: Option<&Path>,
    state: Option<&crate::core::texture_batch::FileState>,
) {
    use crate::core::texture_batch::FileState as S;
    let (name, tint, glyph) = match state {
        None => ("", QUIET, Glyph::Source),
        Some(S::Pending) => ("Waiting", SUB, Glyph::Source),
        Some(S::Running) => ("Converting", ACCENT, Glyph::Convert),
        Some(S::Written) => ("Saved", SUCCESS, Glyph::Check),
        Some(S::Failed(_)) => ("Failed", WARN, Glyph::Warning),
        Some(S::Cancelled) => ("Cancelled", SUB, Glyph::Stop),
    };
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.), Sense::hover());
    if i % 2 == 0 {
        ui.painter().rect_filled(r, 5, INSET);
    }
    art::glyph(
        ui,
        glyph,
        Rect::from_center_size(pos2(r.left() + 13., r.center().y), vec2(14., 14.)),
        tint,
    );
    let label_area = Rect::from_min_max(
        pos2(r.left() + 27., r.top()),
        pos2(
            (r.right() - if state.is_some() { 88. } else { 8. }).max(r.left() + 28.),
            r.bottom(),
        ),
    );
    let mut file_ui = ui.new_child(
        UiBuilder::new()
            .id_salt(("filename", i))
            .max_rect(label_area)
            .layout(Layout::left_to_right(Align::Center)),
    );
    file_ui
        .add(Label::new(RichText::new(short_name(path)).size(13.).color(INK)).truncate())
        .on_hover_text(path.display().to_string());
    if state.is_some() {
        let status_area = Rect::from_min_max(
            pos2(label_area.right() + 2., r.top()),
            pos2(r.right() - 7., r.bottom()),
        );
        let mut status_ui = ui.new_child(
            UiBuilder::new()
                .id_salt(("state", i))
                .max_rect(status_area)
                .layout(Layout::right_to_left(Align::Center)),
        );
        let hit = status_ui.add(Label::new(RichText::new(name).size(12.).color(tint)).truncate());
        if let Some(p) = output {
            hit.on_hover_text(format!("Output: {}", p.display()));
        }
    }
    if let Some(S::Failed(problem)) = state {
        ui.add(Label::new(RichText::new(problem).size(12.).color(WARN)).wrap());
    }
}

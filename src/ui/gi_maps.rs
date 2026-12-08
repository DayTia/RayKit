//! Native workspace for V-Ray lighting caches.
use super::*;
use crate::core::gi;

const MAP_EXT: &str = "vrmap";
const MAX_MAPS: usize = 16;
const MAX_POINTS: usize = 2048;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Mode {
    #[default]
    Inspect,
    Merge,
    Export,
}
impl Mode {
    fn title(self) -> &'static str {
        match self {
            Self::Inspect => "Inspect",
            Self::Merge => "Merge",
            Self::Export => "Export points",
        }
    }
    fn action(self) -> (&'static str, Glyph) {
        match self {
            Self::Inspect => ("Inspect map", Glyph::Inspect),
            Self::Merge => ("Merge maps", Glyph::Convert),
            Self::Export => ("Export points", Glyph::ExportPoints),
        }
    }
    fn description(self) -> &'static str {
        match self {
            Self::Inspect => "Read a map’s sample count without changing the file.",
            Self::Merge => "Combine irradiance maps into a new file. The originals stay untouched.",
            Self::Export => "Save sample positions as a PTS point cloud.",
        }
    }
}

enum Selection {
    Inputs(Vec<PathBuf>),
    Output(PathBuf),
}

#[derive(Default)]
struct Outcome {
    report: Option<gi::Report>,
    preview: Option<Preview>,
    error: Option<String>,
    stopped: bool,
    logs: VecDeque<String>,
}

struct Active {
    mode: Mode,
    job: gi::Job,
    stopping: bool,
}

#[derive(Default)]
pub(super) struct GiMaps {
    mode: Mode,
    single: Option<PathBuf>,
    maps: Vec<PathBuf>,
    merged: Option<PathBuf>,
    exported: Option<PathBuf>,
    rgb: bool,
    picker: Option<mpsc::Receiver<Option<Selection>>>,
    active: Option<Active>,
    job_marker: Option<(Instant, Mode, PathBuf, PathBuf)>,
    outcomes: [Outcome; 3],
    input_error: Option<String>,
}

impl GiMaps {
    pub(super) fn job_observation(&self) -> Option<job_journal::Observation> {
        let (marker, mode, input, output) = self.job_marker.as_ref()?;
        let outcome = &self.outcomes[*mode as usize];
        let state = match self.active.as_ref() {
            Some(active) if active.stopping => State::Stopping,
            Some(_) => State::Running,
            None if outcome.stopped => State::Cancelled,
            None if outcome.error.is_some() => State::Failed,
            None if outcome.report.is_some() => State::Done,
            None => return None,
        };
        Some(job_journal::Observation { kind: job_journal::Kind::Gi, marker: *marker,
            input: input.clone(), output: outcome.report.as_ref().and_then(|r| r.output.clone()).unwrap_or_else(|| output.clone()),
            state, reason: outcome.error.clone(), logs: outcome.logs.clone(), items: Vec::new() })
    }

    pub(super) fn busy(&self) -> bool {
        self.active.is_some()
    }
    pub(super) fn picking(&self) -> bool {
        self.picker.is_some()
    }
    pub(super) fn cancel(&mut self) {
        if let Some(active) = &mut self.active {
            active.job.cancel.store(true, Ordering::Release);
            active.stopping = true;
        }
    }
    pub(super) fn tick(&mut self) {
        if let Some(rx) = &self.picker {
            match rx.try_recv() {
                Ok(selection) => {
                    self.picker = None;
                    if let Some(selection) = selection {
                        self.input_error = None;
                        match selection {
                            Selection::Inputs(inputs) => self.set_inputs(inputs),
                            Selection::Output(output) => self.set_output(output),
                        }
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => self.picker = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        let Some(active) = &self.active else { return };
        let outcome = &mut self.outcomes[active.mode as usize];
        let result = match active.job.result.try_recv() {
            Ok(result) => Some(result),
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(
                "The map utility closed without reporting a result.".into(),
            )),
            Err(mpsc::TryRecvError::Empty) => None,
        };
        for event in active.job.logs.try_iter().take(256) {
            if let Event::Log(line) = event {
                if outcome.logs.len() == 80 {
                    outcome.logs.pop_front();
                }
                outcome.logs.push_back(line);
            }
        }
        if let Some(result) = result {
            match result {
                Ok(report) => {
                    outcome.preview = Preview::new(&report.points);
                    outcome.report = Some(report);
                }
                Err(message) => {
                    outcome.stopped =
                        active.stopping && message.to_ascii_lowercase().contains("cancel");
                    outcome.error = Some(message);
                }
            }
            self.active = None;
        }
    }

    fn inputs(&self) -> &[PathBuf] {
        if self.mode == Mode::Merge {
            &self.maps
        } else {
            self.single.as_slice()
        }
    }
    fn output(&self) -> Option<&Path> {
        match self.mode {
            Mode::Inspect => None,
            Mode::Merge => self.merged.as_deref(),
            Mode::Export => self.exported.as_deref(),
        }
    }
    fn set_inputs(&mut self, maps: Vec<PathBuf>) {
        if maps.is_empty() {
            return;
        }
        if let Some(file) = maps.iter().find(|p| {
            !p.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case(MAP_EXT))
        }) {
            self.input_error = Some(format!(
                "“{}” isn’t a .vrmap irradiance map.",
                filename(file)
            ));
        } else if self.mode != Mode::Merge && maps.len() != 1 {
            self.input_error = Some("Choose one map here, or switch to Merge.".into());
        } else if maps.len() > MAX_MAPS {
            self.input_error = Some(format!("Choose up to {MAX_MAPS} maps at a time."));
        } else {
            self.input_error = None;
            if self.mode == Mode::Merge && self.maps != maps {
                self.maps = maps;
                self.outcomes[Mode::Merge as usize] = Outcome::default();
            } else if self.mode != Mode::Merge && self.single.as_ref() != maps.first() {
                self.single = maps.into_iter().next();
                self.outcomes[Mode::Inspect as usize] = Outcome::default();
                self.outcomes[Mode::Export as usize] = Outcome::default();
            }
        }
    }
    fn set_output(&mut self, path: PathBuf) {
        let out = match self.mode {
            Mode::Inspect => return,
            Mode::Merge => &mut self.merged,
            Mode::Export => &mut self.exported,
        };
        if out.as_ref() != Some(&path) {
            *out = Some(path);
            let result = &mut self.outcomes[self.mode as usize];
            if result.report.is_none() {
                *result = Outcome::default();
            }
        }
    }
    pub(super) fn drop_files(&mut self, files: &[egui::DroppedFile], other_picker: bool) {
        if files.is_empty() {
            return;
        }
        if self.busy() || self.picking() || other_picker {
            self.input_error =
                Some("Wait for the current operation or file picker before dropping maps.".into());
            return;
        }
        let paths = files
            .iter()
            .filter_map(|f| f.path.clone())
            .collect::<Vec<_>>();
        if paths.is_empty() {
            self.input_error = Some("Choose a .vrmap file from a local folder.".into());
            return;
        }
        self.set_inputs(paths);
    }

    fn pick(&mut self, ctx: &Context, output: bool) {
        let ctx = ctx.clone();
        let mode = self.mode;
        let first = self.inputs().first();
        let existing = self.output().filter(|_| output);
        let directory = existing
            .or(first.map(PathBuf::as_path))
            .and_then(Path::parent)
            .map(Path::to_path_buf);
        let ext = if mode == Mode::Export { "pts" } else { MAP_EXT };
        let name = existing.map(filename).unwrap_or_else(|| {
            let stem = first
                .and_then(|p| p.file_stem())
                .and_then(|s| s.to_str())
                .unwrap_or("lighting");
            if mode == Mode::Merge {
                format!("{stem}-merged.{ext}")
            } else {
                format!("{stem}.{ext}")
            }
        });
        let (tx, rx) = mpsc::channel();
        self.picker = Some(rx);
        thread::spawn(move || {
            let mut dialog = rfd::FileDialog::new();
            if let Some(path) = directory {
                dialog = dialog.set_directory(path);
            }
            let selected = if output {
                dialog
                    .set_title("Choose a new output file")
                    .set_file_name(name)
                    .add_filter(
                        if mode == Mode::Export {
                            "PTS point cloud"
                        } else {
                            "V-Ray irradiance map"
                        },
                        &[ext],
                    )
                    .save_file()
                    .map(|p| {
                        Selection::Output(if p.extension().is_none() {
                            p.with_extension(ext)
                        } else {
                            p
                        })
                    })
            } else {
                let dialog = dialog
                    .set_title("Choose V-Ray irradiance maps")
                    .add_filter("V-Ray irradiance map", &[MAP_EXT]);
                if mode == Mode::Merge {
                    dialog.pick_files().map(Selection::Inputs)
                } else {
                    dialog.pick_file().map(|p| Selection::Inputs(vec![p]))
                }
            };
            let _ = tx.send(selected);
            ctx.request_repaint();
        });
    }

    fn start(&mut self, exe: &Path) {
        let request = match self.mode {
            Mode::Inspect => self.single.clone().map(gi::Request::Inspect),
            Mode::Merge => self.merged.clone().map(|output| gi::Request::Merge {
                inputs: self.maps.clone(),
                output,
            }),
            Mode::Export => {
                self.single
                    .clone()
                    .zip(self.exported.clone())
                    .map(|(input, output)| gi::Request::Export {
                        input,
                        output,
                        rgb: self.rgb,
                    })
            }
        };
        let Some(request) = request else { return };
        let (input, output) = match &request {
            gi::Request::Inspect(input) => (input.clone(), PathBuf::new()),
            gi::Request::Merge { inputs, output } => (inputs.first().cloned().unwrap_or_default(), output.clone()),
            gi::Request::Export { input, output, .. } => (input.clone(), output.clone()),
        };
        self.job_marker = Some((Instant::now(), self.mode, input, output));
        self.input_error = None;
        let outcome = &mut self.outcomes[self.mode as usize];
        *outcome = Outcome::default();
        match gi::start(exe, request) {
            Ok(job) => {
                self.active = Some(Active {
                    mode: self.mode,
                    job,
                    stopping: false,
                })
            }
            Err(error) => outcome.error = Some(error),
        }
    }

    fn show(
        &mut self,
        ui: &mut Ui,
        exe: Option<&Path>,
        scanning: bool,
        other_picker: bool,
    ) -> bool {
        use render_controls::{Choice, choices};
        let can_switch = !self.picking() && !self.busy() && !other_picker;
        let modes = [Mode::Inspect, Mode::Merge, Mode::Export].map(|value| Choice {
            value, label: value.title(), icon: Some(value.action().1), enabled: can_switch,
            hint: value.description(),
        });
        if let Some(mode) = choices(ui, "gi-workflow", self.mode, &modes, None)
            && self.mode != mode
        {
            self.mode = mode;
            self.input_error = None;
        }
        ui.add_space(7.);
        let width = ui.available_width();
        if width >= 740. {
            let gap = 16.;
            let column = (width - gap) * 0.5;
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                ui.allocate_ui_with_layout(vec2(column, 0.), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(column);
                    self.files(ui, can_switch);
                });
                ui.allocate_ui_with_layout(vec2(column, 0.), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(column);
                    self.summary(ui);
                });
            });
        } else {
            self.files(ui, can_switch);
            ui.add_space(6.);
            self.summary(ui);
        }
        ui.add_space(7.);
        let settings = self.actions(ui, exe, scanning, can_switch);
        self.details(ui);
        settings
    }

    fn files(&mut self, ui: &mut Ui, enabled: bool) {
        frame(SIDE, 16).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.set_min_height(222.);
            ui.spacing_mut().item_spacing = vec2(9., 4.);
            with_glyph(ui, Glyph::Folder, "Files", 17., INK);
            ui.add_space(5.);
            with_glyph(ui, Glyph::Source, "Source", 12., SUB);
            let mut name = match self.inputs() {
                [] => String::new(),
                [one] => filename(one),
                [first, rest @ ..] => format!("{}  +{}", filename(first), rest.len()),
            };
            let input_hint = if self.mode == Mode::Merge { "Choose or drop .vrmap files…" } else { "Choose or drop a .vrmap…" };
            if export_controls::file_row(ui, "gi-source", &mut name, input_hint, false, enabled, Glyph::Folder) {
                self.pick(ui.ctx(), false);
            }
            ui.add_space(5.);
            with_glyph(ui, Glyph::Save, "Output", 12., SUB);
            let has_output = self.mode != Mode::Inspect;
            let mut output = self.output().map(filename).unwrap_or_default();
            let hint = match self.mode {
                Mode::Inspect => "No output file in Inspect",
                Mode::Merge => "Choose a new .vrmap…",
                Mode::Export => "Choose a new .pts file…",
            };
            if export_controls::file_row(ui, "gi-output", &mut output, hint, false,
                has_output && enabled && !self.inputs().is_empty(), Glyph::Save)
            {
                self.pick(ui.ctx(), true);
            }
            motion::reveal(ui, "gi-export-rgb", self.mode == Mode::Export, |ui| {
                ui.add_enabled_ui(enabled, |ui| {
                    render_controls::check(ui, &mut self.rgb, "Include RGB values")
                        .on_hover_text("Write RGB columns if supplied by V-Ray. The preview shows positions only.");
                });
            });
        });
    }

    fn summary(&self, ui: &mut Ui) {
        let outcome = &self.outcomes[self.mode as usize];
        frame(SIDE, 16).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.set_min_height(222.);
            ui.spacing_mut().item_spacing = vec2(9., 4.);
            with_glyph(ui, Glyph::Result, "Result", 17., INK);
            ui.add_space(5.);
            let (title, color) = if let Some(active) = &self.active {
                if active.stopping { ("Stopping", SUB) } else { ("In progress", ACCENT) }
            } else if outcome.stopped {
                ("Cancelled", SUB)
            } else if outcome.error.is_some() {
                ("Couldn’t finish", WARN)
            } else if outcome.report.is_some() {
                (if self.mode == Mode::Inspect { "Map inspected" } else { "File created" }, SUCCESS)
            } else {
                ("No result yet", SUB)
            };
            ui.horizontal_wrapped(|ui| {
                if self.active.is_some() { ui.add(egui::Spinner::new().size(13.)); }
                label(ui, title, 13., color);
            });
            ui.add_space(4.);
            if let Some(report) = &outcome.report {
                ui.horizontal_wrapped(|ui| {
                    label(ui, &count(report.samples), 27., color);
                    label(ui, "lighting samples", 12., SUB);
                });
                if let Some(path) = &report.output { file_row(ui, path, true); }
            }
            ui.add(Label::new(RichText::new(self.mode.description()).color(SUB).size(12.)).wrap());
        });
    }

    fn actions(&mut self, ui: &mut Ui, exe: Option<&Path>, scanning: bool, can_pick: bool) -> bool {
        let reason = if scanning {
            Some("Looking for the V-Ray map utility…")
        } else if exe.is_none() {
            Some("This V-Ray installation doesn’t include the map utility.")
        } else if !can_pick {
            Some("Finish choosing files first.")
        } else if self.mode == Mode::Merge && self.maps.len() < 2 {
            Some("Choose at least two irradiance maps.")
        } else if self.inputs().is_empty() {
            Some("Choose a map to continue.")
        } else if self.mode != Mode::Inspect && self.output().is_none() {
            Some("Choose a new output file.")
        } else if self.output().is_some_and(|path| {
            self.outcomes[self.mode as usize].report.as_ref().and_then(|r| r.output.as_deref()) == Some(path)
        }) {
            Some("Choose a different output to run again.")
        } else {
            None
        };
        let mut settings = false;
        frame(SIDE, 16).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            let actions = |ui: &mut Ui| {
                ui.spacing_mut().item_spacing.x = 12.;
                if let Some(active) = &self.active {
                    use render_controls::ActionState::{Running, Stopping};
                    let (name, state) = if active.stopping { ("Stopping…", Stopping) } else { ("Cancel", Running) };
                    if render_controls::action(ui, name, state).clicked() { self.cancel(); }
                } else {
                    let (name, icon) = self.mode.action();
                    let ready = reason.is_none();
                    if render_controls::action_sized(ui, name, icon,
                        if ready { SUCCESS } else { SUB }, ready, 190., render_controls::ACTION_FILL).clicked()
                        && let Some(exe) = exe
                    {
                        self.start(exe);
                    }
                    if exe.is_none() && !scanning {
                        settings = export_controls::secondary_action(ui, "V-Ray installations", Glyph::Chain, 172., true).clicked();
                    }
                }
            };
            if ui.available_width() >= 374. || exe.is_some() || scanning { ui.horizontal(actions); }
            else { ui.vertical(actions); }
            if let Some(status) = self.input_error.as_deref().or(self.outcomes[self.mode as usize].error.as_deref()) {
                ui.add(Label::new(RichText::new(status).size(12.).color(WARN)).wrap());
            } else if let Some(message) = if self.active.is_some() { None } else { reason } {
                ui.add(Label::new(RichText::new(message).size(11.5).color(SUB)).wrap());
            } else if self.mode != Mode::Inspect && self.active.is_none() {
                label(ui, "Existing files won’t be replaced.", 11.5, SUB);
            }
        });
        settings
    }

    fn details(&mut self, ui: &mut Ui) {
        if self.inputs().len() > 1 {
            ui.add_space(7.);
            frame(SIDE, 16).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                with_glyph(ui, Glyph::FrameList, "Selected maps", 17., INK);
                let rows = |ui: &mut Ui| {
                    for path in self.inputs() { file_row(ui, path, false); }
                };
                if self.inputs().len() <= 3 {
                    rows(ui);
                } else {
                    ScrollArea::vertical().id_salt("gi-inputs").max_height(145.).show(ui, rows);
                }
            });
        }
        let outcome = &mut self.outcomes[self.mode as usize];
        if outcome.preview.is_none() && outcome.logs.is_empty() { return; }
        ui.add_space(7.);
        frame(SIDE, 16).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            if let Some(preview) = &mut outcome.preview {
                preview.show(ui, outcome.report.as_ref().map_or(preview.points.len(), |report| report.samples));
            }
            if !outcome.logs.is_empty() {
                ui.collapsing("Utility log", |ui| {
                    ScrollArea::vertical().id_salt("gi-log").max_height(123.).stick_to_bottom(true)
                        .show(ui, |ui| for line in &outcome.logs { label(ui, line, 11.5, SUB); });
                });
            }
        });
    }
}

impl App {
    pub(super) fn gi_maps_workbench(&mut self, ui: &mut Ui, other_picker: bool) {
        let width = ui.available_width().min(1056.);
        let inset = (ui.available_width() - width) * 0.5;
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.;
            ui.add_space(inset);
            ui.allocate_ui_with_layout(vec2(width, 0.), Layout::top_down(Align::Min), |ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing.x = 9.;
                self.utility_workbench_title(ui, "gi", "GI Maps");
                if self.page == Page::GiMaps
                    && self.gi_maps.show(ui, self.gi_utility.as_deref(), self.scan.is_some(), other_picker)
                {
                    self.change(ui.ctx(), Page::Settings);
                }
            });
        });
    }
}

fn filename(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

fn file_row(ui: &mut Ui, path: &Path, copy: bool) {
    let mut copied = false;
    frame(INSET, 8).corner_radius(8).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 9.;
            let reserve = if copy { 121. } else { 0. };
            let width = (ui.available_width() - reserve).max(18.);
            ui.allocate_ui_with_layout(vec2(width, 36.), Layout::left_to_right(Align::Center), |ui| {
                ui.set_width(width);
                let (r, _) = ui.allocate_exact_size(vec2(15., 16.), Sense::hover());
                art::glyph(ui, Glyph::Source, r, ACCENT);
                ui.add(Label::new(RichText::new(filename(path)).size(13.).color(INK)).truncate())
                    .on_hover_text(path.display().to_string());
            });
            if copy {
                copied = export_controls::secondary_action(ui, "Copy path", Glyph::Copy, 112., true)
                    .on_hover_text("Copy the full output path").clicked();
            }
        });
    });
    if copied { ui.ctx().copy_text(path.display().to_string()); }
}

fn count(n: usize) -> String {
    let str = n.to_string();
    let mut grouped = String::new();
    for (i, c) in str.chars().enumerate() {
        if i > 0 && (str.len() - i).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(c);
    }
    grouped
}

struct Preview {
    points: Vec<[f32; 3]>,
    yaw: f32,
    pitch: f32,
    zoom: f32,
    floor_z: f32,
    top: bool,
}
impl Preview {
    fn new(points: &[[f32; 3]]) -> Option<Self> {
        let step = points.len().div_ceil(MAX_POINTS).max(1);
        let mut points: Vec<_> = points
            .iter()
            .step_by(step)
            .filter(|p| p.iter().all(|v| v.is_finite()))
            .copied()
            .collect();
        if points.is_empty() {
            return None;
        }
        let mut lo = [f64::INFINITY; 3];
        let mut hi = [f64::NEG_INFINITY; 3];
        for p in &points {
            for axis in 0..3 {
                lo[axis] = lo[axis].min(f64::from(p[axis]));
                hi[axis] = hi[axis].max(f64::from(p[axis]));
            }
        }
        let size = (0..3)
            .map(|a| hi[a] - lo[a])
            .fold(0.0_f64, f64::max)
            .max(1e-30);
        for p in &mut points {
            for axis in 0..3 {
                p[axis] = ((f64::from(p[axis]) - (hi[axis] + lo[axis]) * 0.5) / size) as f32;
            }
        }
        let floor_z = points.iter().map(|p| p[2]).fold(f32::INFINITY, f32::min);
        Some(Self { points, yaw: 0.60, pitch: 0.55, zoom: 1., floor_z, top: false })
    }

    fn fit(&mut self) {
        self.yaw = 0.60;
        self.pitch = 0.55;
        self.zoom = 1.;
    }

    fn show(&mut self, ui: &mut Ui, total: usize) {
        use render_controls::Choice;
        frame(INSET, 7).corner_radius(8).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 9.;
                with_glyph(ui, Glyph::PointCloud, "Point preview", 14., INK);
                if let Some(top) = render_controls::choices(ui, "gi-point-view", self.top,
                    &[Choice::new(false, "Orbit"), Choice::new(true, "Top")], None) { self.top = top; }
                if export_controls::secondary_action(ui, "Fit view", Glyph::Refresh, 93., true).clicked() { self.fit(); }
            });
        });
        ui.add_space(3.);
        let w = ui.available_width();
        let (r, drag) = ui.allocate_exact_size(
            vec2(w, (w * 0.44).clamp(212., 330.)), Sense::click_and_drag());
        if drag.dragged() && !self.top {
            let delta = ui.input(|i| i.pointer.delta());
            self.yaw = (self.yaw + delta.x * 0.009).rem_euclid(std::f32::consts::TAU);
            self.pitch = (self.pitch + delta.y * 0.009).clamp(-1.45, 1.45);
        }
        if drag.hovered() && ui.input(|i| i.modifiers.ctrl) {
            ui.input_mut(|i| {
                self.zoom = (self.zoom * (i.smooth_scroll_delta.y * 0.0024).exp()).clamp(0.5, 4.);
                i.smooth_scroll_delta.y = 0.;
            });
        }
        if drag.double_clicked() { self.fit(); }

        let p = ui.painter_at(r);
        p.rect_filled(r, 9, Color32::from_rgb(14, 19, 26));
        let (sy, cy) = if self.top { (0., 1.) } else { self.yaw.sin_cos() };
        let (sp, cp) = if self.top { (1., 0.) } else { self.pitch.sin_cos() };
        let inner = r.shrink2(vec2(13., 31.));
        // Equal scale on X/Y/Z preserves proportions; the cage's horizontal
        // grid is a reference plane at the lowest sampled Z, not geometry.
        let scale = inner.width().min(inner.height()) * 0.84 * self.zoom;
        let project = |[x, y, z]: [f32; 3]| {
            let plane = x * sy + y * cy;
            let sx = x * cy - y * sy;
            let s_y = z * cp - plane * sp;
            (inner.center() + vec2(sx, -s_y) * scale, z * sp + plane * cp)
        };
        let layer = p.with_clip_rect(inner.intersect(ui.clip_rect()));
        for i in -4..=4 {
            let a = i as f32 * 0.13;
            let tone = Color32::from_rgb(30, 45, 59);
            let stroke = Stroke::new(1., if i == 0 { mix(tone, SUB, 0.18) } else { tone });
            for (from, to) in [
                ([a, -0.52, self.floor_z], [a, 0.52, self.floor_z]),
                ([-0.52, a, self.floor_z], [0.52, a, self.floor_z]),
            ] {
                layer.line_segment([project(from).0, project(to).0], stroke);
            }
        }
        let mut projected: Vec<_> = self.points.iter().copied().map(project).collect();
        projected.sort_unstable_by(|a, b| a.1.total_cmp(&b.1));
        for (xy, depth) in projected {
            let depth = ((depth + 0.8) / 1.6).clamp(0., 1.);
            layer.circle_filled(xy, egui::lerp(1.3..=2.15, depth),
                mix(Color32::from_rgb(74, 120, 169), Color32::from_rgb(180, 229, 255), depth));
        }
        let anchor = r.left_bottom() + vec2(29., -47.);
        for (name, xyz, color) in [
            ("X", [1., 0., 0.], Color32::from_rgb(232, 131, 133)),
            ("Y", [0., 1., 0.], Color32::from_rgb(130, 212, 168)),
            ("Z", [0., 0., 1.], Color32::from_rgb(124, 191, 241)),
        ] {
            if self.top && name == "Z" { continue; }
            let d = (project(xyz).0 - inner.center()) / scale * 19.;
            p.line_segment([anchor, anchor + d], Stroke::new(1.2, color));
            p.text(anchor + d * 1.25, Align2::CENTER_CENTER, name, FontId::proportional(10.), color);
        }
        let shown = format!("{} / {} samples shown", count(self.points.len()), count(total));
        p.text(r.left_bottom() + vec2(12., -10.), Align2::LEFT_BOTTOM, shown, FontId::proportional(11.5), SUB);
        if r.width() >= 320. {
            p.text(r.right_bottom() + vec2(-12., -10.), Align2::RIGHT_BOTTOM,
                "Positions only", FontId::proportional(11.5), QUIET);
        }
        drag.on_hover_cursor(if self.top { CursorIcon::Default } else { CursorIcon::Grab })
            .on_hover_text("Drag to orbit. Ctrl + wheel to zoom. Double-click to fit. Colors indicate depth, not lighting.");
    }
}

#[cfg(test)]
impl GiMaps {
    pub(super) fn seed_capture_result(&mut self, state: usize) {
        self.mode = [Mode::Inspect, Mode::Merge, Mode::Export][state];
        self.set_inputs(match self.mode {
            Mode::Merge => vec!["studio-base.vrmap".into(), "studio-fill.vrmap".into()],
            _ => vec!["studio-base.vrmap".into()],
        });
        let output = match self.mode {
            Mode::Inspect => None,
            Mode::Merge => Some(PathBuf::from("studio-merged.vrmap")),
            Mode::Export => Some(PathBuf::from("studio-lighting.pts")),
        };
        if let Some(p) = output.clone() { self.set_output(p); }
        let mut points = Vec::new();
        if self.mode == Mode::Export {
            for i in 0..23 {
                for j in 0..17 {
                    let x = (i as f32 - 11.) / 11.;
                    let y = (j as f32 - 8.) / 8.;
                    let offset = ((i * 83 + j * 37) as f32).sin() * 0.025;
                    points.push([x + offset, y - offset, -0.55]);
                    if j < 12 { points.push([x - offset, 1., -0.55 + j as f32 * 0.10 + offset]); }
                    if j < 9 { points.push([-1., x, -0.55 + j as f32 * 0.10 - offset]); }
                }
            }
        }
        let outcome = &mut self.outcomes[state];
        outcome.preview = Preview::new(&points);
        outcome.report = Some(gi::Report { samples: if state == 1 { 17_624 } else { 12_480 }, output, points });
    }
}

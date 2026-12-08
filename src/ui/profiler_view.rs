//! Local, read-only inspection of a renderer's timing export. The two views deliberately
//! separate cumulative work (which overlaps) from captured, elapsed trace time.
use super::{
    input_fields,ACCENT, CARD, Glyph, INK, INSET, QUIET, SEL, SUB, WARN, btn, frame};
use crate::profile_report::{self, Report, format_duration};
use eframe::egui::*;
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::mpsc::{self, Receiver, TryRecvError},
    time::Duration,
};

const ROW_GAP: f32 = 1.;
const EVENT_DETAILS_HEIGHT: f32 = 59.;
const RULE: Color32 = Color32::from_rgb(54, 65, 78);
const BAND_BG: Color32 = Color32::from_rgb(41, 51, 63);
const BAND_INK: Color32 = Color32::from_rgb(17, 25, 35);
const MAX_INDIVIDUAL_SLICES: usize = 5;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Hotspots,
    Timeline,
}

#[derive(Default)]
pub(super) struct ProfilerView {
    open_task: Option<Receiver<Result<Loaded, String>>>,
    queued_path: Option<PathBuf>,
    loaded: Option<Loaded>,
    error: Option<String>,
    tab: Tab,
    query: String,
    focus: Option<usize>,
    selected_event: Option<(usize, usize)>,
    show_wrappers: bool,
    reset_scroll: bool,
    matches: Vec<usize>,
    dirty: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WorkKind {
    Frame,
    Setup,
    Geometry,
    Lighting,
    Materials,
    Textures,
    Output,
    Other,
}

impl WorkKind {
    fn classify(name: &str, category: &str) -> Self {
        if frame_wrapper(name) {
            return Self::Frame;
        }
        let name = format!("{name} {category}").to_ascii_lowercase();
        let has = |words: &[&str]| words.iter().any(|word| name.contains(word));
        if has(&["texture", "bump", "mapping", "uv "]) {
            Self::Textures
        } else if has(&[
            "geometry",
            "mesh",
            "proxy",
            "tessell",
            "subdivis",
            "displacement",
            "acceleration structure",
            "bvh",
        ]) {
            Self::Geometry
        } else if has(&[
            "light",
            "illumination",
            "shadow",
            "radiance",
            "photon",
            "irradiance",
            "caustic",
        ]) || name
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|word| word == "gi")
        {
            Self::Lighting
        } else if has(&[
            "material",
            "shad",
            "reflection",
            "refraction",
            "metal",
            "bsdf",
            "brdf",
        ]) {
            Self::Materials
        } else if has(&[
            "image output",
            "save image",
            "write image",
            "denois",
            "color correction",
            "tone map",
            "frame buffer",
            "output",
            "composit",
        ]) {
            Self::Output
        } else if has(&[
            "initializ",
            "prepar",
            "plugin",
            "setup",
            "load scene",
            "export scene",
            "translate",
        ]) {
            Self::Setup
        } else {
            Self::Other
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Frame => "Whole frame",
            Self::Setup => "Setup",
            Self::Geometry => "Geometry",
            Self::Lighting => "Lighting",
            Self::Materials => "Materials",
            Self::Textures => "Textures",
            Self::Output => "Output",
            Self::Other => "Other work",
        }
    }

    fn tint(self) -> Color32 {
        match self {
            Self::Frame => Color32::from_rgb(152, 171, 197),
            Self::Setup => Color32::from_rgb(116, 169, 248),
            Self::Geometry => Color32::from_rgb(96, 201, 235),
            Self::Lighting => Color32::from_rgb(253, 190, 98),
            Self::Materials => Color32::from_rgb(199, 157, 250),
            Self::Textures => Color32::from_rgb(97, 216, 196),
            Self::Output => Color32::from_rgb(246, 148, 183),
            Self::Other => Color32::from_rgb(165, 180, 211),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Slice {
    event: Option<usize>,
    duration: f64,
    runs: usize,
}

struct Loaded {
    report: Report,
    by_time: Vec<usize>,
    by_cost: Vec<usize>,
    threads: usize,
    first: f64,
    wrappers: usize,
    breakdowns: Vec<Vec<Slice>>,
    kinds: Vec<WorkKind>,
    event_kinds: Vec<WorkKind>,
    longest_runs: Vec<Option<usize>>,
    longest_event: Option<usize>,
    priority_groups: Vec<usize>,
}

impl Loaded {
    fn new(report: Report) -> Self {
        let mut by_time: Vec<_> = (0..report.events.len()).collect();
        by_time.sort_unstable_by(|&a, &b| {
            report.events[a]
                .start
                .total_cmp(&report.events[b].start)
                .then_with(|| {
                    report.events[b]
                        .duration
                        .total_cmp(&report.events[a].duration)
                })
                .then(a.cmp(&b))
        });
        let first = by_time.first().map_or(0., |&i| report.events[i].start);
        let mut by_cost: Vec<_> = (0..report.groups.len()).collect();
        by_cost.sort_unstable_by(|&a, &b| {
            report.groups[b]
                .duration
                .total_cmp(&report.groups[a].duration)
                .then_with(|| report.groups[a].name.cmp(&report.groups[b].name))
                .then_with(|| report.groups[a].category.cmp(&report.groups[b].category))
        });
        let threads = report
            .events
            .iter()
            .map(|e| (e.pid, e.tid))
            .collect::<HashSet<_>>()
            .len();
        let wrappers = report
            .groups
            .iter()
            .filter(|g| frame_wrapper(&g.name))
            .count();
        let mut breakdowns = vec![Vec::new(); report.groups.len()];
        let kinds = report
            .groups
            .iter()
            .map(|g| WorkKind::classify(&g.name, &g.category))
            .collect::<Vec<_>>();
        let mut event_kinds = vec![WorkKind::Other; report.events.len()];
        let mut longest_runs: Vec<Option<usize>> = vec![None; report.groups.len()];
        let mut longest_event: Option<usize> = None;
        {
            let group_index = report
                .groups
                .iter()
                .enumerate()
                .map(|(i, g)| ((g.name.as_str(), g.category.as_str()), i))
                .collect::<HashMap<_, _>>();
            for &i in &by_time {
                let e = &report.events[i];
                if e.duration > 0.
                    && !frame_wrapper(&e.name)
                    && longest_event.is_none_or(|old| e.duration > report.events[old].duration)
                {
                    longest_event = Some(i);
                }
                if let Some(&group) = group_index.get(&(e.name.as_str(), e.category.as_str())) {
                    event_kinds[i] = kinds[group];
                    if e.duration <= 0. {
                        continue;
                    }
                    if longest_runs[group]
                        .is_none_or(|old| e.duration > report.events[old].duration)
                    {
                        longest_runs[group] = Some(i);
                    }
                    let segments = &mut breakdowns[group];
                    if segments.len() < MAX_INDIVIDUAL_SLICES {
                        segments.push(Slice {
                            event: Some(i),
                            duration: e.duration,
                            runs: 1,
                        });
                    } else {
                        if segments.len() == MAX_INDIVIDUAL_SLICES {
                            segments.push(Slice {
                                event: None,
                                duration: 0.,
                                runs: 0,
                            });
                        }
                        let overflow = &mut segments[MAX_INDIVIDUAL_SLICES];
                        overflow.duration += e.duration;
                        overflow.runs += 1;
                    }
                }
            }
        }
        let priority_groups = by_cost
            .iter()
            .copied()
            .filter(|&i| report.groups[i].duration > 0. && kinds[i] != WorkKind::Frame)
            .take(3)
            .collect();
        Self {
            report,
            by_time,
            by_cost,
            threads,
            first,
            wrappers,
            breakdowns,
            kinds,
            event_kinds,
            longest_runs,
            longest_event,
            priority_groups,
        }
    }
}

fn frame_wrapper(name: &str) -> bool {
    ["frame begin", "frame render"]
        .iter()
        .any(|s| name.trim().eq_ignore_ascii_case(s))
}

impl ProfilerView {
    pub(super) fn open(&mut self, path: PathBuf) {
        // Drops and shell actions can still arrive while the chooser button is disabled.
        // Keep only the latest pending choice; never parse multiple large reports at once.
        if self.open_task.is_some() {
            self.queued_path = Some(path);
            return;
        }
        // Loading and building indices off the UI thread also keeps large traces responsive.
        let (tx, rx) = mpsc::channel();
        self.error = None;
        self.open_task = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(profile_report::load(&path).map(Loaded::new));
        });
    }
    fn poll(&mut self, ctx: &Context) {
        if let Some(rx) = &self.open_task {
            let result = match rx.try_recv() {
                Ok(r) => r,
                Err(TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(60));
                    return;
                }
                Err(TryRecvError::Disconnected) => Err("Reading the file was interrupted.".into()),
            };
            self.open_task = None;
            if let Some(path) = self.queued_path.take() {
                drop(result);
                self.open(path);
                ctx.request_repaint();
                return;
            }
            match result {
                Ok(loaded) => {
                    self.loaded = Some(loaded);
                    self.show_wrappers = false;
                    self.tab = Tab::Hotspots;
                    self.reset_filters();
                }
                Err(msg) => self.error = Some(msg),
            }
        }
    }
    fn reset_filters(&mut self) {
        self.query.clear();
        self.focus = None;
        self.selected_event = None;
        self.reset_scroll = true;
        self.dirty = true;
    }
    fn navigate(&mut self, tab: Tab, focus: Option<usize>) {
        self.reset_filters();
        self.tab = tab;
        self.focus = focus;
    }
    fn rebuild(&mut self) {
        if !self.dirty {
            return;
        }
        let Some(data) = self.loaded.as_ref() else {
            return;
        };
        let query = self.query.trim().to_lowercase();
        let has = |a: &str, b: &str| {
            query.is_empty()
                || a.to_lowercase().contains(&query)
                || b.to_lowercase().contains(&query)
        };
        self.matches.clear();
        let r = &data.report;
        match self.tab {
            Tab::Hotspots => self
                .matches
                .extend(data.by_cost.iter().copied().filter(|&i| {
                    let g = &r.groups[i];
                    (self.show_wrappers || !frame_wrapper(&g.name)) && has(&g.name, &g.category)
                })),
            Tab::Timeline => {
                let focus = self.focus.and_then(|i| r.groups.get(i));
                self.matches
                    .extend(data.by_time.iter().copied().filter(|&i| {
                        let e = &r.events[i];
                        focus.is_none_or(|g| e.name == g.name && e.category == g.category)
                            && has(&e.name, &e.category)
                    }));
            }
        }
        self.dirty = false;
    }
}

pub(super) fn show(ui: &mut Ui, state: &mut ProfilerView) {
    state.poll(ui.ctx());
    let opening = state.open_task.is_some();
    let top = ui.cursor().min;
    if std::mem::take(&mut state.reset_scroll) {
        ui.scroll_to_rect(Rect::from_min_size(top, vec2(1., 1.)), Some(Align::Min));
    }
    report_header(ui, state, opening);
    ui.add_space(9.);
    if let Some(msg) = &state.error {
        frame(Color32::from_rgb(53, 40, 36), 10).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(
                RichText::new(if state.loaded.is_some() {
                    "Couldn't open this file · Previous report kept"
                } else {
                    "Couldn't open this file"
                })
                .strong()
                .size(14.)
                .color(WARN),
            );
            ui.add(Label::new(RichText::new(msg).size(13.).color(INK)).wrap());
        });
        ui.add_space(5.);
    }
    if opening {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(RichText::new("Reading the profile…").color(SUB));
        });
    }
    let Some(loaded) = state.loaded.as_ref() else {
        if !opening {
            empty_view(ui);
        }
        return;
    };
    let r = &loaded.report;
    if r.skipped > 0 {
        ui.add_space(3.);
        ui.add(
            Label::new(
                RichText::new(format!(
                    "{} entries were skipped because their timing could not be read.",
                    number(r.skipped)
                ))
                .size(11.5)
                .color(WARN),
            )
            .wrap(),
        );
    }
    let switch = view_switcher(ui, state.tab);
    if let Some(tab) = switch {
        if tab != state.tab {
            state.navigate(tab, None);
        }
    }
    ui.add_space(7.);
    let (title, subtitle) = match state.tab {
        Tab::Hotspots => (
            "Where the time went",
            "Pick an operation to see its runs. Some runs overlap in time.",
        ),
        Tab::Timeline => (
            "Event timeline",
            "Follow the render from start to finish. Pick an event for details.",
        ),
    };
    ui.label(RichText::new(title).strong().size(19.).color(INK));
    ui.add(Label::new(RichText::new(subtitle).size(12.).color(SUB)).wrap());
    ui.add_space(3.);
    if let Some(focus) = state
        .focus
        .and_then(|i| state.loaded.as_ref()?.report.groups.get(i))
    {
        let name = focus.name.clone();
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("Showing one operation")
                    .size(11.5)
                    .color(QUIET),
            );
            ui.add(Label::new(RichText::new(&name).strong().color(ACCENT)).truncate())
                .on_hover_text(&name);
            if subtle(ui, "Show all").clicked() {
                state.focus = None;
                state.reset_scroll = true;
                state.dirty = true;
                state.selected_event = None;
            }
        });
    }
    let has_wrappers =
        state.tab == Tab::Hotspots && state.loaded.as_ref().is_some_and(|d| d.wrappers > 0);
    let inline_wrapper = has_wrappers && ui.available_width() >= 490.;
    ui.horizontal(|ui| {
        let reserve = (if inline_wrapper { 158. } else { 0. })
            + if !state.query.is_empty() { 53. } else { 0. };
        let available = (ui.available_width() - reserve).clamp(80., 370.);
        let changed = input_fields::text_sized(ui, available,
                TextEdit::singleline(&mut state.query).hint_text(match state.tab {
                    Tab::Hotspots => "Find an operation…",
                    Tab::Timeline => "Find an event…",
                }),
            )
            .changed();
        let reset = !state.query.is_empty() && subtle(ui, "Clear").clicked();
        if reset {
            state.query.clear();
        }
        if changed || reset {
            state.dirty = true;
            state.reset_scroll = true;
            state.selected_event = None;
        }
        if inline_wrapper {
            wrapper_toggle(ui, state);
        }
    });
    if has_wrappers && !inline_wrapper {
        wrapper_toggle(ui, state);
    }
    state.rebuild();
    ui.add_space(5.);
    attention_note(ui, state);
    results(ui, state);
}

fn attention_note(ui: &mut Ui, state: &mut ProfilerView) {
    if !state.query.trim().is_empty() || state.focus.is_some() {
        return;
    }
    let Some(data) = state.loaded.as_ref() else {
        return;
    };
    let r = &data.report;
    let time = |n| format_duration(n, r.unit);
    let (label, name, value, detail, accent, action) = match state.tab {
        Tab::Hotspots => {
            let Some(&i) = data.priority_groups.first() else {
                return;
            };
            let g = &r.groups[i];
            let Some(longest) = data.longest_runs[i] else {
                return;
            };
            let longest = r.events[longest].duration;
            let detail = if g.count == 1 {
                "1 run".into()
            } else {
                format!("{} runs  ·  Longest run: {}", number(g.count), time(longest))
            };
            (
                "Highest total",
                g.name.as_str(),
                time(g.duration),
                detail,
                data.kinds[i].tint(),
                Some(i),
            )
        }
        Tab::Timeline => {
            let Some(i) = data.longest_event else {
                return;
            };
            let e = &r.events[i];
            (
                "Longest event",
                e.name.as_str(),
                time(e.duration),
                format!(
                    "Starts at {}  ·  {}",
                    time((e.start - data.first).max(0.)),
                    track_label(r, e.pid, e.tid)
                ),
                data.event_kinds[i].tint(),
                None,
            )
        }
    };
    let mut drill = false;
    frame(super::mix(INSET, CARD, 0.50), 10)
        .corner_radius(8)
        .stroke(Stroke::new(1., RULE.gamma_multiply(0.72)))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 14.;
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 1.;
                    ui.label(RichText::new(label).size(11.).color(SUB));
                    ui.label(RichText::new(value).size(20.).color(accent));
                });
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing = vec2(8., 1.);
                    ui.add(Label::new(RichText::new(name).size(13.5).color(INK)).wrap());
                    ui.horizontal_wrapped(|ui| {
                        ui.add(Label::new(RichText::new(detail).size(11.5).color(SUB)).wrap());
                        if action.is_some() {
                            drill = ui
                                .link(RichText::new("See runs").size(11.5).color(ACCENT))
                                .clicked();
                        }
                    });
                });
            });
        });
    ui.add_space(7.);
    if drill && let Some(i) = action {
        state.navigate(Tab::Timeline, Some(i));
        state.rebuild();
    }
}

fn wrapper_toggle(ui: &mut Ui, state: &mut ProfilerView) {
    if super::render_controls::switch(ui, &mut state.show_wrappers, "Whole frame")
        .on_hover_text(
            "Include the total frame in the ranking. It is always visible on the timeline.",
        )
        .changed()
    {
        state.dirty = true;
        state.reset_scroll = true;
    }
}

fn pick_button(ui: &mut Ui, state: &mut ProfilerView, label: &str, opening: bool) {
    if ui
        .add_enabled_ui(!opening, |ui| btn(ui, label, Glyph::Folder, true))
        .inner
        .clicked()
    {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Profiler reports", &["json", "htm", "html"])
            .add_filter("All files", &["*"])
            .pick_file()
        {
            state.open(path);
            ui.ctx().request_repaint();
        }
    }
}

fn report_header(ui: &mut Ui, state: &mut ProfilerView, opening: bool) {
    let summary = state.loaded.as_ref().map(|data| {
        let r = &data.report;
        (
            r.name.clone(),
            r.product.clone(),
            format_duration(r.span, r.unit),
            format!(
                "{} {}",
                number(r.events.len()),
                if r.events.len() == 1 {
                    "event"
                } else {
                    "events"
                }
            ),
            format!(
                "{} {}",
                number(data.threads),
                if data.threads == 1 {
                    "thread"
                } else {
                    "threads"
                }
            ),
        )
    });
    frame(Color32::from_rgb(33, 39, 50), 16).corner_radius(17).show(ui, |ui| {
        let w = ui.available_width();
        ui.set_min_width(w);
        let art_width = if w >= 680. { (w * 0.32).clamp(175., 304.) } else { 0. };
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                vec2((w - art_width - if art_width > 0. { 9. } else { 0. }).max(1.), 84.),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.spacing_mut().item_spacing.y = 3.;
                    ui.label(RichText::new("Render breakdown").size(if w < 360. { 26. } else { 33. }).strong().color(INK));
                    ui.add(Label::new(RichText::new("See where your render spent its time.").size(15.).color(SUB)).wrap());
                    if let Some((_, _, time, events, threads)) = summary.as_ref() {
                        ui.add_space(6.);
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = 9.;
                            ui.label(RichText::new(time).size(22.).strong().color(ACCENT))
                                .on_hover_text("Recorded time from the first event to the end of the last.");
                            ui.label(RichText::new(events).size(13.).color(SUB));
                            ui.label(RichText::new(threads).size(13.).color(SUB));
                        });
                    }
                },
            );
            if art_width > 0. {
                ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                    let (rect, _) = ui.allocate_exact_size(vec2(art_width, 84.), Sense::hover());
                    report_art(ui, rect);
                });
            }
        });
        ui.add_space(10.);
        let label = if summary.is_some() { "Change report" } else { "Open report" };
        frame(Color32::from_rgb(25, 31, 41), 8).corner_radius(10).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            let wide = ui.available_width() >= 360.;
            if !wide { pick_button(ui, state, label, opening); }
            ui.horizontal(|ui| {
                if wide {
                    pick_button(ui, state, label, opening);
                    ui.add_space(5.);
                }
                let (rect, _) = ui.allocate_exact_size(vec2(27., 31.), Sense::hover());
                report_file_icon(ui, rect.center());
                let text_width = ui.available_width().max(1.);
                ui.allocate_ui_with_layout(vec2(text_width, 32.), Layout::top_down(Align::Min), |ui| {
                    ui.set_max_width(text_width);
                    ui.spacing_mut().item_spacing.y = 1.;
                    if let Some((name, product, ..)) = &summary {
                        ui.add(Label::new(RichText::new(name).size(13.).strong().color(INK)).truncate()).on_hover_text(name);
                        ui.add(Label::new(RichText::new(product).size(11.).color(SUB)).truncate()).on_hover_text(product);
                    } else {
                        ui.label(RichText::new("Choose a V-Ray timing report").size(13.).strong().color(INK));
                    }
                });
            });
        });
    });
}

fn report_file_icon(ui: &Ui, c: Pos2) {
    let pen = Stroke::new(1.25, SUB);
    let at = |x, y| c + vec2(x, y);
    ui.painter().add(Shape::closed_line(
        vec![
            at(-5., -7.),
            at(2., -7.),
            at(5., -4.),
            at(5., 7.),
            at(-5., 7.),
        ],
        pen,
    ));
    ui.painter().line_segment([at(-2., 1.), at(2., 1.)], pen);
    ui.painter().line_segment([at(-2., 4.), at(2., 4.)], pen);
}

fn report_art(ui: &Ui, r: Rect) {
    use epaint::CubicBezierShape;
    let painter = ui.painter().with_clip_rect(r);
    let at = |x: f32, y: f32| pos2(r.left() + r.width() * x, r.top() + r.height() * y);
    // Decorative cover art, independent of the loaded report's measurements.
    for (i, color) in [
        Color32::from_rgba_unmultiplied(109, 205, 239, 205),
        Color32::from_rgba_unmultiplied(166, 151, 232, 173),
        Color32::from_rgba_unmultiplied(248, 185, 107, 178),
    ]
    .into_iter()
    .enumerate()
    {
        let y = i as f32 * 0.14;
        let points = [
            at(0.08, 0.61 + y),
            at(0.53, 0.78 - y),
            at(0.46, 0.15 + y),
            at(0.90, 0.20 + y),
        ];
        painter.add(CubicBezierShape::from_points_stroke(
            points,
            false,
            Color32::TRANSPARENT,
            Stroke::new(16., color.gamma_multiply(0.14)),
        ));
        painter.add(CubicBezierShape::from_points_stroke(
            points,
            false,
            Color32::TRANSPARENT,
            Stroke::new(4., color),
        ));
    }
}

fn view_switcher(ui: &mut Ui, current: Tab) -> Option<Tab> {
    use super::render_controls::{Choice, choices};
    choices(ui, "profiler-view", current, &[
        Choice::new(Tab::Hotspots, "Hotspots"),
        Choice::new(Tab::Timeline, "Event timeline"),
    ], None)
}

fn empty_view(ui: &mut Ui) {
    ui.add_space(6.);
    frame(CARD,16).show(ui,|ui|{
        ui.set_min_width(ui.available_width());
        ui.label(RichText::new("See what made a render slow.").size(21.).strong().color(INK));
        ui.add(Label::new(RichText::new("Open a local V-Ray Profiler export to rank costly operations and inspect when each event ran. No scene or rerender is required.").size(14.).color(SUB)).wrap());
        ui.add_space(13.); ui.separator(); ui.add_space(8.);
        ui.label(RichText::new("From Cinema 4D").size(15.).strong().color(INK));
        ui.add(Label::new(RichText::new("In the V-Ray render settings, choose Profiler → Full (with Export). Render the scene, then open the profiler export from the output directory here.").size(13.).color(SUB)).wrap());
        ui.add_space(5.);
        ui.add(Label::new(RichText::new("Use the timing profile, not the separate Memory Tracking report.").size(12.).color(ACCENT)).wrap());
    });
}

fn number(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn subtle(ui: &mut Ui, name: &str) -> Response {
    ui.add(
        Button::new(RichText::new(name).size(12.).color(ACCENT))
            .min_size(vec2(0., 23.))
            .corner_radius(5)
            .fill(INSET)
            .stroke(Stroke::NONE),
    )
    .on_hover_cursor(CursorIcon::PointingHand)
}
fn draw_text(
    ui: &Ui,
    clip: Rect,
    x: f32,
    y: f32,
    value: &str,
    size: f32,
    color: Color32,
    alignment: Align,
) {
    if clip.width() <= 0. || clip.height() <= 0. {
        return;
    }
    // Ellipsize within the column instead of chopping the last letter in half.
    let mut job =
        epaint::text::LayoutJob::simple_singleline(value.into(), FontId::proportional(size), color);
    job.wrap.max_width = clip.width();
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = ui.fonts(|f| f.layout_job(job));
    let bounds = Align2([alignment, Align::Center]).anchor_size(pos2(x, y), galley.size());
    ui.painter()
        .with_clip_rect(clip.intersect(ui.clip_rect()))
        .galley(bounds.min, galley, color);
}

#[derive(Clone, Copy)]
struct RowGrid {
    left: f32,
    label_end: f32,
    track_l: f32,
    track_r: f32,
    value_l: f32,
    right: f32,
    compact: bool,
}
impl RowGrid {
    fn new(row: Rect) -> Self {
        let left = row.left() + 12.;
        let right = row.right() - 12.;
        let compact = row.width() < 430.;
        let value_l = (right - if row.width() < 360. { 67. } else { 83. }).max(left + 25.);
        let track_l = if compact {
            left
        } else {
            left + ((right - left) * 0.30).clamp(124., 340.)
        };
        let track_r = if compact { right } else { value_l - 11. };
        let label_end = if compact { value_l - 8. } else { track_l - 12. };
        Self {
            left,
            label_end,
            track_l,
            track_r,
            value_l,
            right,
            compact,
        }
    }
    fn labels(self, row: Rect) -> Rect {
        Rect::from_min_max(
            pos2(self.left, row.top()),
            pos2(self.label_end, row.bottom()),
        )
    }
    fn values(self, row: Rect) -> Rect {
        Rect::from_min_max(
            pos2(self.value_l, row.top()),
            pos2(self.right, row.bottom()),
        )
    }
    fn band(self, row: Rect) -> Rect {
        let y = if self.compact {
            row.bottom() - 14.
        } else {
            row.center().y
        };
        Rect::from_min_max(pos2(self.track_l, y - 9.), pos2(self.track_r, y + 9.))
    }
}

fn track_label(r: &Report, pid: i64, tid: i64) -> String {
    r.track_names
        .get(&(pid, tid))
        .cloned()
        .unwrap_or_else(|| format!("Thread {tid}"))
}

fn band_label(ui: &Ui, rect: Rect, long: &str, short: &str) {
    if rect.width() < 28. {
        return;
    }
    for label in [long, short] {
        let bounds = ui
            .fonts(|f| f.layout_no_wrap(label.into(), FontId::proportional(11.5), BAND_INK))
            .size();
        if bounds.x + 12. <= rect.width() {
            draw_text(
                ui,
                rect.shrink2(vec2(6., 0.)),
                rect.left() + 6.,
                rect.center().y,
                label,
                11.5,
                BAND_INK,
                Align::LEFT,
            );
            break;
        }
    }
}

fn part_rect(bar: Rect, from: f64, to: f64) -> Rect {
    let x = |v: f64| bar.left() + bar.width() * (v.clamp(0., 1.) as f32);
    Rect::from_min_max(pos2(x(from), bar.top()), pos2(x(to), bar.bottom()))
}

fn draw_scale(ui: &Ui, bar: Rect) {
    ui.painter().rect_filled(bar, 5, BAND_BG);
    for fraction in [0.25_f64, 0.5, 0.75] {
        let x = part_rect(bar, fraction, fraction).left();
        ui.painter().line_segment(
            [pos2(x, bar.top() + 2.), pos2(x, bar.bottom() - 2.)],
            Stroke::new(1., RULE),
        );
    }
}

fn draw_breakdown(
    ui: &Ui,
    bar: Rect,
    r: &Report,
    kind: WorkKind,
    max_cost: f64,
    slices: &[Slice],
) -> Option<String> {
    if max_cost <= 0. {
        return None;
    }
    let mut elapsed = 0.;
    let mut hover = None;
    let pointer = ui.input(|input| input.pointer.hover_pos());
    for (ordinal, part) in slices.iter().enumerate() {
        let from = elapsed / max_cost;
        elapsed += part.duration;
        let mut fill = part_rect(bar, from, elapsed / max_cost);
        if fill.width() < 1. {
            continue;
        }
        // A subtle separator represents a boundary, not a gap in recorded work.
        if ordinal != 0 && fill.width() > 4. {
            fill.min.x += 1.;
        }
        let base = kind.tint();
        let accent = if part.event.is_none() {
            super::mix(base, BAND_BG, 0.20)
        } else if ordinal % 2 != 0 {
            super::mix(base, Color32::WHITE, 0.26)
        } else {
            base
        };
        ui.painter()
            .rect_filled(fill, if slices.len() == 1 { 5 } else { 3 }, accent);
        let time = format_duration(part.duration, r.unit);
        let long = match part.event {
            Some(i) => {
                let e = &r.events[i];
                format!("{time}  ·  {}", track_label(r, e.pid, e.tid))
            }
            None => format!("{time}  ·  {} more", number(part.runs)),
        };
        band_label(ui, fill, &long, &time);
        if pointer.is_some_and(|p| fill.contains(p)) {
            hover = Some(if part.event.is_some() {
                format!("Run {}: {long}", ordinal + 1)
            } else {
                format!("Combined: {long}")
            });
        }
    }
    hover
}

// The page already owns one scroll area. Reserve the full content height and
// render only rows intersecting its viewport, including expanded event details.
struct RowOffsets {
    height: f32,
    details: Vec<(usize, f32)>,
}

impl RowOffsets {
    fn top(&self, i: usize) -> f32 {
        (self.height + ROW_GAP) * i as f32
            + self.details.iter().filter(|(row, _)| *row < i)
                .map(|(_, h)| h + ROW_GAP).sum::<f32>()
    }

    fn visible(&self, count: usize, y_min: f32, y_max: f32) -> std::ops::Range<usize> {
        let partition = |before: &dyn Fn(usize) -> bool| {
            let mut lo = 0;
            let mut hi = count;
            while lo < hi {
                let mid = lo + (hi - lo) / 2;
                if before(mid) {
                    lo = mid + 1;
                } else {
                    hi = mid;
                }
            }
            lo
        };
        let start = partition(&|i| self.top(i + 1) <= y_min);
        let end = partition(&|i| self.top(i) < y_max).max(start);
        start..end
    }
}

fn results(ui: &mut Ui, state: &mut ProfilerView) {
    let data = state.loaded.as_ref().expect("loaded report");
    let r = &data.report;
    let total = state.matches.len();
    let w = ui.available_width().max(1.);
    let hot = state.tab == Tab::Hotspots;
    if total == 0 {
        frame(CARD, 13).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(RichText::new("No matches").size(16.).strong().color(INK));
            ui.label(
                RichText::new(
                    "Try a shorter name, clear the filter, or include frame totals if available.",
                )
                .size(12.)
                .color(SUB),
            );
            if subtle(ui, "Reset filters").clicked() {
                state.reset_filters();
            }
        });
        return;
    }
    let (head, _) = ui.allocate_exact_size(vec2(w, 23.), Sense::hover());
    let grid = RowGrid::new(head);
    draw_text(
        ui,
        grid.labels(head),
        grid.left,
        head.center().y,
        if hot { "Operation" } else { "Event" },
        10.5,
        QUIET,
        Align::LEFT,
    );
    draw_text(
        ui,
        grid.values(head),
        grid.right,
        head.center().y,
        if hot { "Total time" } else { "Duration" },
        10.5,
        QUIET,
        Align::RIGHT,
    );
    if !grid.compact {
        let clip = Rect::from_min_max(
            pos2(grid.track_l, head.top()),
            pos2(grid.track_r, head.bottom()),
        );
        draw_text(
            ui,
            clip,
            grid.track_l,
            head.center().y,
            if hot { "Time by run" } else { "0 s" },
            10.5,
            QUIET,
            Align::LEFT,
        );
        if !hot {
            draw_text(
                ui,
                clip,
                grid.track_r,
                head.center().y,
                &format_duration(r.span, r.unit),
                10.5,
                QUIET,
                Align::RIGHT,
            );
        }
    }
    let max_cost = if hot {
        state
            .matches
            .first()
            .map(|&i| r.groups[i].duration)
            .unwrap_or(0.)
    } else {
        0.
    };
    let mut drill = None;
    let mut select = None;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = ROW_GAP;
        let height = if w < 430. { 65. } else { 43. };
        let selected = state.selected_event.filter(|_| !hot);
        let id = ui.make_persistent_id("profiler-open-events");
        let mut active = ui.ctx().data(|d| d.get_temp::<Vec<(usize, usize)>>(id)).unwrap_or_default();
        if let Some(event) = selected && !active.contains(&event) { active.push(event); }
        let mut list = RowOffsets { height, details: Vec::new() };
        active.retain(|&(row, event)| {
            if hot || state.matches.get(row) != Some(&event) { return false; }
            let is_selected = Some((row, event)) == selected;
            let phase = super::motion::visibility(ui.ctx(), id.with((row, event)), is_selected, 0.16);
            if phase > 0. { list.details.push((row, EVENT_DETAILS_HEIGHT * phase)); }
            is_selected || phase > 0.
        });
        ui.ctx().data_mut(|d| d.insert_temp(id, active));
        let clip = ui.clip_rect();
        let origin = ui.cursor().min;
        let visible = list.visible(total, clip.top() - origin.y, clip.bottom() - origin.y);
        ui.add_space(list.top(visible.start));
        for ordinal in visible.clone() {
            let i = state.matches[ordinal];
            ui.push_id(("profiler-result", hot, i), |ui| {
                let selected = !hot && state.selected_event == Some((ordinal, i));
                let priority = if state.query.trim().is_empty() {
                    if hot {
                        data.priority_groups.iter().position(|&index| index == i)
                    } else if state.focus.is_none() && data.longest_event == Some(i) {
                        Some(0)
                    } else {
                        None
                    }
                } else {
                    None
                };
                let (name, kind, second, range, duration, track, tip) = if hot {
                    let g = &r.groups[i];
                    let kind = data.kinds[i];
                    let runs = format!(
                        "{} {}",
                        number(g.count),
                        if g.count == 1 { "run" } else { "runs" }
                    );
                    let detail = format!("{}  ·  {runs}", kind.label());
                    (
                        g.name.as_str(),
                        kind,
                        detail,
                        None,
                        g.duration,
                        None,
                        format!(
                            "{}\nTotal time: {}  ·  {runs}\nSelect to see individual runs",
                            g.name,
                            format_duration(g.duration, r.unit)
                        ),
                    )
                } else {
                    let e = &r.events[i];
                    let start = (e.start - data.first).max(0.);
                    let end = start + e.duration;
                    let range = (r.span > 0.).then(|| (start / r.span, end / r.span));
                    let track = track_label(r, e.pid, e.tid);
                    let kind = data.event_kinds[i];
                    let detail = format!(
                        "{}  ·  Starts at {}",
                        kind.label(),
                        format_duration(start, r.unit)
                    );
                    (
                        e.name.as_str(),
                        kind,
                        detail,
                        range,
                        e.duration,
                        Some(track.clone()),
                        format!(
                            "{}\n{}  ·  {} to {}",
                            e.name,
                            track,
                            format_duration(start, r.unit),
                            format_duration(end, r.unit)
                        ),
                    )
                };
                let emphasis = match (hot, priority) {
                    (true, Some(0)) => "Highest total. ",
                    (true, Some(_)) => "Among the three highest totals. ",
                    (false, Some(0)) => "Longest event. ",
                    _ => "",
                };
                let duration_text = format_duration(duration, r.unit);
                let compact = w < 430.;
                let (rect, resp) = ui.allocate_exact_size(vec2(w, height), Sense::click());
                resp.widget_info(|| {
                    WidgetInfo::labeled(
                        WidgetType::Button,
                        true,
                        format!("{name}: {duration_text}. {emphasis}{second}"),
                    )
                });
                let on = resp.hovered() || resp.has_focus();
                let p = ui.painter();
                p.rect_filled(
                    rect,
                    if ordinal == 0 || ordinal + 1 == total {
                        5
                    } else {
                        2
                    },
                    if selected {
                        SEL
                    } else if on {
                        CARD.gamma_multiply(1.20)
                    } else if priority == Some(0) {
                        super::mix(CARD, kind.tint(), 0.11)
                    } else if ordinal % 2 == 0 {
                        CARD
                    } else {
                        INSET
                    },
                );
                let color = kind.tint();
                let g = RowGrid::new(rect);
                draw_text(
                    ui,
                    g.labels(rect),
                    g.left,
                    rect.top() + 14.,
                    name,
                    13.5,
                    INK,
                    Align::LEFT,
                );
                draw_text(
                    ui,
                    g.labels(rect),
                    g.left,
                    rect.top() + 30.,
                    &second,
                    11.,
                    SUB,
                    Align::LEFT,
                );
                draw_text(
                    ui,
                    g.values(rect),
                    g.right,
                    if compact {
                        rect.top() + 14.
                    } else {
                        rect.center().y
                    },
                    &duration_text,
                    if priority.is_some() { 14.5 } else { 13. },
                    match priority {
                        Some(0) => color,
                        Some(_) => Color32::WHITE,
                        None => INK,
                    },
                    Align::RIGHT,
                );
                let band = g.band(rect);
                let mut tip = tip;
                if hot {
                    p.rect_filled(band, 5, BAND_BG);
                    if let Some(part) =
                        draw_breakdown(ui, band, r, kind, max_cost, &data.breakdowns[i])
                    {
                        tip.push_str("\n");
                        tip.push_str(&part);
                    }
                } else {
                    draw_scale(ui, band);
                    if let Some((from, to)) = range {
                        let fill = part_rect(band, from, to);
                        if fill.width() >= 1. {
                            p.rect_filled(fill, 5, color);
                            let time = format_duration(duration, r.unit);
                            band_label(
                                ui,
                                fill,
                                &format!("{time}  ·  {}", track.as_deref().unwrap_or_default()),
                                &time,
                            );
                        } else if duration > 0. {
                            // A point-sized event remains visible without reporting a fake duration.
                            p.vline(fill.center().x, fill.y_range(), Stroke::new(1., color));
                        }
                    }
                }
                if resp
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .on_hover_text(tip)
                    .clicked()
                {
                    if hot {
                        drill = Some(i)
                    } else {
                        select = Some((ordinal, i));
                    }
                }
                if let Some((_, detail_height)) = list.details.iter().find(|(row, _)| *row == ordinal) {
                    let e = &r.events[i];
                    let start = (e.start - data.first).max(0.);
                    let (detail, response) =
                        ui.allocate_exact_size(vec2(w, *detail_height), Sense::hover());
                    ui.painter().rect_filled(detail, 8, SEL);
                    let inside = detail.shrink2(vec2(10., 0.));
                    let times = format!(
                        "Start {}   ·   End {}",
                        format_duration(start, r.unit),
                        format_duration(start + e.duration, r.unit)
                    );
                    let track = format!(
                        "{}  ·  {}",
                        data.event_kinds[i].label(),
                        track_label(r, e.pid, e.tid)
                    );
                    for (y, text, size, color) in [
                        (13., e.name.as_str(), 13.5, INK),
                        (31., times.as_str(), 12., SUB),
                        (47., track.as_str(), 11.5, SUB),
                    ] {
                        draw_text(
                            ui,
                            inside,
                            inside.left(),
                            detail.top() + y,
                            text,
                            size,
                            color,
                            Align::LEFT,
                        );
                    }
                    response.on_hover_text(format!("{}\n{times}\n{track}", e.name));
                }
            });
        }
        let rest = list.top(total) - list.top(visible.end);
        if rest > 0. {
            ui.add_space(rest);
        }
    });
    ui.add_space(4.);
    ui.label(
        RichText::new(format!(
            "{} {}",
            number(total),
            if hot { "operations" } else { "events" }
        ))
        .size(12.)
        .color(QUIET),
    );
    if let Some(i) = drill {
        state.navigate(Tab::Timeline, Some(i));
    }
    if let Some(i) = select {
        state.selected_event = if state.selected_event == Some(i) {
            None
        } else {
            Some(i)
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile_report::{Event as TimedEvent, Group};
    use std::collections::BTreeMap;

    fn report() -> Report {
        let entries = [
            ("Frame render", "vray", 0., 15.),
            ("Shading", "shader", 1., 9.),
            ("Shading", "shader", 10., 2.),
            ("Light cache", "GI", 0., 4.),
        ];
        Report {
            name: "Example.profile.json".into(),
            product: "V-Ray".into(),
            unit: "ms",
            span: 15.,
            skipped: 0,
            events: entries
                .into_iter()
                .map(|(name, cat, start, duration)| TimedEvent {
                    name: name.into(),
                    category: cat.into(),
                    pid: 1,
                    tid: 1,
                    start,
                    duration,
                })
                .collect(),
            groups: [
                ("Light cache", "GI", 1, 4.),
                ("Frame render", "vray", 1, 15.),
                ("Shading", "shader", 2, 11.),
            ]
            .into_iter()
            .map(|(name, cat, count, duration)| Group {
                name: name.into(),
                category: cat.into(),
                count,
                duration,
            })
            .collect(),
            track_names: BTreeMap::from([((1, 1), "Render".into())]),
        }
    }
    fn ready() -> ProfilerView {
        ProfilerView {
            loaded: Some(Loaded::new(report())),
            dirty: true,
            ..Default::default()
        }
    }
    #[test]
    fn repeated_drops_queue_only_the_last_path() {
        let (_sender, wait) = mpsc::channel();
        let mut state = ProfilerView {
            open_task: Some(wait),
            ..Default::default()
        };
        state.open(PathBuf::from("first.json"));
        state.open(PathBuf::from("last.json"));
        assert_eq!(
            state.queued_path.as_deref(),
            Some(std::path::Path::new("last.json"))
        );
    }

    #[test]
    fn inclusive_ranking_and_drilldown_keep_real_events() {
        let mut s = ready();
        s.rebuild();
        // Frame wrappers should not masquerade as independent hotspots.
        assert_eq!(s.matches, vec![2, 0]);
        s.show_wrappers = true;
        s.dirty = true;
        s.rebuild();
        assert_eq!(s.matches, vec![1, 2, 0]);
        s.navigate(Tab::Timeline, Some(2));
        s.rebuild();
        assert_eq!(s.matches, vec![1, 2]);
        s.navigate(Tab::Timeline, None);
        s.rebuild();
        assert_eq!(s.matches, vec![0, 3, 1, 2]);
        s.query = " gI ".into();
        s.dirty = true;
        s.rebuild();
        assert_eq!(s.matches, vec![3]);
    }
    fn paint(ctx: &Context, state: &mut ProfilerView, w: f32, events: Vec<Event>) -> FullOutput {
        ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(w, 1100.))),
                events,
                ..Default::default()
            },
            |ctx| {
                CentralPanel::default().show(ctx, |ui| show(ui, state));
            },
        )
    }
    fn caption(out: &FullOutput, needle: &str) -> Rect {
        out.shapes
            .iter()
            .find_map(|cs| {
                if let Shape::Text(t) = &cs.shape {
                    let bounds = t.visual_bounding_rect();
                    (t.galley.text() == needle && cs.clip_rect.expand(1.).contains_rect(bounds))
                        .then_some(bounds)
                } else {
                    None
                }
            })
            .unwrap_or_else(|| panic!("label missing or clipped: {needle}"))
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
    fn report_is_readable_at_narrow_and_wide_sizes_and_rows_open_events() {
        for width in [292., 480., 860.] {
            let ctx = Context::default();
            ctx.set_fonts(super::super::ui_font_definitions());
            let mut state = ready();
            let first = paint(&ctx, &mut state, width, vec![]);
            for lbl in [
                "Render breakdown",
                "Change report",
                "4 events",
                "1 thread",
                "Where the time went",
                "Shading",
                "Total time",
            ] {
                caption(&first, lbl);
            }
            let change = caption(&first, "Change report");
            let file = caption(&first, "Example.profile.json");
            assert!(change.left() < width * 0.30);
            if width >= 480. {
                assert!(change.right() < file.left());
            } else {
                assert!(change.bottom() < file.top());
            }
            // The summary shows the same operation name above the table.
            let header = caption(&first, "Total time");
            let row = first
                .shapes
                .iter()
                .find_map(|cs| match &cs.shape {
                    Shape::Text(t) if t.galley.text() == "Shading" => {
                        let bounds = t.visual_bounding_rect();
                        (bounds.top() > header.bottom()).then_some(bounds)
                    }
                    _ => None,
                })
                .expect("ranked Shading row");
            paint(&ctx, &mut state, width, click(row.center()));
            let events = paint(&ctx, &mut state, width, vec![]);
            assert_eq!(state.focus, Some(2));
            caption(&events, "Showing one operation");
            caption(&events, "Show all");
            assert_eq!(state.matches, vec![1, 2]);
        }
    }
    #[test]
    fn attention_ignores_frame_wrappers_and_uses_real_run_lengths() {
        let data = Loaded::new(report());
        assert_eq!(data.priority_groups, vec![2, 0]);
        assert_eq!(data.longest_runs[2], Some(1));
        assert_eq!(data.longest_event, Some(1));
        let ctx = Context::default();
        let mut state = ready();
        let first = paint(&ctx, &mut state, 820., vec![]);
        caption(&first, "Highest total");
        caption(&first, "2 runs  ·  Longest run: 9.00 ms");
        let btn = caption(&first, "See runs");
        paint(&ctx, &mut state, 820., click(btn.center()));
        assert_eq!(state.focus, Some(2));
        assert_eq!(state.matches, vec![1, 2]);
    }

    #[test]
    fn priority_emphasizes_numeric_values_at_desktop_and_compact_widths() {
        for width in [292., 480., 860.] {
            let ctx = Context::default();
            let mut state = ready();
            let hot = paint(&ctx, &mut state, width, vec![]);
            let label = caption(&hot, "Highest total");
            let metric = caption(&hot, "11.00 ms");
            assert!(label.bottom() <= metric.top());
            assert!(metric.left() < width * 0.25);
            state.navigate(Tab::Timeline, None);
            let timeline = paint(&ctx, &mut state, width, vec![]);
            caption(&timeline, "Longest event");
        }
    }

    #[test]
    fn viewport_reserves_hidden_rows_and_expanded_details() {
        let rows = RowOffsets {
            height: 43.,
            details: vec![(2, EVENT_DETAILS_HEIGHT)],
        };
        assert_eq!(rows.top(3), 192.);
        assert_eq!(rows.visible(250_000, 140., 165.), 2..3);
        assert_eq!(rows.visible(250_000, 9_000., 9_600.).len(), 14);
        assert!(rows.visible(5, 5_000., 5_400.).is_empty());
        let switching = RowOffsets { height: 43., details: vec![(2, 23.), (6, 17.)] };
        assert_eq!(switching.top(7), 7. * (43. + ROW_GAP) + 40. + 2. * ROW_GAP);
        assert_eq!(switching.visible(250_000, switching.top(6), switching.top(7)), 6..7);
    }

    #[test]
    fn long_timeline_scrolls_past_first_eight_and_paints_only_visible_rows() {
        let ctx = Context::default();
        let mut model = report();
        model.span = 320.;
        for i in 0..120 {
            model.events.push(TimedEvent {
                name: format!("Timing row {i:03}"),
                category: "vray".into(),
                pid: 1,
                tid: 1,
                start: 20. + i as f64 * 2.,
                duration: 1.,
            });
        }
        let mut state = ProfilerView {
            loaded: Some(Loaded::new(model)),
            tab: Tab::Timeline,
            dirty: true,
            ..Default::default()
        };
        let mut render = |offset: Option<f32>| {
            ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(950., 800.))),
                    ..Default::default()
                },
                |ctx| {
                    CentralPanel::default().show(ctx, |ui| {
                        let mut scroll = ScrollArea::vertical();
                        if let Some(y) = offset {
                            scroll = scroll.vertical_scroll_offset(y);
                        }
                        scroll.show(ui, |ui| show(ui, &mut state));
                    });
                },
            )
        };
        let first = render(None);
        caption(&first, "Timing row 000");
        let lower = render(Some(1880.));
        let rendered = lower
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                Shape::Text(t) if t.galley.job.text.starts_with("Timing row ") => {
                    Some(&t.galley.job.text)
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert!(
            rendered
                .iter()
                .any(|label| label.as_str() == "Timing row 040"),
            "{rendered:?}"
        );
        assert!(rendered.len() <= 20, "{rendered:?}");
        assert!(
            !rendered
                .iter()
                .any(|label| label.as_str() == "Timing row 000")
        );
    }

    #[test]
    fn category_grouping_does_not_hide_similarly_named_user_operations() {
        assert!(frame_wrapper("FRAME BEGIN"));
        assert!(!frame_wrapper("Frame render postprocess"));
        assert_eq!(number(2_003_400), "2,003,400");
    }
}

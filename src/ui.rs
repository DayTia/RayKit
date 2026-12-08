//! Native workspace shell; the worker API knows nothing about egui.
mod deep_exr;
mod export_controls;
mod denoise;
mod denoise_sequence;
mod vrimg_workbench;
mod sequence_timeline;
mod geometry;
mod proxy_info;
mod proxy_preview;
mod gi_maps;
mod installation_check;
mod lens_maps;
mod glare_kernel;
mod render_profiler;
mod render_disclosure;
mod profiler_view;
mod render_timing;
mod render_options;
mod render_queue;
pub(crate) mod render_controls;
pub(crate) mod input_fields;
mod render_productivity;
mod server;
mod server_activity;
mod include_folders;
mod texture_batch;
mod tiled_workbench;
mod transcript_export;
mod viewer_window;
mod viewer_sequence;
mod main_viewer;
mod job_workbench;
mod job_journal;
mod settings_workbench;
#[path = "ui/utility_library.rs"]
mod utility_library;
#[cfg(windows)]
#[path = "ui/window_chrome.rs"]
mod window_chrome;
#[path = "ui/motion.rs"]
pub(crate) mod motion;

fn native_live_resize() -> bool {
    #[cfg(windows)]
    return window_chrome::live_resize();
    #[cfg(not(windows))]
    false
}

#[path = "ui/top_navigation.rs"]
mod top_navigation;
use crate::{
    art::{self, Glyph},
    core::{self, DenoiserEngine, Event, Job, Options, RenderTelemetry, Request, Tool},
    installations::{self, InstallProfile},
    viewer::{Slot, Viewer},
};
use denoise::{DenoiseBench, viewport_button};
use eframe::egui::{self, *};
use geometry::GeometryBench;
use render_options::RenderOptions;
use render_queue::RenderQueueForm;
use render_productivity::{Defaults as RenderDefaults, Productivity as RenderProductivity};
use server::ServerPanel;
use std::{
    collections::VecDeque,
    fs,
    path::{Path, PathBuf},
    sync::{atomic::Ordering, mpsc},
    thread,
    time::{Duration, Instant},
};

const BG: Color32 = Color32::from_rgb(21, 25, 32);
const SIDE: Color32 = Color32::from_rgb(25, 30, 38);
const CARD: Color32 = Color32::from_rgb(32, 38, 47);
const INSET: Color32 = Color32::from_rgb(22, 28, 36);
const INK: Color32 = Color32::from_rgb(231, 237, 242);
const SUB: Color32 = Color32::from_rgb(166, 178, 193);
const QUIET: Color32 = Color32::from_rgb(131, 149, 168);
const ACCENT: Color32 = Color32::from_rgb(137, 213, 255);
const SEL: Color32 = Color32::from_rgb(44, 61, 76);
const WARN: Color32 = Color32::from_rgb(252, 187, 141);
const SUCCESS: Color32 = Color32::from_rgb(158, 216, 191);
const TOOLS: [Tool; 6] = [
    Tool::Denoise,
    Tool::Vrimg,
    Tool::Mesh,
    Tool::Tiled,
    Tool::Render,
    Tool::Deep,
];
const MAX_HISTORY: usize = 32;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Studio,
    Server,
    Flow(Tool),
    GiMaps,
    LensMaps,
    GlareKernel,
    Viewer,
    Profiler,
    Jobs,
    Settings,
}
struct Meta {
    key: &'static str,
    title: &'static str,
    short: &'static str,
    ext: &'static str,
}
fn meta(t: Tool) -> Meta {
    match t {
        Tool::Denoise => Meta {
            key: "denoise",
            title: "Denoise",
            short: "Denoise",
            ext: "",
        },
        Tool::Vrimg => Meta {
            key: "vrimg",
            title: "VRIMG to OpenEXR",
            short: "Extract EXR",
            ext: "exr",
        },
        Tool::Mesh => Meta {
            key: "mesh",
            title: "Build a mesh proxy",
            short: "Mesh proxy",
            ext: "vrmesh",
        },
        Tool::Tiled => Meta {
            key: "tiled",
            title: "Tiled OpenEXR",
            short: "Tile textures",
            ext: "exr",
        },
        Tool::Deep => Meta {
            key: "deep",
            title: "Deep EXR",
            short: "Deep EXR",
            ext: "exr",
        },
        Tool::Render => Meta {
            key: "render",
            title: "Render a scene",
            short: "Render",
            ext: "exr",
        },
    }
}
fn idx(t: Tool) -> usize {
    TOOLS.iter().position(|&x| x == t).unwrap_or(0)
}
fn tool_page(p: Page) -> &'static str {
    match p {
        Page::Studio => "Studio",
        Page::Server => "Server",
        Page::Flow(t) => meta(t).short,
        Page::GiMaps => "GI Maps",
        Page::LensMaps => "Lens maps",
        Page::GlareKernel => "Glare filter",
        Page::Viewer => "Viewer",
        Page::Profiler => "Profiler",
        Page::Jobs => "Jobs",
        Page::Settings => "Settings",
    }
}
fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t.clamp(0., 1.)).round() as u8;
    Color32::from_rgb(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()))
}
fn frame(fill: Color32, pad: i8) -> egui::Frame {
    egui::Frame::NONE
        .fill(fill)
        .corner_radius(12)
        .inner_margin(Margin::same(pad))
}
fn label(ui: &mut Ui, t: &str, n: f32, c: Color32) {
    ui.label(RichText::new(t).size(n).color(c));
}
fn cap(ui: &mut Ui, t: &str) {
    label(ui, t, 11., QUIET)
}
fn plate(ui: &mut Ui, key: &str, size: f32, fill: Color32, inset: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    ui.painter().rect_filled(rect, 9, fill);
    tool_icon(ui, key, rect.shrink(inset));
}
fn tool_icon(ui: &mut Ui, key: &str, rect: Rect) {
    if key == "deep" {
        deep_exr::icon(ui, rect);
    } else if key == "lens" {
        lens_maps::icon(ui, rect);
    } else if key == "glare" {
        glare_kernel::icon(ui, rect);
    } else {
        art::icon(ui, key, rect);
    }
}
fn with_glyph(ui: &mut Ui, icon: Glyph, text: &str, size: f32, color: Color32) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.;
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(15.), Sense::hover());
        art::glyph(ui, icon, rect, color);
        label(ui, text, size, color);
    });
}
fn btn(ui: &mut Ui, t: &str, icon: Glyph, primary: bool) -> Response {
    drawn_button(ui, t, primary, |ui, rect, color| {
        art::glyph(ui, icon, rect, color)
    })
}
fn drawn_button(
    ui: &mut Ui,
    t: &str,
    primary: bool,
    draw: impl Fn(&Ui, Rect, Color32),
) -> Response {
    drawn_button_width(ui, t, primary, 0., draw)
}
fn drawn_button_width(
    ui: &mut Ui,
    t: &str,
    primary: bool,
    width: f32,
    draw: impl Fn(&Ui, Rect, Color32),
) -> Response {
    use egui::text::{LayoutJob, TextFormat};
    let enabled = ui.is_enabled();
    let (fill, color) = if !enabled {
        (Color32::from_rgb(43, 53, 64), QUIET)
    } else if primary {
        (ACCENT, INSET)
    } else {
        (SEL, INK)
    };
    let mut layout = LayoutJob::default();
    layout.append(
        t,
        21.,
        TextFormat {
            font_id: FontId::proportional(13.),
            color,
            ..Default::default()
        },
    );
    let button = Button::new(layout)
        .wrap_mode(TextWrapMode::Extend)
        .fill(fill)
        .stroke(Stroke::NONE)
        .corner_radius(8)
        .min_size(vec2(width, 32.));
    let xpad = ui.spacing().button_padding.x;
    let r = ui.add(button);
    let h = motion::blend(ui.ctx(), r.id, enabled && r.hovered(), 0.12);
    let press = motion::blend(ui.ctx(), r.id.with("press"), r.is_pointer_button_down_on() && enabled, 0.065);
    if h > 0.01 || press > 0.01 {
        let alpha = (8. * h + 11. * press).round() as u8;
        ui.painter()
            .rect_filled(r.rect, 8, Color32::from_white_alpha(alpha));
    }
    if ui.is_rect_visible(r.rect) {
        let caption_width = ui.fonts(|f| f.layout_no_wrap(t.to_owned(), FontId::proportional(13.), INK).size().x);
        let leading_space = (r.rect.width() - (xpad * 2. + 21. + caption_width)).max(0.) * 0.5;
        let center = pos2(r.rect.left() + xpad + leading_space + 7.0, r.rect.center().y);
        draw(ui, Rect::from_center_size(center, Vec2::splat(15.)), color);
    }
    if enabled {
        r.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        r
    }
}
fn glyph(ui: &Ui, r: Rect, name: &str, col: Color32) {
    let p = ui.painter();
    let mid = r.center();
    let s = r.width().min(r.height());
    let pt = |x: f32, y: f32| mid + vec2(x * s, y * s);
    let pen = Stroke::new(1.55_f32, col);
    let seg = |a: (f32, f32), b: (f32, f32)| {
        p.line_segment([pt(a.0, a.1), pt(b.0, b.1)], pen);
    };
    match name {
        "close" => {
            seg((-0.23, -0.23), (0.23, 0.23));
            seg((-0.23, 0.23), (0.23, -0.23))
        }
        "min" => seg((-0.26, 0.), (0.26, 0.)),
        "max" => {
            p.rect_stroke(
                Rect::from_two_pos(pt(-0.23, -0.23), pt(0.23, 0.23)),
                1.,
                pen,
                StrokeKind::Inside,
            );
        }
        "arrow" => {
            seg((-0.23, 0.), (0.23, 0.));
            seg((0., -0.23), (0.23, 0.));
            seg((0., 0.23), (0.23, 0.))
        }
        "studio" => {
            for i in [-1., 1.] {
                for j in [-1., 1.] {
                    p.rect_stroke(
                        Rect::from_center_size(pt(i * 0.17, j * 0.17), vec2(s * 0.23, s * 0.23)),
                        1.,
                        pen,
                        StrokeKind::Inside,
                    );
                }
            }
        }
        "jobs" => {
            for y in [-0.23, 0., 0.23] {
                seg((-0.27, y), (0.27, y))
            }
        }
        "settings" => {
            for (y, x) in [(-0.19, 0.13), (0.2, -0.13)] {
                seg((-0.3, y), (0.3, y));
                p.circle_filled(pt(x, y), s * 0.085, col);
            }
        }
        "viewer" => {
            p.rect_stroke(
                Rect::from_two_pos(pt(-0.34, -0.25), pt(0.34, 0.25)),
                2.,
                pen,
                StrokeKind::Inside,
            );
            seg((0., -0.25), (0., 0.25));
        }
        _ => {
            p.circle_stroke(mid, s * 0.23, pen);
        }
    }
}

#[derive(Clone)]
struct Form {
    source: String,
    out: String,
    auto_name: bool,
    preset: String,
    cpu: bool,
    tile: Option<u32>,
}
impl Default for Form {
    fn default() -> Self {
        Self {
            source: String::new(),
            out: String::new(),
            auto_name: true,
            preset: "default".into(),
            cpu: false,
            tile: None,
        }
    }
}
fn suggested(tool: Tool, source: &str) -> String {
    let p = Path::new(source.trim());
    let Some(stem) = p.file_stem().and_then(|p| p.to_str()) else {
        return String::new();
    };
    let m = meta(tool);
    let ext = if m.ext.is_empty() {
        p.extension().and_then(|e| e.to_str()).unwrap_or("exr")
    } else {
        m.ext
    };
    let suffix = match tool {
        Tool::Denoise => "_denoised",
        Tool::Tiled => "_tiled",
        Tool::Deep => "_deep",
        _ => "",
    };
    p.with_file_name(format!("{stem}{suffix}.{ext}"))
        .to_string_lossy()
        .into_owned()
}
fn portable_settings_dir(executable: &Path) -> Option<PathBuf> {
    let folder = executable.parent()?;
    let marker = fs::symlink_metadata(folder.join("RayKit.portable")).ok()?;
    marker.is_file().then(|| folder.join("RayKit-data"))
}

fn selected_portable_settings_dir(executable: &Path) -> Option<PathBuf> {
    if cfg!(feature = "standalone-portable") {
        return executable.parent().map(|folder| folder.join("RayKit-data"));
    }
    portable_settings_dir(executable)
}

#[cfg(all(test, feature = "standalone-portable"))]
#[test]
fn standalone_portable_needs_no_sidecar() {
    let exe = std::env::temp_dir().join("raykit-standalone-mode-unit-test").join("RayKit.exe");
    assert_eq!(selected_portable_settings_dir(&exe), Some(exe.with_file_name("RayKit-data")));
}

fn config_path() -> Option<PathBuf> {
    if let Some(directory) = std::env::current_exe()
        .ok()
        .as_deref()
        .and_then(selected_portable_settings_dir)
    {
        return Some(directory.join("tool-directory.txt"));
    }
    let p = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from))
        .or_else(|| std::env::var_os("HOME").map(|x| PathBuf::from(x).join(".config")))?;
    Some(p.join("RayKit").join("tool-directory.txt"))
}
fn load_root() -> String {
    config_path()
        .and_then(|p| fs::read_to_string(p).ok())
        .filter(|s| s.len() < 8192)
        .unwrap_or_default()
}
fn save_root(s: &str) -> Result<(), String> {
    let p = config_path().ok_or("No user settings directory is available.")?;
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?
    }
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
    let temp = p.with_extension(format!("{}.{}.tmp", std::process::id(), stamp));
    let write = || -> std::io::Result<()> {
        use std::io::Write;
        let mut file = fs::OpenOptions::new().create_new(true).write(true).open(&temp)?;
        file.write_all(s.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, &p)
    };
    match write() { Ok(()) => Ok(()), Err(e) => { let _ = fs::remove_file(temp); Err(e.to_string()) } }
}

#[derive(Clone, Copy, PartialEq)]
enum State {
    Running,
    Stopping,
    Done,
    Failed,
    Cancelled,
}
impl State {
    fn caption(self) -> &'static str {
        match self {
            Self::Running => "Running",
            Self::Stopping => "Stopping",
            Self::Done => "Complete",
            Self::Failed => "Failed",
            Self::Cancelled => "Cancelled",
        }
    }
}
struct Record {
    id: u64,
    t: Tool,
    extra: job_journal::Extra,
    input: PathBuf,
    output: PathBuf,
    at: Instant,
    elapsed: Option<Duration>,
    state: State,
    logs: VecDeque<String>,
    job: Option<Job>,
    reason: Option<String>,
    vfb_requested: bool,
    frame_queue: Option<core::frame_queue::Report>,
    timing: Option<crate::render_timing::RenderTiming>,
}
fn log(g: &mut Record, l: String) {
    for line in l.lines() {
        if g.logs.len() >= job_journal::LOG_LIMIT {
            g.logs.pop_front();
        }
        g.logs.push_back(line.chars().take(1700).collect());
    }
}
const RESOURCE_WINDOW_SECS: f32 = 30.0;
#[derive(Default)]
struct ResourceHistory {
    job: Option<u64>,
    last: Option<RenderTelemetry>,
    cpu: VecDeque<(Instant, Option<f32>)>,
    gpu: VecDeque<(Instant, Option<f32>)>,
}
impl ResourceHistory {
    fn observe(&mut self, job: Option<u64>, sample: Option<RenderTelemetry>) {
        let new_process = self.last.zip(sample).is_some_and(|(a, b)| a.pid != b.pid);
        if self.job != job || new_process {
            self.job = job;
            self.last = None;
            self.cpu.clear();
            self.gpu.clear();
        }
        if job.is_none() { return; }
        let Some(sample) = sample else { return; };
        if self.last.is_some_and(|last| last.sampled_at >= sample.sampled_at) { return; }
        self.last = Some(sample);
        for (history, metric) in [
            (&mut self.cpu, sample.cpu_percent),
            (&mut self.gpu, sample.gpu_engine_percent),
        ] {
            history.push_back((sample.sampled_at, metric.filter(|x| x.is_finite())));
            while history.len() > 64 || history.front().is_some_and(|&(t, _)| {
                sample.sampled_at.saturating_duration_since(t).as_secs_f32() > RESOURCE_WINDOW_SECS
            }) { history.pop_front(); }
        }
    }
    fn trend(&self, ui: &mut Ui, live: bool) {
        let width = ui.available_width().max(1.);
        let (outer, response) = ui.allocate_exact_size(vec2(width, 60.), Sense::hover());
        let p = ui.painter().with_clip_rect(ui.clip_rect().intersect(outer));
        p.rect_filled(outer, 6, INSET);
        let r = outer.shrink2(vec2(6., 5.));
        for fraction in [0., 0.5, 1.] {
            p.hline(r.x_range(), lerp(r.y_range(), fraction), Stroke::new(1.0_f32, SEL));
        }
        let Some(last) = self.last.filter(|_| live) else {
            p.text(r.center(), Align2::CENTER_CENTER, "No live samples", FontId::proportional(11.), QUIET);
            return;
        };
        let mut painted = false;
        for (series, color) in [(&self.cpu, ACCENT), (&self.gpu, Color32::from_rgb(190, 164, 255))] {
            let point = |t: Instant, v: f32| {
                let age = last.sampled_at.saturating_duration_since(t).as_secs_f32();
                pos2(lerp(r.x_range(), 1. - age / RESOURCE_WINDOW_SECS),
                     lerp(r.y_range(), 1. - v.clamp(0., 100.) / 100.))
            };
            for (a, b) in series.iter().zip(series.iter().skip(1)) {
                if let (Some(x), Some(y)) = (a.1, b.1) {
                    if b.0.saturating_duration_since(a.0) > Duration::from_secs(3) { continue; }
                    let a = point(a.0, x);
                    let b = point(b.0, y);
                    let points = (0..=6).map(|i| {
                        let t = i as f32 / 6.;
                        // Monotone interpolation: pass through measured points,
                        // without fictitious spikes or bridging missing samples.
                        pos2(lerp(a.x..=b.x, t), lerp(a.y..=b.y, ease_sample(t)))
                    }).collect();
                    p.add(Shape::line(points, Stroke::new(1.6_f32, color)));
                    painted = true;
                }
            }
        }
        if !painted {
            p.text(r.center(), Align2::CENTER_CENTER, "Collecting history", FontId::proportional(11.), QUIET);
        }
        response.on_hover_text("Past 30 seconds · CPU and GPU utilization · 0–100%. Gaps mean missing readings.");
    }
}
fn ease_sample(t: f32) -> f32 { t * t * (3. - 2. * t) }

fn working_set(bytes: u64) -> String {
    let mb = bytes as f64 / (1_024. * 1_024.);
    if mb >= 1_024. {
        format!("{:.2} GiB", mb / 1_024.)
    } else {
        format!("{mb:.0} MiB")
    }
}
fn resource_metric(ui: &mut Ui, title: &str, value: Option<&str>, detail: &str) {
    ui.spacing_mut().item_spacing.y = 3.;
    cap(ui, title);
    label(
        ui,
        value.unwrap_or("—"),
        23.,
        if value.is_some() { INK } else { QUIET },
    );
    label(ui, detail, 11., QUIET);
}
// Pin both columns to the viewport width. A child with a long control can
// never move its sibling or expand the workspace beyond the right gutter.
fn workbench_split<T>(
    ui: &mut Ui, width: f32, left: impl FnOnce(&mut T, &mut Ui),
    right: impl FnOnce(&mut T, &mut Ui), state: &mut T,
) {
    fn pane<T>(
        ui: &mut Ui, index: u8, rect: Rect, paint: impl FnOnce(&mut T, &mut Ui), state: &mut T,
    ) -> f32 {
        let parent_clip = ui.clip_rect();
        let mut child = ui.new_child(UiBuilder::new().id_salt(("workbench-pane", index))
            .max_rect(rect).layout(Layout::top_down(Align::Min)));
        child.set_width(rect.width());
        child.set_clip_rect(parent_clip.intersect(Rect::from_min_max(
            pos2(rect.left(), parent_clip.top()), pos2(rect.right(), parent_clip.bottom()))));
        paint(state, &mut child);
        child.min_rect().bottom()
    }
    let origin = ui.cursor().min;
    let gap = 18.;
    let left_width = ((width - gap) * 0.59).round();
    let bottom = ui.max_rect().bottom().max(origin.y);
    let left_bounds = Rect::from_min_max(origin, pos2(origin.x + left_width, bottom));
    let right_bounds = Rect::from_min_max(pos2(left_bounds.right() + gap, origin.y),
        pos2(origin.x + width, bottom));
    let left_bottom = pane(ui, 0, left_bounds, left, state);
    let right_bottom = pane(ui, 1, right_bounds, right, state);
    ui.advance_cursor_after_rect(Rect::from_min_max(origin,
        pos2(origin.x + width, left_bottom.max(right_bottom))));
}

fn resource_panel(ui: &mut Ui, id: &str, title: &str, history: &ResourceHistory, running: bool, idle: &str) {
    let sample = history.last.filter(|s| s.sampled_at.elapsed() <= Duration::from_secs(3));
    let status = match (running, sample) {
        (false, _) => idle.to_owned(),
        (true, None) => "Waiting for process measurements.".into(),
        (_, Some(s)) if s.cpu_percent.is_none() && s.ram_bytes.is_none()
            && s.gpu_engine_percent.is_none() && s.vram_bytes.is_none() =>
            format!("PID {} · process metrics unavailable", s.pid),
        (_, Some(s)) => format!("PID {} · V-Ray process only", s.pid),
    };
    let pct = |v: f32| v.is_finite().then(|| format!("{:.1}%", v.clamp(0., 100.)));
    let metrics = [
        ("CPU", sample.and_then(|s| s.cpu_percent).and_then(pct), ACCENT),
        ("GPU", sample.and_then(|s| s.gpu_engine_percent).and_then(pct), Color32::from_rgb(190, 164, 255)),
        ("RAM", sample.and_then(|s| s.ram_bytes).map(working_set), SUB),
        ("VRAM", sample.and_then(|s| s.vram_bytes).map(working_set), SUB),
    ];
    render_disclosure::show(ui, id, title, "CPU, RAM & GPU", Glyph::Pulse, true, |ui| {
        let metric_width = ((ui.available_width() - 3. * ui.spacing().item_spacing.x) / 4.).clamp(69., 96.);
        ui.horizontal_wrapped(|ui| {
            for (name, value, tone) in &metrics {
                let (metric, _) = ui.allocate_exact_size(vec2(metric_width, 38.), Sense::hover());
                let p = ui.painter();
                p.text(metric.left_top(), Align2::LEFT_TOP, name, FontId::proportional(10.), *tone);
                p.text(metric.left_bottom(), Align2::LEFT_BOTTOM, value.as_deref().unwrap_or("—"),
                    FontId::proportional(15.), if value.is_some() { INK } else { SUB });
            }
        });
        ui.add_space(5.);
        history.trend(ui, running && sample.is_some());
        ui.add(Label::new(RichText::new(status).color(QUIET).size(11.5)).wrap());
    });
}
fn dock_render(ctx: &Context) -> bool {
    let r = ctx.screen_rect();
    r.width() < 900. || r.height() < 690.
}
fn human_duration(d: Duration) -> String {
    let s = d.as_secs();
    if s < 60 {
        format!("{s}s")
    } else {
        format!("{}m {:02}s", s / 60, s % 60)
    }
}

#[derive(Clone, Copy)]
enum Pick {
    Source(Tool),
    Output(Tool),
    Root,
    SequenceInput,
    SequenceParent,
    Viewer(Slot),
    ViewerSequence,
    ViewerOcioConfig,
    DenoiseOcioConfig,
    ViewerOcioTool,
    ProxyInfo,
    LensOutput,
    LensReference,
    GlareOutput,
    AssetDestination(u64, u64),
    RenderIncludeFolder(u64),
}
struct InstallScan {
    selection: Option<String>,
    profiles: Vec<InstallProfile>,
    root: Option<PathBuf>,
    tools: Vec<Option<PathBuf>>,
    gi_utility: Option<PathBuf>,
}
fn installation_root(saved: &str, profiles: &[InstallProfile]) -> Option<PathBuf> {
    let saved = saved.trim();
    if saved.is_empty() {
        profiles.first().map(|profile| profile.root.clone())
    } else {
        Some(PathBuf::from(saved))
    }
}

struct App {
    #[cfg(all(windows, not(feature = "raykit-setup")))]
    updater: crate::app_update::ui::Updater,
    #[cfg(windows)]
    native_vfb: crate::native_vfb::NativeVfb,
    page: Page,
    requested_page: Option<Page>,
    native_hit_test: bool,
    #[cfg(windows)]
    acrylic: bool,
    forms: [Form; TOOLS.len()],
    root: String,
    saved_root: String,
    tools: Vec<Option<PathBuf>>,
    scan: Option<mpsc::Receiver<InstallScan>>,
    profiles: Vec<InstallProfile>,
    resolved_root: Option<PathBuf>,
    installation_probe: Option<crate::installation_check::CheckJob>,
    installation_probe_report: Option<crate::installation_check::Report>,
    installation_report_export: transcript_export::TranscriptExport,
    manual_open: bool,
    picker: Option<mpsc::Receiver<(Pick, Option<PathBuf>)>>,
    jobs: Vec<Record>,
    job_journal: job_journal::Journal,
    sequence_marker: Option<Instant>,
    serial: u64,
    opened_job: Option<u64>,
    viewer: Viewer,
    viewer_sequence: viewer_sequence::Playback,
    profiler_view: profiler_view::ProfilerView,
    viewer_detached: bool,
    denoise: DenoiseBench,
    sequence_mode: bool,
    denoise_sequence: denoise_sequence::SequenceForm,
    sequence_job: Option<core::denoise_sequence::Job>,
    vrimg_probe: Option<(String, core::vrimg_info::Inspection)>,
    vrimg_metadata: Option<(String, Result<core::vrimg_info::Metadata, String>)>,
    vrimg_pass: Option<(String, crate::vrimg_export::PassName)>,
    vrimg_compression: crate::vrimg_export::Compression,
    vrimg_half: bool,
    tiled_encoding: crate::tiled_export::Encoding,
    deep_compression: crate::deep_exr::Compression,
    texture_batch: texture_batch::TextureBatch,
    gi_maps: gi_maps::GiMaps,
    lens_maps: lens_maps::LensMaps,
    glare_kernel: glare_kernel::GlareKernel,
    gi_utility: Option<PathBuf>,
    server: ServerPanel,
    geometry: GeometryBench,
    notice: Option<(String, bool)>,
    close_dialog: bool,
    exiting: bool,
    render_frame: u32,
    render_queue: RenderQueueForm,
    render_options: RenderOptions,
    render_profiler: core::RenderProfiler,
    render_detailed_timing: bool,
    render_source_generation: u64,
    render_includes: core::RenderIncludes,
    recent_scenes: crate::recent_scenes::RecentScenes,
    render_productivity: RenderProductivity,
    render_trust: bool,
    render_vfb: bool,
    resources: ResourceHistory,
}
const UI_FONT: &str = "RayKit Inter";

fn ui_font_definitions() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        UI_FONT.into(),
        FontData::from_static(include_bytes!("../assets/fonts/Inter.ttf")).into(),
    );
    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(0, UI_FONT.into());
    fonts
}

impl App {
    fn new(ctx: &Context) -> Self {
        ctx.set_fonts(ui_font_definitions());
        let mut visuals = Visuals::dark();
        visuals.window_fill = CARD;
        visuals.panel_fill = BG;
        visuals.override_text_color = Some(INK);
        visuals.faint_bg_color = INSET;
        visuals.extreme_bg_color = INSET;
        visuals.selection.bg_fill = Color32::from_rgb(49, 88, 110);
        visuals.selection.stroke = Stroke::new(1.00_f32, ACCENT);
        for w in [
            &mut visuals.widgets.inactive,
            &mut visuals.widgets.hovered,
            &mut visuals.widgets.active,
        ] {
            w.corner_radius = CornerRadius::same(7);
            w.bg_stroke = Stroke::NONE;
        }
        ctx.set_visuals(visuals);
        ctx.style_mut(|s| {
            s.spacing.item_spacing = vec2(10., 8.);
            s.spacing.button_padding = vec2(14., 7.);
            s.spacing.interact_size = vec2(34., 30.);
            s.animation_time = 0.18;
        });
        let root = load_root();
        let (job_journal, jobs) = job_journal::Journal::load(if cfg!(test) {
            None
        } else { config_path().map(|p| p.with_file_name("job-history-v1.json")) });
        let serial = jobs.iter().map(|job| job.id).max().unwrap_or(0);
        let mut a = Self {
            #[cfg(all(windows, not(feature = "raykit-setup")))]
            updater: Default::default(),
            #[cfg(windows)]
            native_vfb: Default::default(),
            page: Page::Flow(Tool::Render),
            requested_page: None,
            native_hit_test: false,
            #[cfg(windows)]
            acrylic: false,
            forms: std::array::from_fn(|_| Form::default()),
            saved_root: root.clone(),
            root,
            tools: vec![None; TOOLS.len()],
            scan: None,
            profiles: Vec::new(),
            resolved_root: None,
            installation_probe: None,
            installation_probe_report: None,
            installation_report_export: Default::default(),
            manual_open: false,
            picker: None,
            jobs,
            job_journal,
            sequence_marker: None,
            serial,
            opened_job: None,
            viewer: Viewer::default(),
            viewer_sequence: Default::default(),
            profiler_view: profiler_view::ProfilerView::default(),
            viewer_detached: false,
            denoise: DenoiseBench::default(),
            sequence_mode: false,
            denoise_sequence: Default::default(),
            sequence_job: None,
            vrimg_probe: None,
            vrimg_metadata: None,
            vrimg_pass: None,
            vrimg_compression: Default::default(),
            vrimg_half: false,
            tiled_encoding: Default::default(),
            deep_compression: Default::default(),
            texture_batch: Default::default(),
            gi_maps: Default::default(),
            lens_maps: Default::default(),
            glare_kernel: Default::default(),
            gi_utility: None,
            server: ServerPanel::default(),
            geometry: GeometryBench::default(),
            notice: None,
            close_dialog: false,
            exiting: false,
            render_frame: 0,
            render_queue: RenderQueueForm::default(),
            render_options: RenderOptions::default(),
            render_profiler: core::RenderProfiler::default(),
            render_detailed_timing: false,
            render_source_generation: 0,
            render_includes: Default::default(),
            recent_scenes: crate::recent_scenes::RecentScenes::load(
                config_path().map(|p| p.with_file_name("recent-scenes-v1.txt")),
            ),
            render_productivity: RenderProductivity::new(
                config_path().map(|p| p.with_file_name("render-presets-v1.tsv")),
            ),
            render_trust: false,
            render_vfb: false,
            resources: ResourceHistory::default(),
        };
        a.scan(ctx);
        a
    }
    fn change(&mut self, ctx: &Context, p: Page) {
        if self.page != p {
            if self.page == Page::GlareKernel {
                self.glare_kernel.suspend_preview();
            }
            if p == Page::Flow(Tool::Denoise) {
                self.denoise.offer_room(ctx);
            }
            motion::page_changed(ctx, self.page, p);
            self.page = p;
            self.notice = None;
            ctx.request_repaint();
        }
    }
    fn issue(&mut self, s: impl Into<String>) {
        self.notice = Some((s.into(), true))
    }
    fn scan(&mut self, ctx: &Context) {
        self.scan_installation(ctx, None);
    }

    fn installation_guard(&self) -> Option<&'static str> {
        if self.scan.is_some() { Some("Installation scan is already running.") }
        else if self.installation_probe.is_some() { Some("Wait for the installation check to finish.") }
        else if self.jobs.iter().any(|r| r.job.is_some()) || self.sequence_job.is_some()
            || self.texture_batch.busy() || self.gi_maps.busy() || self.geometry.proxy_busy()
            || self.geometry.snapshot_busy() || self.vrimg_probe.is_some() || self.server.active()
        { Some("Wait for active V-Ray jobs and previews to finish before changing installations.") }
        else { None }
    }

    fn scan_installation(&mut self, ctx: &Context, selection: Option<String>) {
        if let Some(reason) = self.installation_guard() { self.issue(reason); return; }
        // Keep the current tools/report alive until this candidate is validated.
        let saved = selection.clone().unwrap_or_else(|| self.saved_root.clone());
        let c = ctx.clone();
        let (tx, rx) = mpsc::channel();
        match thread::Builder::new().name("raykit-installations".into()).spawn(move || {
            let profiles = installations::catalog();
            let root = installation_root(&saved, &profiles);
            let tools = TOOLS.iter().map(|&tool| root.as_deref()
                .filter(|root| root.is_absolute() && root.is_dir())
                .and_then(|root| core::discover(tool, Some(root)))).collect();
            let gi_utility = root.as_deref().filter(|root| root.is_absolute() && root.is_dir()).and_then(core::gi::discover);
            let _ = tx.send(InstallScan { selection, gi_utility, profiles, root, tools });
            c.request_repaint();
        }) {
            Ok(_) => self.scan = Some(rx),
            Err(e) => self.issue(format!("Could not start installation scan: {e}")),
        }
    }

    fn use_installation(&mut self, ctx: &Context, root: &str) {
        let root = root.trim();
        if root.bytes().any(|c| matches!(c, b'\0' | b'\r' | b'\n')) ||
            (!root.is_empty() && (!Path::new(root).is_absolute() || !Path::new(root).is_dir()))
        {
            self.issue("Choose an existing V-Ray installation folder with its full path, not an executable.");
            return;
        }
        self.notice = None;
        self.scan_installation(ctx, Some(root.to_owned()));
    }

    fn finish_install_scan(&mut self, result: InstallScan, persist: impl FnOnce(&str) -> Result<(), String>) {
        if let Some(reason) = self.installation_guard() {
            self.issue(format!("{reason} Discovery result was not applied."));
            return;
        }
        if let Some(selection) = result.selection.as_deref() {
            if !selection.is_empty() && result.tools.iter().all(Option::is_none) && result.gi_utility.is_none() {
                self.issue("No supported V-Ray tools were found in that folder. The previous installation is unchanged.");
                return;
            }
            if let Err(error) = persist(selection) {
                self.issue(format!("Could not save installation selection: {error}"));
                return;
            }
            self.saved_root = selection.to_owned();
            self.root = self.saved_root.clone();
        }
        let extractor_changed = self.tools[idx(Tool::Vrimg)] != result.tools[idx(Tool::Vrimg)];
        self.tools = result.tools;
        self.gi_utility = result.gi_utility;
        self.profiles = result.profiles;
        self.resolved_root = result.root;
        self.installation_probe_report = None;
        self.installation_report_export.clear_notice();
        if extractor_changed { self.denoise.retry_vrimg_source(); }
        self.notice = None;
    }
    fn core_picker_busy(&self) -> bool {
        self.picker.is_some() || self.installation_report_export.is_busy()
    }

    fn pick(&mut self, ctx: &Context, what: Pick) {
        if self.core_picker_busy() || self.render_productivity.is_exporting() || self.server.is_exporting() || self.texture_batch.picking() || self.gi_maps.picking() {
            return;
        }
        let c = ctx.clone();
        let (tx, rx) = mpsc::channel();
        self.picker = Some(rx);
        let current = match what {
            Pick::Output(t) => PathBuf::from(&self.forms[idx(t)].out),
            Pick::LensOutput => self.lens_maps.output_path(),
            Pick::GlareOutput => self.glare_kernel.output_path(),
            _ => PathBuf::new(),
        };
        thread::spawn(move || {
            let d = rfd::FileDialog::new();
            let p = match what {
                Pick::SequenceInput => d
                    .set_title("Choose the first numbered EXR")
                    .add_filter("OpenEXR sequence", &["exr"])
                    .pick_file(),
                Pick::SequenceParent => d
                    .set_title("Choose where to create the new result folder")
                    .pick_folder(),
                Pick::Root => d
                    .set_title("Choose one V-Ray installation folder")
                    .pick_folder(),
                Pick::RenderIncludeFolder(_) => d.set_title("Choose a scene include folder").pick_folder(),
                Pick::AssetDestination(..) => d
                    .set_title("Choose the relocated asset folder")
                    .pick_folder(),
                Pick::ProxyInfo => d.set_title("Choose a VRMesh proxy").add_filter("V-Ray proxy", &["vrmesh"]).pick_file(),
                Pick::ViewerOcioConfig | Pick::DenoiseOcioConfig => d.set_title("Choose an OpenColorIO config")
                    .add_filter("OpenColorIO config", &["ocio", "ocioz"]).pick_file(),
                Pick::ViewerOcioTool => d.set_title("Choose installed ocioconvert").pick_file(),
                Pick::ViewerSequence => d.set_title("Choose the first numbered frame")
                    .add_filter("Image sequence", &["exr","png","jpeg","jpg","tif","tiff","bmp","hdr","tga"]).pick_file(),
                Pick::Viewer(_) => d
                    .add_filter(
                        "Preview file",
                        &[
                            "exr", "vrimg", "png", "jpeg", "jpg", "tif", "tiff", "bmp", "hdr",
                            "tga", "obj", "ply", "vrmesh",
                        ],
                    )
                    .pick_file(),
                Pick::Source(t) => d
                    .add_filter("Source files", t.input_extensions())
                    .pick_file(),
                Pick::LensReference => d
                    .set_title("Choose a lens reference photo")
                    .add_filter("PNG or JPEG", &["png", "jpg", "jpeg"])
                    .pick_file(),
                Pick::GlareOutput => {
                    let mut dialog = d
                        .set_title("Export glare filter")
                        .add_filter("Radiance HDR", &["hdr"])
                        .set_file_name(current.file_name().and_then(|s| s.to_str()).unwrap_or("glare_filter.hdr"));
                    if let Some(dir) = current.parent().filter(|p| p.is_dir()) {
                        dialog = dialog.set_directory(dir);
                    }
                    dialog.save_file().map(|path| {
                        if path.extension().is_none() { path.with_extension("hdr") } else { path }
                    })
                }
                Pick::LensOutput => {
                    let mut dialog = d
                        .set_title("Export a new UV map")
                        .add_filter("OpenEXR UV map", &["exr"])
                        .set_file_name(current.file_name().and_then(|s| s.to_str()).unwrap_or("lens_uv.exr"));
                    if let Some(dir) = current.parent().filter(|p| p.is_dir()) {
                        dialog = dialog.set_directory(dir);
                    }
                    dialog.save_file().map(|path| {
                        if path.extension().is_none() { path.with_extension("exr") } else { path }
                    })
                }
                Pick::Output(t) => {
                    let ext = current
                        .extension()
                        .and_then(|e| e.to_str())
                        .filter(|x| !x.is_empty())
                        .unwrap_or(if t == Tool::Mesh { "vrmesh" } else { "exr" });
                    let mut d = d.add_filter("Output", &[ext]);
                    if let Some(file) = current.file_name().and_then(|x| x.to_str()) {
                        d = d.set_file_name(file)
                    }
                    if let Some(dir) = current.parent().filter(|p| p.is_dir()) {
                        d = d.set_directory(dir)
                    }
                    d.save_file()
                }
            };
            let _ = tx.send((what, p));
            c.request_repaint();
        });
    }
    fn set_source(&mut self, t: Tool, s: String) {
        if t == Tool::Denoise {
            self.denoise.select_source(PathBuf::from(s.trim()));
        }
        if t == Tool::Mesh {
            self.geometry.select(PathBuf::from(s.trim()));
        }
        let f = &mut self.forms[idx(t)];
        if t == Tool::Render && f.source != s {
            self.render_options.clear_camera();
            self.render_options.clear_asset_remap();
            self.render_includes = Default::default();
            self.render_source_generation = self.render_source_generation.wrapping_add(1);
            self.render_trust = false;
        }
        f.source = s;
        if f.auto_name {
            f.out = suggested(t, &f.source)
        }
    }
    fn load_viewer(&mut self, ctx: &Context, slot: Slot, p: PathBuf) {
        self.change(ctx, Page::Viewer);
        if self.viewer.loading() {
            self.issue("A preview is loading. Try again when it finishes.");
            return;
        }
        if slot == Slot::Source {
            self.viewer_sequence.clear(&mut self.viewer);
        }
        if let Err(e) = self
            .viewer
            .open(ctx, slot, p, self.tools[idx(Tool::Vrimg)].clone())
        {
            self.issue(e)
        }
    }
    fn tick(&mut self, ctx: &Context) {
        #[cfg(windows)]
        if self.native_vfb.running() {
            self.native_vfb.poll();
            if self.native_vfb.running() { ctx.request_repaint_after(Duration::from_millis(450)); }
        }
        #[cfg(all(windows, not(feature = "raykit-setup")))]
        self.updater.tick(ctx);
        self.installation_report_export.tick();
        self.tick_denoise_sequence();
        self.denoise_sequence.tick_preview(ctx, self.sequence_mode &&
            (self.page == Page::Flow(Tool::Denoise) || self.denoise.detached));
        if let Some(probe) = &self.installation_probe {
            match probe.result.try_recv() {
                Ok(report) => {
                    self.installation_probe_report = Some(report);
                    self.installation_probe = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.installation_probe = None;
                    self.issue("The installation check ended without a result.");
                }
                Err(mpsc::TryRecvError::Empty) => (),
            }
        }
        self.texture_batch.tick();
        self.gi_maps.tick();
        self.lens_maps.tick();
        self.glare_kernel.tick(ctx, self.page == Page::GlareKernel && !self.exiting);
        if let Some((source, probe)) = &self.vrimg_probe {
            let finished = match probe.result.try_recv() {
                Ok(report) => Some(report),
                Err(mpsc::TryRecvError::Disconnected) => Some(Err("V-Ray inspection ended without a result.".into())),
                Err(mpsc::TryRecvError::Empty) => None,
            };
            if let Some(report) = finished {
                self.vrimg_metadata = Some((source.clone(), report));
                self.vrimg_probe = None;
            }
        }
        self.render_productivity.tick();
        self.server.tick_export();
        self.viewer.tick(ctx);
        self.viewer_sequence.tick(ctx, (self.page == Page::Viewer || self.viewer_detached) && !self.exiting, &mut self.viewer);
        self.geometry.tick(ctx);
        if let Some(rx) = &self.scan {
            match rx.try_recv() {
                Ok(result) => {
                    self.scan = None;
                    self.finish_install_scan(result, save_root);
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.scan = None;
                    self.issue("Tool discovery stopped; rescan in Settings.")
                }
                _ => (),
            }
        }
        if let Some(rx) = &self.picker {
            match rx.try_recv() {
                Ok((k, p)) => {
                    self.picker = None;
                    if let Some(p) = p {
                        let s = p.to_string_lossy().into_owned();
                        match k {
                            Pick::Source(t) => {
                                if t == Tool::Render {
                                    self.render_trust = false;
                                    self.render_vfb = false;
                                    self.recent_scenes.remember(&p);
                                }
                                self.set_source(t, s);
                            }
                            Pick::Output(t) => {
                                let f = &mut self.forms[idx(t)];
                                f.out = s;
                                f.auto_name = false
                            }
                            Pick::Root => self.root = s,
                            Pick::SequenceInput => self.denoise_sequence.input = s,
                            Pick::SequenceParent => self.denoise_sequence.destination = s,
                            Pick::Viewer(slot) => self.load_viewer(ctx, slot, p),
                            Pick::ViewerSequence => self.viewer_sequence.open(ctx, p, &mut self.viewer),
                            Pick::ViewerOcioConfig => self.viewer.choose_ocio_config(ctx, p),
                            Pick::DenoiseOcioConfig => {
                                if self.sequence_mode { self.denoise_sequence.viewer().choose_ocio_config(ctx, p); }
                                else { self.denoise.preview.choose_ocio_config(ctx, p); }
                            }
                            Pick::ViewerOcioTool => self.viewer.set_ocio_file(p, true),
                            Pick::ProxyInfo => self.geometry.select_proxy(p),
                            Pick::LensOutput => self.lens_maps.set_output(p),
                            Pick::GlareOutput => self.glare_kernel.start_export(ctx, p),
                            Pick::LensReference => self.lens_maps.set_reference(ctx, p),
                            Pick::RenderIncludeFolder(generation) => {
                                if self.render_source_generation == generation {
                                    match self.render_includes.add(p) {
                                        Ok(true) => self.render_trust = false,
                                        Ok(false) => {},
                                        Err(e) => self.issue(e),
                                    }
                                }
                            }
                            Pick::AssetDestination(generation, row) => {
                                if self.render_source_generation == generation
                                    && self.render_options.set_asset_destination(row, p)
                                {
                                    self.render_trust = false;
                                }
                            }
                        }
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => self.picker = None,
                _ => (),
            }
        }
        let mut denoise_result = None;
        let mut journal_changed = false;
        for r in self.jobs.iter_mut() {
            if r.job.is_none() {
                continue;
            }
            for _ in 0..64 {
                let e = r.job.as_ref().unwrap().events.try_recv();
                match e {
                    Ok(Event::Log(s)) => {
                        journal_changed = true;
                        if r.t == Tool::Render && s == core::RENDER_MISSING_BITMAP {
                            r.reason = Some(s.clone());
                        }
                        log(r, s);
                    }
                    Ok(Event::Done(done)) => {
                        journal_changed = true;
                        let stopping = r.state == State::Stopping;
                        r.elapsed = Some(r.at.elapsed());
                        if done.is_ok() {
                            r.timing = r.job.as_ref().and_then(|job| job.timing.as_ref())
                                .and_then(|slot| slot.lock().ok().and_then(|mut report| report.take()));
                        }
                        r.job = None;
                        match done {
                            Ok(path) => {
                                r.state = State::Done;
                                if self.denoise.current_job == Some(r.id) {
                                    denoise_result = Some(path.clone());
                                }
                                r.output = path
                            }
                            Err(e) => {
                                r.state = if stopping {
                                    State::Cancelled
                                } else {
                                    State::Failed
                                };
                                log(r, e.clone());
                                r.reason = Some(e)
                            }
                        }
                        break;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => {
                        r.job = None;
                        r.state = State::Failed;
                        r.elapsed = Some(r.at.elapsed());
                        journal_changed = true;
                        r.reason = Some("The job worker stopped without a result.".into());
                        break;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                }
            }
        }
        if journal_changed { self.job_journal.dirty(); }
        self.sync_job_observations();
        self.job_journal.flush(&self.jobs, self.exiting);
        if let Some(wait) = self.job_journal.wait_to_flush() { ctx.request_repaint_after(wait); }
        let active = self
            .jobs
            .iter()
            .find(|r| r.t == Tool::Render && r.job.is_some());
        let sample = active
            .and_then(|r| r.job.as_ref())
            .and_then(|job| job.telemetry.try_lock().ok().and_then(|sample| *sample));
        self.resources.observe(active.map(|r| r.id), sample);
        if let Some(result) = denoise_result {
            self.denoise.publish(result);
        }
        self.denoise.tick(ctx, self.tools[idx(Tool::Vrimg)].clone());
        if self.work_in_progress() {
            ctx.request_repaint_after(Duration::from_millis(150));
        } else if self.exiting {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
        let dropped = ctx.input(|i| {
            let files = &i.raw.dropped_files;
            let other_picker = self.core_picker_busy() || self.render_productivity.is_exporting() || self.server.is_exporting();
            if self.page == Page::GiMaps {
                self.gi_maps.drop_files(files, other_picker || self.texture_batch.picking());
                None
            } else if self.page == Page::Flow(Tool::Tiled)
                && self.texture_batch.accept_drop(files, other_picker || self.gi_maps.picking())
            {
                None
            } else {
                files.first().and_then(|f| f.path.clone())
            }
        });
        if let Some(p) = dropped {
            match self.page {
                Page::Flow(Tool::Render)
                    if self
                        .jobs
                        .iter()
                        .any(|r| r.t == Tool::Render && r.job.is_some()) =>
                {
                    self.issue("Stop the current render before changing the scene.");
                }
                Page::Flow(Tool::Render)
                    if !p
                        .extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case("vrscene")) =>
                {
                    self.issue("Drop an exported .vrscene file to select it.");
                }
                Page::Flow(Tool::Denoise) if self.sequence_mode => {
                    if self.sequence_job.is_none() {
                        self.denoise_sequence.input = p.to_string_lossy().into_owned();
                    }
                }
                Page::Flow(t) => {
                    self.notice = None;
                    if t == Tool::Render {
                        self.render_trust = false;
                        self.render_vfb = false;
                        self.recent_scenes.remember(&p);
                    }
                    self.set_source(t, p.to_string_lossy().into_owned());
                }
                Page::Viewer | Page::Studio => self.load_viewer(ctx, Slot::Source, p),
                Page::Profiler if !self.core_picker_busy() => self.profiler_view.open(p),
                _ => (),
            }
        }
    }
    fn denoise_gate(
        &self,
        engine: DenoiserEngine,
        upscale: bool,
        prefilter: bool,
    ) -> Option<&'static str> {
        crate::installation_check::denoise_gate(
            self.installation_probe_report.as_ref(),
            engine,
            upscale,
            prefilter,
        )
    }

    fn denoise_run_gate(&self) -> Option<&'static str> {
        let engine = self.denoise.engine;
        self.denoise_gate(
            engine,
            engine == DenoiserEngine::Nvidia && self.denoise.nvidia_upscale_2x,
            engine == DenoiserEngine::Intel && self.denoise.intel_prefilter,
        )
        .or_else(|| {
            crate::installation_check::denoise_hidden_preview_gate(
                self.installation_probe_report.as_ref(),
            )
        })
        .or_else(|| {
            (self.denoise.element_mode != denoise::ElementMode::Default
                && !crate::installation_check::denoise_render_elements_ready(self.installation_probe_report.as_ref()))
                .then_some("Run Installation check with a Denoiser that supports render element selection, or reset to default elements.")
        })
        .or_else(|| {
            (self.denoise.element_mode == denoise::ElementMode::Choose && self.denoise.elements.is_empty())
                .then_some("Select at least one color element, or choose all color elements.")
        })
    }

    fn submit(&mut self, ctx: &Context, t: Tool) {
        if t == Tool::Tiled && self.texture_batch.busy() {
            self.issue("Wait for the current texture batch or cancel it before converting a single file.");
            return;
        }
        let Some(executable) = self.tools[idx(t)].clone() else {
            self.issue("Choose your V-Ray installation in Settings.");
            return;
        };
        if t == Tool::Denoise {
            if self.sequence_job.is_some() {
                self.issue("Stop or finish the sequence before denoising a single frame.");
                return;
            }
            if let Some(message) = self.denoise_run_gate() {
                self.issue(message);
                return;
            }
        }
        let f = &self.forms[idx(t)];
        let input = PathBuf::from(f.source.trim());
        let output = PathBuf::from(f.out.trim());
        if self.jobs.iter().filter(|r| r.job.is_some()).count() >= 3 {
            self.issue("Three jobs are running. Wait for one to finish.");
            return;
        }
        if self
            .jobs
            .iter()
            .any(|r| r.job.is_some() && r.output == output)
        {
            self.issue("Another job already targets that output.");
            return;
        }
        let render_camera = if t == Tool::Render {
            match self.render_options.camera() {
                Ok(camera) => camera,
                Err(message) => { self.issue(message); return; }
            }
        } else { None };
        let render_asset_remap = if t == Tool::Render {
            match self.render_options.asset_remap() {
                Ok(remap) => remap,
                Err(message) => { self.issue(message); return; }
            }
        } else { core::RenderAssetRemaps::default() };
        let options = Options {
            tile_size: if t == Tool::Tiled { f.tile } else { None },
            tiled_encoding: if t == Tool::Tiled { self.tiled_encoding } else { Default::default() },
            deep_compression: if t == Tool::Deep { self.deep_compression } else { Default::default() },
            render_camera,
            render_asset_remap,
            render_includes: if t == Tool::Render { self.render_includes.clone() } else { Default::default() },
            vrimg_export: if t == Tool::Vrimg {
                crate::vrimg_export::Export {
                    pass: self.vrimg_pass.as_ref().filter(|(src, _)| src == f.source.trim()).map(|(_, name)| name.clone()),
                    compression: self.vrimg_compression,
                    half: self.vrimg_half,
                }
            } else { Default::default() },
            render_profiler: if t == Tool::Render { self.render_profiler } else { core::RenderProfiler::Off },
            render_detailed_timing: t == Tool::Render && self.render_detailed_timing
                && !self.render_queue.enabled()
                && self.render_options.overrides().engine == core::RenderEngine::Cpu,
            render_overrides: if t == Tool::Render {
                self.render_options.overrides()
            } else {
                core::RenderOverrides::default()
            },
            ..if t == Tool::Denoise { self.denoise_common_options(false) } else { Options::default() }
        };
        if t == Tool::Render
            && self
                .jobs
                .iter()
                .any(|r| r.t == Tool::Render && r.job.is_some())
        {
            self.issue("One local render is already running.");
            return;
        }
        let settings = format!("{options:#?}");
        let request = Request {
            tool: t,
            executable,
            input: input.clone(),
            output: output.clone(),
            options,
        };
        let queued = t == Tool::Render && self.render_queue.enabled();
        let mut frame_queue = None;
        let requested_vfb = t == Tool::Render && std::mem::take(&mut self.render_vfb);
        let show_vfb = requested_vfb && !queued;
        let draft = (t == Tool::Render).then(|| job_journal::RenderDraft {
            input: input.clone(), output: output.clone(),
            frame: self.render_frame, queue: self.render_queue.clone(),
            options: self.render_options.snapshot(), includes: self.render_includes.clone(),
            profiler: self.render_profiler, detailed: self.render_detailed_timing, vfb: show_vfb,
        });
        let start = if t == Tool::Render {
            let accepted = std::mem::take(&mut self.render_trust);
            if queued {
                self.render_queue.frames().and_then(|frames| {
                    core::frame_queue::start(request, frames, accepted, self.render_queue.skip_existing)
                }).map(|(job, report)| {
                    frame_queue = Some(report);
                    job
                })
            } else {
                core::start_local_render(request, self.render_frame, accepted, show_vfb)
            }
        } else {
            core::start(request)
        };
        match start {
            Ok(job) => {
                if t == Tool::Render {
                    self.recent_scenes.remember(&input);
                }
                if self.jobs.len() >= MAX_HISTORY {
                    if let Some(i) = self.jobs.iter().rposition(|r| !r.active() && Some(r.id) != self.opened_job) {
                        self.jobs.remove(i);
                    }
                }
                self.serial += 1;
                if self.opened_job.is_none() { self.opened_job = Some(self.serial); }
                self.job_journal.dirty();
                self.jobs.insert(
                    0,
                    Record {
                        id: self.serial,
                        t,
                        extra: job_journal::Extra { start: job_journal::timestamp(), settings, draft, ..Default::default() },
                        input,
                        output,
                        at: Instant::now(),
                        elapsed: None,
                        state: State::Running,
                        logs: VecDeque::new(),
                        job: Some(job),
                        reason: None,
                        vfb_requested: show_vfb,
                        frame_queue,
                        timing: None,
                    },
                );
                self.notice = None;
                match t {
                    Tool::Render => ctx.request_repaint(),
                    Tool::Denoise => self.denoise.begin(self.serial),
                    Tool::Mesh => self.geometry.job_started(self.serial),
                    _ => self.change(ctx, Page::Jobs),
                }
            }
            Err(e) => self.issue(e),
        }
    }
    fn work_in_progress(&self) -> bool {
        self.jobs.iter().any(|j| j.job.is_some())
            || self.sequence_job.is_some()
            || self.texture_batch.busy()
            || self.gi_maps.busy()
            || self.lens_maps.busy()
            || self.glare_kernel.busy()
            || self.vrimg_probe.is_some()
            || self.viewer.loading()
            || self.denoise.preview.loading()
            || self.geometry.preview.loading()
            || self.geometry.proxy_busy()
            || self.geometry.snapshot_busy()
            || self.server.active()
    }
    fn close(&mut self, ctx: &Context) {
        if self.work_in_progress() {
            self.close_dialog = true
        } else {
            self.exiting = true;
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }
    fn studio(&mut self, ui: &mut Ui) {
        if let Some(page) = utility_library::show(ui) {
            self.change(ui.ctx(), page);
        }
    }
    fn render(&mut self, ui: &mut Ui) {
        // Use the same window gutters as the navigation instead of boxing
        // Render into a second, narrower canvas inside the workspace.
        let width = (ui.clip_rect().right() - ui.cursor().left())
            .min(ui.available_width())
            .max(1.);
        ui.set_width(width);
        self.render_workspace(ui, width);
    }

    fn render_workspace(&mut self, ui: &mut Ui, width: f32) {
        let active = self.jobs.iter().position(|j| j.t == Tool::Render && j.job.is_some());
        let latest = active.or_else(|| self.jobs.iter().position(|j| j.t == Tool::Render));
        let online = self.tools[idx(Tool::Render)].is_some();
        let checking = self.scan.is_some();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.;
            let (icon, _) = ui.allocate_exact_size(vec2(36., 36.), Sense::hover());
            ui.painter().rect_filled(icon, 9, SEL);
            top_navigation::render_icon(ui.painter(), icon.shrink(8.), ACCENT);
            label(ui, "Local render", 28., INK);
            ui.add_space(8.);
            if online || checking {
                with_glyph(ui, if online { Glyph::Check } else { Glyph::Refresh },
                    if online { "V-Ray ready" } else { "Checking V-Ray…" }, 12., SUB);
            } else if btn(ui, "Set up V-Ray", Glyph::Chain, false)
                .on_hover_text("V-Ray Standalone was not found. Choose an installation in Settings.")
                .clicked()
            {
                self.change(ui.ctx(), Page::Settings);
            }
        });
        ui.add_space(15.);
        if width >= 880. {
            workbench_split(ui, width, |app, ui| app.render_setup(ui, active),
                |app, ui| app.render_activity(ui, active, latest), self);
        } else {
            self.render_setup(ui, active);
            ui.add_space(12.);
            self.render_activity(ui, active, latest);
        }
    }

    fn render_activity(&mut self, ui: &mut Ui, active: Option<usize>, latest: Option<usize>) {
        self.render_resources(ui, active);
        ui.add_space(8.);
        self.render_live_progress(ui, active);
        self.render_transcript(ui, latest);
    }

    fn apply_render_preset(&mut self, preset: crate::presets::Preset) {
        self.render_frame = preset.frame;
        let f = &mut self.forms[idx(Tool::Render)];
        f.auto_name = preset.auto_output;
        if f.auto_name && f.out.trim().is_empty() {
            f.out = suggested(Tool::Render, &f.source);
        }
        // A preset only contains render defaults. Do not authorize a scene or
        // open an external window on the user's behalf.
        self.render_trust = false;
        self.render_vfb = false;
    }
    fn render_productivity_modal(&mut self, ctx: &Context) {
        let defaults = RenderDefaults {
            frame: self.render_frame,
            auto_output: self.forms[idx(Tool::Render)].auto_name,
        };
        let running = self
            .jobs
            .iter()
            .any(|r| r.t == Tool::Render && r.job.is_some());
        if let Some(preset) = self
            .render_productivity
            .presets_modal(ctx, defaults, !running)
        {
            self.apply_render_preset(preset);
        }
    }
    fn select_recent_scene(&mut self, path: String) {
        self.set_source(Tool::Render, path);
        self.render_trust = false;
        self.render_vfb = false;
    }

    fn recent_scene_picker(&mut self, ui: &mut Ui) {
        if self.recent_scenes.entries.is_empty() && self.recent_scenes.error.is_none() {
            return;
        }
        let summary = format!("{} saved", self.recent_scenes.entries.len());
        render_disclosure::show(ui, "standalone-recent-scenes", "Recent scenes", &summary,
            Glyph::Folder, false, |ui| {
                let mut chosen = None;
                let mut removed = None;
                for (i, path) in self.recent_scenes.entries.iter().enumerate() {
                    ui.push_id(i, |ui| {
                        let name = Path::new(path).file_name().and_then(|name| name.to_str()).unwrap_or("Scene");
                        ui.horizontal(|ui| {
                            if ui.add(Button::new("Forget").small()).on_hover_text("Remove this entry from history").clicked() {
                                removed = Some(i);
                            }
                            if ui.add(Button::new(name).truncate().frame(false)).on_hover_text(path).clicked() {
                                chosen = Some(path.clone());
                            }
                        });
                    });
                }
                if let Some(path) = chosen {
                    self.select_recent_scene(path);
                }
                if let Some(index) = removed {
                    self.recent_scenes.remove(index);
                }
                if !self.recent_scenes.entries.is_empty()
                    && ui.small_button("Clear history").on_hover_text("Remove saved paths, not scene files").clicked()
                {
                    self.recent_scenes.clear();
                }
                if let Some(error) = &self.recent_scenes.error {
                    ui.add(Label::new(RichText::new(error).color(WARN).size(11.5)).wrap());
                }
            });
    }

    fn render_setup(&mut self, ui: &mut Ui, active: Option<usize>) {
        let ctx = ui.ctx().clone();
        let i = idx(Tool::Render);
        let compact = ctx.screen_rect().height() < 620.;
        frame(SIDE, if compact { 11 } else { 15 }).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = if compact { 4. } else { 6. };
            ui.set_min_width(ui.available_width());
            with_glyph(ui, Glyph::Folder, "Scene & output", 17., INK);
            ui.add_space(if compact { 3. } else { 7. });
            ui.add_enabled_ui(active.is_none(), |ui| {
                let f = &mut self.forms[i];
                let prev = f.source.clone();
                let source = render_path_field(ui, "render-scene", &mut f.source,
                    ("Scene file", Glyph::Source), "Choose a .vrscene file", ("Browse", Glyph::Folder), compact);
                if prev != f.source {
                    self.render_options.clear_camera();
                    self.render_options.clear_asset_remap();
                    self.render_includes = Default::default();
                    self.render_source_generation = self.render_source_generation.wrapping_add(1);
                    self.render_trust = false;
                    if f.auto_name {
                        f.out = suggested(Tool::Render, &f.source);
                    }
                }
                let prev = f.out.clone();
                ui.add_space(if compact { 2. } else { 7. });
                let output_title = if self.render_queue.enabled() { "Sequence filename" } else { "Output file" };
                let output = render_path_field(ui, "output", &mut f.out,
                    (output_title, Glyph::Result), "Choose an .exr destination", ("Save as", Glyph::Save), compact);
                if prev != f.out { f.auto_name = false; }
                if render_controls::check(ui, &mut f.auto_name, "Name output after the scene").changed() && f.auto_name {
                    f.out = suggested(Tool::Render, &f.source);
                }
                if source { self.pick(&ctx, Pick::Source(Tool::Render)); }
                if output { self.pick(&ctx, Pick::Output(Tool::Render)); }
                ui.add_space(if compact { 3. } else { 7. });
                ui.separator();
                ui.add_space(if compact { 1. } else { 4. });
                ui.horizontal_wrapped(|ui| {
                    with_glyph(ui, Glyph::FrameRange, "Frames", 13., INK);
                    if drawn_button(ui, "Render presets", false, |ui, rect, color| {
                        art::glyph(ui, Glyph::Tune, rect, color);
                    }).on_hover_text("Save or apply frame and output naming defaults").clicked() {
                        self.render_productivity.open_presets();
                    }
                });
                self.render_queue.show(ui, &mut self.render_frame, Path::new(self.forms[i].out.trim()));
                ui.add_space(7.);
                render_controls::check(ui, &mut self.render_trust, "I trust this scene and its referenced files.")
                    .on_hover_text(core::LOCAL_RENDER_NOTICE);
                ui.add(Label::new(RichText::new("Scenes can read referenced files and write additional outputs.").size(11.5).color(QUIET)).wrap());
            });
            if !dock_render(&ctx) {
                ui.add_space(5.);
                ui.separator();
                ui.add_space(3.);
                let hint = if active.is_none() {
                    self.render_waiting_reason().unwrap_or("Ready to render")
                } else { "Render in progress" };
                self.render_action_row(ui, active, hint);
            }
        });
        if let Some((s, true)) = &self.notice {
            ui.add(Label::new(RichText::new(s).color(WARN).size(12.5)).wrap());
        }
        ui.add_space(10.);
        self.render_additional_settings(ui, active);
    }

    fn render_additional_settings(&mut self, ui: &mut Ui, active: Option<usize>) {
        let ctx = ui.ctx().clone();
        let mut vfb = active.map(|i| self.jobs[i].vfb_requested).unwrap_or(self.render_vfb);
        ui.add_enabled_ui(active.is_none(), |ui| {
            self.recent_scene_picker(ui);
            let prior_remap = self.render_trust.then(|| self.render_options.asset_remap());
            self.render_options.show(ui);
            match include_folders::controls(ui, self.render_includes.folders(), self.core_picker_busy()) {
                include_folders::Action::None => {},
                include_folders::Action::Add => self.pick(&ctx, Pick::RenderIncludeFolder(self.render_source_generation)),
                include_folders::Action::Remove(index) => {
                    if self.render_includes.remove(index) { self.render_trust = false; }
                }
            }
            if prior_remap.is_some_and(|remap| remap != self.render_options.asset_remap()) {
                self.render_trust = false;
            }
            if let Some(row) = self.render_options.take_asset_folder_request() {
                self.pick(&ctx, Pick::AssetDestination(self.render_source_generation, row));
            }
            let single = !self.render_queue.enabled();
            let cpu = self.render_options.overrides().engine == core::RenderEngine::Cpu;
            let diagnostic_summary = if self.render_profiler != core::RenderProfiler::Off || self.render_detailed_timing || vfb {
                "Custom settings"
            } else {
                "Profiler, timing, frame buffer"
            };
            render_disclosure::show(ui, "render-extras", "Diagnostics & preview", diagnostic_summary,
                Glyph::Pulse, false, |ui| {
                    render_profiler::show(ui, &mut self.render_profiler, single, cpu);
                    render_timing::controls(ui, &mut self.render_detailed_timing, single && cpu);
                    if single {
                        render_controls::check(ui, &mut vfb, "Open V-Ray Frame Buffer")
                            .on_hover_text("Opens a separate V-Ray window for this render only. The transcript and saved output are still available in RayKit.");
                    }
                });
            if !single { vfb = false; }
        });
        if active.is_none() { self.render_vfb = vfb; }
    }

    fn render_waiting_reason(&self) -> Option<&'static str> {
        let i = idx(Tool::Render);
        let f = &self.forms[i];
        let has_ext = |path: &str, ext: &str| Path::new(path.trim()).extension()
            .is_some_and(|value| value.eq_ignore_ascii_case(ext));
        if self.scan.is_some() && self.tools[i].is_none() { Some("Checking V-Ray…") }
        else if self.tools[i].is_none() { Some("Set up V-Ray to render.") }
        else if !has_ext(&f.source, "vrscene") { Some("Choose a scene to render.") }
        else if !has_ext(&f.out, "exr") { Some("Choose where to save the EXR.") }
        else if !self.render_trust { Some("Confirm that you trust this scene.") }
        else if self.render_options.validate().is_err() { Some("Review Render overrides.") }
        else if self.render_profiler != core::RenderProfiler::Off
            && (self.render_queue.enabled() || self.render_options.overrides().engine != core::RenderEngine::Cpu)
        { Some("The profiler needs a single CPU frame.") }
        else if self.render_queue.enabled() && self.render_queue.frames().is_err() { Some("Check the selected frames.") }
        else if self.picker.is_some() { Some("Finish choosing a file or folder.") }
        else { None }
    }

    fn render_action(&mut self, ui: &mut Ui, active: Option<usize>) {
        let ctx = ui.ctx().clone();
        if let Some(index) = active {
            let rec = &mut self.jobs[index];
            let stopping = rec.state == State::Stopping;
            if render_controls::action(
                    ui,
                    if stopping {
                        "Stopping…"
                    } else if rec.frame_queue.is_some() {
                        "Stop queue"
                    } else {
                        "Stop render"
                    },
                    if stopping { render_controls::ActionState::Stopping } else { render_controls::ActionState::Running },
                ).clicked()
                && let Some(job) = &rec.job
            {
                job.cancel.store(true, Ordering::Release);
                rec.state = State::Stopping;
            }
        } else {
            let waiting = self.render_waiting_reason();
            let caption = if self.render_queue.enabled() { "Start frame queue" } else { "Render frame" };
            let state = if waiting.is_some() {
                render_controls::ActionState::Unavailable
            } else if self.render_queue.enabled() {
                render_controls::ActionState::ReadyQueue
            } else {
                render_controls::ActionState::ReadyFrame
            };
            if render_controls::action(ui, caption, state)
                .on_disabled_hover_text(waiting.unwrap_or(""))
                .clicked()
            {
                self.submit(&ctx, Tool::Render);
            }
        }
    }

    fn render_action_row(&mut self, ui: &mut Ui, active: Option<usize>, hint: &str) {
        let width = ui.available_width();
        let action_width = (width * 0.5).clamp(1., render_controls::ACTION_WIDTH);
        ui.horizontal(|ui| {
            let status_width = (width - action_width - ui.spacing().item_spacing.x).max(1.);
            ui.allocate_ui_with_layout(vec2(status_width, render_controls::ACTION_HEIGHT),
                Layout::left_to_right(Align::Center), |ui| {
                    ui.set_width(status_width);
                    ui.add(Label::new(
                        RichText::new(hint).size(13.).color(if active.is_some() { ACCENT } else { SUB })
                    ).truncate()).on_hover_text(hint);
                });
            ui.allocate_ui_with_layout(vec2(action_width, render_controls::ACTION_HEIGHT),
                Layout::left_to_right(Align::Center), |ui| self.render_action(ui, active));
        });
    }

    fn render_dock(&mut self, ui: &mut Ui) {
        let active = self
            .jobs
            .iter()
            .position(|r| r.t == Tool::Render && r.job.is_some());
        let subtitle = active
            .map(|i| {
                let r = &self.jobs[i];
                let progress = r.job.as_ref().and_then(|job| job.progress.try_lock().ok().and_then(|s| *s));
                if r.state == State::Stopping {
                    "Stopping render".into()
                } else if let Some(p) = progress {
                    match (p.phase, p.percent) {
                        (_, Some(pct)) => format!("Frame {} · {pct:.1}%", p.frame),
                        (crate::render_progress::Phase::Preparing, _) => format!("Preparing frame {}", p.frame),
                        (crate::render_progress::Phase::Rendering, _) => format!("Rendering frame {}", p.frame),
                        (crate::render_progress::Phase::Saving, _) => format!("Saving frame {}", p.frame),
                    }
                } else {
                    format!("{} · {}", r.state.caption(), human_duration(r.at.elapsed()))
                }
            })
            .unwrap_or_else(|| self.render_waiting_reason().unwrap_or("Ready to render").into());
        self.render_action_row(ui, active, &subtitle);
    }

    fn open_render_in_denoise(&mut self, ctx: &Context, path: PathBuf) {
        if self.jobs.iter().any(|r| r.t == Tool::Denoise && r.job.is_some()) {
            self.issue("Wait for the current denoise job before changing its input.");
            return;
        }
        let Some(source) = path.to_str().filter(|_| path.is_file()) else {
            self.issue("This rendered file is no longer available.");
            return;
        };
        self.forms[idx(Tool::Denoise)].auto_name = true;
        self.set_source(Tool::Denoise, source.to_owned());
        self.change(ctx, Page::Flow(Tool::Denoise));
    }

    fn render_transcript(&mut self, ui: &mut Ui, recent: Option<usize>) {
        let mut open = None;
        let mut denoise = None;
        let denoise_idle = !self.jobs.iter().any(|r| r.t == Tool::Denoise && r.job.is_some());
        frame(Color32::from_rgb(24,29,37),17).show(ui,|ui|{
            ui.set_min_width(ui.available_width());
            with_glyph(ui,Glyph::Log,"Render activity",17.,INK);
            if let Some(rec)=recent.map(|i| &self.jobs[i]) {
                let color=match rec.state {State::Done=>SUCCESS,State::Failed=>WARN,State::Running=>ACCENT,_=>SUB};
                ui.horizontal_wrapped(|ui| {
                    label(ui,rec.state.caption(),13.,color);
                    label(ui,&human_duration(rec.elapsed.unwrap_or_else(||rec.at.elapsed())),12.,QUIET);
                    if rec.vfb_requested {label(ui,"VFB requested",11.,QUIET);}
                    if rec.frame_queue.is_some() {label(ui,"Frame queue",11.,QUIET);}
                });
                let scene=rec.input.file_name().unwrap_or_default().to_string_lossy();
                let _=ui.add(Label::new(RichText::new(scene).size(15.).color(INK)).truncate())
                    .on_hover_text(rec.input.display().to_string());
                let path=rec.output.display().to_string();
                ui.add(Label::new(RichText::new(&path).size(12.).color(QUIET)).truncate()).on_hover_text(&path);
                if let Some(reason)=&rec.reason {ui.add(Label::new(RichText::new(reason).color(color).size(12.)).wrap());}
                ui.add_space(4.);
                if let Some(report) = &rec.frame_queue {
                    match render_queue::show_report(ui, report, denoise_idle) {
                        Some(render_queue::FrameAction::View(path)) => open = Some(path),
                        Some(render_queue::FrameAction::Denoise(path)) => denoise = Some(path),
                        None => (),
                    }
                } else if rec.state == State::Done {
                    ui.add_enabled_ui(denoise_idle, |ui| {
                        if btn(ui, "Open in Denoise", Glyph::Tune, false)
                            .on_hover_text("Open this saved EXR in Denoise without starting a job.")
                            .clicked()
                        { denoise = Some(rec.output.clone()); }
                    });
                }
                if let Some(report) = &rec.timing {
                    ui.push_id(rec.id, |ui| render_timing::show(ui, report));
                }
                if self.render_productivity.transcript(ui,rec.id,&rec.logs,self.core_picker_busy() || self.gi_maps.picking() || self.texture_batch.picking() || self.server.is_exporting(),rec.state==State::Done && rec.frame_queue.is_none()){
                    open=Some(rec.output.clone());
                }
            } else {
                self.render_productivity.set_job(None);
                ui.add_space(6.);
                label(ui, "No render yet", 15., SUB);
                ui.add(Label::new(RichText::new("Progress, messages and the saved image are available here after you start.").size(12.).color(QUIET)).wrap());
            }
        });
        if let Some(path) = denoise {
            self.open_render_in_denoise(ui.ctx(), path);
        } else if let Some(path) = open {
            self.load_viewer(ui.ctx(), Slot::Source, path);
        }
    }
    fn render_live_progress(&self, ui: &mut Ui, active: Option<usize>) {
        let Some(rec) = active.map(|i| &self.jobs[i]) else { return; };
        let state = rec.job.as_ref().and_then(|job| job.progress.try_lock().ok().and_then(|s| *s));
        let stopping = rec.state == State::Stopping;
        frame(Color32::from_rgb(24, 29, 37), 12).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                let heading = if stopping {
                    "Stopping render"
                } else {
                    state.map_or("Preparing render", |s| s.phase.label())
                };
                with_glyph(ui, Glyph::Pulse, heading, 15.5, INK);
                if !stopping && let Some(p) = state {
                    label(ui, &format!("Frame {}", p.frame), 12., QUIET);
                }
            });
            if !stopping && let Some(p) = state {
                if let Some(percent) = p.percent {
                    ui.add(egui::ProgressBar::new(percent / 100.).desired_height(5.).fill(ACCENT));
                }
                ui.horizontal_wrapped(|ui| {
                    if let Some(percent) = p.percent { label(ui, &format!("{percent:.1}%"), 12., ACCENT); }
                    let duration = |d: Duration| if !d.is_zero() && d.as_secs() == 0 { "<1s".into() } else { human_duration(d) };
                    if let Some(elapsed) = p.elapsed { label(ui, &format!("Elapsed {}", duration(elapsed)), 12., SUB); }
                    if let Some(eta) = p.eta { label(ui, &format!("ETA {}", duration(eta)), 12., SUB); }
                });
            }
        });
        ui.add_space(8.);
    }

    fn render_resources(&mut self, ui: &mut Ui, active: Option<usize>) {
        resource_panel(ui, "render-resource-monitor", "Resource monitor", &self.resources,
            active.is_some(), "Starts sampling with a local render.");
    }
    fn vrimg_inspect_button(&mut self, ui: &mut Ui, i: usize) {
        let source = self.forms[i].source.trim().to_owned();
        if self.vrimg_pass.as_ref().is_some_and(|(key, _)| key != &source) {
            self.vrimg_pass = None;
        }
        let executable = self.tools[idx(Tool::Vrimg)].clone();
        let ready = executable.is_some() && Path::new(&source).extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("vrimg"));
        ui.horizontal_wrapped(|ui| {
            if let Some((_, probe)) = &self.vrimg_probe {
                label(ui, "Reading VRIMG metadata…", 12., SUB);
                if btn(ui, "Cancel", Glyph::Stop, false).clicked() {
                    probe.cancel.store(true, Ordering::Release);
                }
            } else {
                ui.add_enabled_ui(ready, |ui| {
                    if btn(ui, "Inspect channels", Glyph::Inspect, false)
                        .on_hover_text("Read resolution and render channels. This does not convert the source.")
                        .clicked()
                        && let Some(executable) = executable
                    {
                        self.vrimg_metadata = None;
                        self.vrimg_pass = None;
                        match core::vrimg_info::start(executable, PathBuf::from(&source)) {
                            Ok(probe) => self.vrimg_probe = Some((source.clone(), probe)),
                            Err(error) => self.vrimg_metadata = Some((source.clone(), Err(error))),
                        }
                    }
                });
            }
        });
    }
    fn vrimg_channel_report(&mut self, ui: &mut Ui, i: usize) {
        let source = self.forms[i].source.trim().to_owned();
        if let Some((key, report)) = &self.vrimg_metadata && *key == source {
            frame(SIDE, 16).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                with_glyph(ui, Glyph::Compare, "Channel inspection", 17., INK);
                ui.add_space(5.);
                match report {
                    Err(error) => { ui.add(Label::new(RichText::new(error).color(WARN).size(12.)).wrap()); }
                    Ok(details) => {
                        ui.horizontal_wrapped(|ui| {
                            if let Some([width, height]) = details.dimensions {
                                label(ui, &format!("{width} × {height} px"), 13., INK);
                            }
                            if let Some(count) = details.total_channels {
                                label(ui, &format!("{count} channels"), 12., SUB);
                            }
                        });
                        if segment(ui, "All channels", self.vrimg_pass.is_none()) {
                            self.vrimg_pass = None;
                        }
                        ScrollArea::vertical().id_salt("vrimg-inspection-results").max_height(145.).show(ui, |ui| {
                            for channel in &details.channels {
                                let pass = crate::vrimg_export::PassName::new(&channel.name);
                                let selected = self.vrimg_pass.as_ref().is_some_and(|(_, from)| Some(from) == pass.as_ref());
                                ui.horizontal_wrapped(|ui| {
                                    ui.add_enabled_ui(pass.is_some(), |ui| {
                                        if segment(ui, &channel.name, selected) && let Some(pass) = pass {
                                            self.vrimg_pass = Some((source.clone(), pass));
                                        }
                                    });
                                    label(ui, &channel.kind, 11.5, QUIET);
                                });
                            }
                        });
                        if self.vrimg_pass.is_some() {
                            ui.add(Label::new(RichText::new("One channel is exported as the RGB image.").size(11.5).color(SUB)).wrap());
                        }
                        if details.total_channels.is_some_and(|count| count > details.channels.len()) {
                            label(ui, "Some channels were not shown by the metadata reader.", 11.5, QUIET);
                        }
                    }
                }
            });
        }
    }

    fn utility_workbench_title(&mut self, ui: &mut Ui, icon_key: &str, title: &str) {
        ui.horizontal_wrapped(|ui| {
            let back = drawn_button(ui, "", false, |ui, rect, color| {
                let c = rect.center();
                let p = ui.painter();
                p.line_segment([c + vec2(-5., 0.), c + vec2(5., 0.)], Stroke::new(1.4, color));
                p.add(Shape::line(vec![c + vec2(-1., -4.), c + vec2(-5., 0.), c + vec2(-1., 4.)], Stroke::new(1.4, color)));
            }).on_hover_text("Back to Utilities");
            back.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, "Back"));
            if back.clicked() {
                // Finish this workspace before capturing the return flight.
                self.requested_page = Some(Page::Studio);
            }
            let (icon, _) = ui.allocate_exact_size(vec2(36., 36.), Sense::hover());
            ui.painter().rect_filled(icon, 9, SEL);
            utility_library::utility_icon(ui.painter(), icon_key, icon.shrink(5.));
            label(ui, title, 28., INK);
        });
        ui.add_space(if ui.ctx().screen_rect().height() < 620. { 8. } else { 15. });
    }

    fn denoise_mode_picker(&mut self, ui: &mut Ui) {
        frame(SIDE, 14).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            self.denoise_engine_picker(ui);
            with_glyph(ui, Glyph::FrameRange, "Processing mode", 14., INK);
            use render_controls::Choice;
            let choices = [
                Choice { icon: Some(Glyph::Frame), ..Choice::new(false, "Single frame") },
                Choice { icon: Some(Glyph::FrameRange), ..Choice::new(true, "EXR sequence") },
            ];
            if let Some(mode) = render_controls::choices(ui, "denoise-mode", self.sequence_mode, &choices, None)
                && mode != self.sequence_mode
            {
                if mode {
                    self.denoise_sequence.viewer().copy_view_preferences(&self.denoise.preview);
                } else {
                    self.denoise.preview.copy_view_preferences(self.denoise_sequence.viewer());
                }
                self.sequence_mode = mode;
            }
            if self.sequence_job.is_some() && !self.sequence_mode {
                with_glyph(ui, Glyph::Pulse, "EXR sequence running", 12., ACCENT);
            }
        });
    }

    fn denoise_common_options(&self, sequence: bool) -> Options {
        let f = &self.forms[idx(Tool::Denoise)];
        let engine = self.denoise.engine;
        let classic = engine == DenoiserEngine::Vray;
        Options {
            denoiser_engine: engine,
            denoise_elements: match self.denoise.element_mode {
                denoise::ElementMode::Default => core::DenoiseElements::Default,
                denoise::ElementMode::All => core::DenoiseElements::All,
                denoise::ElementMode::Choose => core::DenoiseElements::Named(self.denoise.elements.clone()),
            },
            preset: (classic && f.preset != "custom").then(|| f.preset.clone()),
            vray_custom: (classic && f.preset == "custom").then_some(core::VrayCustom {
                strength: self.denoise.strength, radius: self.denoise.radius,
            }),
            intel_prefilter: engine == DenoiserEngine::Intel && self.denoise.intel_prefilter,
            nvidia_upscale_2x: !sequence && engine == DenoiserEngine::Nvidia && self.denoise.nvidia_upscale_2x,
            vrimg_upscale_verifier: (!sequence).then(|| self.tools[idx(Tool::Vrimg)].clone()).flatten(),
            no_gpu: classic && f.cpu,
            ..Default::default()
        }
    }

    fn denoise_sequence_panel(&mut self, ui: &mut Ui) {
        use denoise_sequence::Action;
        let busy = self.sequence_job.is_some();
        let single_busy = self.jobs.iter().any(|record| record.t == Tool::Denoise && record.job.is_some());
        let executable = self.tools[idx(Tool::Denoise)].clone();
        use crate::installation_check::ToolCheck;
        let engine = self.denoise.engine;
        self.denoise_sequence.engine = engine;
        let report = self.installation_probe_report.as_ref();
        let temporal_blocked = engine == DenoiserEngine::Nvidia && self.denoise_sequence.nvidia_temporal
            && report.is_some_and(|report| matches!(report.denoiser, ToolCheck::Denoiser { temporal: false, .. }));
        let gate = self.denoise_gate(engine, false, self.denoise.intel_prefilter)
            .or_else(|| crate::installation_check::denoise_hidden_preview_gate(report))
            .or(temporal_blocked.then_some("This installation does not list NVIDIA Temporal. Turn off temporal or choose another installation."))
            .or((self.denoise.element_mode != denoise::ElementMode::Default
                && !crate::installation_check::denoise_render_elements_ready(report))
                .then_some("Run Installation check for render element selection, or use V-Ray defaults."))
            .or((self.denoise.element_mode == denoise::ElementMode::Choose && self.denoise.elements.is_empty())
                .then_some("Select at least one color element, or choose all color elements."));
        self.denoise_sequence.dialog_busy = self.core_picker_busy()
            || self.render_productivity.is_exporting() || self.server.is_exporting()
            || self.texture_batch.picking() || self.gi_maps.picking();
        self.denoise_sequence.blocked_reason = gate.or(single_busy.then_some(
            "Finish the current single-frame denoise before running a sequence."
        ));
        match self.denoise_sequence.show_settings(ui, executable.is_some(), busy) {
            Action::PickInput => self.pick(ui.ctx(), Pick::SequenceInput),
            Action::PickDestination => self.pick(ui.ctx(), Pick::SequenceParent),
            Action::Run if !busy && !single_busy && gate.is_none() => {
                let Some(executable) = executable else { return };
                let options = self.denoise_common_options(true);
                let form = &mut self.denoise_sequence;
                let Ok(count) = u16::try_from(form.count) else { return };
                let ctx = ui.ctx().clone();
                form.log.clear();
                form.progress = None;
                let request = core::denoise_sequence::Request {
                    executable,
                    first: PathBuf::from(form.input.trim()),
                    parent: PathBuf::from(form.destination.trim()),
                    count,
                    blend: form.blend_neighbors,
                    outside_context: form.outside_context,
                    nvidia_temporal: engine == DenoiserEngine::Nvidia && form.nvidia_temporal,
                    options,
                };
                match core::denoise_sequence::start(request, move || ctx.request_repaint()) {
                    Ok(job) => {
                        self.sequence_job = Some(job);
                        self.sequence_marker = Some(Instant::now());
                        form.status = Some(("Preparing sequence…".into(), false));
                    }
                    Err(err) => form.status = Some((err, true)),
                }
            }
            Action::Cancel => {
                if let Some(job) = &self.sequence_job {
                    job.cancel();
                    self.denoise_sequence.status = Some(("Stopping sequence…".into(), false));
                }
            }
            _ => {}
        }
    }

    fn tick_denoise_sequence(&mut self) {
        for _ in 0..64 {
            let Some(job) = &self.sequence_job else { break };
            match job.poll() {
                Ok(Event::Log(line)) => {
                    let log = &mut self.denoise_sequence.log;
                    if log.len() >= 120 { log.pop_front(); }
                    log.push_back(line);
                }
                Ok(Event::Done(result)) => {
                    let form = &mut self.denoise_sequence;
                    form.status = Some(match result {
                        Ok(folder) => {
                            form.progress = Some((form.count, form.count));
                            (format!("Saved {} frames in {}", form.count, folder.display()), false)
                        }
                        Err(err) => (err, true),
                    });
                    self.sequence_job = None;
                    break;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.denoise_sequence.status = Some(("The sequence worker ended without a result.".into(), true));
                    self.sequence_job = None;
                    break;
                }
                Err(mpsc::TryRecvError::Empty) => break,
            }
        }
    }

    fn flow(&mut self, ui: &mut Ui, t: Tool) {
        match t {
            Tool::Deep => self.deep_exr(ui),
            Tool::Denoise => {
                self.utility_workbench_title(ui, "denoise", "Denoise");
                if self.page == Page::Flow(Tool::Denoise) { self.denoise_workbench(ui); }
            }
            Tool::Vrimg => self.vrimg_workbench(ui),
            Tool::Render => self.render(ui),
            Tool::Mesh => self.geometry_workbench(ui),
            Tool::Tiled => self.tiled_workbench(ui),
        }
    }

    fn detached_viewer_window(&mut self, ctx: &Context) {
        if !self.viewer_detached || self.exiting {
            return;
        }

        let mut dock = false;
        ctx.show_viewport_immediate(
            ViewportId::from_hash_of("raykit-main-viewer"),
            ViewportBuilder::default()
                .with_title("RayKit · Viewer")
                .with_inner_size([970., 680.])
                .with_min_inner_size([400., 350.])
                .with_clamp_size_to_monitor_size(true)
                .with_resizable(true)
                .with_transparent(true)
                .with_decorations(false),
            |ctx, class| {
                let native = class != ViewportClass::Embedded;
                // OS close dismisses only the child. Do not cancel shared image
                // loading, switch workspaces, or rebuild the viewer.
                dock |= native && ctx.input(|i| i.viewport().close_requested());
                dock |= viewer_window::contents(ctx, &mut self.viewer, &mut self.viewer_sequence, native);
            },
        );
        if dock {
            self.viewer_detached = false;
            ctx.request_repaint();
        }
    }
    fn titlebar(&mut self, ui: &mut Ui, r: Rect) {
        let logo = Rect::from_center_size(pos2(r.left() + 26., r.center().y), Vec2::splat(28.));
        art::icon(ui, "brand", logo);
        ui.painter().text(
            pos2(r.left() + 48., r.center().y),
            Align2::LEFT_CENTER,
            "RayKit",
            FontId::proportional(19.),
            INK,
        );
        ui.painter().text(
            pos2(r.left() + 116., r.center().y + 1.),
            Align2::LEFT_CENTER,
            "/   V-Ray workspace",
            FontId::proportional(12.5),
            QUIET,
        );
        let ctx = ui.ctx().clone();
        let max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        if !self.native_hit_test {
            let drag_rect = Rect::from_min_max(
                r.left_top() + vec2(6., 4.),
                r.right_bottom() - vec2(136., 0.),
            );
            let drag = ui.interact(drag_rect, Id::new("title drag"), Sense::click_and_drag());
            if drag.double_clicked() {
                ctx.send_viewport_cmd(ViewportCommand::Maximized(!max));
            } else if drag.drag_started() {
                ctx.send_viewport_cmd(ViewportCommand::StartDrag);
            }
        }
        for (i, (k, tip)) in [
            ("close", "Close RayKit"),
            (
                "max",
                if max {
                    "Restore window"
                } else {
                    "Maximize window"
                },
            ),
            ("min", "Minimize window"),
        ]
        .iter()
        .enumerate()
        {
            let q = Rect::from_center_size(
                pos2(r.right() - 25. - i as f32 * 39., r.center().y),
                vec2(35., 29.),
            );
            let v = ui.interact(q, Id::new(("chrome", k)), Sense::click());
            let hover = motion::blend(&ctx, v.id, v.hovered(), 0.12);
            if hover > 0. {
                ui.painter().rect_filled(
                    q,
                    7,
                    mix(
                        BG,
                        if *k == "close" {
                            Color32::from_rgb(110, 57, 64)
                        } else {
                            SEL
                        },
                        hover,
                    ),
                );
            }
            glyph(
                ui,
                Rect::from_center_size(q.center(), Vec2::splat(17.)),
                k,
                INK,
            );
            if v.on_hover_text(*tip).clicked() {
                match *k {
                    "min" => ctx.send_viewport_cmd(ViewportCommand::Minimized(true)),
                    "max" => ctx.send_viewport_cmd(ViewportCommand::Maximized(!max)),
                    _ => self.close(&ctx),
                }
            }
        }
    }
}
fn segment(ui: &mut Ui, text: &str, on: bool) -> bool {
    let amount = motion::blend(ui.ctx(), ui.id().with(("channel-selection", text)), on, 0.14);
    let r = ui.add(
        Button::new(
            RichText::new(text)
                .color(if on { ACCENT } else { SUB })
                .size(12.5),
        )
        .selected(on)
        .fill(mix(INSET, SEL, amount))
        .stroke(Stroke::NONE)
        .corner_radius(7)
        .min_size(vec2(35., 29.)),
    );
    r.on_hover_cursor(CursorIcon::PointingHand).clicked()
}
fn render_path_field(
    ui: &mut Ui,
    id: &str,
    value: &mut String,
    title: (&str, Glyph),
    hint: &str,
    action: (&str, Glyph),
    compact: bool,
) -> bool {
    let inline = ui.available_width() >= if compact { 440. } else { 550. };
    if !inline {
        with_glyph(ui, title.1, title.0, 13., INK);
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.;
        if inline {
            // Reserve space for the longest caption ("Sequence filename") so
            // the text field starts in the same column in all frame modes.
            const CAPTION_WIDTH: f32 = 140.;
            ui.allocate_ui_with_layout(vec2(CAPTION_WIDTH, 31.), Layout::left_to_right(Align::Center), |ui| {
                ui.set_width(CAPTION_WIDTH);
                with_glyph(ui, title.1, title.0, 12.5, INK);
            });
        }
        let action_width = 106.;
        let field_width = (ui.available_width() - action_width - 8. - 16.).max(1.);
        input_fields::text_field(ui, TextEdit::singleline(value)
            .id_salt(id)
            .hint_text(hint)
            .desired_width(field_width));
        drawn_button_width(ui, action.0, false, action_width,
            |ui, rect, color| art::glyph(ui, action.1, rect, color)).clicked()
    }).inner
}
fn path_field(
    ui: &mut Ui,
    id: &str,
    value: &mut String,
    hint: &str,
    button: &str,
    browse: &mut bool,
) {
    path_field_with_button(ui, id, value, hint, button, browse, 0.);
}
fn path_field_with_button(
    ui: &mut Ui,
    id: &str,
    value: &mut String,
    hint: &str,
    button: &str,
    browse: &mut bool,
    min_button_width: f32,
) {
    ui.horizontal(|ui| {
        let icon = if id == "output" {
            Glyph::Save
        } else {
            Glyph::Folder
        };
        let button_text = ui.fonts(|f| {
            f.layout_no_wrap(button.to_owned(), FontId::proportional(13.), INK)
                .size()
                .x
        });
        let button_width = (button_text + ui.spacing().button_padding.x * 2. + 21.).max(min_button_width);
        let width =
            (ui.available_width() - button_width - ui.spacing().item_spacing.x - 17.).max(1.);
        let edit = TextEdit::singleline(value)
            .id_salt(id)
            .hint_text(hint)
            .desired_width(width);
        input_fields::text_field(ui, edit);
        *browse = drawn_button_width(ui, button, false, min_button_width,
            |ui, rect, ink| art::glyph(ui, icon, rect, ink)).clicked();
    });
}
fn resize_handles(ui: &mut Ui, r: Rect) {
    if ui.ctx().input(|i| i.viewport().maximized.unwrap_or(false)) {
        return;
    }
    let z = 6.;
    let c = 13.;
    let corner = |v: Pos2| Rect::from_center_size(v, Vec2::splat(c * 2.)).intersect(r);
    let region = [
        (
            Rect::from_min_max(r.min + vec2(c, 0.), r.right_top() + vec2(-c, z)),
            ResizeDirection::North,
            CursorIcon::ResizeVertical,
        ),
        (
            Rect::from_min_max(r.left_bottom() + vec2(c, -z), r.max - vec2(c, 0.)),
            ResizeDirection::South,
            CursorIcon::ResizeVertical,
        ),
        (
            Rect::from_min_max(r.min + vec2(0., c), r.left_bottom() + vec2(z, -c)),
            ResizeDirection::West,
            CursorIcon::ResizeHorizontal,
        ),
        (
            Rect::from_min_max(r.right_top() + vec2(-z, c), r.max - vec2(0., c)),
            ResizeDirection::East,
            CursorIcon::ResizeHorizontal,
        ),
        (
            corner(r.min),
            ResizeDirection::NorthWest,
            CursorIcon::ResizeNwSe,
        ),
        (
            corner(r.max),
            ResizeDirection::SouthEast,
            CursorIcon::ResizeNwSe,
        ),
        (
            corner(r.right_top()),
            ResizeDirection::NorthEast,
            CursorIcon::ResizeNeSw,
        ),
        (
            corner(r.left_bottom()),
            ResizeDirection::SouthWest,
            CursorIcon::ResizeNeSw,
        ),
    ];
    for (i, (rect, d, cur)) in region.into_iter().enumerate() {
        let q = ui
            .interact(rect, Id::new(("resize", i)), Sense::drag())
            .on_hover_cursor(cur);
        if q.drag_started() {
            ui.ctx().send_viewport_cmd(ViewportCommand::BeginResize(d));
        }
    }
}
fn window_shell_surface(client: Rect, acrylic: bool, maximized: bool) -> (Rect, u8) {
    if acrylic {
        // Desktop Acrylic and the tint share the HWND's bounds. DWM alone
        // clips their corners, including on a per-monitor DPI change.
        (client, 0)
    } else {
        (client.shrink(1.), if maximized { 0 } else { 13 })
    }
}

impl App {
    fn draw(&mut self, ctx: &Context) {
        motion::sync_preferences(ctx);
        self.tick(ctx);
        if ctx.input(|i| i.viewport().close_requested()) && self.work_in_progress() {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.close_dialog = true;
        }
        CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                let client = ui.max_rect();
                // Keep content placement and resize targets independent of the tint.
                let r = client.shrink(1.);
                let top = r.top() + 49.;
                let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                #[cfg(windows)]
                let acrylic = self.acrylic;
                #[cfg(not(windows))]
                let acrylic = false;
                let (shell, radius) = window_shell_surface(client, acrylic, maximized);
                // Tint only the shell. Images, foreground controls and text stay opaque.
                #[cfg(windows)]
                let graphite = crate::window_material::graphite(BG, acrylic);
                #[cfg(not(windows))]
                let graphite = BG;
                ui.painter().rect_filled(shell, radius, graphite);
                self.titlebar(ui, Rect::from_min_max(r.min, pos2(r.right(), top)));
                let pad = if r.width() < 850. { 20. } else { 30. };
                let tr =
                    Rect::from_min_max(pos2(r.left() + 8., top), pos2(r.right() - 8., top + 47.));
                ui.painter().rect_filled(tr, 8, SIDE);
                let mut nav = ui.new_child(
                    UiBuilder::new()
                        .id_salt("topbar")
                        .max_rect(tr.shrink2(vec2(pad - 8., 8.)))
                        .layout(Layout::left_to_right(Align::Center)),
                );
                let shown = self.page;
                let requested = top_navigation::show(self, &mut nav);
                let docked = matches!(self.page, Page::Flow(Tool::Render) | Page::Server)
                    && dock_render(ctx);
                let bounds = Rect::from_min_max(pos2(tr.left(), tr.bottom() + 4.), pos2(tr.right(), r.bottom() - 6.));
                let mut surface = ui.new_child(UiBuilder::new().id_salt("workspace-surface").max_rect(bounds));
                surface.set_clip_rect(bounds);
                let workspace_motion = motion::workspace(&mut surface, bounds, shown);
                let workspace_start = motion::paint_start(&surface);
                if docked {
                    let dock = Rect::from_min_max(
                        pos2(r.left() + 8., r.bottom() - 53.),
                        pos2(r.right() - 8., r.bottom() - 7.),
                    );
                    surface.painter().rect_filled(dock, 8, SIDE);
                    let mut foot = surface.new_child(
                        UiBuilder::new()
                            .id_salt("render-footer")
                            .max_rect(dock.shrink2(vec2(pad - 8., 5.)))
                            .layout(Layout::top_down(Align::Min)),
                    );
                    if self.page == Page::Server {
                        self.server
                            .dock(&mut foot, self.tools[idx(Tool::Render)].as_deref());
                    } else {
                        self.render_dock(&mut foot);
                    }
                }
                let cr = Rect::from_min_max(
                    pos2(r.left() + pad, tr.bottom() + 16.),
                    pos2(r.right() - pad, r.bottom() - if docked { 61. } else { 12. }),
                );
                let mut body = surface.new_child(
                    UiBuilder::new()
                        .id_salt(("workspace", tool_page(self.page)))
                        .max_rect(cr)
                        .layout(Layout::top_down(Align::Min)),
                );
                body.set_clip_rect(cr);
                if self.page == Page::Settings {
                    self.settings(&mut body);
                } else {
                ScrollArea::vertical()
                    .id_salt(tool_page(self.page))
                    .auto_shrink([false, false])
                    .show(&mut body, |ui| {
                        match self.page {
                            Page::Studio => self.studio(ui),
                            Page::Server => {
                                let dialog_busy = self.core_picker_busy()
                                    || self.render_productivity.is_exporting()
                                    || self.gi_maps.picking() || self.texture_batch.picking();
                                if self.server.show(
                                    ui,
                                    self.tools[idx(Tool::Render)].as_deref(),
                                    docked,
                                    dialog_busy,
                                ) {
                                    self.change(ctx, Page::Settings);
                                }
                            }
                            Page::Flow(t) => self.flow(ui, t),
                            Page::GiMaps => {
                                let other_picker = self.core_picker_busy()
                                    || self.texture_batch.picking()
                                    || self.render_productivity.is_exporting()
                                    || self.server.is_exporting();
                                self.gi_maps_workbench(ui, other_picker);
                            }
                            Page::LensMaps => {
                                let other_picker = self.core_picker_busy()
                                    || self.texture_batch.picking()
                                    || self.gi_maps.picking()
                                    || self.render_productivity.is_exporting()
                                    || self.server.is_exporting();
                                self.lens_maps_workbench(ui, other_picker);
                            }
                            Page::GlareKernel => {
                                let picker_busy = self.core_picker_busy()
                                    || self.texture_batch.picking()
                                    || self.gi_maps.picking()
                                    || self.render_productivity.is_exporting()
                                    || self.server.is_exporting();
                                self.glare_filter_workbench(ui, picker_busy);
                            }
                            Page::Viewer => self.viewer(ui),
                            Page::Profiler => profiler_view::show(ui, &mut self.profiler_view),
                            Page::Jobs => self.jobs(ui),
                            Page::Settings => {},
                        }
                        if self.page != Page::Flow(Tool::Render) {
                            if let Some((s, bad)) = &self.notice {
                                ui.add_space(4.);
                                ui.colored_label(if *bad { WARN } else { ACCENT }, s);
                            }
                        }
                        ui.add_space(8.);
                    });
                }
                let requested = self.requested_page.take().or(requested);
                let changing = self.page != shown || requested.is_some_and(|next| next != shown);
                let outgoing = (changing && !motion::instant(ctx)).then(|| motion::capture_workspace(&surface, workspace_start));
                drop(workspace_motion);
                motion::workspace_glint(ui, bounds, shown);
                if let Some(next) = requested.filter(|&next| next != self.page) {
                    self.change(ctx, next);
                }
                if let Some(shapes) = outgoing {
                    motion::remember_outgoing(ctx, shapes);
                }
                if !self.native_hit_test {
                    resize_handles(ui, r);
                }
            });
        #[cfg(windows)]
        if !self.close_dialog {
            self.native_vfb.show(ctx);
        }
        self.denoise_window(ctx);
        self.geometry_window(ctx);
        self.detached_viewer_window(ctx);
        if !self.close_dialog && self.page == Page::Flow(Tool::Render) {
            self.render_productivity_modal(ctx);
        }
        let exit_opacity = motion::visibility(ctx, Id::new("exit-visibility"), self.close_dialog, 0.15);
        if self.close_dialog || exit_opacity > 0. {
            use crate::dialogs::{ExitChoice, active_exit};
            match active_exit(ctx, self.exiting, self.server.active(), self.close_dialog, exit_opacity) {
                ExitChoice::None => {}
                ExitChoice::KeepWorking => self.close_dialog = false,
                ExitChoice::StopAndClose => {
                    self.exiting = true;
                    self.viewer.cancel();
                    self.denoise.cancel();
                    if let Some(job) = &self.sequence_job { job.cancel(); }
                    self.geometry.cancel();
                    self.server.close_owned();
                    self.texture_batch.cancel();
                    self.gi_maps.cancel();
                    self.lens_maps.cancel();
                    self.glare_kernel.cancel();
                    if let Some((_, probe)) = &self.vrimg_probe {
                        probe.cancel.store(true, Ordering::Release);
                    }
                    for entry in &mut self.jobs {
                        if let Some(job) = &entry.job {
                            job.cancel.store(true, Ordering::Release);
                            entry.state = State::Stopping;
                        }
                    }
                }
            }
        }
    }
}
#[cfg(windows)]
mod vfb_capture;

impl eframe::App for App {
    fn clear_color(&self, _: &Visuals) -> [f32; 4] {
        [0., 0., 0., 0.]
    }
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.draw(ctx)
    }
}
pub fn run() -> eframe::Result<()> {
    #[cfg(windows)]
    {
        // A missing Vulkan adapter may fall back only before RayKit creates any app state.
        let initialized = std::cell::Cell::new(false);
        let result = run_with_renderer(eframe::Renderer::Wgpu, &initialized);
        if matches!(result, Err(eframe::Error::Wgpu(_))) && !initialized.get() {
            return run_with_renderer(eframe::Renderer::Glow, &initialized);
        }
        result
    }
    #[cfg(not(windows))]
    run_with_renderer(eframe::Renderer::Glow, &std::cell::Cell::new(false))
}

fn run_with_renderer(renderer: eframe::Renderer, initialized: &std::cell::Cell<bool>) -> eframe::Result<()> {
    let mut viewport = ViewportBuilder::default()
        .with_title("RayKit")
        .with_inner_size([1100., 730.])
        .with_min_inner_size([660., 470.])
        .with_decorations(false)
        .with_transparent(true)
        .with_resizable(true);
    if let Some(icon) = art::app_icon() {
        viewport = viewport.with_icon(icon);
    }
    eframe::run_native(
        "RayKit",
        eframe::NativeOptions {
            viewport,
            renderer,
            #[cfg(windows)]
            wgpu_options: {
                let mut options = eframe::egui_wgpu::WgpuConfiguration::default();
                if let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut options.wgpu_setup {
                    setup.instance_descriptor.backends = if vfb_capture::output_arg().is_some() {
                        eframe::wgpu::Backends::DX12
                    } else {
                        eframe::wgpu::Backends::VULKAN
                    };
                    setup.power_preference = eframe::wgpu::PowerPreference::LowPower;
                }
                options.present_mode = eframe::wgpu::PresentMode::AutoNoVsync;
                options.desired_maximum_frame_latency = Some(1);
                options
            },
            // Windows already composites the window. Don't block the UI
            // thread on another present wait inside its native size/move loop.
            vsync: !cfg!(windows),
            ..Default::default()
        },
        Box::new(|cc| {
            initialized.set(true);
            let mut app = App::new(&cc.egui_ctx);
            #[cfg(windows)]
            {
                app.native_hit_test = window_chrome::install(cc);
                app.acrylic = crate::window_material::install(cc);
                if let Some(output) = vfb_capture::output_arg() {
                    return Ok(Box::new(vfb_capture::VfbCapture::new(app, output)));
                }
            }
            Ok(Box::new(app))
        }),
    )
}
#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn acrylic_shell_has_no_inset_or_second_corner_mask() {
        let client = Rect::from_min_size(pos2(0., 0.), vec2(1100., 730.));
        for maximized in [false, true] {
            assert_eq!(window_shell_surface(client, true, maximized), (client, 0));
        }
    }

    #[test]
    fn solid_shell_keeps_its_existing_normal_and_maximized_shapes() {
        let client = Rect::from_min_size(pos2(0., 0.), vec2(1100., 730.));
        assert_eq!(window_shell_surface(client, false, false), (client.shrink(1.), 13));
        assert_eq!(window_shell_surface(client, false, true), (client.shrink(1.), 0));
    }

    #[test]
    fn portable_settings_are_opt_in_and_relative_to_the_executable() {
        let temp = std::env::temp_dir().join(format!("raykit-portable-test-{}-{:?}", std::process::id(), std::thread::current().id()).replace(['(',')'], ""));
        fs::create_dir(&temp).unwrap();
        let exe = temp.join("RayKit.exe");
        assert!(portable_settings_dir(&exe).is_none());
        let marker = temp.join("RayKit.portable");
        fs::create_dir(&marker).unwrap();
        assert!(portable_settings_dir(&exe).is_none());
        fs::remove_dir(&marker).unwrap();
        fs::write(&marker, []).unwrap();
        let data = temp.join("RayKit-data");
        assert_eq!(portable_settings_dir(&exe), Some(data.clone()));
        assert!(!data.exists(), "detecting the marker must not create preferences");
        fs::remove_file(&marker).unwrap();
        fs::remove_dir(&temp).unwrap();
    }
    #[test]
    fn an_asset_picker_result_cannot_change_a_new_scene() {
        let ctx = Context::default();
        let mut app = App::new(&ctx);
        app.scan = None;
        app.set_source(Tool::Render, "old.vrscene".into());
        let generation = app.render_source_generation;
        let (tx, rx) = mpsc::channel();
        app.picker = Some(rx);
        app.set_source(Tool::Render, "new.vrscene".into());
        app.render_trust = true;
        tx.send((Pick::AssetDestination(generation, 0), Some("D:/Assets".into()))).unwrap();
        app.tick(&ctx);
        assert!(app.render_options.asset_remap().unwrap().is_empty());
        assert!(app.render_trust);

        let (tx, rx) = mpsc::channel();
        app.picker = Some(rx);
        tx.send((Pick::AssetDestination(app.render_source_generation, app.render_options.first_asset_row_id()), Some("D:/Assets".into()))).unwrap();
        app.tick(&ctx);
        assert!(app.render_options.asset_remap().is_err()); // destination only: incomplete until From is supplied
        assert!(!app.render_trust);
        app.set_source(Tool::Render, "third.vrscene".into());
        assert!(app.render_options.asset_remap().unwrap().is_empty());
    }

    #[test]
    fn proposed_vray_installation_only_replaces_the_verified_set_after_persistence() {
        let ctx = Context::default();
        let mut app = App::new(&ctx);
        app.scan = None;
        let old = PathBuf::from("previous-vray");
        let candidate = PathBuf::from("candidate-vray");
        let old_tool = old.join("vray.exe");
        let new_tool = candidate.join("vray.exe");
        app.saved_root = "previous-vray".into();
        app.resolved_root = Some(old.clone());
        app.tools[idx(Tool::Render)] = Some(old_tool.clone());
        let probe = |tool: Option<PathBuf>| {
            let mut tools = vec![None; TOOLS.len()];
            tools[idx(Tool::Render)] = tool;
            InstallScan { selection: Some("candidate-vray".into()), root: Some(candidate.clone()), profiles: vec![], tools, gi_utility: None }
        };
        app.finish_install_scan(probe(None), |_| panic!("empty folder must not be saved"));
        assert_eq!(app.saved_root, "previous-vray");
        assert_eq!(app.tools[idx(Tool::Render)], Some(old_tool.clone()));
        app.finish_install_scan(probe(Some(new_tool.clone())), |_| Err("disk unavailable".into()));
        assert_eq!(app.resolved_root, Some(old));
        assert_eq!(app.tools[idx(Tool::Render)], Some(old_tool));
        app.finish_install_scan(probe(Some(new_tool.clone())), |path| {
            assert_eq!(path, "candidate-vray"); Ok(())
        });
        assert_eq!(app.saved_root, "candidate-vray");
        assert_eq!(app.resolved_root, Some(candidate));
        assert_eq!(app.tools[idx(Tool::Render)], Some(new_tool));
    }

    #[test]
    fn settings_copies_only_the_shareable_report() {
        use crate::installation_check::{Report, ToolCheck};
        let ctx = Context::default();
        let mut app = App::new(&ctx);
        app.scan = None;
        app.installation_probe_report = Some(Report {
            renderer: ToolCheck::Renderer { version: "7.40.06".into() },
            denoiser: ToolCheck::Error("Private path: C:/Users/Name".into()),
        });
        let mut draw = |at: f64, events| {
            ctx.run(
                RawInput {
                    time: Some(at),
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1100., 730.))),
                    events,
                    ..Default::default()
                },
                |ctx| { CentralPanel::default().show(ctx, |ui| app.settings_diagnostics(ui)); },
            )
        };
        let setup = draw(0.1, vec![]);
        let pos = setup.shapes.iter().find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == "Copy report" => {
                Some(text.visual_bounding_rect().center())
            }
            _ => None,
        }).expect("report action was drawn");
        let event = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        draw(0.2, vec![egui::Event::PointerMoved(pos)]);
        let copied = draw(0.3, vec![event(true), event(false)]);
        let report = copied.platform_output.commands.iter().find_map(|command| match command {
            egui::OutputCommand::CopyText(text) => Some(text),
            _ => None,
        }).expect("report was copied");
        assert!(report.contains("V-Ray Standalone: 7.40.06"));
        assert!(report.contains("Denoiser: Check failed"));
        assert!(!report.contains("C:/Users/Name"));
    }

    #[test]
    fn preserves_denoise_extension() {
        assert_eq!(
            suggested(Tool::Denoise, "shot.vrimg"),
            "shot_denoised.vrimg"
        );
        assert_eq!(suggested(Tool::Tiled, "shot.exr"), "shot_tiled.exr");
        assert_eq!(suggested(Tool::Deep, "shot.VRST"), "shot_deep.exr");
    }
    #[test]
    fn bundled_inter_keeps_cyrillic_and_the_default_monospace() {
        let ctx = Context::default();
        let fonts = ui_font_definitions();
        let defaults = FontDefinitions::default();
        let proportional = &fonts.families[&FontFamily::Proportional];
        assert_eq!(proportional[0], UI_FONT);
        assert_eq!(&proportional[1..], &defaults.families[&FontFamily::Proportional]);
        assert_eq!(
            fonts.families[&FontFamily::Monospace],
            defaults.families[&FontFamily::Monospace]
        );
        ctx.set_fonts(fonts);
        let _ = ctx.run(RawInput::default(), |ctx| {
            ctx.fonts(|fonts| {
                assert!(fonts.has_glyphs(&FontId::proportional(14.), "Сцена Время рендера № 3"));
                let mono = FontId::monospace(14.);
                assert_eq!(fonts.glyph_width(&mono, 'i'), fonts.glyph_width(&mono, 'W'));
            });
        });
    }

    #[test]
    fn paints_all_pages_at_both_supported_layout_sizes() {
        for size in [vec2(660., 470.), vec2(1100., 730.)] {
            let ctx = Context::default();
            let mut app = App::new(&ctx);
            for page in [
                Page::Studio,
                Page::Server,
                Page::Flow(Tool::Denoise),
                Page::Flow(Tool::Vrimg),
                Page::Flow(Tool::Mesh),
                Page::Flow(Tool::Tiled),
                Page::Flow(Tool::Deep),
                Page::GiMaps,
                Page::LensMaps,
                Page::GlareKernel,
                Page::Flow(Tool::Render),
                Page::Viewer,
                Page::Profiler,
                Page::Jobs,
                Page::Settings,
            ] {
                app.page = page;
                let out = ctx.run(
                    RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                        ..Default::default()
                    },
                    |c| app.draw(c),
                );
                for shape in &out.shapes {
                    if let egui::Shape::Rect(rect) = &shape.shape {
                        if rect.fill == CARD {
                            assert!(
                                rect.rect.right() <= shape.clip_rect.right() + 1.,
                                "{} card extends past viewport ({:?}, {:?})",
                                tool_page(page),
                                rect.rect,
                                shape.clip_rect
                            );
                        }
                    }
                }
                assert!(out.shapes.len() > 15, "{} did not paint", tool_page(page));
                if page == Page::Flow(Tool::Deep) {
                    assert!(out.shapes.iter().any(|shape| {
                        matches!(&shape.shape, egui::Shape::Text(text)
                            if text.galley.text() == "Convert to Deep EXR"
                                && shape.clip_rect.contains_rect(text.visual_bounding_rect()))
                    }), "Deep EXR action must fit the viewport at {size:?}");
                }
                if page == Page::Studio {
                    assert!(out.shapes.iter().any(|shape| {
                        matches!(&shape.shape, egui::Shape::Text(text)
                            if text.galley.text() == "Glare filter"
                                && shape.clip_rect.contains_rect(text.visual_bounding_rect()))
                    }), "Glare filter must be discoverable without scrolling at {size:?}");
                }
                if page == Page::GlareKernel {
                    for caption in ["Filter shape", "Halo detail", "Export HDR"] {
                        assert!(out.shapes.iter().any(|shape| {
                            matches!(&shape.shape, egui::Shape::Text(text)
                                if text.galley.text().contains(caption)
                                    && shape.clip_rect.contains_rect(text.visual_bounding_rect()))
                        }), "Glare filter control '{caption}' must fit the viewport at {size:?}");
                    }
                }
                if page == Page::LensMaps {
                    for caption in ["Save as", "Export UV map", "32-bit OpenEXR"] {
                        assert!(out.shapes.iter().any(|shape| {
                            matches!(&shape.shape, egui::Shape::Text(text)
                                if text.galley.text().contains(caption)
                                    && shape.clip_rect.contains_rect(text.visual_bounding_rect()))
                        }), "Lens maps footer caption '{caption}' must fit at {size:?}");
                    }
                }
            }
        }
    }
    #[test]
    fn detached_main_viewer_keeps_both_images_when_switching_pages_and_docking() {
        let directory = std::env::temp_dir().join(format!(
            "raykit-detached-viewer-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
                .unwrap().as_nanos(),
        ));
        std::fs::create_dir(&directory).unwrap();
        let source = directory.join("a.png");
        let result = directory.join("b.png");
        image::RgbImage::from_pixel(16,8,image::Rgb([255,32,0])).save(&source).unwrap();
        image::RgbImage::from_pixel(16,8,image::Rgb([0,32,255])).save(&result).unwrap();

        let context = Context::default();
        let mut app = App::new(&context);
        app.viewer.compare(&context,source.clone(),result.clone(),None).unwrap();
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        while app.viewer.loading() {
            assert!(Instant::now() < deadline);
            app.viewer.tick(&context);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(app.viewer.has_image() && app.viewer.has_result());

        let paint = |app: &mut App| context.run(
            RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO,vec2(1100.,730.))), ..Default::default() },
            |ctx| app.draw(ctx),
        );
        app.page = Page::Viewer;
        app.viewer_detached = true;
        paint(&mut app);
        app.change(&context,Page::Settings);
        paint(&mut app);
        assert!(app.viewer_detached && app.viewer.has_image() && app.viewer.has_result());
        app.viewer_detached = false;
        app.change(&context,Page::Viewer);
        paint(&mut app);
        assert!(app.viewer.has_image() && app.viewer.has_result());

        std::fs::remove_file(source).unwrap();
        std::fs::remove_file(result).unwrap();
        std::fs::remove_dir(directory).unwrap();
    }
    #[test]
    fn compact_render_action_is_visible_during_render_and_trust_is_per_scene() {
        let c = Context::default();
        let mut ui = App::new(&c);
        ui.set_source(Tool::Render, "test-a.vrscene".into());
        ui.render_trust = true;
        ui.set_source(Tool::Render, "test-b.vrscene".into());
        assert!(!ui.render_trust);
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(660., 470.));
        let raw = || RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        let has_button = |out: egui::FullOutput, caption: &str| {
            out.shapes.iter().any(|s|{
            matches!(&s.shape,egui::Shape::Text(t) if t.galley.text()==caption && screen.contains(t.pos) && s.clip_rect.contains(t.pos))
        })
        };
        let empty = c.run(raw(), |ctx| ui.draw(ctx));
        assert!(has_button(empty, "Render frame"));
        ui.render_queue.test_list("3, 15, 11");
        let queued = c.run(raw(), |ctx| ui.draw(ctx));
        assert!(has_button(queued, "Start frame queue"));
        assert_eq!(ui.render_queue.frames().unwrap(), [3, 15, 11]);
        let (_send, events) = mpsc::sync_channel(4);
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        ui.jobs.push(Record {
            extra: Default::default(),
            id: 7,
            t: Tool::Render,
            input: "test-b.vrscene".into(),
            output: "test-b.exr".into(),
            at: Instant::now(),
            elapsed: None,
            state: State::Running,
            logs: VecDeque::new(),
            job: Some(Job {
                events,
                cancel,
                telemetry: Default::default(),
                progress: Default::default(),
                timing: None,
            }),
            reason: None,
            vfb_requested: false,
            frame_queue: None,
            timing: None,
        });
        let running = c.run(raw(), |ctx| ui.draw(ctx));
        assert!(has_button(running, "Stop render"));
    }
    #[test]
    fn rendered_exr_handoff_prefills_denoise_without_starting_a_job() {
        let c = Context::default();
        let mut app = App::new(&c);
        app.page = Page::Flow(Tool::Render);
        let folder = std::env::temp_dir().join(format!("raykit-handoff-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir(&folder).unwrap();
        let input = folder.join("beauty.0007.exr");
        image::ImageBuffer::from_pixel(2, 2, image::Rgb([0.2_f32, 0.4, 0.6])).save(&input).unwrap();
        let original = fs::read(&input).unwrap();
        let form = &mut app.forms[idx(Tool::Denoise)];
        form.auto_name = false;
        form.out = folder.join("old-request.exr").to_string_lossy().into_owned();
        let _ = c.run(RawInput::default(), |ctx| app.open_render_in_denoise(ctx, input.clone()));
        let form = &app.forms[idx(Tool::Denoise)];
        assert!(app.page == Page::Flow(Tool::Denoise));
        assert_eq!(Path::new(&form.source), input);
        assert_eq!(Path::new(&form.out), folder.join("beauty.0007_denoised.exr"));
        assert!(app.jobs.is_empty());
        assert_eq!(fs::read(&input).unwrap(), original);
        fs::remove_file(&input).unwrap();
        fs::remove_dir(&folder).unwrap();
    }

    #[test]
    fn resource_curve_interpolation_is_smooth_and_bounded() {
        assert_eq!(ease_sample(0.), 0.);
        assert_eq!(ease_sample(0.5), 0.5);
        assert_eq!(ease_sample(1.), 1.);
        let values: Vec<_> = (0..=100).map(|i| ease_sample(i as f32 / 100.)).collect();
        assert!(values.windows(2).all(|w| w[0] <= w[1]));
        assert!(values[1] < 0.001 && values[99] > 0.999);
    }

    #[test]
    fn resource_history_deduplicates_os_reads_and_clears_on_process_change() {
        let mut h = ResourceHistory::default();
        let now = Instant::now();
        let sample = RenderTelemetry {
            pid: 7,
            sampled_at: now,
            cpu_percent: None,
            ram_bytes: Some(4_194_304),
            gpu_engine_percent: Some(30.0),
            vram_bytes: Some(134_217_728),
        };
        h.observe(Some(1), Some(sample));
        h.observe(Some(1), Some(sample));
        assert_eq!(h.cpu.len(), 1);
        assert_eq!(h.last.unwrap().cpu_percent, None);
        h.observe(
            Some(1),
            Some(RenderTelemetry {
                sampled_at: now + Duration::from_secs(1),
                cpu_percent: Some(2.5),
                ..sample
            }),
        );
        assert_eq!(h.cpu.len(), 2);
        assert_eq!(h.gpu.len(), 2);
        // Each queued frame owns a new renderer even though the queue job ID stays the same.
        h.observe(Some(1), Some(RenderTelemetry { pid: 8, sampled_at: now + Duration::from_secs(2), gpu_engine_percent: None, vram_bytes: None, ..sample }));
        assert_eq!(h.cpu.len(), 1);
        assert_eq!(h.gpu.len(), 1);
        assert_eq!(h.last.unwrap().gpu_engine_percent, None);
        h.observe(Some(2), None);
        assert!(h.last.is_none());
        assert!(h.cpu.is_empty());
        assert_eq!(working_set(4_194_304), "4 MiB");
        assert_eq!(working_set(1_610_612_736), "1.50 GiB");
    }
    #[test]
    fn auto_uses_one_ranked_root_and_manual_does_not_fall_back() {
        let sample = |name: &str| InstallProfile {
            label: name.to_owned(),
            root: PathBuf::from(name),
            version: None,
            tool_count: 0,
        };
        let profiles = vec![sample("selected install"), sample("unselected install")];
        assert_eq!(
            installation_root("", &profiles),
            Some(PathBuf::from("selected install"))
        );
        assert_eq!(
            installation_root("custom install", &profiles),
            Some(PathBuf::from("custom install"))
        );
        assert!(installation_root(" ", &[]).is_none());
    }
    #[test]
    fn server_has_visible_lifecycle_controls_when_window_is_compact() {
        let c = Context::default();
        let mut app = App::new(&c);
        app.page = Page::Server;
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(660., 470.));
        let output = c.run(
            RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| app.draw(ctx),
        );
        for expected in ["Start", "Stop", "Restart", "Server stopped"] {
            assert!(output.shapes.iter().any(|s| matches!(&s.shape,egui::Shape::Text(t)
                if t.galley.text()==expected && screen.contains(t.pos) && s.clip_rect.contains(t.pos)
            )),"missing {expected}");
        }
    }

    #[test]
    fn preset_application_keeps_current_paths_and_clears_vfb_and_trust() {
        let ctx = Context::default();
        let mut a = App::new(&ctx);
        a.set_source(Tool::Render, "private.vrscene".into());
        a.forms[idx(Tool::Render)].out = "manual-private.exr".into();
        a.render_trust = true;
        a.render_vfb = true;
        a.apply_render_preset(crate::presets::Preset {
            name: "final".into(),
            frame: 47,
            vfb: true,
            auto_output: true,
        });
        assert_eq!(a.render_frame, 47);
        assert_eq!(a.forms[idx(Tool::Render)].source, "private.vrscene");
        assert_eq!(a.forms[idx(Tool::Render)].out, "manual-private.exr");
        assert!(a.forms[idx(Tool::Render)].auto_name);
        assert!(!a.render_trust);
        assert!(!a.render_vfb);
    }
    #[test]
    fn selecting_same_recent_scene_resets_trust_and_vfb_without_opening_it() {
        let ctx = Context::default();
        let mut app = App::new(&ctx);
        let nonexistent = std::env::temp_dir().join("RayKit does not have to open this.vrscene");
        let path = nonexistent.to_string_lossy().into_owned();
        app.set_source(Tool::Render, path.clone());
        app.render_trust = true;
        app.render_vfb = true;
        app.select_recent_scene(path.clone());
        assert_eq!(app.forms[idx(Tool::Render)].source, path);
        assert!(!app.render_trust && !app.render_vfb);
        assert!(app.jobs.is_empty());
    }

    #[test]
    fn render_presets_modal_paints_at_compact_and_default_size() {
        for size in [vec2(660., 470.), vec2(1100., 730.)] {
            let ctx = Context::default();
            let mut app = App::new(&ctx);
            app.render_productivity.open_presets();
            let raw = |time| RawInput {
                time: Some(time),
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                ..Default::default()
            };
            let _ = ctx.run(raw(1.), |c| app.draw(c));
            let painted = ctx.run(raw(2.), |c| app.draw(c));
            for text in ["Render presets", "Save current settings", "Done"] {
                assert!(painted.shapes.iter().any(|s|matches!(&s.shape,egui::Shape::Text(t) if t.galley.text()==text&&s.clip_rect.contains(t.pos))),"missing {text}");
            }
        }
    }
    #[test]
    fn render_overrides_summary_and_invalid_hint_remain_visible_when_collapsed() {
        let ctx = Context::default();
        let mut app = App::new(&ctx);
        app.render_options.set_test_size([16_384, 16_384]);
        let raw = || RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(660., 470.))),
            ..Default::default()
        };
        let _ = ctx.run(raw(), |_ctx| {});
        let painted = ctx.run(raw(), |c| {
            CentralPanel::default().show(c, |ui| app.render_options.show(ui));
        });
        for expected in ["Render overrides", "16", "Choose dimensions"] {
            assert!(painted.shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t)
                if t.galley.text().contains(expected) && s.clip_rect.contains(t.pos))), "missing {expected}");
        }
    }
    #[test]
    fn mesh_output_is_distinct() {
        assert_eq!(suggested(Tool::Mesh, "shot.ply"), "shot.vrmesh");
    }
}

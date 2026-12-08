//! Real RayKit paint, hit testing and opt-in local video capture.
use super::*;
use std::process::{Command, Stdio};

fn click(point: Pos2) -> Vec<egui::Event> {
    let mut events = vec![egui::Event::PointerMoved(point)];
    events.extend([true, false].map(|pressed| egui::Event::PointerButton {
        pos: point, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE,
    }));
    events
}

fn input(width: usize, height: usize, scale: f32, time: f64, events: Vec<egui::Event>) -> RawInput {
    let mut raw = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width as f32, height as f32))),
        time: Some(time), events, ..Default::default()
    };
    raw.viewports.get_mut(&egui::ViewportId::ROOT).unwrap().native_pixels_per_point = Some(scale);
    raw
}

#[derive(Clone, Copy)]
enum Place { Tab, Body, Rail, Field, Back, Engine }

struct Screen {
    ctx: Context,
    app: App,
    width: usize,
    height: usize,
    scale: f32,
    time: f64,
    output: egui::FullOutput,
    atlas: HashMap<TextureId, Tex>,
}

impl Screen {
    fn new(width: usize, height: usize, scale: f32, page: Page) -> Self {
        let ctx = Context::default();
        // Headless CI can have Windows client-area animations switched off.
        // Exercise the animation path independently of the host preference.
        crate::ui::motion::set_test_reduced_motion(&ctx, false);
        let mut app = App::new(&ctx);
        app.scan = None;
        app.page = page;
        let mut screen = Self {
            ctx, app, width, height, scale, time: 0.,
            output: Default::default(), atlas: HashMap::new(),
        };
        screen.step(0.3, vec![]);
        screen.step(0.3, vec![]);
        screen
    }

    fn step(&mut self, dt: f64, events: Vec<egui::Event>) {
        self.time += dt;
        self.output = self.ctx.run(input(self.width, self.height, self.scale, self.time, events), |ctx| self.app.draw(ctx));
        assert_eq!(self.output.pixels_per_point, self.scale);
        cache(&self.output, &mut self.atlas);
        for shape in &self.output.shapes { assert!(shape.clip_rect.is_finite()); }
    }

    fn point(&self, label: &str, place: Place) -> Pos2 {
        let engine_y = matches!(place, Place::Engine).then(|| self.point("CPU RT", Place::Rail).y);
        if let Place::Back = place {
            let heading = self.point(label, Place::Body);
            return self.output.shapes.iter().find_map(|s| match &s.shape {
                Shape::LineSegment { points: [a, b], .. }
                    if a.x < heading.x && (a.y - heading.y).abs() < 4. && a.y == b.y
                    && ((a.x - b.x).abs() - 10.).abs() < 0.1 && s.clip_rect.contains(*a) =>
                    Some(a.lerp(*b, 0.5)),
                _ => None,
            }).expect("Back arrow in the utility heading");
        }
        if let Place::Field = place {
            let label = self.point(label, Place::Body);
            return self.output.shapes.iter().filter_map(|s| match &s.shape {
                Shape::Text(t) => {
                    let p = t.visual_bounding_rect().center();
                    (s.clip_rect.contains(p) && p.x > label.x + 40. && (p.y - label.y).abs() < 4.).then_some(p)
                }
                _ => None,
            }).min_by(|a,b| a.x.total_cmp(&b.x)).expect("field value to the right of its caption");
        }
        self.output.shapes.iter().rev().find_map(|s| {
            let p = position(&s.shape, label)?;
            if !s.clip_rect.contains(p) { return None; }
            let inside = match place {
                Place::Tab => (50. .. 97.).contains(&p.y),
                Place::Body => p.y > 98.,
                Place::Field | Place::Back => unreachable!(),
                Place::Rail | Place::Engine => engine_y.is_none_or(|y| (y - p.y).abs() < 3.)
                    && self.output.shapes.iter().any(|track| matches!(&track.shape,
                    Shape::Rect(r) if r.fill == Color32::from_rgb(18, 23, 31) && r.rect.contains(p))),
            };
            inside.then_some(p)
        }).unwrap_or_else(|| panic!("missing visible {label} at {}x{} @ {}", self.width, self.height, self.scale))
    }

    fn tap(&mut self, label: &str, place: Place) {
        let p = self.point(label, place);
        self.step(1. / 60., click(p));
    }

    fn settle(&mut self) {
        // Multiple native input passes also refresh the hit-test registry after layout changes.
        for _ in 0..12 { self.step(0.052, vec![]); }
    }
}

#[test]
fn all_cards_and_tabs_return_and_reopen_at_three_dpi_scales() {
    for scale in [1., 1.25, 1.5] {
        for (w, h) in [(660, 470), (1580, 940)] {
            let mut s = Screen::new(w, h, scale, Page::Studio);
            let utilities = s.point("Utilities", Place::Tab);
            for entry in GROUPS.iter().flat_map(|group| group.entries) {
                let start = s.point(entry.name, Place::Body);
                s.tap(entry.name, Place::Body);
                assert!(s.app.page == entry.page);
                s.step(0.19, vec![]);
                assert_eq!(s.point("Utilities", Place::Tab), utilities);
                s.tap("Utilities", Place::Tab);
                assert!(s.app.page == Page::Studio);
                s.step(0.075, vec![]);
                // A second launch may interrupt collapse at the original card.
                s.step(0.015, click(start));
                assert!(s.app.page == entry.page, "reopen {}", entry.name);
                s.settle();
                s.tap("Utilities", Place::Tab);
                s.settle();
                assert!((s.point(entry.name, Place::Body) - start).length() < 0.75);
            }
            for (name, page) in [("Viewer", Page::Viewer), ("Profiler", Page::Profiler),
                ("Jobs", Page::Jobs), ("Settings", Page::Settings), ("Server", Page::Server),
                ("Render", Page::Flow(Tool::Render))] {
                s.tap(name, Place::Tab);
                s.settle();
                assert!(s.app.page == page);
            }
            assert!(s.app.jobs.is_empty() && !s.app.server.active());
        }
    }
}

#[test]
fn back_arrow_keeps_the_full_outgoing_tool_in_the_return_flight() {
    let mut s = Screen::new(1100, 730, 1.25, Page::Studio);
    s.tap("Denoise", Place::Body);
    s.settle();
    s.tap("Denoise", Place::Back);
    assert!(s.app.page == Page::Studio);
    s.step(0.055, vec![]);
    s.point("Processing mode", Place::Body);
    s.settle();
    assert!(s.output.shapes.iter().all(|p| position(&p.shape, "Processing mode").is_none()));
}

#[test]
fn one_painted_indicator_retargets_without_moving_focus_or_hit_boxes() {
    use crate::ui::render_controls::{Choice, choices};
    let selected_fill = Color32::from_rgb(47, 58, 72);
    for scale in [1., 1.25, 1.5] {
        for width in [660, 1580] {
            let ctx = Context::default();
            let mut value = 0;
            let mut boxes = [Rect::NOTHING; 4];
            let mut frame = |time, events, focus: Option<usize>| {
                let out = ctx.run(input(width, 470, scale, time, events), |ctx| {
                    CentralPanel::default().show(ctx, |ui| {
                        let opts = [Choice::new(0, "CPU"), Choice::new(1, "CPU RT"),
                            Choice::new(2, "CUDA accelerated"), Choice { enabled: false, ..Choice::new(3, "RTX") }];
                        if let Some(next) = choices(ui, "probe", value, &opts, None) { value = next; }
                        for (i, bounds) in boxes.iter_mut().enumerate() {
                            let id = ui.id().with(("segmented-choice", "probe", i));
                            *bounds = ctx.read_response(id).unwrap().rect;
                            if focus == Some(i) { ctx.memory_mut(|m| m.request_focus(id)); }
                        }
                    });
                });
                let plate: Vec<_> = out.shapes.iter().filter_map(|s| match &s.shape {
                    Shape::Rect(r) if r.fill == selected_fill => Some(r.rect), _ => None,
                }).collect();
                assert_eq!(plate.len(), 1, "exactly one shared selection background");
                (plate[0], boxes, value, out.viewport_output[&egui::ViewportId::ROOT].repaint_delay)
            };
            let (a, targets, _, _) = frame(1., vec![], None);
            assert_eq!(a, targets[0]);
            assert_eq!(frame(1.02, click(targets[2].center()), None).2, 2);
            frame(1.03, vec![], None);
            let (mid, still, _, _) = frame(1.105, vec![], None);
            assert_eq!(still, targets);
            assert!(a.left() < mid.left() && mid.left() < targets[2].left());
            assert!(a.width() < mid.width() && mid.width() < targets[2].width());
            let (on_click, _, v, _) = frame(1.105, click(targets[0].center()), Some(0));
            assert_eq!((on_click, v), (mid, 0));
            let (reversed, hits, _, _) = frame(1.105, vec![], None);
            assert_eq!((reversed, hits), (mid, targets));
            let focused = ctx.memory(|m| m.focused()).expect("the selected control keeps keyboard focus");
            assert_eq!(ctx.read_response(focused).unwrap().rect, targets[0]);
            assert!(frame(1.165, vec![], None).0.left() < reversed.left());
            assert_eq!(frame(1.35, vec![], None).0, a);
            assert_eq!(frame(1.4, click(targets[3].center()), None).2, 0);
            frame(1.6, vec![egui::Event::PointerGone], None);
            frame(1.8, vec![], None);
            assert!(frame(2., vec![], None).3 > Duration::from_millis(200));
            ctx.style_mut(|s| s.animation_time = 0.);
            frame(2.1, click(targets[1].center()), None);
            assert_eq!(frame(2.11, vec![], None).0, targets[1]);
        }
    }
}

#[test]
fn clipped_field_height_follows_paint_and_closed_controls_ignore_clicks() {
    for scale in [1., 1.25, 1.5] {
        let ctx = Context::default();
        ctx.style_mut(|s| s.animation_time = 0.18);
        let paint = |time, open, events| {
            let mut below = 0.;
            let mut activated = false;
            let mut control = Rect::NOTHING;
            let out = ctx.run(input(660, 470, scale, time, events), |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    crate::ui::motion::reveal(ui, "qa", open, |ui| {
                        ui.allocate_space(vec2(12., 75.));
                        let r = ui.button("Visible action");
                        control = r.rect;
                        activated = r.clicked();
                    });
                    below = ui.next_widget_position().y;
                });
            });
            let visible = out.shapes.iter().any(|s| position(&s.shape, "Visible action").is_some_and(|p| s.clip_rect.contains(p)));
            (below, activated, control, visible)
        };
        let closed = paint(1., false, vec![]).0;
        paint(1.01, true, vec![]);
        let middle = paint(1.055, true, vec![]).0;
        let mut full = paint(1.22, true, vec![]);
        for i in 0..16 { full = paint(1.23 + i as f64 / 60., true, vec![]); }
        assert!(closed < middle && middle < full.0 && full.3);
        let closing = paint(1.51, false, click(full.2.center()));
        assert!(!closing.1);
        let contraction = paint(1.55, false, vec![]).0;
        assert!(closed < contraction && contraction < full.0);
        paint(1.56, true, vec![]);
        for i in 0..16 { full = paint(1.57 + i as f64 / 60., true, vec![]); }
        assert!(full.3 && paint(1.85, true, click(full.2.center())).1);
    }
}

#[test]
fn native_combo_clips_rows_on_open_and_retracts_after_escape() {
    for scale in [1., 1.25, 1.5] {
        let ctx = Context::default();
        let mut value = "A";
        let mut trigger = Rect::ZERO;
        let mut frame = |time, events| {
            let out = ctx.run(input(660, 470, scale, time, events), |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    let combo = egui::ComboBox::from_id_salt("test-menu").selected_text(value);
                    let response = crate::ui::motion::combo(ui, combo, |ui| {
                        for option in ["A","B","C","D"] { ui.selectable_value(&mut value, option, option); }
                    });
                    trigger = response.rect;
                });
            });
            let last = out.shapes.iter().rev().find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text() == "D" => Some((t.visual_bounding_rect(), s.clip_rect)),
                _ => None,
            });
            (trigger.center(), last, value)
        };
        let (button, _, _) = frame(1., vec![]);
        frame(1.01, click(button));
        frame(1.025, vec![]);
        let (_, last, _) = frame(1.23, vec![]);
        let (box_d, clip) = last.expect("fourth option on open menu");
        assert!(clip.contains_rect(box_d));
        let escape = egui::Event::Key { key: Key::Escape, physical_key: None, pressed: true,
            repeat: false, modifiers: Modifiers::NONE };
        frame(1.25, vec![escape]);
        let (_, fading, _) = frame(1.31, vec![]);
        let (_, closing_clip) = fading.expect("closing paint survives native dismissal");
        assert!(closing_clip.height() < clip.height());
        assert!(frame(1.46, vec![]).1.is_none());
        frame(1.5, click(button));
        frame(1.52, vec![]);
        let (_, row, _) = frame(1.54, vec![]);
        assert!(row.is_none_or(|(r,c)| !c.contains(r.center())));
        let (_, _, selected) = frame(1.545, click(box_d.center()));
        assert_eq!(selected, "A", "unrevealed choice accepted a click");
    }
}

#[test]
fn app_modal_exits_and_windows_motion_override_settles_immediately() {
    let mut s = Screen::new(1100, 730, 1.25, Page::Flow(Tool::Render));
    s.tap("Render presets", Place::Body);
    s.settle();
    s.tap("Done", Place::Body);
    s.step(0.02, vec![]);
    assert!(s.output.shapes.iter().any(|p| position(&p.shape, "Done").is_some()));
    s.settle();
    assert!(!s.output.shapes.iter().any(|p| position(&p.shape, "Done").is_some()));
    crate::ui::motion::set_test_reduced_motion(&s.ctx, true);
    s.step(0.01, vec![]);
    assert_eq!(s.ctx.style().animation_time, 0.);
    s.tap("Utilities", Place::Tab);
    s.step(0.01, vec![]);
    s.tap("Denoise", Place::Body);
    s.step(0.01, vec![]);
    s.tap("EXR sequence", Place::Rail);
    assert!(s.app.sequence_mode);
    s.tap("Utilities", Place::Tab);
    s.step(0.01, vec![]);
    s.tap("Denoise", Place::Body);
    assert!(s.app.page == Page::Flow(Tool::Denoise));
}

fn record(screen: &mut Screen, dir: &Path, name: &str, crop: Option<(usize, usize, usize, usize)>,
          actions: &[(&str, Place, usize)]) {
    let encoder = std::env::var_os("RAYKIT_QA_FFMPEG").expect("path to local ffmpeg");
    let mut cmd = Command::new(encoder);
    cmd.args(["-hide_banner", "-loglevel", "error", "-y", "-f", "image2pipe", "-framerate", "30",
        "-vcodec", "ppm", "-i", "pipe:0", "-an"]);
    if let Some((w,h,x,y)) = crop { cmd.args(["-vf", &format!("crop={w}:{h}:{x}:{y}")]); }
    let mut child = cmd.args(["-c:v", "libx264", "-preset", "veryfast", "-crf", "17",
        "-pix_fmt", "yuv420p", "-movflags", "+faststart"]).arg(dir.join(format!("{name}.mp4")))
        .stdin(Stdio::piped()).spawn().unwrap();
    let mut pipe = std::io::BufWriter::new(child.stdin.take().unwrap());
    for &(label, place, frames) in actions {
        let mut events = if label.is_empty() { vec![] } else { click(screen.point(label, place)) };
        for _ in 0..frames {
            screen.step(1. / 30., std::mem::take(&mut events));
            write_ppm(&screen.ctx, screen.output.clone(), &screen.atlas, screen.width, screen.height, &mut pipe);
        }
    }
    drop(pipe);
    assert!(child.wait().unwrap().success());
    assert!(screen.app.jobs.is_empty() && !screen.app.server.active());
}

#[test]
fn capture_interaction_reels() {
    let Some(dir) = std::env::var_os("RAYKIT_INTERACTION_CAPTURE").map(PathBuf::from) else { return; };
    use Place::{Back, Body, Engine, Field, Rail, Tab};
    let mut s = Screen::new(1240, 850, 1., Page::Flow(Tool::Render));
    let frame_y = s.point("Single frame", Rail).y;
    record(&mut s, &dir, "01-render-frames", Some((750, 310, 14, (frame_y - 84.) as usize)), &[
        ("", Body, 18), ("Range", Rail, 23), ("Custom list", Rail, 20), ("Single frame", Rail, 17),
        ("Custom list", Rail, 3), ("Single frame", Rail, 3), ("Range", Rail, 16), ("Single frame", Rail, 22),
    ]);
    assert!(!s.app.render_queue.enabled());
    s.tap("Render overrides", Body);
    s.settle();
    let cpu = s.point("CPU", Rail);
    record(&mut s, &dir, "02-render-engines", Some((620, 136, (cpu.x - 235.).max(6.) as usize, (cpu.y - 68.) as usize)), &[
        ("", Body, 18), ("CPU", Engine, 16), ("CPU RT", Engine, 16), ("CUDA", Engine, 16), ("RTX", Engine, 17),
        ("From scene", Engine, 3), ("RTX", Engine, 3), ("CPU", Engine, 20), ("From scene", Engine, 20),
    ]);
    assert_eq!(s.app.render_options.overrides().engine, crate::core::RenderEngine::Scene);
    let mut s = Screen::new(1100, 730, 1., Page::Server);
    let y = s.point("Launch behavior", Body).y;
    record(&mut s, &dir, "03-server-disclosure", Some((652, 388, 12, ((y - 100.) as usize).min(342))), &[
        ("", Body, 16), ("Launch behavior", Body, 23), ("Auto-close when idle", Body, 18),
        ("Auto-close when idle", Body, 14), ("Launch behavior", Body, 18), ("Launch behavior", Body, 4),
        ("Launch behavior", Body, 4), ("Launch behavior", Body, 21), ("Launch behavior", Body, 19),
    ]);
    let mut s = Screen::new(1100, 730, 1., Page::Studio);
    record(&mut s, &dir, "04-utilities-and-settings", None, &[
        ("", Body, 16), ("Denoise", Body, 25), ("EXR sequence", Rail, 20), ("Single frame", Rail, 14),
        ("Denoise", Back, 23), ("Mesh proxy", Body, 22), ("Mesh proxy", Back, 22),
        ("Viewer", Tab, 16), ("Profiler", Tab, 16), ("Jobs", Tab, 14), ("Settings", Tab, 22),
        ("Diagnostics", Body, 19), ("Compatibility", Body, 20), ("Render", Tab, 21),
    ]);
    let mut s = Screen::new(1100, 730, 1., Page::Flow(Tool::Tiled));
    let title = s.point("Tile size", Body);
    record(&mut s, &dir, "05-export-menu", Some((560, 440, 524, (title.y - 110.).max(6.) as usize)), &[
        ("", Body, 16), ("Tile size", Field, 18), ("128 × 128", Body, 18), ("Tile size", Field, 16), ("64 × 64", Body, 19),
    ]);
    assert_eq!(s.app.forms[idx(Tool::Tiled)].tile, Some(64));
    let mut s = Screen::new(1100, 730, 1., Page::Viewer);
    record(&mut s, &dir, "06-viewer-inspector", None, &[
        ("", Body, 16), ("Hide panel", Body, 20), ("Show panel", Body, 20),
        ("Color management", Body, 22), ("Color management", Body, 22),
        ("Hide panel", Body, 3), ("Show panel", Body, 19),
    ]);
    let mut s = Screen::new(1100, 730, 1., Page::Flow(Tool::Render));
    record(&mut s, &dir, "07-render-presets", None, &[
        ("", Body, 15), ("Render presets", Body, 24), ("Done", Body, 22),
        ("Render presets", Body, 18), ("Done", Body, 19),
    ]);
}

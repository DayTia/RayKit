//! Source-model viewer and a separate read-only VRMesh metadata inspector.
use super::*;

#[derive(Default)]
pub(super) struct GeometryBench {
    pub(super) preview: Viewer,
    source: PathBuf,
    due: Option<Instant>,
    detached: bool,
    job: Option<u64>,
    proxy: Option<PathBuf>,
    proxy_probe: Option<crate::proxy_info::Inspection>,
    proxy_result: Option<Result<crate::proxy_info::Info, String>>,
    snapshot_job: Option<core::proxy_preview::Preview>,
    snapshot_result: Option<Result<egui::TextureHandle, String>>,
}
impl GeometryBench {
    pub(super) fn select(&mut self, source: PathBuf) {
        if self.source == source {
            return;
        }
        self.source = source;
        self.preview.clear();
        self.job = None;
        self.due = self
            .source
            .extension()
            .is_some_and(|e| ["obj", "ply"].iter().any(|v| e.eq_ignore_ascii_case(v)))
            .then(|| Instant::now() + Duration::from_millis(250));
        if self.due.is_none()
            && self
                .source
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("vrmesh"))
        {
            self.preview.message = Some(
                "A .vrmesh is a proxy output. Select its original PLY or OBJ to inspect the model."
                    .into(),
            );
        }
    }
    pub(super) fn tick(&mut self, ctx: &Context) {
        self.preview.tick(ctx);
        if let Some(job) = &self.snapshot_job {
            let result = match job.result.try_recv() {
                Ok(result) => Some(result),
                Err(mpsc::TryRecvError::Disconnected) =>
                    Some(Err("The preview ended without an image.".into())),
                Err(mpsc::TryRecvError::Empty) => None,
            };
            if let Some(result) = result {
                if !job.cancel.load(Ordering::Acquire) {
                    self.snapshot_result = Some(result.map(|pixels| {
                        let size = [pixels.width() as usize, pixels.height() as usize];
                        ctx.load_texture("proxy-rendered-preview",
                            egui::ColorImage::from_rgba_unmultiplied(size, pixels.as_raw()),
                            egui::TextureOptions::LINEAR)
                    }));
                }
                self.snapshot_job = None;
                ctx.request_repaint();
            } else {
                ctx.request_repaint_after(Duration::from_millis(50));
            }
        }
        if let Some(probe) = &self.proxy_probe {
            match probe.result.try_recv() {
                Ok(report) => {
                    if !probe.cancel.load(Ordering::Acquire) {
                        self.proxy_result = Some(report);
                    }
                    self.proxy_probe = None;
                    ctx.request_repaint();
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    if !probe.cancel.load(Ordering::Acquire) {
                        self.proxy_result = Some(Err("The inspection ended without a report.".into()));
                    }
                    self.proxy_probe = None;
                    ctx.request_repaint();
                }
                Err(mpsc::TryRecvError::Empty) => ctx.request_repaint_after(Duration::from_millis(50)),
            }
        }
        if self.preview.loading() {
            return;
        }
        if let Some(due) = self.due {
            if let Some(delay) = due.checked_duration_since(Instant::now()) {
                ctx.request_repaint_after(delay);
            } else {
                self.due = None;
                if let Err(e) = self
                    .preview
                    .open(ctx, Slot::Source, self.source.clone(), None)
                {
                    self.preview.message = Some(e);
                }
            }
        }
    }
    pub(super) fn cancel(&mut self) {
        self.due = None;
        self.preview.cancel();
        self.cancel_proxy();
    }
    pub(super) fn select_proxy(&mut self, path: PathBuf) {
        self.cancel_proxy();
        self.proxy = Some(path);
    }

    pub(super) fn proxy_busy(&self) -> bool {
        self.proxy_probe.is_some()
    }

    pub(super) fn cancel_proxy(&mut self) {
        if let Some(probe) = &self.proxy_probe {
            probe.cancel.store(true, Ordering::Release);
        }
        self.proxy_result = None;
        self.cancel_snapshot();
    }

    pub(super) fn snapshot_busy(&self) -> bool {
        self.snapshot_job.is_some()
    }

    fn cancel_snapshot(&mut self) {
        if let Some(job) = &self.snapshot_job {
            job.cancel.store(true, Ordering::Release);
        }
        self.snapshot_result = None;
    }

    fn render_snapshot(&mut self, renderer: PathBuf, inspector: PathBuf, ctx: &Context) {
        if self.snapshot_busy() || self.proxy_busy() { return; }
        let Some(file) = self.proxy.clone() else { return; };
        self.snapshot_result = None;
        match core::proxy_preview::start(renderer, inspector, file) {
            Ok(job) => self.snapshot_job = Some(job),
            Err(reason) => self.snapshot_result = Some(Err(reason)),
        }
        ctx.request_repaint();
    }

    fn inspect_proxy(&mut self, exe: PathBuf, ctx: &Context) {
        if self.proxy_busy() || self.snapshot_busy() { return; }
        self.cancel_snapshot();
        let Some(path) = self.proxy.clone() else { return; };
        self.proxy_result = None;
        match crate::proxy_info::start(exe, path) {
            Ok(probe) => self.proxy_probe = Some(probe),
            Err(reason) => self.proxy_result = Some(Err(reason)),
        }
        ctx.request_repaint();
    }

    pub(super) fn job_started(&mut self, id: u64) {
        self.job = Some(id);
    }
}
impl App {
    pub(super) fn geometry_workbench(&mut self, ui: &mut Ui) {
        self.utility_workbench_title(ui, "mesh", "Mesh proxy");
        if self.page != Page::Flow(Tool::Mesh) { return; }
        let width = ui.available_width();
        if width >= 780. {
            let controls = (width * 0.325).clamp(315., 440.);
            let gap = 16.;
            let view = width - controls - gap;
            let canvas = (ui.clip_rect().bottom() - ui.next_widget_position().y - 69.).clamp(220., 900.);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                ui.allocate_ui_with_layout(vec2(view, 0.), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(view);
                    self.geometry_preview_host(ui, canvas);
                });
                ui.allocate_ui_with_layout(vec2(controls, 0.), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(controls);
                    self.geometry_controls(ui);
                });
            });
        } else {
            self.geometry_preview_host(ui, (width * 0.55).clamp(195., 365.));
            ui.add_space(7.);
            self.geometry_controls(ui);
        }
    }

    fn geometry_preview_host(&mut self, ui: &mut Ui, canvas: f32) {
        if self.geometry.detached {
            frame(SIDE, 12).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    with_glyph(ui, Glyph::Inspect, "Preview is in its own window", 13., INK);
                    if mesh_icon(ui, "Dock preview", true, |ui, rect, ink| {
                        denoise::draw_viewport_icon(ui, rect, ink, true);
                    }).clicked() {
                        self.geometry.detached = false;
                    }
                });
            });
        } else if self.geometry_panel(ui, canvas, false) {
            self.geometry.detached = true;
        }
    }

    fn geometry_panel(&mut self, ui: &mut Ui, canvas: f32, floating: bool) -> bool {
        let mut move_view = false;
        let mut pick_model = false;
        frame(SIDE, 9).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            let width = ui.available_width();
            let dock = if floating { "Dock preview" } else { "Detach preview" };
            frame(INSET, 5).corner_radius(8).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    let end = 27.;
                    ui.spacing_mut().item_spacing.x = 4.;
                    let tools = (ui.available_width() - end - 4.).max(1.);
                    ui.allocate_ui_with_layout(vec2(tools, 29.), Layout::left_to_right(Align::Center), |ui| {
                        ui.set_width(tools);
                        if width >= 485. {
                            with_glyph(ui, Glyph::Inspect, "Source model", 13., INK);
                            ui.add_space(7.);
                        }
                        let view = &mut self.geometry.preview;
                        view.geometry_display_picker(ui);
                        let has_model = view.has_mesh();
                        let ratio = view.geometry_zoom();
                        for (step, caption, enabled) in [(-1, "Zoom out", ratio > 0.221), (1, "Zoom in", ratio < 4.999)] {
                            if mesh_icon(ui, caption, has_model && enabled, |ui, r, ink| {
                                let c = r.center();
                                let stroke = Stroke::new(1.4, ink);
                                ui.painter().line_segment([c - vec2(4., 0.), c + vec2(4., 0.)], stroke);
                                if step > 0 { ui.painter().line_segment([c - vec2(0., 4.), c + vec2(0., 4.)], stroke); }
                            }).clicked() {
                                view.step_geometry_zoom(step);
                            }
                        }
                        if mesh_glyph(ui, "Fit and reset view", Glyph::Refresh, has_model).clicked() {
                            view.fit_geometry();
                        }
                        if view.loading() {
                            if mesh_glyph(ui, "Cancel preview", Glyph::Stop, true).clicked() { view.cancel(); }
                        } else if !has_model && !floating {
                            pick_model = mesh_glyph(ui, "Choose model", Glyph::Folder, !self.core_picker_busy()).clicked();
                        } else {
                            let _ = mesh_glyph(ui, "Navigation help", Glyph::Info, true)
                                .on_hover_text("Drag to orbit · wheel or +/− to zoom · double-click to fit. X red, Y green, Z blue.");
                        }
                    });
                    ui.allocate_ui_with_layout(vec2(end, 29.), Layout::right_to_left(Align::Center), |ui| {
                        move_view = mesh_icon(ui, dock, true, |ui, rect, ink| {
                            denoise::draw_viewport_icon(ui, rect, ink, floating);
                        }).clicked();
                    });
                });
            });
            ui.add_space(3.);
            self.geometry.preview.show_proxy_model(ui, canvas);
        });
        if pick_model { self.pick(ui.ctx(), Pick::Source(Tool::Mesh)); }
        move_view
    }
    fn geometry_controls(&mut self, ui: &mut Ui) {
        let t = Tool::Mesh;
        let i = idx(t);
        let job_active = self.jobs.iter().any(|r| Some(r.id) == self.geometry.job && r.job.is_some());
        let can_pick = !job_active && !self.core_picker_busy();
        frame(SIDE, 14).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.spacing_mut().item_spacing = vec2(9., 4.);
            with_glyph(ui, Glyph::Folder, "Files", 17., INK);
            ui.add_space(5.);
            with_glyph(ui, Glyph::Source, "Source model", 12., SUB);
            let mut source = self.forms[i].source.clone();
            if export_controls::file_row(ui, "mesh-source", &mut source, "Choose a PLY or OBJ…", true, can_pick, Glyph::Folder) {
                self.pick(ui.ctx(), Pick::Source(t));
            }
            if source != self.forms[i].source { self.set_source(t, source); }
            ui.add_space(4.);
            with_glyph(ui, Glyph::Save, "Output proxy", 12., SUB);
            let mut output = self.forms[i].out.clone();
            if export_controls::file_row(ui, "mesh-output", &mut output, "Choose a .vrmesh…", true, can_pick, Glyph::Save) {
                self.pick(ui.ctx(), Pick::Output(t));
            }
            if output != self.forms[i].out {
                self.forms[i].out = output;
                self.forms[i].auto_name = false;
            }
            ui.add_enabled_ui(!job_active, |ui| {
                if render_controls::check(ui, &mut self.forms[i].auto_name, "Name from source").changed() && self.forms[i].auto_name {
                    self.forms[i].out = suggested(t, &self.forms[i].source);
                }
            });
        });
        let status = self
            .jobs
            .iter()
            .find(|r| Some(r.id) == self.geometry.job)
            .map(|r| (r.state, r.reason.clone()));
        let can_stop = status
            .as_ref()
            .is_some_and(|(state, _)| *state == State::Running);
        let busy = can_stop
            || status
                .as_ref()
                .is_some_and(|(state, _)| *state == State::Stopping);
        let installed = self.tools[i].is_some();
        let ready =
            installed
                && !busy
                && !self.forms[i].out.trim().is_empty()
                && self.geometry.source.extension().is_some_and(|e| {
                    e.eq_ignore_ascii_case("ply") || e.eq_ignore_ascii_case("obj")
                });
        frame(SIDE, 14).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            let mut open_settings = false;
            let actions = |ui: &mut Ui| {
                ui.spacing_mut().item_spacing.x = 12.;
                let action = if busy {
                    use render_controls::ActionState::{Running, Stopping};
                    let (title, state) = if can_stop { ("Stop build", Running) } else { ("Stopping…", Stopping) };
                    render_controls::action(ui, title, state)
                } else {
                    export_controls::export_action(ui, "Build proxy", ready && can_pick)
                };
                if action.clicked() {
                    if can_stop {
                        if let Some(r) = self.jobs.iter_mut().find(|r| Some(r.id) == self.geometry.job)
                            && let Some(j) = &r.job {
                            j.cancel.store(true, Ordering::Release);
                            r.state = State::Stopping;
                        }
                    } else if !busy {
                        self.submit(ui.ctx(), t);
                    }
                }
                if !installed {
                    open_settings = export_controls::secondary_action(ui, "V-Ray installations", Glyph::Chain, 172., true).clicked();
                }
            };
            if installed || ui.available_width() >= 374. { ui.horizontal(actions); }
            else { ui.vertical(actions); }
            if open_settings { self.change(ui.ctx(), Page::Settings); }
            if installed && let Some((state, reason)) = status {
                let text = match state {
                    State::Running => "Building the proxy…",
                    State::Stopping => "Stopping export…",
                    State::Done => "Proxy saved.",
                    State::Cancelled => "Export stopped.",
                    State::Failed => "Could not build the proxy.",
                };
                let ink = if state == State::Failed { WARN } else if state == State::Done { SUCCESS } else { SUB };
                ui.add(Label::new(RichText::new(reason.as_deref().unwrap_or(text)).color(ink).size(11.5)).wrap());
            }
        });
        let converter = self.scan.is_none().then(|| self.tools[i].clone()).flatten();
        let status = if self.geometry.proxy_busy() {
            proxy_info::Status::Reading
        } else {
            match &self.geometry.proxy_result {
                Some(Ok(report)) => proxy_info::Status::Ready(report),
                Some(Err(reason)) => proxy_info::Status::Failed(reason),
                None => proxy_info::Status::Idle,
            }
        };
        match proxy_info::show(ui, self.geometry.proxy.as_deref(), status, converter.is_some()) {
            Some(proxy_info::Action::Browse) => self.pick(ui.ctx(), Pick::ProxyInfo),
            Some(proxy_info::Action::Inspect) => {
                if let Some(exe) = converter.clone() {
                    self.geometry.inspect_proxy(exe, ui.ctx());
                }
            }
            None => {}
        }
        if self.geometry.proxy.is_some() {
            use proxy_preview::{Action, Status};
            let renderer = self.scan.is_none().then(|| self.tools[idx(Tool::Render)].clone()).flatten();
            let status = if self.geometry.snapshot_busy() {
                Status::Rendering
            } else if converter.is_none() || renderer.is_none() {
                Status::Unavailable("The selected V-Ray installation needs Standalone and the proxy tool.")
            } else {
                match &self.geometry.proxy_result {
                    Some(Ok(info)) if info.frames == 1 && info.triangles > 0 && info.bounds.is_some() => {
                        match &self.geometry.snapshot_result {
                            Some(Ok(texture)) => Status::Ready(texture),
                            Some(Err(reason)) => Status::Failed(reason),
                            None => Status::Idle,
                        }
                    }
                    Some(Ok(_)) => Status::Unavailable("Only static proxies with triangles and readable bounds can be rendered."),
                    _ => Status::Unavailable("Inspect the selected proxy first."),
                }
            };
            match proxy_preview::show(ui, status) {
                Some(Action::Render) => {
                    if let (Some(renderer), Some(inspector)) = (renderer, converter) {
                        self.geometry.render_snapshot(renderer, inspector, ui.ctx());
                    }
                }
                Some(Action::Cancel) => self.geometry.cancel_snapshot(),
                None => {}
            }
        }
    }

    pub(super) fn geometry_window(&mut self, ctx: &Context) {
        if !self.geometry.detached {
            return;
        }
        let mut dock = false;
        let mut dropped = None;
        let mut builder = ViewportBuilder::default()
            .with_title("RayKit · Source model")
            .with_inner_size([900., 650.])
            .with_min_inner_size([390., 310.])
            .with_clamp_size_to_monitor_size(true)
            .with_resizable(true)
            .with_transparent(true)
            .with_decorations(false);
        if let Some(icon) = art::app_icon() {
            builder = builder.with_icon(icon);
        }
        ctx.show_viewport_immediate(
            ViewportId::from_hash_of("raykit-geometry-preview"),
            builder,
            |ctx, class| {
                if class == ViewportClass::Embedded {
                    let mut open = true;
                    Window::new("Source model")
                        .open(&mut open)
                        .resizable(true)
                        .default_width(650.)
                        .show(ctx, |ui| {
                            dock |= self.geometry_panel(ui, (ui.available_width() * 0.55).clamp(145., 460.), true);
                        });
                    dock |= !open;
                } else {
                    dock |= ctx.input(|i| i.viewport().close_requested());
                    dropped =
                        ctx.input(|i| i.raw.dropped_files.first().and_then(|f| f.path.clone()));
                    CentralPanel::default()
                        .frame(frame(BG, 13))
                        .show(ctx, |ui| {
                            let root = ctx.screen_rect();
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 7.;
                                let (ico, _) =
                                    ui.allocate_exact_size(vec2(30., 30.), Sense::hover());
                                art::icon(ui, "mesh", ico);
                                let w = (ui.available_width() - 1.).max(14.);
                                let (r, response) =
                                    ui.allocate_exact_size(vec2(w, 35.), Sense::click_and_drag());
                                ui.painter().text(
                                    r.left_center(),
                                    Align2::LEFT_CENTER,
                                    "Source model",
                                    FontId::proportional(18.),
                                    INK,
                                );
                                if response.drag_started() {
                                    ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                                }
                                if response.double_clicked() {
                                    ctx.send_viewport_cmd(ViewportCommand::Maximized(
                                        !ctx.input(|i| i.viewport().maximized.unwrap_or(false)),
                                    ));
                                }

                            });
                            dock |= self.geometry_panel(ui, (root.height() - 106.).max(145.), true);
                            resize_handles(ui, root);
                        });
                }
            },
        );
        if let Some(file) = dropped {
            self.set_source(Tool::Mesh, file.to_string_lossy().into_owned());
        }
        if dock {
            self.geometry.detached = false;
            ctx.request_repaint();
        }
    }
}

fn mesh_glyph(ui: &mut Ui, caption: &str, glyph: Glyph, enabled: bool) -> Response {
    mesh_icon(ui, caption, enabled, |ui, rect, ink| art::glyph(ui, glyph, rect, ink))
}

fn mesh_icon(ui: &mut Ui, caption: &str, enabled: bool, draw: impl FnOnce(&Ui, Rect, Color32)) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(26., 28.), if enabled { Sense::click() } else { Sense::hover() });
    if response.hovered() && enabled {
        ui.painter().rect_filled(rect, 5, SEL);
    }
    if response.has_focus() {
        ui.painter().rect_stroke(rect.shrink(1.), 5, Stroke::new(1., ACCENT), StrokeKind::Inside);
    }
    let ink = if enabled { if response.hovered() { INK } else { SUB } } else { QUIET.gamma_multiply(0.66) };
    draw(ui, Rect::from_center_size(rect.center(), Vec2::splat(16.)), ink);
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, caption));
    if enabled { response.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(caption) }
    else { response.on_hover_text(caption) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires the installed Windows Cinema 4D V-Ray proxy tool"]
    fn geometry_reads_real_proxy_details_and_clears_stale_reports() {
        let ctx = Context::default();
        let mut app = App::new(&ctx);
        app.page = Page::Flow(Tool::Mesh);
        let root = PathBuf::from(std::env::var_os("RAYKIT_CHAOS_TOOLS").expect("V-Ray bundle"));
        let exe = crate::core::discover(Tool::Mesh, Some(&root)).expect("ply2vrmesh");
        let folder = std::env::temp_dir().join(format!("raykit-proxy-panel-{}", std::process::id()));
        fs::create_dir(&folder).unwrap();
        struct Scratch(PathBuf);
        impl Drop for Scratch { fn drop(&mut self) {
            for file in ["a.obj", "Proxy \u{043f}\u{0440}\u{043e}\u{0431}\u{0430}.vrmesh", "bad.vrmesh"] {
                let _ = fs::remove_file(self.0.join(file));
            }
            let _ = fs::remove_dir(&self.0);
        } }
        let temp = Scratch(folder);
        let source = temp.0.join("a.obj");
        let output = temp.0.join("Proxy \u{043f}\u{0440}\u{043e}\u{0431}\u{0430}.vrmesh");
        let invalid = temp.0.join("bad.vrmesh");
        fs::write(&source, "v 0 0 0\nv 2 0 0\nv 2 3 0\nv 0 3 0\nf 1 2 3\nf 1 3 4\n").unwrap();
        fs::write(&invalid, "invalid VRMesh").unwrap();
        let conversion = crate::core::start(Request {
            tool: Tool::Mesh, executable: exe.clone(), input: source, output: output.clone(),
            options: crate::core::Options::default(),
        }).unwrap();
        loop {
            match conversion.events.recv_timeout(Duration::from_secs(15)) {
                Ok(Event::Done(result)) => { assert_eq!(result.unwrap(), output); break; }
                Ok(Event::Log(_)) => {}
                Err(error) => { conversion.cancel.store(true, Ordering::Release); panic!("{error}"); }
            }
        }
        let expected_bytes = fs::read(&output).unwrap();
        let load = |app: &mut App, path| {
            let (tx, rx) = mpsc::channel();
            app.picker = Some(rx);
            tx.send((Pick::ProxyInfo, Some(path))).unwrap();
            app.tick(&ctx);
            assert!(app.geometry.proxy_result.is_none());
            app.geometry.inspect_proxy(exe.clone(), &ctx);
            let until = Instant::now() + Duration::from_secs(25);
            while app.geometry.proxy_busy() {
                assert!(Instant::now() < until, "proxy inspection timed out");
                app.tick(&ctx);
                thread::sleep(Duration::from_millis(5));
            }
        };
        load(&mut app, output.clone());
        let info = app.geometry.proxy_result.as_ref().unwrap().as_ref().unwrap();
        assert_eq!((info.frames, info.voxels, info.triangles), (1, 2, 2));
        assert_eq!(info.preview_triangles, Some(2));
        assert_eq!(info.bounds, Some(([0., 0., 0.], [2., 3., 0.])));
        assert!(!app.viewer.has_mesh());
        assert_eq!(fs::read(output).unwrap(), expected_bytes);
        load(&mut app, invalid.clone());
        assert!(app.geometry.proxy_result.as_ref().unwrap().is_err());
        assert_eq!(fs::read_to_string(invalid).unwrap(), "invalid VRMesh");
        load(&mut app, temp.0.join("missing.vrmesh"));
        assert!(app.geometry.proxy_result.as_ref().unwrap().is_err());
    }

    #[test]
    fn source_loads_into_model_workspace_not_generic_viewer_and_retains_on_dock() {
        let ctx = Context::default();
        ctx.set_embed_viewports(true);
        let mut app = App::new(&ctx);
        app.page = Page::Flow(Tool::Mesh);
        let path = std::env::temp_dir().join(format!(
            "raykit-geometry-docking-{}.obj",
            std::process::id()
        ));
        fs::write(&path, "v 0 0 0\nv 0 1 0\nv 0 0 1\nf 1 2 3\n").unwrap();
        app.set_source(Tool::Mesh, path.to_string_lossy().into_owned());
        app.geometry.due = Some(Instant::now());
        let until = Instant::now() + Duration::from_secs(4);
        while !app.geometry.preview.has_mesh() {
            app.tick(&ctx);
            assert!(Instant::now() < until, "model loader time exceeded");
            assert!(app.geometry.preview.message.is_none());
            thread::sleep(Duration::from_millis(5));
        }
        assert!(!app.viewer.has_mesh());
        for docked in [false, true, false] {
            app.geometry.detached = docked;
            let paint = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1100., 730.))),
                    ..Default::default()
                },
                |c| app.draw(c),
            );
            assert!(app.geometry.preview.has_mesh());
            assert!(app.page == Page::Flow(Tool::Mesh));
            assert!(!paint.shapes.is_empty());
        }
        app.set_source(Tool::Mesh, "unsupported.vrmesh".into());
        assert!(!app.geometry.preview.has_mesh());
        assert!(app.geometry.due.is_none());
        assert!(
            app.geometry
                .preview
                .message
                .as_ref()
                .is_some_and(|m| m.contains("proxy output"))
        );
        fs::remove_file(path).unwrap();
    }
}

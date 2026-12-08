//! Opt-in smoke-test screenshot of this app's rendered egui panel, not the desktop.
use super::*;

pub(super) fn output_arg() -> Option<PathBuf> {
    match std::env::args_os().skip(1).collect::<Vec<_>>().as_slice() {
        [flag, path] if flag == "--capture-vfb-setup-frame" => Some(PathBuf::from(path)),
        _ => None,
    }
}

pub(super) struct VfbCapture {
    app: App,
    output: PathBuf,
    started: Instant,
    requested: bool,
}

impl VfbCapture {
    pub(super) fn new(mut app: App, output: PathBuf) -> Self {
        app.native_vfb.preview_setup();
        Self { app, output, started: Instant::now(), requested: false }
    }
}

impl eframe::App for VfbCapture {
    fn clear_color(&self, visuals: &Visuals) -> [f32; 4] { eframe::App::clear_color(&self.app, visuals) }

    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.app.draw(ctx);
        let screenshot = ctx.input(|i| i.events.iter().find_map(|event| match event {
            egui::Event::Screenshot { image, .. } => Some(image.clone()),
            _ => None,
        }));
        if let Some(frame) = screenshot {
            let [width, height] = frame.size;
            if (650..=2560).contains(&width) && (440..=1600).contains(&height) {
                let data: Vec<u8> = frame.pixels.iter().flat_map(|p| p.to_srgba_unmultiplied()).collect();
                use image::ImageEncoder as _;
                if let Ok(file) = fs::OpenOptions::new().write(true).create_new(true).open(&self.output) {
                    if image::codecs::png::PngEncoder::new(file)
                        .write_image(&data, width as u32, height as u32, image::ExtendedColorType::Rgba8).is_err()
                    {
                        let _ = fs::remove_file(&self.output);
                    }
                }
            }
            ctx.send_viewport_cmd(ViewportCommand::Close);
        } else if self.started.elapsed() > Duration::from_secs(12) {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        } else {
            if !self.requested && self.started.elapsed() >= Duration::from_millis(900) {
                self.requested = true;
                ctx.send_viewport_cmd(ViewportCommand::Screenshot(Default::default()));
            }
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }
}

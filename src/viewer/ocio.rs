//! Optional OpenColorIO 2 display transform. Only bounded thumbnail pixels are
//! staged; this path never rewrites the source, a selected AOV, or a job output.
use super::{LinearFrame, Scratch};
use std::{
    fs, io::Read, path::{Path, PathBuf}, process::{Command, Stdio},
    sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}}, thread, time::{Duration, Instant},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Transform {
    converter: PathBuf,
    config: PathBuf,
    input: String,
    display: String,
    view: String,
}

impl Transform {
    pub(super) fn view_name(&self) -> &str { &self.view }
}

#[derive(Clone, Default)]
pub(super) struct Panel {
    pub config: String,
    pub converter: String,
    pub input: String,
    pub display: String,
    pub view: String,
    pub active: Option<Transform>,
    pub status: Option<String>,
    discovery: Option<(String, Arc<Mutex<Option<Result<Catalog, String>>>>)>,
    pub catalog: Option<Catalog>,
}

#[derive(Clone, Default, Debug)]
pub(super) struct Catalog {
    pub displays: std::collections::BTreeMap<String, Vec<String>>,
    pub spaces: Vec<String>,
    default_display: String,
    default_view: String,
}

impl Catalog {
    fn parse(text: &str) -> Result<Self, String> {
        let mut catalog = Self::default();
        let mut section = "";
        let name = |s: &str| !s.is_empty() && s.len() <= 180 && !s.starts_with('-')
            && !s.chars().any(char::is_control);
        for row in text.lines().map(str::trim).take(4000) {
            if let Some(value) = row.strip_prefix("Default Display: ") {
                if name(value) { catalog.default_display = value.to_owned(); }
            } else if let Some(value) = row.strip_prefix("Default View: ") {
                if name(value) { catalog.default_view = value.to_owned(); }
            } else if row.starts_with("**") {
                section = row;
            } else if section.contains("(Display, View) pairs") {
                if let Some((display, view)) = row.strip_prefix('(').and_then(|r| r.strip_suffix(')'))
                    .and_then(|r| r.split_once(", "))
                    && name(display) && name(view)
                {
                    let views = catalog.displays.entry(display.into()).or_default();
                    if !views.iter().any(|v| v == view) { views.push(view.into()); }
                }
            } else if section == "** ColorSpaces **" && !row.contains("ERROR:") {
                let value = row.strip_suffix(" -- output only").unwrap_or(row);
                if name(value) && !catalog.spaces.iter().any(|space| space == value) {
                    catalog.spaces.push(value.into());
                }
            }
        }
        if catalog.displays.is_empty() && name(&catalog.default_display) && name(&catalog.default_view) {
            catalog.displays.insert(catalog.default_display.clone(), vec![catalog.default_view.clone()]);
        }
        if catalog.displays.is_empty() { Err("ociocheck did not list a display and view. Enter their names manually.".into()) }
        else { Ok(catalog) }
    }
}

fn config_path(s: &str) -> Result<PathBuf, String> {
    let config = PathBuf::from(s.trim());
    let info = fs::metadata(&config).map_err(|_| "Choose an existing local OpenColorIO config.")?;
    if !config.is_absolute() || !info.is_file() || info.len() > 64 * 1024 * 1024
        || !config.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("ocio") || ext.eq_ignore_ascii_case("ocioz"))
    {
        return Err("Choose a local .ocio or .ocioz configuration up to 64 MiB.".into());
    }
    Ok(config)
}

fn on_path(name: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").into_iter().flat_map(|path| std::env::split_paths(&path).collect::<Vec<_>>())
        .filter(|dir| dir.is_absolute()).map(|dir| dir.join(name)).find(|path| path.is_file())
}

fn read_catalog(tool: &Path, config: &Path) -> Result<Catalog, String> {
    let tmp = Scratch::new()?;
    let path = tmp.0.join("catalog.txt");
    let log = fs::File::create(&path).map_err(|e| e.to_string())?;
    let mut command = Command::new(tool);
    command.current_dir(&tmp.0).env_remove("OCIO_ACTIVE_VIEWS").env_remove("OCIO_ACTIVE_DISPLAYS")
        .arg("--iconfig").arg(config).stdin(Stdio::null()).stdout(log).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let mut child = command.spawn().map_err(|e| format!("Can't run ociocheck: {e}"))?;
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        if Instant::now() >= deadline || fs::metadata(&path).is_ok_and(|meta| meta.len() > 1024 * 1024) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Reading the OCIO config exceeded its time or output limit.".into());
        }
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(_)) => return Err("ociocheck could not validate this config. Check OCIO version and LUT paths.".into()),
            Ok(None) => thread::sleep(Duration::from_millis(35)),
            Err(e) => { let _ = child.kill(); let _ = child.wait(); return Err(e.to_string()); }
        }
    }
    let mut text = String::new();
    fs::File::open(path).and_then(|file| file.take(1024 * 1024).read_to_string(&mut text))
        .map_err(|e| format!("Can't read OCIO display options: {e}"))?;
    Catalog::parse(&text)
}

impl Panel {
    pub fn discover(&mut self, ctx: &eframe::egui::Context) {
        self.status = None;
        let job = (|| {
            let config = config_path(&self.config)?;
            let name = if cfg!(windows) { "ociocheck.exe" } else { "ociocheck" };
            let adjacent = Path::new(self.converter.trim()).parent().filter(|p| p.is_absolute())
                .map(|p| p.join(name)).filter(|p| p.is_file());
            let checker = adjacent.or_else(|| on_path(name))
                .ok_or("ociocheck was not found. Install it beside ocioconvert, or enter the names manually.")?;
            let outcome = Arc::new(Mutex::new(None));
            let worker = Arc::clone(&outcome);
            let ctx = ctx.clone();
            thread::Builder::new().name("raykit-ocio-catalog".into()).spawn(move || {
                let result = read_catalog(&checker, &config);
                if let Ok(mut guard) = worker.lock() { *guard = Some(result); }
                ctx.request_repaint();
            }).map_err(|e| e.to_string())?;
            Ok::<_, String>(outcome)
        })();
        match job {
            Ok(job) => self.discovery = Some((self.config.clone(), job)),
            Err(error) => self.status = Some(error),
        }
    }

    pub fn busy(&self) -> bool { self.discovery.is_some() }

    pub fn poll_catalog(&mut self) {
        let Some((request, state)) = self.discovery.as_ref() else { return; };
        let result = state.try_lock().ok().and_then(|guard| guard.clone());
        if let Some(result) = result {
            let matches = *request == self.config;
            self.discovery = None;
            if !matches { return; }
            match result {
                Ok(catalog) => {
                    if !catalog.displays.contains_key(&self.display) { self.display = catalog.default_display.clone(); }
                    if !catalog.displays.get(&self.display).is_some_and(|views| views.contains(&self.view)) {
                        self.view = catalog.displays.get(&self.display).and_then(|v| v.first()).cloned().unwrap_or_default();
                    }
                    if catalog.displays.get(&self.display).is_some_and(|v| v.contains(&catalog.default_view)) {
                        self.view = catalog.default_view.clone();
                    }
                    self.catalog = Some(catalog);
                    self.status = None;
                }
                Err(error) => self.status = Some(error),
            }
        }
    }

    pub fn transform(&self) -> Result<Transform, String> {
        let config = config_path(&self.config)?;
        let named = |value: &str, caption: &str| {
            let value = value.trim();
            if value.is_empty() || value.len() > 180 || value.starts_with('-') || value.chars().any(char::is_control) {
                Err(format!("Enter the exact {caption} name from your config."))
            } else { Ok(value.to_owned()) }
        };
        let base_name = if cfg!(windows) { "ocioconvert.exe" } else { "ocioconvert" };
        let converter = if self.converter.trim().is_empty() {
            on_path(base_name).ok_or(
                "OpenColorIO 2 ocioconvert was not found on PATH. Choose the executable from your OCIO installation.",
            )?
        } else {
            let path = PathBuf::from(self.converter.trim());
            if !path.is_absolute() || !path.is_file()
                || !path.file_name().is_some_and(|name| name.eq_ignore_ascii_case(base_name)) {
                return Err(format!("Choose the installed {base_name} executable."));
            }
            path
        };
        Ok(Transform {
            converter, config, input: named(&self.input, "input color space")?,
            display: named(&self.display, "display")?, view: named(&self.view, "view")?,
        })
    }
}

fn code(value: f32) -> u8 {
    if value.is_finite() { (255. * value.clamp(0., 1.)).round() as u8 } else { 0 }
}

impl Transform {
    pub fn apply(&self, input: LinearFrame, ev: i8, stop: &AtomicBool) -> Result<Vec<u8>, String> {
        let ([w, h], values) = input;
        if w == 0 || h == 0 || w.max(h) > super::exr_layers::PREVIEW_EDGE || values.len() != w * h * 4 {
            return Err("OCIO can only process a decoded RayKit thumbnail.".into());
        }
        if stop.load(Ordering::Acquire) { return Err("Display transform cancelled.".into()); }
        let tmp = Scratch::new()?;
        let source = tmp.0.join("linear.exr");
        let result = tmp.0.join("display.exr");
        let log = tmp.0.join("ocioconvert.log");
        let scale = 2_f32.powi(i32::from(ev.clamp(-6, 6)));
        let input_image = image::Rgb32FImage::from_fn(w as u32, h as u32, |x, y| {
            let i = (y as usize * w + x as usize) * 4;
            let rgb = std::array::from_fn(|ch| {
                let value = values[i + ch] * scale;
                if value.is_finite() { value } else { 0. }
            });
            image::Rgb(rgb)
        });
        input_image.save(&source).map_err(|e| format!("Can't write OCIO thumbnail: {e}"))?;
        drop(input_image);
        if stop.load(Ordering::Acquire) { return Err("Display transform cancelled.".into()); }
        let error_log = fs::File::create(&log).map_err(|e| e.to_string())?;
        let mut command = Command::new(&self.converter);
        command.current_dir(&tmp.0).env("OCIO", &self.config)
            .env_remove("OCIO_ACTIVE_DISPLAYS").env_remove("OCIO_ACTIVE_VIEWS")
            .arg("--view").arg(&source).arg(&self.input).arg(&result).arg(&self.display).arg(&self.view)
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(error_log);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }
        let mut child = command.spawn().map_err(|e| format!("Can't start ocioconvert: {e}"))?;
        let deadline = Instant::now() + Duration::from_secs(20);
        let status = loop {
            let exceeded = [&log, &result].into_iter().any(|p| fs::metadata(p).is_ok_and(|info|
                info.len() > if p == &log { 1024 * 1024 } else { 64 * 1024 * 1024 }));
            if stop.load(Ordering::Acquire) || Instant::now() >= deadline || exceeded {
                let _ = child.kill();
                let _ = child.wait();
                return Err("OCIO display transform was cancelled, timed out, or exceeded its output budget.".into());
            }
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => thread::sleep(Duration::from_millis(35)),
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("Can't wait for ocioconvert: {e}"));
                }
            }
        };
        if !status.success() {
            let mut details = String::new();
            if let Ok(file) = fs::File::open(log) {
                let _ = file.take(768).read_to_string(&mut details);
            }
            let details: String = details.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
            return Err(format!("OCIO could not apply this configuration ({status}). {}", details.trim()));
        }
        let decoded = checked_output(&result, [w as u32, h as u32])?;
        // OCIO returns display-encoded RGB. Do not apply the sRGB transfer
        // function again. The preview alpha is always taken from the source.
        let mut display = Vec::with_capacity(values.len());
        for (rgb, rgba) in decoded.as_raw().chunks_exact(3).zip(values.chunks_exact(4)) {
            display.extend([code(rgb[0]), code(rgb[1]), code(rgb[2]), code(rgba[3])]);
        }
        Ok(display)
    }
}

fn checked_output(path: &Path, size: [u32; 2]) -> Result<image::Rgb32FImage, String> {
    let info = fs::symlink_metadata(path).map_err(|_| "OCIO produced no preview image.")?;
    if !info.is_file() || info.len() > 64 * 1024 * 1024 {
        return Err("OCIO output is not a bounded preview image.".into());
    }
    let mut reader = image::ImageReader::open(path).map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(size[0]);
    limits.max_image_height = Some(size[1]);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().map_err(|e| format!("Can't decode OCIO output: {e}"))?;
    if [image.width(), image.height()] != size { return Err("OCIO changed the thumbnail dimensions.".into()); }
    Ok(image.to_rgb32f())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_pairs_displays_with_their_own_views() {
        let values = Catalog::parse(concat!(
            "Default Display: sRGB - Display
",
            "Default View: ACES 2.0 (SDR)
",
            "** (Display, View) pairs **
",
            "(sRGB - Display, ACES 2.0 (SDR))
",
            "(sRGB - Display, Raw)
",
            "(P3, Cinema (48 nits))
",
            "** ColorSpaces **
",
            "ACEScg
ACES2065-1
",
        )).unwrap();
        assert_eq!(values.default_view, "ACES 2.0 (SDR)");
        assert_eq!(values.displays["sRGB - Display"], ["ACES 2.0 (SDR)", "Raw"]);
        assert_eq!(values.displays["P3"], ["Cinema (48 nits)"]);
        assert_eq!(values.spaces, ["ACEScg", "ACES2065-1"]);
        assert!(Catalog::parse("No usable configuration").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn display_transform_stages_a_thumbnail_and_keeps_alpha_without_a_second_transfer() {
        use std::{os::unix::fs::PermissionsExt, sync::Arc};
        let tmp = Scratch::new().unwrap();
        let cfg = tmp.0.join("ACES sample.ocio");
        fs::write(&cfg, "fixture").unwrap();
        let exe = tmp.0.join("ocioconvert");
        fs::write(&exe, r#"#!/bin/sh
test "$1" = --view && test "$3" = "ACEScg" && test "$5" = "sRGB" && test "$6" = "ACES 1.0 SDR" || exit 3
test -f "$OCIO" || exit 4
cp -- "$2" "$4"
"#).unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
        let form = Panel {
            config: cfg.to_string_lossy().into(), converter: exe.to_string_lossy().into(),
            input: "ACEScg".into(), display: "sRGB".into(), view: "ACES 1.0 SDR".into(), ..Default::default()
        };
        let transform = form.transform().unwrap();
        let stop = AtomicBool::new(false);
        let input = ([1, 1], Arc::from([0.25f32, 0.125, 0.5, 0.3]));
        assert_eq!(transform.apply(input, 1, &stop).unwrap(), [128, 64, 255, 77]);
        assert_eq!(fs::read_to_string(cfg).unwrap(), "fixture");
    }
}

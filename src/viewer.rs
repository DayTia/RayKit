//! In-process previews. No vendor GUI, socket, or external image viewer is used.
mod exr_layers;
mod layer_ui;
use layer_ui::PreviewLayer;
mod exposure;
mod exposure_ui;
mod geometry;
mod proxy_companion;
mod navigation;
mod navigation_ui;
mod ocio;
use crate::core::{self, Event, Options, Request, Tool};
use crate::exr_windows::PreviewLayers;
use eframe::egui::{Color32 as C, *};
use std::{
    fs,
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

const MAX_BYTES: u64 = 128 * 1024 * 1024;
const MAX_PIXELS: u64 = 20_000_000;
const MAX_VERTICES: usize = 1_500_000;
const MAX_POINTS: usize = 12_000;
const MAX_EDGES: usize = geometry::MAX_POLYGON_INDICES;
const HERO: C = C::from_rgb(101, 192, 246);
const CANVAS: C = C::from_rgb(14, 19, 26);
type P = [f32; 3];
#[derive(Default)]
pub struct Cloud {
    pub points: Vec<P>,
    pub edges: Vec<(usize, usize)>,
    pub triangles: Vec<[usize; 3]>,
    pub vertices: usize,
    pub faces: usize,
    polygons: Vec<Vec<usize>>,
    polygon_indices: usize,
    reduced: bool,
    unfilled: usize,
    proxy_companion: bool,
}
fn normalize(points: &mut [P]) -> Result<(), String> {
    if points.is_empty() {
        return Err("No vertices found.".into());
    }
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for p in points.iter() {
        for a in 0..3 {
            if !p[a].is_finite() {
                return Err("Non-finite vertex position.".into());
            }
            min[a] = min[a].min(p[a]);
            max[a] = max[a].max(p[a]);
        }
    }
    let dim = (0..3)
        .map(|a| max[a] as f64 - min[a] as f64)
        .fold(0f64, f64::max)
        .max(f64::EPSILON);
    for p in points {
        for a in 0..3 {
            p[a] = ((2. * p[a] as f64 - (max[a] as f64 + min[a] as f64)) / dim) as f32
        }
    }
    Ok(())
}
fn vertex_num(s: &str) -> Result<f32, String> {
    s.parse::<f32>()
        .ok()
        .filter(|x| x.is_finite())
        .ok_or("Invalid vertex position.".into())
}
fn prepare_mesh(mut cloud: Cloud) -> Result<Cloud, String> {
    normalize(&mut cloud.points)?;
    cloud.vertices = cloud.points.len();
    let step = cloud.vertices.div_ceil(MAX_POINTS).max(1);
    cloud.reduced |= step > 1;
    if cloud.reduced {
        cloud.points = cloud.points.iter().step_by(step).copied().collect();
        cloud.edges.clear();
        cloud.polygons.clear();
        return Ok(cloud);
    }
    let polygons = std::mem::take(&mut cloud.polygons);
    for ids in polygons {
        if ids.iter().any(|&i| i >= cloud.vertices) {
            return Err("A face references a vertex that does not exist.".into());
        }
        // Keep the original outlines (not generated triangulation diagonals).
        for (&a, &b) in ids.iter().zip(ids.iter().cycle().skip(1)) {
            if a != b {
                cloud.edges.push((a.min(b), a.max(b)));
            }
        }
        if !geometry::triangulate(&ids, &cloud.points, &mut cloud.triangles) {
            cloud.unfilled += 1;
        }
        if cloud.triangles.len() > geometry::MAX_TRIANGLES || cloud.edges.len() > MAX_EDGES {
            cloud.reduced = true;
            cloud.triangles.clear();
            cloud.edges.clear();
            break;
        }
    }
    if cloud.unfilled > 0 {
        // A partially filled model could conceal missing geometry. Wire mode
        // keeps the authored outlines without inventing opaque surfaces.
        cloud.triangles.clear();
    }
    cloud.edges.sort_unstable();
    cloud.edges.dedup();
    Ok(cloud)
}
fn bounded_line(r: &mut impl BufRead, buf: &mut String) -> Result<usize, String> {
    buf.clear();
    let n = (&mut *r)
        .take(65537)
        .read_line(buf)
        .map_err(|_| "Invalid text in geometry file.")?;
    if n > 65536 {
        return Err("A line exceeds the preview safety limit.".into());
    }
    Ok(n)
}
fn face(g: &mut Cloud, indices: Vec<usize>) {
    g.faces += 1;
    if g.reduced {
        return;
    }
    g.polygon_indices += indices.len();
    if g.polygon_indices > geometry::MAX_POLYGON_INDICES || g.faces > geometry::MAX_TRIANGLES {
        g.reduced = true;
        g.polygons.clear();
    } else {
        g.polygons.push(indices);
    }
}
#[cfg(test)]
fn obj(r: &mut impl BufRead) -> Result<Cloud, String> {
    parse_obj(r, &AtomicBool::new(false))
}
fn parse_obj(r: &mut impl BufRead, cancel: &AtomicBool) -> Result<Cloud, String> {
    let mut g = Cloud::default();
    let mut line = String::new();
    while bounded_line(r, &mut line)? > 0 {
        if cancel.load(Ordering::Relaxed) {
            return Err("Preview cancelled.".into());
        }
        let mut words = line.split('#').next().unwrap_or("").split_whitespace();
        match words.next() {
            Some("v") => {
                if g.points.len() >= MAX_VERTICES {
                    return Err("Mesh exceeds the interactive preview limit.".into());
                }
                let mut p = [0.; 3];
                for a in &mut p {
                    *a = vertex_num(words.next().ok_or("Incomplete OBJ vertex.")?)?
                }
                g.points.push(p);
            }
            Some("f") => {
                let mut ids = Vec::new();
                for w in words.take(4097) {
                    let i = w
                        .split('/')
                        .next()
                        .unwrap_or("")
                        .parse::<isize>()
                        .map_err(|_| "Invalid OBJ face.")?;
                    let ix = if i > 0 {
                        i - 1
                    } else if i < 0 {
                        g.points.len() as isize + i
                    } else {
                        return Err("OBJ indices start at 1.".into());
                    };
                    ids.push(usize::try_from(ix).map_err(|_| "Invalid relative OBJ face index.")?);
                }
                if ids.len() > 4096 {
                    return Err("OBJ face exceeds the preview limit.".into());
                }
                face(&mut g, ids);
            }
            _ => (),
        }
    }
    prepare_mesh(g)
}
#[derive(Clone, Copy)]
enum Num {
    I8,
    U8,
    I16,
    U16,
    I32,
    U32,
    F32,
    F64,
}
fn typ(t: &str) -> Result<Num, String> {
    match t {
        "char" | "int8" => Ok(Num::I8),
        "uchar" | "uint8" => Ok(Num::U8),
        "short" | "int16" => Ok(Num::I16),
        "ushort" | "uint16" => Ok(Num::U16),
        "int" | "int32" => Ok(Num::I32),
        "uint" | "uint32" => Ok(Num::U32),
        "float" | "float32" => Ok(Num::F32),
        "double" | "float64" => Ok(Num::F64),
        _ => Err("Unsupported PLY scalar type.".into()),
    }
}
#[derive(Clone, Copy, PartialEq)]
enum Enc {
    Ascii,
    Le,
    Be,
}
fn number(r: &mut impl Read, t: Num, fmt: Enc) -> Result<f64, String> {
    macro_rules! n {
        ($kind:ty,$len:literal) => {{
            let mut b = [0; $len];
            r.read_exact(&mut b).map_err(|_| "Truncated binary PLY.")?;
            if fmt == Enc::Le {
                <$kind>::from_le_bytes(b) as f64
            } else {
                <$kind>::from_be_bytes(b) as f64
            }
        }};
    }
    Ok(match t {
        Num::I8 => n!(i8, 1),
        Num::U8 => n!(u8, 1),
        Num::I16 => n!(i16, 2),
        Num::U16 => n!(u16, 2),
        Num::I32 => n!(i32, 4),
        Num::U32 => n!(u32, 4),
        Num::F32 => n!(f32, 4),
        Num::F64 => n!(f64, 8),
    })
}
fn count(f: f64, max: usize) -> Result<usize, String> {
    if f.is_finite() && f >= 0. && f.fract() == 0. && f <= max as f64 {
        Ok(f as usize)
    } else {
        Err("Invalid PLY count or index.".into())
    }
}
struct Elem {
    name: String,
    count: usize,
    props: Vec<(String, Num, Option<Num>)>,
}
#[cfg(test)]
fn ply(r: &mut impl BufRead) -> Result<Cloud, String> {
    parse_ply(r, &AtomicBool::new(false))
}
fn parse_ply(r: &mut impl BufRead, cancel: &AtomicBool) -> Result<Cloud, String> {
    let mut line = String::new();
    bounded_line(r, &mut line)?;
    if line.trim() != "ply" {
        return Err("Not a PLY file.".into());
    }
    let mut enc = None;
    let mut schema: Vec<Elem> = vec![];
    let mut header_len = 0;
    loop {
        let n = bounded_line(r, &mut line)?;
        header_len += n;
        if n == 0 || header_len > 128 * 1024 {
            return Err("Incomplete or oversized PLY header.".into());
        }
        let w: Vec<_> = line.split_whitespace().collect();
        match w.as_slice() {
            ["end_header"] => break,
            ["format", f, "1.0"] => {
                enc = Some(match *f {
                    "ascii" => Enc::Ascii,
                    "binary_little_endian" => Enc::Le,
                    "binary_big_endian" => Enc::Be,
                    _ => return Err("Unknown PLY encoding.".into()),
                })
            }
            ["element", name, n] => {
                let c = n
                    .parse::<usize>()
                    .map_err(|_| "Invalid PLY element count.")?;
                if c > MAX_VERTICES || schema.len() >= 64 {
                    return Err("PLY exceeds the interactive preview limit.".into());
                }
                schema.push(Elem {
                    name: name.to_string(),
                    count: c,
                    props: vec![],
                })
            }
            ["property", t, name] => schema
                .last_mut()
                .ok_or("PLY property outside an element.")?
                .props
                .push((name.to_string(), typ(t)?, None)),
            ["property", "list", ct, it, name] => schema
                .last_mut()
                .ok_or("PLY property outside an element.")?
                .props
                .push((name.to_string(), typ(it)?, Some(typ(ct)?))),
            ["comment", ..] | ["obj_info", ..] | [] => (),
            _ => return Err("Unsupported PLY header.".into()),
        }
    }
    let fmt = enc.ok_or("Missing PLY format.")?;
    let mut g = Cloud::default();
    for e in &schema {
        if e.props.is_empty() || e.props.len() > 128 {
            return Err("Invalid PLY property layout.".into());
        }
        if e.name == "vertex"
            && !["x", "y", "z"]
                .iter()
                .all(|k| e.props.iter().any(|(n, _, l)| n == k && l.is_none()))
        {
            return Err("PLY is missing x/y/z coordinates.".into());
        }
        if e.name == "vertex" && g.points.len() + e.count > MAX_VERTICES {
            return Err("PLY exceeds the interactive preview limit.".into());
        }
        for row in 0..e.count {
            if row % 1024 == 0 && cancel.load(Ordering::Relaxed) {
                return Err("Preview cancelled.".into());
            }
            if fmt == Enc::Ascii && bounded_line(r, &mut line)? == 0 {
                return Err("Truncated ASCII PLY.".into());
            }
            let mut words = line.split_whitespace();
            let mut val = |t| -> Result<f64, String> {
                if fmt == Enc::Ascii {
                    words
                        .next()
                        .ok_or("Missing scalar in PLY.")?
                        .parse::<f64>()
                        .map_err(|_| "Invalid PLY number.".into())
                } else {
                    number(r, t, fmt)
                }
            };
            let mut p = [0.; 3];
            let mut ids = Vec::new();
            for (name, t, l) in &e.props {
                if let Some(ct) = l {
                    let n = count(val(*ct)?, 4096)?;
                    for _ in 0..n {
                        let x = val(*t)?;
                        if e.name == "face" && (name == "vertex_indices" || name == "vertex_index")
                        {
                            ids.push(count(x, MAX_VERTICES)?);
                        }
                    }
                } else {
                    let x = val(*t)?;
                    if e.name == "vertex" {
                        if let Some(a) = ["x", "y", "z"].iter().position(|k| *k == name.as_str()) {
                            p[a] = x as f32
                        }
                    }
                }
            }
            if e.name == "vertex" {
                g.points.push(p)
            } else if e.name == "face" {
                face(&mut g, ids)
            }
        }
    }
    prepare_mesh(g)
}

#[derive(Debug)]
struct VrimgPasses {
    converter: PathBuf,
    channels: Vec<crate::core::vrimg_info::Channel>,
}

impl VrimgPasses {
    fn beauty_pass(&self) -> Option<crate::vrimg_export::PassName> {
        // Single-channel extraction discards alpha. Keep the combined EXR
        // path when alpha is available so Beauty remains faithful.
        if self.channels.iter().any(|p| p.name.eq_ignore_ascii_case("alpha") || p.name.eq_ignore_ascii_case("a")) {
            return None;
        }
        self.channels.iter().find(|p| p.name.eq_ignore_ascii_case("RGB color"))
            .and_then(|p| crate::vrimg_export::PassName::new(&p.name))
    }
}

struct Pixels {
    vrimg: Option<Arc<VrimgPasses>>,
    exr_passes: Arc<[exr_layers::Pass]>,
    pending_exposure: Option<(i8, Vec<u8>)>,
    layers: PreviewLayers,
    rgba: Vec<u8>,
    size: [usize; 2],
    original: [u32; 2],
    linear: Option<Arc<[f32]>>,
}
enum Decoded {
    Image(Pixels),
    Mesh(Cloud),
}
fn decode(path: &Path, cancel: &AtomicBool) -> Result<Decoded, String> {
    let meta = fs::metadata(path).map_err(|_| "File could not be opened.".to_string())?;
    if !meta.is_file() {
        return Err("Choose a regular file to preview.".into());
    }
    if cancel.load(Ordering::Acquire) {
        return Err("Preview cancelled.".into());
    }
    let ext = path.extension().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
    if ext == "exr" {
        let layout = fs::File::open(path).and_then(crate::exr_windows::preview_layout);
        match layout {
            Ok((original, layers)) if meta.len() > MAX_BYTES
                || u64::from(original[0]) * u64::from(original[1]) > MAX_PIXELS => {
                let size = exr_layers::thumbnail_size(original);
                let values = exr_layers::decode(path, original, size, cancel, ["R", "G", "B", "A"])?;
                return Ok(Decoded::Image(Pixels {
                    vrimg: None,
                    exr_passes: Arc::from(exr_layers::list_passes(path)),
                    pending_exposure: None,
                    layers,
                    rgba: exposure::rgba_for_display(&values, 0),
                    size,
                    original,
                    linear: Some(Arc::from(values)),
                }));
            }
            Err(e) if meta.len() > MAX_BYTES => return Err(format!("Large EXR preview needs a flat, single-part RGB EXR: {e}")),
            _ => {}
        }
    } else if meta.len() > MAX_BYTES {
        return Err("Preview for this format accepts files up to 128 MiB. Conversion is independent of this limit.".into());
    }
    if ext == "vrmesh" {
        return proxy_companion::load(path, cancel).map(Decoded::Mesh);
    }
    if ext == "obj" || ext == "ply" {
        let f = fs::File::open(path).map_err(|e| e.to_string())?;
        let mut r = BufReader::new(f);
        return Ok(Decoded::Mesh(if ext == "obj" {
            parse_obj(&mut r, cancel)?
        } else {
            parse_ply(&mut r, cancel)?
        }));
    }
    if ![
        "png", "jpg", "jpeg", "exr", "tif", "tiff", "tga", "bmp", "hdr",
    ]
    .contains(&ext.as_str())
    {
        return Err(match ext.as_str(){
        "vrimg"=>"Extract an OpenEXR copy first. RayKit does not interpret proprietary VRIMG pixels.",

        _=>"Choose PNG, JPEG, OpenEXR, PLY or OBJ for preview."}.into());
    }
    let (w, h) = image::ImageReader::open(path)
        .map_err(|e| e.to_string())?
        .into_dimensions()
        .map_err(|e| e.to_string())?;
    if w == 0 || h == 0 || w as u64 * h as u64 > MAX_PIXELS {
        return Err("Image exceeds the 20 megapixel preview budget.".into());
    }
    let mut reader = image::ImageReader::open(path).map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(384 * 1024 * 1024);
    reader.limits(limits);
    let img = reader
        .decode()
        .map_err(|e| format!("Cannot decode this image: {e}"))?;
    let img = if w.max(h) > 1536 {
        img.thumbnail(1536, 1536)
    } else {
        img
    };
    let size = [img.width() as usize, img.height() as usize];
    let linear: Option<Arc<[f32]>> =
        matches!(ext.as_str(), "exr" | "hdr").then(|| Arc::from(img.to_rgba32f().into_raw()));
    let rgba = if let Some(ref values) = linear {
        exposure::rgba_for_display(values, 0)
    } else {
        img.to_rgba8().into_raw()
    };
    Ok(Decoded::Image(Pixels {
        vrimg: None,
        exr_passes: if ext == "exr" { Arc::from(exr_layers::list_passes(path)) } else { Arc::from([]) },
        pending_exposure: None,
        layers: if ext == "exr" {
            crate::exr_windows::preview_layers(path).unwrap_or_default()
        } else {
            PreviewLayers::default()
        },
        rgba,
        size,
        original: [w, h],
        linear,
    }))
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Slot {
    Source,
    Result,
}
/// A uniquely-created directory owned by this preview. Never remove a caller-supplied path.
struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Result<Self, String> {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir();
        for _ in 0..100 {
            let p = root.join(format!(
                "raykit-preview-{}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_nanos(),
                SERIAL.fetch_add(1, Ordering::Relaxed)
            ));
            let b = fs::DirBuilder::new();
            #[cfg(unix)]
            let b = {
                use std::os::unix::fs::DirBuilderExt;
                let mut restrictive = b;
                restrictive.mode(0o700);
                restrictive
            };
            match b.create(&p) {
                Ok(()) => return Ok(Self(p)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.to_string()),
            }
        }
        Err("Cannot reserve a temporary preview directory.".into())
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn preview(
    path: &Path,
    extractor: Option<PathBuf>,
    cancel: &AtomicBool,
) -> Result<Decoded, String> {
    let is_vrimg = path
        .extension()
        .is_some_and(|v| v.eq_ignore_ascii_case("vrimg"));
    if !is_vrimg {
        return decode(path, cancel);
    }
    let executable = extractor.ok_or(
        "VRIMG preview needs the VRIMG to OpenEXR utility. Connect its folder in Settings first.",
    )?;
    let available = match core::vrimg_info::start(executable.clone(), path.to_owned()) {
        Ok(inspection) => loop {
            if cancel.load(Ordering::Acquire) {
                inspection.cancel.store(true, Ordering::Release);
                return Err("Preview cancelled.".into());
            }
            match inspection.result.recv_timeout(Duration::from_millis(75)) {
                Ok(result) => break result.ok(),
                Err(mpsc::RecvTimeoutError::Disconnected) => break None,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        },
        Err(_) => None,
    };
    let vrimg = available.map(|metadata| Arc::new(VrimgPasses {
        converter: executable.clone(),
        channels: metadata.channels.into_iter()
            .filter(|channel| crate::vrimg_export::PassName::new(&channel.name).is_some())
            .collect(),
    }));
    // Prefer a single Beauty extraction to an on-disk copy of every AOV.
    let beauty = vrimg.as_deref().and_then(VrimgPasses::beauty_pass);
    let mut frame = match convert_vrimg_preview(path, executable.clone(), beauty.clone(), cancel) {
        Err(_) if beauty.is_some() && !cancel.load(Ordering::Acquire) =>
            convert_vrimg_preview(path, executable, None, cancel)?,
        result => result?,
    };
    if let Decoded::Image(image) = &mut frame { image.vrimg = vrimg; image.exr_passes = Arc::from([]); }
    Ok(frame)
}

fn convert_vrimg_preview(
    path: &Path,
    executable: PathBuf,
    pass: Option<crate::vrimg_export::PassName>,
    cancel: &AtomicBool,
) -> Result<Decoded, String> {
    let metadata = fs::metadata(path).map_err(|e| format!("Cannot read source: {e}"))?;
    if !metadata.is_file() {
        return Err("Choose a regular VRIMG file to preview.".into());
    }
    if cancel.load(Ordering::Acquire) {
        return Err("Preview cancelled.".into());
    }
    let temp = Scratch::new()?;
    let destination = temp.0.join("frame.exr");
    let job = core::start(Request {
        tool: Tool::Vrimg,
        input: path.to_path_buf(),
        output: destination,
        executable,
        options: Options {
            vrimg_export: crate::vrimg_export::Export { pass, ..Default::default() },
            ..Default::default()
        },
    })?;
    loop {
        if cancel.load(Ordering::Acquire) {
            job.cancel.store(true, Ordering::Release);
        }
        match job.events.recv_timeout(Duration::from_millis(100)) {
            Ok(Event::Done(Ok(_))) if cancel.load(Ordering::Acquire) => {
                return Err("Preview cancelled.".into());
            }
            Ok(Event::Done(Ok(result))) => return decode(&result, cancel),
            Ok(Event::Done(Err(e))) => {
                return Err(format!("Could not extract the VRIMG preview: {e}"));
            }
            Ok(Event::Log(_)) | Err(mpsc::RecvTimeoutError::Timeout) => (),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err("VRIMG preview extraction stopped unexpectedly.".into());
            }
        }
    }
}

struct Loaded {
    path: PathBuf,
    content: Content,
}
enum Content {
    Image(PreviewImage),
    Mesh(Cloud),
}
struct PreviewImage {
    vrimg: Option<Arc<VrimgPasses>>,
    exr_passes: Arc<[exr_layers::Pass]>,
    layers: PreviewLayers,
    layer: PreviewLayer,
    base: TextureHandle,
    adjusted: Option<TextureHandle>,
    original: [u32; 2],
    size: [usize; 2],
    linear: Option<Arc<[f32]>>,
}
impl PreviewImage {
    fn color_pass(&self) -> bool {
        match self.layer {
            PreviewLayer::Exr(i) => self.exr_passes.get(i).is_some_and(|pass| pass.color),
            PreviewLayer::Vrimg(i) => self.vrimg.as_ref().and_then(|v| v.channels.get(i))
                .is_some_and(|pass| {
                    let kind = pass.kind.to_ascii_lowercase();
                    kind.contains("color") && !exr_layers::data_pass_name(&pass.name)
                }),
            PreviewLayer::Beauty | PreviewLayer::Denoiser | PreviewLayer::Effects => true,
        }
    }

    fn texture(&self) -> &TextureHandle {
        self.adjusted.as_ref().unwrap_or(&self.base)
    }
}
type LinearFrame = ([usize; 2], Arc<[f32]>);
type DisplayFrames = [Option<ColorImage>; 2];

#[derive(Default)]
struct Exposure {
    wanted: i8,
    applied: i8,
    generation: u64,
    dirty: bool,
    pending: Option<mpsc::Receiver<(u64, i8, Result<DisplayFrames, String>)>>,
    cancel: Option<Arc<AtomicBool>>,
}
struct Pending {
    switch_layer: Option<PreviewLayer>,
    rx: mpsc::Receiver<Result<Decoded, String>>,
    slot: Slot,
    path: PathBuf,
    cancel: Arc<AtomicBool>,
}
pub struct Viewer {
    a: Option<Loaded>,
    b: Option<Loaded>,
    pending: Option<Pending>,
    next: Option<(PathBuf, Option<PathBuf>)>,
    pub message: Option<String>,
    split: f32,
    allow_doubled_result: bool,
    preserve_view_on_load: bool,
    geometry: geometry::View,
    exposure: Exposure,
    ocio: ocio::Panel,
    navigation: navigation::Navigation,
}
impl Default for Viewer {
    fn default() -> Self {
        Self {
            a: None,
            b: None,
            pending: None,
            next: None,
            message: None,
            split: 0.5,
            allow_doubled_result: false,
            preserve_view_on_load: false,
            geometry: geometry::View::default(),
            exposure: Exposure::default(),
            ocio: ocio::Panel::default(),
            navigation: navigation::Navigation::default(),
        }
    }
}
fn compatible_frames(a: [u32; 2], b: [u32; 2], allow_doubled: bool) -> bool {
    a == b
        || (allow_doubled && a[0].checked_mul(2) == Some(b[0]) && a[1].checked_mul(2) == Some(b[1]))
}
impl Viewer {
    pub fn for_sequence() -> Self {
        let mut viewer = Self::default();
        viewer.preserve_view_on_load = true;
        viewer
    }

    pub fn set_sequence_navigation(&mut self, active: bool) {
        self.preserve_view_on_load = active;
    }

    pub fn copy_view_preferences(&mut self, source: &Self) {
        self.ocio = source.ocio.clone();
        self.exposure.wanted = source.exposure.wanted;
        self.invalidate_exposure();
    }

    pub fn for_denoise() -> Self {
        let mut viewer = Self::default();
        viewer.allow_doubled_result = true;
        viewer
    }
    pub fn open(
        &mut self,
        ctx: &Context,
        slot: Slot,
        path: PathBuf,
        extractor: Option<PathBuf>,
    ) -> Result<(), String> {
        if self.pending.is_some() {
            return Err("A preview is loading. Try again when it finishes.".into());
        }
        if path.as_os_str().is_empty() {
            return Err("Choose a file first.".into());
        }
        let (tx, rx) = mpsc::sync_channel(1);
        let p = path.clone();
        let c = ctx.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        self.next = None;
        thread::Builder::new()
            .name("raykit-preview".into())
            .spawn(move || {
                let result = preview(&p, extractor, &stop);
                let _ = tx.send(result);
                c.request_repaint()
            })
            .map_err(|e| e.to_string())?;
        self.pending = Some(Pending {
            switch_layer: None,
            rx,
            path,
            slot,
            cancel,
        });
        self.message = None;
        Ok(())
    }
    #[cfg(test)]
    pub fn compare(
        &mut self,
        ctx: &Context,
        a: PathBuf,
        b: PathBuf,
        extractor: Option<PathBuf>,
    ) -> Result<(), String> {
        self.open(ctx, Slot::Source, a, extractor.clone())?;
        self.next = Some((b, extractor));
        Ok(())
    }
    fn available_layers(&self) -> Option<(PreviewLayer, PreviewLayers)> {
        let source = self.a.as_ref()?;
        match &source.content {
            Content::Image(image) if (image.layers.denoiser || image.layers.effects) && source.path.extension()
                .is_some_and(|v| v.eq_ignore_ascii_case("exr")) => Some((image.layer, image.layers)),
            _ => None,
        }
    }
    fn switch_layer(&mut self, ctx: &Context, layer: PreviewLayer) -> Result<(), String> {
        let Some(Loaded { path, content: Content::Image(current) }) = &self.a else { return Ok(()); };
        if self.pending.is_some() || current.layer == layer { return Ok(()); }
        let vrimg = current.vrimg.clone();
        let layers = current.layers;
        let exr_passes = current.exr_passes.clone();
        let selected_exr = if let PreviewLayer::Exr(index) = layer {
            Some(exr_passes.get(index).ok_or("This EXR channel is no longer available.")?.clone())
        } else { None };
        let requested_pass = match (&vrimg, layer) {
            (Some(info), PreviewLayer::Vrimg(index)) => {
                let name = info.channels.get(index).ok_or("This VRIMG channel is no longer available.")?;
                crate::vrimg_export::PassName::new(&name.name)
            }
            (Some(info), PreviewLayer::Beauty) => info.beauty_pass(),
            (Some(_), _) | (None, PreviewLayer::Vrimg(_)) => return Ok(()),
            (None, PreviewLayer::Exr(_)) => None,
            (None, PreviewLayer::Beauty) if !exr_passes.is_empty() => None,
            _ => {
                let Some((_, layers)) = self.available_layers() else { return Ok(()); };
                if layer == PreviewLayer::Denoiser && !layers.denoiser
                    || layer == PreviewLayer::Effects && !layers.effects { return Ok(()); }
                None
            }
        };
        let path = path.clone();
        let original = current.original;
        let size = current.size;
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&cancel);
        let input = path.clone();
        let c = ctx.clone();
        let wanted = if self.ocio.active.is_some() { 0 } else { self.exposure.wanted };
        let (tx, rx) = mpsc::sync_channel(1);
        thread::Builder::new().name("raykit-exr-layer".into())
            .spawn(move || {
                let result = match (vrimg.as_ref(), layer) {
                    (Some(info), _) => {
                        convert_vrimg_preview(&input, info.converter.clone(), requested_pass, &stop)
                    }
                    (None, PreviewLayer::Beauty) => decode(&input, &stop),
                    (None, PreviewLayer::Denoiser | PreviewLayer::Effects | PreviewLayer::Exr(_)) => {
                        let channels = if let Some(pass) = &selected_exr {
                            pass.channels.each_ref().map(String::as_str)
                        } else if layer == PreviewLayer::Denoiser {
                            ["denoiser.R", "denoiser.G", "denoiser.B", "A"]
                        } else {
                            ["effectsResult.R", "effectsResult.G", "effectsResult.B", "effectsResult.A"]
                        };
                        exr_layers::decode(&input, original, size, &stop, channels)
                        .map(|values| Decoded::Image(Pixels {
                            vrimg: None,
                            exr_passes,
                            rgba: exposure::rgba_for_display(&values, 0),
                            pending_exposure: None,
                            linear: Some(Arc::from(values)),
                            layers, original, size,
                        }))
                    },
                    (None, PreviewLayer::Vrimg(_)) => unreachable!("VRIMG menu requires metadata"),
                };
                let result = result.map(|mut decoded| {
                    if let Some(info) = vrimg && let Decoded::Image(image) = &mut decoded {
                        image.vrimg = Some(info);
                    }
                    if wanted != 0 && let Decoded::Image(frame) = &mut decoded
                        && let Some(pixels) = &frame.linear
                    {
                        frame.pending_exposure = Some((wanted, exposure::rgba_for_display(pixels, wanted)));
                    }
                    decoded
                });
                let _ = tx.send(result);
                c.request_repaint();
            }).map_err(|e| format!("Can't start EXR layer preview: {e}"))?;
        self.pending = Some(Pending { switch_layer: Some(layer), rx, path, slot: Slot::Source, cancel });
        self.message = None;
        Ok(())
    }
    pub fn cancel(&mut self) {
        self.next = None;
        if let Some(p) = &self.pending {
            p.cancel.store(true, Ordering::Release);
        }
    }
    /// Invalidate immediately, but keep the one in-flight worker until it exits.
    /// This bounds decoding memory and prevents an obsolete frame flashing after a source switch.
    pub fn clear(&mut self) {
        self.cancel();
        self.a = None;
        self.b = None;
        self.message = None;
        self.split = 0.5;
        self.navigation.reset();
        if !self.preserve_view_on_load { self.exposure.wanted = 0; }
        self.invalidate_exposure();
    }
    pub fn clear_result(&mut self) {
        self.b = None;
        self.next = None;
        self.invalidate_exposure();
        if self
            .pending
            .as_ref()
            .is_some_and(|p| p.slot == Slot::Result)
        {
            self.cancel();
        }
    }
    pub fn has_result(&self) -> bool {
        self.b.is_some()
    }
    pub fn tick(&mut self, ctx: &Context) {
        self.ocio.poll_catalog();
        self.tick_exposure(ctx);
        let Some(p) = &self.pending else { return };
        let event = match p.rx.try_recv() {
            Ok(x) => x,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(_) => Err("Preview worker stopped.".into()),
        };
        let p = self.pending.take().unwrap();
        if p.cancel.load(Ordering::Acquire) {
            return;
        }
        match event {
            Err(e) => {
                self.next = None;
                self.message = Some(e)
            }
            Ok(data) => {
                let applied = match &data {
                    Decoded::Image(b) => b.pending_exposure.as_ref().map_or(0, |(ev, _)| *ev),
                    Decoded::Mesh(_) => 0,
                };
                let content = match data {
                    Decoded::Image(b) => Content::Image(PreviewImage {
                        vrimg: b.vrimg,
                        exr_passes: b.exr_passes,
                        layer: p.switch_layer.unwrap_or_default(),
                        layers: b.layers,
                        base: ctx.load_texture(
                            format!("raykit-{:?}", p.slot),
                            ColorImage::from_rgba_unmultiplied(b.size, &b.rgba),
                            TextureOptions::LINEAR,
                        ),
                        adjusted: b.pending_exposure.map(|(_, rgba)| ctx.load_texture(
                            "raykit-layer-exposure", ColorImage::from_rgba_unmultiplied(b.size, &rgba),
                            TextureOptions::LINEAR,
                        )),
                        original: b.original,
                        size: b.size,
                        linear: b.linear,
                    }),
                    Decoded::Mesh(g) => Content::Mesh(g),
                };
                if p.switch_layer.is_some() {
                    let compatible = matches!((&self.a, &content),
                        (Some(Loaded { path, content: Content::Image(before) }), Content::Image(after))
                            if *path == p.path && before.original == after.original);
                    if !compatible {
                        self.message = Some("Image dimensions changed while reading the layer. Reopen the file.".into());
                        return;
                    }
                    self.a = Some(Loaded { path: p.path, content });
                    self.exposure.generation = self.exposure.generation.wrapping_add(1);
                    self.exposure.applied = applied;
                    self.exposure.dirty = self.exposure.wanted != applied || self.ocio.active.is_some();
                    if let Some(cancel) = &self.exposure.cancel { cancel.store(true, Ordering::Release); }
                    return;
                }
                if matches!(content, Content::Mesh(_)) && p.slot == Slot::Result {
                    self.message =
                        Some("Choose a 2D image for comparison. Open meshes as the source.".into());
                    return;
                }
                if p.slot == Slot::Result {
                    let matches = matches!((&self.a,&content),(Some(Loaded{content:Content::Image(a),..}),Content::Image(b)) if compatible_frames(a.original,b.original,self.allow_doubled_result));
                    if !matches {
                        self.message = Some(
                            "Image dimensions differ. Use matching frames for accurate comparison."
                                .into(),
                        );
                        return;
                    }
                }
                let loaded = Some(Loaded {
                    path: p.path,
                    content,
                });
                match p.slot {
                    Slot::Source => {
                        self.a = loaded;
                        self.b = None;
                        if !self.preserve_view_on_load {
                            self.exposure.wanted = 0;
                            self.navigation.reset();
                            self.split = 0.5;
                        }
                        self.invalidate_exposure();
                        self.geometry = geometry::View::default();
                        if let Some((b, ex)) = self.next.take() {
                            if let Err(e) = self.open(ctx, Slot::Result, b, ex) {
                                self.message = Some(e)
                            }
                        }
                    }
                    Slot::Result => {
                        self.b = loaded;
                        self.invalidate_exposure();
                    }
                }
            }
        }
    }
    fn images_mut(&mut self) -> impl Iterator<Item = Option<&mut PreviewImage>> {
        [&mut self.a, &mut self.b].into_iter().map(|slot| {
            slot.as_mut().and_then(|loaded| match &mut loaded.content {
                Content::Image(image) => Some(image),
                Content::Mesh(_) => None,
            })
        })
    }
    fn linear_frames(&self) -> [Option<LinearFrame>; 2] {
        [&self.a, &self.b].map(|slot| match &slot.as_ref()?.content {
            Content::Image(image) => Some((image.size, image.linear.clone()?)),
            Content::Mesh(_) => None,
        })
    }
    fn invalidate_exposure(&mut self) {
        self.exposure.generation = self.exposure.generation.wrapping_add(1);
        self.exposure.applied = 0;
        self.exposure.dirty = self.exposure.wanted != 0 || self.ocio.active.is_some();
        if let Some(cancel) = &self.exposure.cancel { cancel.store(true, Ordering::Release); }
        for image in self.images_mut().flatten() {
            image.adjusted = None;
        }
    }
    fn select_exposure(&mut self, ev: i8) {
        let ev = ev.clamp(-6, 6);
        if ev != self.exposure.wanted {
            self.exposure.wanted = ev;
            self.exposure.generation = self.exposure.generation.wrapping_add(1);
            self.exposure.dirty = self.ocio.active.is_some() || ev != self.exposure.applied || self.exposure.pending.is_some();
            if let Some(cancel) = &self.exposure.cancel { cancel.store(true, Ordering::Release); }
        }
    }
    fn tick_exposure(&mut self, ctx: &Context) {
        if let Some(pending) = &self.exposure.pending {
            match pending.try_recv() {
                Ok((generation, ev, frames)) => {
                    self.exposure.pending = None;
                    self.exposure.cancel = None;
                    if generation == self.exposure.generation && ev == self.exposure.wanted {
                        let frames = match frames {
                            Ok(result) => result,
                            Err(error) => {
                                self.ocio.active = None;
                                self.ocio.status = Some(error);
                                self.invalidate_exposure();
                                return;
                            }
                        };
                        for (image, frame) in self.images_mut().zip(frames) {
                            if let (Some(image), Some(frame)) = (image, frame) {
                                image.adjusted = Some(ctx.load_texture(
                                    "raykit-hdr-exposure",
                                    frame,
                                    TextureOptions::LINEAR,
                                ));
                            }
                        }
                        self.exposure.applied = ev;
                        self.exposure.dirty = false;
                        if self.ocio.active.is_some() { self.ocio.status = None; }
                    }
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.exposure.pending = None;
                    self.exposure.cancel = None;
                    self.exposure.dirty = false;
                    self.exposure.wanted = self.exposure.applied;
                    self.message = Some("Exposure preview worker stopped.".into());
                }
            }
        }
        if !self.exposure.dirty {
            return;
        }
        if self.exposure.wanted == 0 && self.ocio.active.is_none() {
            self.invalidate_exposure();
            return;
        }
        if self.exposure.pending.is_some() {
            return;
        }
        let inputs = self.linear_frames();
        if inputs.iter().all(Option::is_none) {
            self.exposure.wanted = 0;
            self.exposure.dirty = false;
            return;
        }
        let (tx, rx) = mpsc::sync_channel(1);
        let ctx = ctx.clone();
        let (generation, ev) = (self.exposure.generation, self.exposure.wanted);
        let transform = self.ocio.active.clone();
        let colors = [&self.a, &self.b].map(|slot| match slot.as_ref().map(|l| &l.content) {
            Some(Content::Image(image)) => image.color_pass(),
            _ => false,
        });
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let started = thread::Builder::new()
            .name("raykit-view-transform".into())
            .spawn(move || {
                let frames = (|| -> Result<DisplayFrames, String> {
                    let mut frames = [None, None];
                    for (i, input) in inputs.into_iter().enumerate() {
                        if let Some((size, values)) = input {
                            let rgba = if let Some(t) = &transform && colors[i] {
                                t.apply((size, values), ev, &stop)?
                            } else {
                                exposure::rgba_for_display(&values, ev)
                            };
                            frames[i] = Some(ColorImage::from_rgba_unmultiplied(size, &rgba));
                        }
                    }
                    Ok(frames)
                })();
                let _ = tx.send((generation, ev, frames));
                ctx.request_repaint();
            });
        if started.is_ok() {
            self.exposure.pending = Some(rx);
            self.exposure.cancel = Some(cancel);
        } else {
            self.exposure.dirty = false;
            self.exposure.wanted = self.exposure.applied;
            self.message = Some("Could not start the exposure preview worker.".into());
        }
    }
    pub fn loading(&self) -> bool {
        self.pending.is_some()
    }
    pub fn has_image(&self) -> bool {
        self.a
            .as_ref()
            .is_some_and(|a| matches!(a.content, Content::Image(..)))
    }
    pub fn has_mesh(&self) -> bool {
        self.a
            .as_ref()
            .is_some_and(|a| matches!(a.content, Content::Mesh(_)))
    }
    pub fn geometry_display_picker(&mut self, ui: &mut Ui) {
        use geometry::Mode;
        let g = self.a.as_ref().and_then(|entry| match &entry.content {
            Content::Mesh(value) => Some(value),
            _ => None,
        });
        let shaded = g.is_some_and(|mesh| !mesh.triangles.is_empty());
        let wire = g.is_some_and(|mesh| !mesh.edges.is_empty());
        let mut mode = match (self.geometry.mode, g.is_some()) {
            (Mode::Shaded, true) if !shaded => if wire { Mode::Wire } else { Mode::Points },
            (Mode::Wire, true) if !wire => Mode::Points,
            (current, _) => current,
        };
        let choices = [
            (Mode::Shaded, "Shaded", shaded),
            (Mode::Wire, "Wireframe", wire),
            (Mode::Points, "Points", g.is_some()),
        ];
        let title = choices.iter().find(|(value, ..)| *value == mode).unwrap().1;
        ui.add_enabled_ui(g.is_some(), |ui| {
            let visuals = ui.visuals_mut();
            visuals.widgets.inactive.weak_bg_fill = CANVAS;
            visuals.widgets.inactive.bg_stroke = Stroke::new(1., C::from_rgb(58, 74, 89));
            visuals.widgets.hovered.weak_bg_fill = C::from_rgb(44, 61, 76);
            ui.spacing_mut().interact_size.y = 28.;
            let menu = ComboBox::from_id_salt("mesh-display-mode").width(108.)
                .selected_text(RichText::new(title).size(12.));
            crate::ui::motion::combo(ui, menu, |ui| for (value, title, available) in choices {
                    ui.add_enabled_ui(available, |ui| { ui.selectable_value(&mut mode, value, title); });
                })
                .on_hover_text("Model display mode");
        });
        if g.is_some() { self.geometry.set_mode(mode); }
    }

    pub fn file_path(&self, slot: Slot) -> Option<&Path> {
        match slot { Slot::Source => self.a.as_ref(), Slot::Result => self.b.as_ref() }
            .map(|loaded| loaded.path.as_path())
    }

    pub fn color_display_name(&self) -> &str {
        self.ocio.active.as_ref().map_or("sRGB", ocio::Transform::view_name)
    }

    pub fn geometry_summary(&self) -> Option<String> {
        let Content::Mesh(g) = &self.a.as_ref()?.content else { return None; };
        Some(if g.reduced {
            format!("{} of {} vertices · {} faces · sampled", g.points.len(), g.vertices, g.faces)
        } else if g.unfilled > 0 {
            format!("{} vertices · {} faces · some outlines only", g.vertices, g.faces)
        } else {
            format!("{} vertices · {} faces", g.vertices, g.faces)
        })
    }

    pub fn geometry_zoom(&self) -> f32 { self.geometry.zoom_scale() }

    pub fn step_geometry_zoom(&mut self, step: i32) { self.geometry.step_zoom(step); }

    pub fn fit_geometry(&mut self) { self.geometry.reset(); }

    /// Mesh Proxy's compact canvas. No flat-image or color-management controls
    /// are created here; counts and the source name live on the canvas itself.
    pub fn show_proxy_model(&mut self, ui: &mut Ui, height: f32) {
        let (rect, hit) = ui.allocate_exact_size(vec2(ui.available_width(), height.max(120.)), Sense::click_and_drag());
        let p = ui.painter_at(rect);
        p.rect_filled(rect, 9, CANVAS);
        if let Some(Loaded { content: Content::Mesh(g), path, .. }) = self.a.as_ref() {
            self.geometry.controls(ui, &hit);
            hit.on_hover_cursor(CursorIcon::Grab);
            self.geometry.paint(&p, rect.shrink2(vec2(6., 12.)), g);
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            geometry_chip(&p, rect, rect.left_top() + vec2(11., 11.), name.as_ref(), false);
            let stats = if g.reduced {
                format!("{} / {} vertices  ·  {} faces  ·  sampled", g.points.len(), g.vertices, g.faces)
            } else if g.unfilled > 0 {
                format!("{} vertices  ·  {} faces  ·  outlines", g.vertices, g.faces)
            } else {
                format!("{} vertices  ·  {} faces", g.vertices, g.faces)
            };
            geometry_chip(&p, rect, rect.left_bottom() + vec2(11., -10.), &stats, true);
        } else if self.pending.is_none() {
            p.text(rect.center(), Align2::CENTER_CENTER,
                "Drop a PLY or OBJ here", FontId::proportional(15.), C::from_rgb(166, 185, 201));
        }
        let state = if let Some(pending) = &self.pending {
            Some(if pending.cancel.load(Ordering::Relaxed) { "Cancelling preview…" } else { "Loading model…" })
        } else { self.message.as_deref() };
        if let Some(message) = state {
            geometry_chip(&p, rect, rect.left_bottom() + vec2(11., -10.), message, true);
        }
    }

    pub fn show_geometry(&mut self, ui: &mut Ui, height: f32) {
        let Some(Loaded {
            content: Content::Mesh(g),
            ..
        }) = &self.a
        else {
            self.show(ui, height);
            return;
        };
        use geometry::Mode;
        let shaded = !g.triangles.is_empty();
        let wire = !g.edges.is_empty();
        let counts = (g.vertices, g.faces, g.points.len());
        let trimmed = g.reduced;
        let unfilled = g.unfilled;
        let mode = match self.geometry.mode {
            Mode::Shaded if !shaded => {
                if wire {
                    Mode::Wire
                } else {
                    Mode::Points
                }
            }
            Mode::Wire if !wire => Mode::Points,
            m => m,
        };
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 5.;
            for (text, value, enabled) in [
                ("Shaded", Mode::Shaded, shaded),
                ("Wireframe", Mode::Wire, wire),
                ("Points", Mode::Points, true),
            ] {
                if ui
                    .add_enabled(
                        enabled,
                        Button::new(RichText::new(text).size(12.5).color(if mode == value {
                            HERO
                        } else {
                            C::from_rgb(182, 201, 216)
                        }))
                        .min_size(vec2(35., 29.))
                        .corner_radius(7)
                        .stroke(Stroke::NONE)
                        .fill(if mode == value {
                            C::from_rgb(44, 61, 76)
                        } else {
                            CANVAS
                        }),
                    )
                    .clicked()
                {
                    self.geometry.set_mode(value);
                }
            }
            if ui
                .add(
                    Button::new(
                        RichText::new("Reset view")
                            .size(12.5)
                            .color(C::from_rgb(182, 201, 216)),
                    )
                    .min_size(vec2(35., 29.))
                    .corner_radius(7)
                    .fill(CANVAS),
                )
                .on_hover_text("Center and fit the original orientation")
                .clicked()
            {
                self.geometry.reset();
            }
        });
        self.show(ui, height);
        let numbers = if trimmed {
            format!(
                "{} of {} vertices shown · {} source faces · sampled point view",
                counts.2, counts.0, counts.1
            )
        } else if unfilled > 0 {
            format!(
                "{} vertices · {} faces · outlines only: unsupported face shape",
                counts.0, counts.1
            )
        } else {
            format!("{} vertices · {} faces", counts.0, counts.1)
        };
        ui.label(
            RichText::new(numbers)
                .small()
                .color(C::from_rgb(151, 174, 193)),
        );
    }
    pub fn source_vrimg_channels(&self) -> &[core::vrimg_info::Channel] {
        self.a.as_ref().and_then(|a| match &a.content {
            Content::Image(image) => image.vrimg.as_ref().map(|info| info.channels.as_slice()),
            Content::Mesh(_) => None,
        }).unwrap_or_default()
    }

    pub fn source_element_name(&self) -> Option<&str> {
        let Content::Image(image) = &self.a.as_ref()?.content else { return None; };
        match image.layer {
            PreviewLayer::Exr(i) => image.exr_passes.get(i).map(|p| p.name.as_str()),
            PreviewLayer::Vrimg(i) => image.vrimg.as_ref()?.channels.get(i).map(|p| p.name.as_str()),
            PreviewLayer::Denoiser => Some("denoiser"),
            PreviewLayer::Effects => Some("effectsResult"),
            PreviewLayer::Beauty => None,
        }
    }

    pub fn select_exr_element(&mut self, ctx: &Context, name: &str) -> Result<(), String> {
        let Some(Loaded { content: Content::Image(image), .. }) = &self.a else { return Ok(()); };
        let index = image.exr_passes.iter().position(|p| p.name == name)
            .ok_or_else(|| format!("Element {name} is not in this frame. Showing Beauty."))?;
        self.switch_layer(ctx, PreviewLayer::Exr(index))
    }

    pub fn denoise_channel_names(&self) -> impl Iterator<Item = &str> {
        let exr = self.a.as_ref().and_then(|loaded| match &loaded.content {
            Content::Image(image) if image.vrimg.is_none()
                && loaded.path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("exr")) => Some(image),
            _ => None,
        });
        exr.into_iter().flat_map(|image| std::iter::once("RGB color")
            .chain(image.exr_passes.iter().filter(|p| p.color
                && !p.name.eq_ignore_ascii_case("denoiser")
                && !p.name.eq_ignore_ascii_case("effectsResult"))
                .map(|p| p.name.as_str())))
            .chain(self.source_vrimg_channels().iter().filter(|p| {
                let kind = p.kind.to_ascii_lowercase();
                (kind.starts_with("rgb ") || kind.starts_with("rgba ")) && kind.contains("color")
                    && !exr_layers::data_pass_name(&p.name)
            }).map(|p| p.name.as_str()))
    }

    fn show_render_elements(&mut self, ui: &mut Ui, compact: bool) -> bool {
        let Some(Loaded { content: Content::Image(image), .. }) = &self.a else { return false; };
        let vrimg = image.vrimg.as_ref().filter(|info| !info.channels.is_empty());
        if vrimg.is_none() && image.exr_passes.is_empty() { return false; }
        let selected = image.layer;
        let busy = self.pending.is_some();
        let title = match selected {
            PreviewLayer::Vrimg(index) => vrimg.and_then(|v| v.channels.get(index)).map_or("Beauty", |p| p.name.as_str()),
            PreviewLayer::Exr(index) => image.exr_passes.get(index).map_or("Beauty", |p| p.name.as_str()),
            PreviewLayer::Denoiser => "Denoiser",
            PreviewLayer::Effects => "Effects",
            PreviewLayer::Beauty => "Beauty",
        };
        let mut next = selected;
        ui.horizontal_wrapped(|ui| {
            ui.label("Render element");
            ui.add_enabled_ui(!busy, |ui| {
                let widgets = &mut ui.visuals_mut().widgets;
                for (style, fill) in [
                    (&mut widgets.inactive, C::from_rgb(28, 37, 48)),
                    (&mut widgets.hovered, C::from_rgb(47, 60, 74)),
                    (&mut widgets.active, C::from_rgb(48, 65, 82)),
                ] {
                    style.bg_fill = fill;
                    style.weak_bg_fill = fill;
                    style.bg_stroke = Stroke::new(1., C::from_rgb(59, 74, 89));
                }
                let menu = ComboBox::from_id_salt("viewer-render-element")
                    .width(if compact { 127. } else { 214. })
                    .selected_text(title);
                crate::ui::motion::combo(ui, menu, |ui| {
                        ui.selectable_value(&mut next, PreviewLayer::Beauty, "Beauty (RGB color)");
                        if let Some(info) = vrimg {
                            for (index, pass) in info.channels.iter().enumerate() {
                                if !pass.name.eq_ignore_ascii_case("RGB color") {
                                    ui.selectable_value(&mut next, PreviewLayer::Vrimg(index), &pass.name)
                                        .on_hover_text(&pass.kind);
                                }
                            }
                        } else {
                            for (index, pass) in image.exr_passes.iter().enumerate() {
                                ui.selectable_value(&mut next, PreviewLayer::Exr(index), &pass.name);
                            }
                        }
                    });
            });
            if busy { ui.spinner().on_hover_text("Loading the selected render element"); }
        });
        if selected != next && let Err(e) = self.switch_layer(ui.ctx(), next) { self.message = Some(e); }
        true
    }

    pub fn set_ocio_file(&mut self, path: PathBuf, executable: bool) {
        let value = path.to_string_lossy().into_owned();
        if executable { self.ocio.converter = value; }
        else { self.ocio.config = value; self.ocio.catalog = None; }
    }

    pub fn choose_ocio_config(&mut self, ctx: &Context, path: PathBuf) {
        self.set_ocio_file(path, false);
        self.ocio.discover(ctx);
    }

    fn show_color_management(&mut self, ui: &mut Ui) {
        let header = if self.ocio.active.is_some() { "Color management · OpenColorIO" } else { "Color management · sRGB" };
        CollapsingHeader::new(header).id_salt("viewer-color-management").show(ui, |ui| {
            let _ = self.show_color_management_open(ui, false);
        });
    }

    /// Returns a file-picker request to the owning App so only one native
    /// dialog can be open at a time.
    pub fn show_color_management_open(&mut self, ui: &mut Ui, file_picker: bool) -> bool {
        self.show_color_management_with_pickers(ui, file_picker, false).0
    }

    pub fn show_color_management_with_pickers(&mut self, ui: &mut Ui, config_picker: bool, tool_picker: bool) -> (bool, bool) {
        let active = self.ocio.active.is_some();
        let mut browse = false;
        let mut browse_tool = false;
        let row = |ui: &mut Ui, caption: &str, body: &mut dyn FnMut(&mut Ui, f32)| {
            let gap = 7.;
            let width = ui.available_width();
            let label: f32 = 76.;
            let value = (width - label - gap - 16.).max(32.);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                ui.allocate_ui_with_layout(vec2(label, 32.), Layout::left_to_right(Align::Center), |ui| {
                    ui.set_min_width(label);
                    ui.label(RichText::new(caption).size(12.));
                });
                ui.allocate_ui_with_layout(vec2(value, 32.), Layout::left_to_right(Align::Center), |ui| {
                    ui.set_width(value);
                    body(ui, value);
                });
            });
        };
        let browse_button = |ui: &mut Ui, text, hint| {
            ui.add(Button::new(RichText::new(text).size(11.5)).min_size(vec2(72., 32.))
                .corner_radius(7).stroke(Stroke::NONE).fill(C::from_rgb(44, 61, 76)))
                .on_hover_text(hint).clicked()
        };
        let field = |ui: &mut Ui, caption, value: &mut String, hint| {
            row(ui, caption, &mut |ui, width| {
                crate::ui::input_fields::text_sized(ui, width, TextEdit::singleline(value).hint_text(hint));
            });
        };
        row(ui, "Config", &mut |ui, width| {
            let field_width = (width - if config_picker { 80. } else { 0. }).max(32.);
            if crate::ui::input_fields::text_sized(ui, field_width,
                TextEdit::singleline(&mut self.ocio.config).hint_text(".ocio or .ocioz")).changed() {
                self.ocio.catalog = None;
            }
            if config_picker { browse = browse_button(ui, "Browse…", "Choose an OCIO configuration"); }
        });
        row(ui, "Tool", &mut |ui, width| {
            let field_width = (width - if tool_picker { 80. } else { 0. }).max(32.);
            crate::ui::input_fields::text_sized(ui, field_width,
                TextEdit::singleline(&mut self.ocio.converter).hint_text("ocioconvert or path"));
            if tool_picker { browse_tool = browse_button(ui, "Browse…", "Choose the ocioconvert executable"); }
        });
        if let Some(options) = self.ocio.catalog.clone() {
            let select = |ui: &mut Ui, caption, id, value: &mut String, entries: Vec<String>| {
                row(ui, caption, &mut |ui, width| {
                    ui.spacing_mut().interact_size.y = 32.;
                    let menu = ComboBox::from_id_salt(id).width(width).truncate()
                        .selected_text(if value.is_empty() { "Choose…" } else { value.as_str() });
                    crate::ui::motion::combo(ui, menu, |ui| {
                            for entry in &entries { ui.selectable_value(value, entry.clone(), entry); }
                        });
                });
            };
            if options.spaces.is_empty() { field(ui, "Input space", &mut self.ocio.input, "e.g. ACEScg"); }
            else { select(ui, "Input space", "ocio-space", &mut self.ocio.input, options.spaces); }
            select(ui, "Display", "ocio-display", &mut self.ocio.display, options.displays.keys().cloned().collect());
            let views = options.displays.get(&self.ocio.display).cloned().unwrap_or_default();
            if !views.contains(&self.ocio.view) { self.ocio.view = views.first().cloned().unwrap_or_default(); }
            select(ui, "View", "ocio-view", &mut self.ocio.view, views);
        } else {
            field(ui, "Input space", &mut self.ocio.input, "e.g. ACEScg");
            field(ui, "Display", &mut self.ocio.display, "Display name in config");
            field(ui, "View", &mut self.ocio.view, "View name in config");
        }
        ui.horizontal_wrapped(|ui| {
            use crate::ui::render_controls::{Choice, choices};
            let modes = [
                Choice::new(true, "Apply OCIO"),
                Choice { enabled: active, ..Choice::new(false, "Use sRGB") },
            ];
            let change = choices(ui, "display-transform", active, &modes, None);
            if change == Some(true) {
                match self.ocio.transform() {
                    Ok(transform) => {
                        self.ocio.active = Some(transform);
                        self.ocio.status = None;
                        self.invalidate_exposure();
                    }
                    Err(error) => self.ocio.status = Some(error),
                }
            }
            if change == Some(false) {
                self.ocio.active = None;
                self.ocio.status = None;
                self.invalidate_exposure();
            }
            if ui.add_enabled(!self.ocio.busy() && !self.ocio.config.trim().is_empty(), Button::new("Read views")).clicked() {
                self.ocio.discover(ui.ctx());
            }
            if self.ocio.busy() || active && self.exposure.dirty { ui.spinner(); }
        });
        if let Some(error) = &self.ocio.status { ui.colored_label(C::from_rgb(246, 181, 128), error); }
        (browse, browse_tool)
    }

    pub fn show_layer_controls(&mut self, ui: &mut Ui) {
        self.layer_controls(ui, false);
    }

    pub fn layer_controls(&mut self, ui: &mut Ui, compact: bool) {
        if !self.show_render_elements(ui, compact) {
            if let Some((current, layers)) = self.available_layers() {
            let loading = self.pending.as_ref().and_then(|pending| pending.switch_layer);
            if let Some(layer) = layer_ui::controls(ui, current, loading, layers.denoiser, layers.effects)
                && let Err(error) = self.switch_layer(ui.ctx(), layer)
            {
                self.message = Some(error);
            }
            } else {
                ui.horizontal_wrapped(|ui| {
                    ui.label("Render element");
                    ui.add_enabled(false, Button::new("Beauty").min_size(vec2(120., 27.)));
                });
            }
        }
        if self.b.is_some() && self.source_element_name().is_some() {
            if compact {
                ui.label(RichText::new("A").small().weak())
                    .on_hover_text("Source layer only. Select Beauty to restore A/B.");
            } else {
                ui.label(RichText::new("Source layer only · Beauty restores A/B").small().weak());
            }
        }
    }

    fn stable_preview_chrome(&self) -> bool {
        self.allow_doubled_result || self.preserve_view_on_load
    }

    pub fn show_exposure_controls(&mut self, ui: &mut Ui) {
        let hdr = [&self.a, &self.b].iter().any(|slot| {
            matches!(slot.as_ref().map(|l| &l.content), Some(Content::Image(i)) if i.linear.is_some())
        });
        if hdr || self.stable_preview_chrome() {
            let ev = ui.add_enabled_ui(hdr, |ui| exposure_ui::controls(
                ui, self.exposure.wanted, self.exposure.applied, self.exposure.dirty,
            )).inner;
            if hdr && let Some(ev) = ev {
                self.select_exposure(ev);
                ui.ctx().request_repaint();
            }
        }
    }

    pub fn compact_exposure(&mut self, ui: &mut Ui) {
        let ready = self.linear_frames().iter().any(Option::is_some);
        let action = ui.add_enabled_ui(ready, |ui|
            exposure_ui::compact(ui, self.exposure.wanted, self.exposure.applied, self.exposure.dirty)
        ).inner;
        if ready && let Some(value) = action { self.select_exposure(value); ui.ctx().request_repaint(); }
    }

    pub fn show_display_controls(&mut self, ui: &mut Ui) {
        if !self.allow_doubled_result { self.show_color_management(ui); }
        self.show_layer_controls(ui);
        self.show_exposure_controls(ui);
    }

    pub fn show(&mut self, ui: &mut Ui, height: f32) {
        let top = ui.next_widget_position().y;
        self.show_display_controls(ui);
        self.show_canvas(ui, height - (ui.next_widget_position().y - top));
    }

    pub fn show_canvas(&mut self, ui: &mut Ui, height: f32) {
        let ppp = ui.ctx().pixels_per_point();
        let image_loaded = self.has_image();
        let footer = image_loaded || self.stable_preview_chrome();
        let spacing = ui.spacing().item_spacing.y;
        if footer { ui.spacing_mut().item_spacing.y = 0.; }
        let comparison_visible = self.source_element_name().is_none();
        let compare = self.b.as_ref().filter(|_| comparison_visible);
        let height = (height - if footer { 38. } else { 0. })
        .max(96.);
        let mut navigation_metrics = None;
        let (r, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click_and_drag());
        let p = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
        p.rect_filled(r, if footer {
            CornerRadius { nw: 10, ne: 10, sw: 0, se: 0 }
        } else { CornerRadius::same(12) }, CANVAS);
        if let Some(a) = &self.a {
            match &a.content {
                Content::Image(image) => {
                    let orig = &image.original;
                    let inner = r.shrink2(vec2(15_f32.min(r.width() * 0.25), 28.));
                    let (fit, actual) =
                        navigation::Navigation::display_size(inner, *orig, image.size, ppp);
                    self.navigation.reflow(inner, fit, actual);
                    navigation_metrics = Some((inner, fit, actual));
                    if response.hovered() {
                        if let Some(q) = response.hover_pos().filter(|q| inner.contains(*q)) {
                            let factor = ui.input_mut(|i| {
                                let zoom = i.zoom_delta();
                                let scroll = i.smooth_scroll_delta.y;
                                i.smooth_scroll_delta.y = 0.;
                                if (zoom - 1.).abs() > f32::EPSILON {
                                    zoom
                                } else {
                                    (scroll * 0.0024).exp()
                                }
                            });
                            self.navigation.scale(inner, fit, actual, factor, q);
                        }
                    }
                    let panning = response.dragged_by(PointerButton::Middle)
                        || response.dragged_by(PointerButton::Secondary);
                    if panning {
                        self.navigation.pan_by(inner, fit, response.drag_delta());
                        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
                    }
                    let dst = self.navigation.image_rect(inner, fit);
                    let uv = Rect::from_min_max(Pos2::ZERO, pos2(1., 1.));
                    let img_p = p.with_clip_rect(inner.intersect(p.clip_rect()));
                    img_p.image(image.texture().id(), dst, uv, C::WHITE);
                    if let Some(b) = compare {
                        if let Content::Image(other) = &b.content {
                            let orig2 = &other.original;
                            if compatible_frames(*orig, *orig2, self.allow_doubled_result) {
                                if (response.dragged_by(PointerButton::Primary)
                                    || response.clicked_by(PointerButton::Primary))
                                    && !panning
                                {
                                    if let Some(q) = response
                                        .interact_pointer_pos()
                                        .filter(|q| inner.contains(*q))
                                    {
                                        self.split =
                                            ((q.x - dst.left()) / dst.width()).clamp(0., 1.)
                                    }
                                }
                                let x = dst.left() + dst.width() * self.split;
                                let clip = Rect::from_min_max(pos2(x, dst.top()), dst.max);
                                img_p
                                    .with_clip_rect(clip.intersect(img_p.clip_rect()))
                                    .image(other.texture().id(), dst, uv, C::WHITE);
                                img_p.line_segment(
                                    [pos2(x, dst.top()), pos2(x, dst.bottom())],
                                    Stroke::new(1.60_f32, C::WHITE),
                                );
                                img_p.circle_filled(
                                    pos2(
                                        x,
                                        dst.center().y.clamp(inner.top() + 8., inner.bottom() - 8.),
                                    ),
                                    6.,
                                    C::WHITE,
                                );
                                p.text(
                                    dst.intersect(inner).left_top() + vec2(6., 6.),
                                    Align2::LEFT_TOP,
                                    "A  /  SOURCE",
                                    FontId::proportional(11.),
                                    C::WHITE,
                                );
                                p.text(
                                    dst.intersect(inner).right_top() + vec2(-6., 6.),
                                    Align2::RIGHT_TOP,
                                    "B  /  RESULT",
                                    FontId::proportional(11.),
                                    C::WHITE,
                                );
                            }
                        }
                    }
                    let second = compare.and_then(|b| {
                        if let Content::Image(image) = &b.content {
                            Some(image.original)
                        } else {
                            None
                        }
                    });
                    let label = if let Some(size) = second.filter(|s| s != orig) {
                        format!(
                            "A {} × {}   /   B {} × {}   ·   scaled to fit",
                            orig[0], orig[1], size[0], size[1]
                        )
                    } else {
                        format!(
                            "{} × {}    /    {}",
                            orig[0],
                            orig[1],
                            if image.linear.is_some() {
                                if self.ocio.active.is_some() && !self.exposure.dirty && image.color_pass() {
                                    "HDR source · OpenColorIO display"
                                } else { "HDR source · sRGB display" }
                            } else {
                                "RGB display"
                            }
                        )
                    };
                    p.text(
                        r.left_bottom() + vec2(12., -7.),
                        Align2::LEFT_BOTTOM,
                        label,
                        FontId::proportional(11.),
                        C::GRAY,
                    );
                }
                Content::Mesh(g) => {
                    self.geometry.controls(ui, &response);
                    response
                        .on_hover_cursor(CursorIcon::Grab)
                        .on_hover_text_at_pointer(
                            "Drag to orbit · scroll to zoom · double-click to reset
Axes: X red, Y green, Z blue",
                        );
                    self.geometry.paint(&p, r, g);
                    p.text(
                        r.right_bottom() - vec2(12., 8.),
                        Align2::RIGHT_BOTTOM,
                        "ORTHOGRAPHIC",
                        FontId::proportional(10.5),
                        HERO,
                    );
                }
            }
        } else {
            let mid = r.center();
            for y in [0., 1., 2.] {
                let inset = y * 6.;
                let rr = Rect::from_center_size(
                    mid - vec2(0., 20.) + vec2(inset, -inset),
                    vec2(46., 34.),
                );
                p.rect_stroke(
                    rr,
                    4,
                    Stroke::new(1.00_f32, C::from_rgb(62, 88, 110)),
                    StrokeKind::Inside,
                );
            }
            p.text(
                mid + vec2(0., 20.),
                Align2::CENTER_CENTER,
                "Open a source to inspect it here",
                FontId::proportional(18.),
                C::from_rgb(182, 201, 216),
            );
        }
        if let Some((inner, fit, actual)) = navigation_metrics {
            let (in_ok, out_ok) = self.navigation.zoom_availability(actual);
            if let Some(action) =
                navigation_ui::controls(ui, self.navigation.percent(actual), in_ok, out_ok)
            {
                use navigation_ui::Action::*;
                match action {
                    Fit => self.navigation.reset(),
                    Actual => self.navigation.actual(inner, fit, actual),
                    ZoomIn => self.navigation.step(inner, fit, actual, true),
                    ZoomOut => self.navigation.step(inner, fit, actual, false),
                }
                ui.ctx().request_repaint();
            }
        }
        if footer && !image_loaded {
            ui.add_enabled_ui(false, |ui| { let _ = navigation_ui::controls(ui, 100, false, false); });
        }
        ui.spacing_mut().item_spacing.y = spacing;
        if let Some(pend) = &self.pending {
            let name = pend.path.file_name().unwrap_or_default().to_string_lossy();
            let cancelled = pend.cancel.load(Ordering::Relaxed);
            ui.horizontal_wrapped(|ui| {
                ui.spinner();
                ui.label(if cancelled { "Cancelling preview…".to_owned() } else { format!("Loading {name}…") });
                if !self.allow_doubled_result && !cancelled && ui.button("Cancel preview").clicked() {
                    pend.cancel.store(true, Ordering::Release);
                }
            });
        }
        for (prefix, entry) in [("Source", &self.a), ("Result", &self.b)] {
            if let Some(entry) = entry {
                let prefix = if matches!(&entry.content, Content::Mesh(mesh) if mesh.proxy_companion) {
                    "Companion geometry"
                } else {
                    prefix
                };
                let name = entry.path.file_name().unwrap_or_default().to_string_lossy();
                ui.add(
                    Label::new(
                        RichText::new(format!("{prefix}    {name}"))
                            .small()
                            .color(C::GRAY),
                    )
                    .truncate(),
                )
                .on_hover_text(entry.path.to_string_lossy());
            }
        }
        if let Some(reason) = &self.message {
            ui.colored_label(C::from_rgb(246, 181, 128), reason);
        }
    }
}
fn geometry_chip(p: &Painter, area: Rect, corner: Pos2, value: &str, bottom: bool) {
    let mut job = eframe::egui::text::LayoutJob::simple_singleline(
        value.to_owned(), FontId::proportional(11.5), C::from_rgb(172, 191, 206));
    job.wrap.max_width = (area.width() - 44.).max(1.);
    job.wrap.max_rows = 1;
    let galley = p.layout_job(job);
    let size = galley.size() + vec2(16., 8.);
    let top = if bottom { corner - vec2(0., size.y) } else { corner };
    p.rect_filled(Rect::from_min_size(top, size), 6, C::from_rgba_unmultiplied(19, 25, 33, 228));
    p.galley(top + vec2(8., 4.), galley, C::from_rgb(172, 191, 206));
}

impl Drop for Viewer {
    fn drop(&mut self) {
        self.cancel();
        if let Some(cancel) = &self.exposure.cancel { cancel.store(true, Ordering::Release); }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    #[test]
    #[ignore = "set RAYKIT_LAYER_FIXTURES to isolated vendor-generated memory-0/1/2.exr and off.exr"]
    fn windows_real_vray_exr_layers_remain_linear_through_async_switch() {
        let fixture = PathBuf::from(std::env::var_os("RAYKIT_LAYER_FIXTURES").unwrap());
        let ctx = Context::default();
        let mut viewer = Viewer::default();
        let finish = |viewer: &mut Viewer| {
            let until = std::time::Instant::now() + Duration::from_secs(5);
            while viewer.pending.is_some() {
                viewer.tick(&ctx);
                assert!(std::time::Instant::now() < until);
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(viewer.message.is_none(), "{:?}", viewer.message);
        };
        for name in ["memory-0.exr", "memory-1.exr", "memory-2.exr"] {
            let path = fixture.join(name);
            let bytes = fs::read(&path).unwrap();
            viewer.open(&ctx, Slot::Source, path.clone(), None).unwrap();
            finish(&mut viewer);
            assert_eq!(viewer.available_layers().map(|(selected, _)| selected), Some(PreviewLayer::Beauty));
            let (size, beauty) = viewer.linear_frames()[0].clone().unwrap();
            viewer.select_exposure(-2);
            viewer.switch_layer(&ctx, PreviewLayer::Denoiser).unwrap();
            assert_eq!(viewer.available_layers().map(|(selected, _)| selected), Some(PreviewLayer::Beauty));
            finish(&mut viewer);
            assert_eq!(viewer.available_layers().map(|(selected, _)| selected), Some(PreviewLayer::Denoiser));
            assert_eq!(viewer.exposure.wanted, -2);
            assert_eq!(viewer.exposure.applied, -2);
            let (same_size, denoiser) = viewer.linear_frames()[0].clone().unwrap();
            assert_eq!(size, same_size);
            let changed = beauty.chunks_exact(4).zip(denoiser.chunks_exact(4)).filter(|(a,b)| {
                (0..3).any(|i| (a[i]-b[i]).abs() > 1e-5)
            }).count();
            assert!(changed > 0, "{name}: the named channels were not distinct");
            assert!(viewer.available_layers().unwrap().1.effects);
            viewer.switch_layer(&ctx, PreviewLayer::Effects).unwrap();
            finish(&mut viewer);
            assert_eq!(viewer.available_layers().map(|(selected, _)| selected), Some(PreviewLayer::Effects));
            assert_eq!(viewer.exposure.applied, -2);
            let (effects_size, effects) = viewer.linear_frames()[0].clone().unwrap();
            assert_eq!(size, effects_size);
            assert!(beauty.chunks_exact(4).zip(effects.chunks_exact(4))
                .any(|(a, b)| (0..3).any(|i| (a[i] - b[i]).abs() > 1e-5)));
            viewer.switch_layer(&ctx, PreviewLayer::Beauty).unwrap();
            finish(&mut viewer);
            assert_eq!(viewer.available_layers().map(|(selected, _)| selected), Some(PreviewLayer::Beauty));
            assert_eq!(viewer.linear_frames()[0].as_ref().unwrap().1.as_ref(), beauty.as_ref());
            assert_eq!(fs::read(path).unwrap(), bytes);
            println!("{name}: {changed} pixels differed between Beauty and Denoiser");
        }
        let undenoised = fixture.join("off.exr");
        viewer.open(&ctx, Slot::Source, undenoised.clone(), None).unwrap();
        finish(&mut viewer);
        assert_eq!(viewer.available_layers().map(|(selected, _)| selected), None);
        let channels = ["denoiser.R", "denoiser.G", "denoiser.B", "A"];
        assert!(exr_layers::decode(&undenoised, [128,96], [128,96], &Arc::new(AtomicBool::new(false)), channels).is_err());
        assert!(exr_layers::decode(&fixture.join("memory-1.exr"), [128,96], [128,96], &Arc::new(AtomicBool::new(true)), channels).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn vrimg_preview_uses_converter_and_removes_scratch_without_changing_source() {
        use std::os::unix::fs::PermissionsExt;
        let temp = Scratch::new().unwrap();
        let input = temp.0.join("my frame.vrimg");
        let im = image::ImageBuffer::<image::Rgb<f32>, Vec<f32>>::from_pixel(
            4,
            2,
            image::Rgb([0.25, 0.5, 1.]),
        );
        im.save_with_format(&input, image::ImageFormat::OpenExr)
            .unwrap();
        let before = fs::read(&input).unwrap();
        let exe = temp.0.join("vrimg2exr");
        fs::write(
            &exe,
            concat!(
                "#!/bin/sh\n",
                "printf '%s' \"$2\" > \"$0.seen\"\n",
                "cp -- \"$1\" \"$2\"\n"
            ),
        )
        .unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
        let cancel = AtomicBool::new(false);
        assert!(matches!(preview(&input,None,&cancel),Err(s) if s.contains("Connect")));
        let Decoded::Image(pix) = preview(&input, Some(exe), &cancel).unwrap() else {
            panic!("not an image")
        };
        assert_eq!(pix.original, [4, 2]);
        assert!(pix.linear.is_some());
        assert_eq!(fs::read(input).unwrap(), before);
        let staged = PathBuf::from(fs::read_to_string(temp.0.join("vrimg2exr.seen")).unwrap());
        let outer = staged.parent().unwrap().parent().unwrap();
        assert!(
            outer
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("raykit-preview-")
        );
        assert!(!outer.exists());
    }
    #[cfg(unix)]
    #[test]
    fn vrimg_viewer_discovers_and_switches_a_named_pass_in_the_background() {
        use std::os::unix::fs::PermissionsExt;
        let dir = Scratch::new().unwrap();
        let input = dir.0.join("render.vrimg");
        fs::write(&input, b"mock vrimg source").unwrap();
        for (name, red) in [("beauty.exr", 1.), ("reflection.exr", 3.)] {
            image::Rgb32FImage::from_pixel(8, 4, image::Rgb([red, 0.25, 0.5]))
                .save(dir.0.join(name)).unwrap();
        }
        let exe = dir.0.join("vrimg2exr");
        fs::write(&exe, r#"#!/bin/sh
if [ "$1" = -info ]; then
    printf 'Resolution: 8 x 4
Number of channels: 2
    "RGB color";  type: RGB color;  alias: unknown
    "VRay Reflection";  type: RGB color;  alias: unknown
'
    exit 0
fi
test "$3" = "-channel" || exit 3
case "$4" in
 "RGB color") pass=beauty ;;
 "VRay Reflection") pass=reflection ;;
 *) exit 4 ;;
esac
cp -- "${0%/*}/$pass.exr" "$2"
"#).unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
        let ctx = Context::default();
        let mut viewer = Viewer::default();
        let finish = |v: &mut Viewer| {
            let start = std::time::Instant::now();
            while v.loading() {
                assert!(start.elapsed() < Duration::from_secs(10));
                v.tick(&ctx);
                thread::sleep(Duration::from_millis(5));
            }
            assert!(v.message.is_none(), "{:?}", v.message);
        };
        viewer.open(&ctx, Slot::Source, input.clone(), Some(exe)).unwrap();
        finish(&mut viewer);
        assert_eq!(viewer.source_vrimg_channels()[1].name, "VRay Reflection");
        assert_eq!(viewer.linear_frames()[0].as_ref().unwrap().1[0], 1.);
        viewer.switch_layer(&ctx, PreviewLayer::Vrimg(1)).unwrap();
        finish(&mut viewer);
        assert_eq!(viewer.linear_frames()[0].as_ref().unwrap().1[0], 3.);
        assert_eq!(viewer.a.as_ref().unwrap().path, input);
        viewer.switch_layer(&ctx, PreviewLayer::Beauty).unwrap();
        finish(&mut viewer);
        assert_eq!(viewer.linear_frames()[0].as_ref().unwrap().1[0], 1.);
        assert_eq!(fs::read(input).unwrap(), b"mock vrimg source");
    }

    #[test]
    fn exr_viewer_selects_rgb_groups_and_scalar_passes_without_denoising_data() {
        use exr::prelude::*;
        let tmp = Scratch::new().unwrap();
        let path = tmp.0.join("test.0001.exr");
        let channels = SpecificChannels::build()
            .with_channel("R").with_channel("G").with_channel("B")
            .with_channel("Reflection.R").with_channel("Reflection.G").with_channel("Reflection.B")
            .with_channel("ZDepth")
            .with_pixel_fn(|_| (0.25f32, 0.5f32, 0.75f32, 1., 2., 3., 4.));
        Image::from_channels((8, 4), channels).write().to_file(&path).unwrap();
        let ctx = Context::default();
        let mut viewer = Viewer::default();
        let finish = |v: &mut Viewer| {
            let start = std::time::Instant::now();
            while v.loading() {
                assert!(start.elapsed() < Duration::from_secs(5));
                v.tick(&ctx);
                thread::sleep(Duration::from_millis(3));
            }
            assert!(v.message.is_none(), "{:?}", v.message);
        };
        viewer.open(&ctx, Slot::Source, path.clone(), None).unwrap();
        finish(&mut viewer);
        assert_eq!(viewer.denoise_channel_names().collect::<Vec<_>>(), ["RGB color", "Reflection"]);
        viewer.select_exr_element(&ctx, "Reflection").unwrap();
        finish(&mut viewer);
        assert_eq!(viewer.source_element_name(), Some("Reflection"));
        assert_eq!(&viewer.linear_frames()[0].as_ref().unwrap().1[..4], &[1., 2., 3., 1.]);
        viewer.select_exr_element(&ctx, "ZDepth").unwrap();
        finish(&mut viewer);
        assert_eq!(&viewer.linear_frames()[0].as_ref().unwrap().1[..4], &[4., 4., 4., 1.]);
        assert!(viewer.select_exr_element(&ctx, "Absent").is_err());
        let (number, next) = core::denoise_sequence::preview_frame(&path, 1).unwrap();
        assert_eq!(number, 2);
        assert_eq!(next.file_name().unwrap(), "test.0002.exr");
    }

    #[test]
    fn large_exr_previews_stream_rgb_without_full_frame_storage() {
        use exr::prelude::*;
        let dir = Scratch::new().unwrap();
        let path = dir.0.join("large-frame.exr");
        let layer = Layer::new(
            (4096, 2048),
            LayerAttributes::default(),
            Encoding::UNCOMPRESSED,
            SpecificChannels::rgba(|Vec2(x, y)| {
                (x as f32 / 4096., y as f32 / 2048., 2_f32, 1_f32)
            }),
        );
        Image::from_layer(layer).write().non_parallel().to_file(&path).unwrap();
        assert!(fs::metadata(&path).unwrap().len() > MAX_BYTES);
        let stop = AtomicBool::new(false);
        let Decoded::Image(preview) = decode(&path, &stop).unwrap() else { panic!("Expected RGB preview") };
        assert_eq!(preview.original, [4096, 2048]);
        assert_eq!(preview.size, [1536, 768]);
        let rgba = preview.linear.unwrap();
        assert_eq!(rgba.len(), 1536 * 768 * 4);
        let center = (384 * 1536 + 768) * 4;
        assert!((rgba[center] - 0.5).abs() < 0.003);
        assert!((rgba[center + 1] - 0.5).abs() < 0.003);
        assert_eq!(&rgba[center + 2..center + 4], &[2., 1.]);
        stop.store(true, Ordering::Release);
        assert!(matches!(decode(&path, &stop), Err(e) if e.contains("cancelled")));
    }

    #[cfg(unix)]
    #[test]
    fn large_vrimg_is_sent_to_converter_by_path_without_size_gate() {
        use std::os::unix::fs::PermissionsExt;
        let dir = Scratch::new().unwrap();
        let path = dir.0.join("large.vrimg");
        let logical_size = 21 * 1024_u64.pow(3);
        fs::File::create(&path).unwrap().set_len(logical_size).unwrap();
        let frame = dir.0.join("fixture.exr");
        image::Rgb32FImage::from_pixel(4, 2, image::Rgb([0.25, 0.5, 1.])).save(&frame).unwrap();
        let exe = dir.0.join("vrimg2exr");
        fs::write(&exe, r#"#!/bin/sh
test "$(stat -c %s -- "$1")" -eq 22548578304 || exit 2
cp -- "${0%/*}/fixture.exr" "$2"
"#).unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
        let result = preview(&path, Some(exe), &AtomicBool::new(false)).unwrap();
        assert!(matches!(result, Decoded::Image(image) if image.original == [4, 2]));
        assert_eq!(fs::metadata(path).unwrap().len(), logical_size);
    }

    #[test]
    fn frames_decode_and_compare_in_background() {
        let t = Scratch::new().unwrap();
        let a = t.0.join("a.png");
        let b = t.0.join("b.png");
        let bad = t.0.join("bad.png");
        for (path, w, pixel) in [(&a, 4, 20), (&b, 4, 200), (&bad, 8, 10)] {
            image::RgbaImage::from_pixel(w, 4, image::Rgba([pixel, 0, 0, 255]))
                .save(path)
                .unwrap();
        }
        let c = Context::default();
        let mut v = Viewer::default();
        let wait = |v: &mut Viewer| {
            let start = std::time::Instant::now();
            while v.loading() {
                assert!(start.elapsed() < Duration::from_secs(10));
                v.tick(&c);
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        v.compare(&c, a.clone(), b.clone(), None).unwrap();
        wait(&mut v);
        assert!(v.has_image());
        assert_eq!(v.a.as_ref().unwrap().path, a);
        assert_eq!(v.b.as_ref().unwrap().path, b);
        v.open(&c, Slot::Result, bad, None).unwrap();
        wait(&mut v);
        assert!(v.message.as_ref().unwrap().contains("differ"));
        assert_eq!(v.b.as_ref().unwrap().path, b);
    }
    #[test]
    fn hdr_exposure_applies_to_both_images_and_latest_selection_wins() {
        let dir = Scratch::new().unwrap();
        let a = dir.0.join("source.exr");
        let b = dir.0.join("result.exr");
        for (path, level) in [(&a, 4.), (&b, 2.)] {
            image::Rgb32FImage::from_pixel(16, 8, image::Rgb([level, 0.25, 0.5]))
                .save_with_format(path, image::ImageFormat::OpenExr)
                .unwrap();
        }
        let original = fs::read(&a).unwrap();
        let ctx = Context::default();
        let mut viewer = Viewer::default();
        viewer.compare(&ctx, a.clone(), b, None).unwrap();
        let wait = |viewer: &mut Viewer, done: fn(&Viewer) -> bool| {
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while !done(viewer) {
                assert!(std::time::Instant::now() < deadline);
                viewer.tick(&ctx);
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        wait(&mut viewer, |v| !v.loading());
        let linear = viewer.linear_frames();
        assert_eq!(linear[0].as_ref().unwrap().1[0], 4.);
        assert_eq!(linear[1].as_ref().unwrap().1[0], 2.);
        viewer.select_exposure(3);
        viewer.tick(&ctx);
        viewer.select_exposure(-3);
        wait(&mut viewer, |v| !v.exposure.dirty);
        assert_eq!(viewer.exposure.applied, -3);
        assert!(viewer.images_mut().flatten().all(|i| i.adjusted.is_some()));
        viewer.select_exposure(0);
        viewer.tick(&ctx);
        assert_eq!(viewer.exposure.applied, 0);
        assert!(viewer.images_mut().flatten().all(|i| i.adjusted.is_none()));
        assert_eq!(fs::read(a).unwrap(), original);
    }
    #[test]
    fn binary_ply_parses_both_endians() {
        for (s, little) in [("little", true), ("big", false)] {
            let mut b=format!("ply\nformat binary_{s}_endian 1.0\nelement vertex 2\nproperty float x\nproperty float y\nproperty float z\nend_header\n").into_bytes();
            for v in [0f32, 1., 0., 2., 1., 0.] {
                b.extend(if little {
                    v.to_le_bytes()
                } else {
                    v.to_be_bytes()
                })
            }
            let g = ply(&mut std::io::Cursor::new(b)).unwrap();
            assert_eq!(g.points, [[-1., 0., 0.], [1., 0., 0.]]);
        }
    }
    #[test]
    fn reads_obj_negative_faces() {
        let mut r = std::io::Cursor::new(b"v 0 0 0\nv 1 0 0\nv 0 1 0\nf -3 -2 -1\n");
        let g = obj(&mut r).unwrap();
        assert_eq!(g.edges.len(), 3);
        assert_eq!(g.faces, 1);
    }
    #[test]
    fn missing_indices_are_rejected_and_large_geometry_is_point_only() {
        let err = obj(&mut std::io::Cursor::new(
            b"v 1 1 1
 v 1 1 2
 v 1 2 1
 f 1 2 4
",
        ))
        .err()
        .unwrap();
        assert!(err.contains("does not exist"));
        let mut data = format!(
            "ply\nformat ascii 1.0\nelement vertex {}\nproperty float x\nproperty float y\nproperty float z\nelement face 1\nproperty list uchar int vertex_indices\nend_header\n",
            MAX_POINTS + 1
        );
        data.push_str("0 0 0\n1 0 0\n0 1 0\n");
        for _ in 3..=MAX_POINTS {
            data.push_str("1 1 1\n");
        }
        data.push_str("3 0 1 2\n");
        let g = ply(&mut std::io::Cursor::new(data)).unwrap();
        assert!(g.reduced && g.vertices == MAX_POINTS + 1 && g.points.len() <= MAX_POINTS);
        assert!(g.triangles.is_empty() && g.edges.is_empty());
    }
    #[test]
    fn ascii_ply_reordered_fields() {
        let mut r=std::io::Cursor::new(b"ply\nformat ascii 1.0\nelement vertex 2\nproperty uchar red\nproperty float z\nproperty float x\nproperty float y\nend_header\n128 0 0 1\n255 1 1 0\n");
        let g = ply(&mut r).unwrap();
        assert_eq!(g.vertices, 2);
        assert_eq!(g.points[0], [-1., 1., -1.]);
    }
    #[test]
    fn binary_ply_rejects_truncation() {
        let mut r=std::io::Cursor::new(b"ply\nformat binary_little_endian 1.0\nelement vertex 1\nproperty float x\nproperty float y\nproperty float z\nend_header\n");
        assert!(ply(&mut r).is_err());
    }
    #[test]
    fn nonfinite_rejected() {
        assert!(vertex_num("NaN").is_err());
    }
}

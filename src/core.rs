//! Typed, single-file adapters for the utilities installed by Chaos.
//!
//! We never invoke a shell or redistribute the vendor binaries. Arguments mirror
//! the Chaos V-Ray Tools CLI documentation; process success alone is not enough
//! to publish a file. See docs for supported versions and acceptance boundaries.

#[path = "frame_queue.rs"]
pub mod frame_queue;
#[path = "denoise_sequence.rs"]
pub mod denoise_sequence;
#[path = "gi.rs"]
pub mod gi;
#[path = "texture_batch.rs"]
pub mod texture_batch;
#[path = "uv_map.rs"]
pub mod uv_map;
#[path = "lens_fit.rs"]
pub mod lens_fit;
#[path = "glare_kernel.rs"]
pub mod glare_kernel;
#[path = "vrimg_info.rs"]
pub mod vrimg_info;
#[path = "proxy_info.rs"]
pub mod proxy_info;
#[path = "proxy_preview.rs"]
pub mod proxy_preview;

#[path = "render_profiler.rs"]
mod render_profiler;
pub use render_profiler::RenderProfiler;

use std::{
    collections::{HashSet, VecDeque},
    env,
    ffi::{OsStr, OsString},
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
        mpsc::{self, Receiver, SyncSender, TrySendError},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum Tool {
    Denoise,
    Vrimg,
    Mesh,
    Tiled,
    Deep,
    Render,
}

/// Visible every time the user authorizes standalone scene processing.
pub const LOCAL_RENDER_NOTICE: &str = "Only render scenes you trust. V-Ray can read referenced assets and include files, even on network paths. Scene settings may write additional files. RayKit stages the selected EXR, but does not sandbox V-Ray.";

const MAX_RENDER_FRAME: u32 = 1_000_000;
const OPENEXR_MAGIC: [u8; 4] = [0x76, 0x2f, 0x31, 0x01];

const IMAGE_FORMATS: &[&str] = &[
    "vrimg", "png", "bmp", "tga", "hdr", "sgi", "rgb", "rgba", "jpg", "jpeg", "jpe", "exr", "pic",
    "tif", "tiff", "psd",
];
const MESH_FORMATS: &[&str] = &[
    "ply",
    "obj",
    "bin",
    "geo",
    "bgeo",
    "hclassic",
    "bhclassic",
    "abc",
    "prt",
];

impl Tool {
    pub fn executable_stem(self) -> &'static str {
        match self {
            Self::Denoise => "vdenoise",
            Self::Vrimg => "vrimg2exr",
            Self::Mesh => "ply2vrmesh",
            Self::Tiled => "img2tiledexr",
            Self::Deep => "vrstconvert",
            Self::Render => "vray",
        }
    }

    pub fn input_extensions(self) -> &'static [&'static str] {
        match self {
            Self::Denoise => &["exr", "vrimg"],
            Self::Vrimg => &["vrimg"],
            Self::Mesh => MESH_FORMATS,
            Self::Tiled => IMAGE_FORMATS,
            Self::Deep => &["vrst"],
            Self::Render => &["vrscene"],
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum DenoiserEngine {
    #[default]
    Vray,
    Nvidia,
    Intel,
}

impl DenoiserEngine {
    fn explicit_cli_flag(self) -> Option<&'static str> {
        match self {
            // V-Ray is the default, including older vdenoise builds without -engine.
            Self::Vray => None,
            Self::Nvidia => Some("-engine=nvidia"),
            Self::Intel => Some("-engine=intel"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VrayCustom {
    pub strength: f32,
    pub radius: u32,
}

impl VrayCustom {
    fn valid(self) -> bool {
        (0.1..=4.0).contains(&self.strength) && (1..=50).contains(&self.radius)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum DenoiseElements {
    #[default]
    Default,
    All,
    Named(Vec<String>),
}

#[derive(Clone, Debug, Default)]
pub struct Options {
    pub denoiser_engine: DenoiserEngine,
    pub denoise_elements: DenoiseElements,
    pub vray_custom: Option<VrayCustom>,
    pub nvidia_upscale_2x: bool,
    pub vrimg_upscale_verifier: Option<PathBuf>,
    pub intel_prefilter: bool,
    pub preset: Option<String>,
    pub no_gpu: bool,
    pub tile_size: Option<u32>,
    pub tiled_encoding: crate::tiled_export::Encoding,
    pub deep_compression: crate::deep_exr::Compression,
    pub render_overrides: RenderOverrides,
    pub render_profiler: RenderProfiler,
    pub render_detailed_timing: bool,
    pub render_camera: Option<CameraName>,
    pub render_asset_remap: RenderAssetRemaps,
    pub render_includes: RenderIncludes,
    pub vrimg_export: crate::vrimg_export::Export,
}


#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RenderIncludes(Vec<PathBuf>);

impl RenderIncludes {
    pub fn folders(&self) -> &[PathBuf] { &self.0 }

    pub fn add(&mut self, folder: PathBuf) -> Result<bool, String> {
        let text = folder.to_str().ok_or("Choose an include folder with valid Unicode.")?;
        if !folder.is_absolute()
            || folder.components().any(|p| matches!(p, std::path::Component::ParentDir))
            || text.contains([';', '"'])
            || text.chars().any(char::is_control)
        {
            return Err("Choose a complete local include folder without ';', quotes or parent components.".into());
        }
        #[cfg(windows)]
        if !matches!(folder.components().next(), Some(std::path::Component::Prefix(prefix))
            if matches!(prefix.kind(), std::path::Prefix::Disk(_)))
        {
            return Err("Choose an include folder on a local drive.".into());
        }
        let folder: PathBuf = folder.components().collect();
        if self.0.iter().any(|p| {
            if cfg!(windows) { p.to_string_lossy().eq_ignore_ascii_case(&folder.to_string_lossy()) }
            else { p == &folder }
        }) { return Ok(false); }
        if self.0.len() == 4 { return Err("Choose at most four include folders.".into()); }
        self.0.push(folder);
        Ok(true)
    }

    pub fn remove(&mut self, index: usize) -> bool {
        if index >= self.0.len() { return false; }
        self.0.remove(index);
        true
    }

    fn apply(&self, command: &mut Command) -> Result<(), String> {
        for folder in &self.0 {
            if !folder.is_dir() {
                return Err(format!("The include folder is no longer accessible: {}.", folder.display()));
            }
            command.arg(path_flag("-include=", folder));
        }
        Ok(())
    }
}
pub const MAX_RENDER_EDGE: u32 = 16_384;
pub const MAX_RENDER_PIXELS: u64 = 64 * 1024 * 1024;
pub const MAX_RENDER_THREADS: u16 = 256;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RenderArea {
    #[default]
    Scene,
    FullFrame,
    Region([u32; 4]),
    Crop([u32; 4]),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RenderEngine {
    #[default]
    Scene,
    Cpu,
    CpuRt,
    Cuda,
    Rtx,
}

impl RenderEngine {
    pub const CHOICES: [Self; 5] = [Self::Scene, Self::Cpu, Self::CpuRt, Self::Cuda, Self::Rtx];

    pub fn label(self) -> &'static str {
        match self {
            Self::Scene => "From scene",
            Self::Cpu => "CPU",
            Self::CpuRt => "CPU RT",
            Self::Cuda => "CUDA",
            Self::Rtx => "RTX",
        }
    }

    fn flag(self) -> Option<&'static str> {
        match self {
            Self::Scene => None,
            Self::Cpu => Some("-rtEngine=0"),
            Self::CpuRt => Some("-rtEngine=1"),
            Self::Cuda => Some("-rtEngine=5"),
            Self::Rtx => Some("-rtEngine=7"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RenderSamplerMode {
    #[default]
    Scene,
    Bucket,
    Progressive,
}

impl RenderSamplerMode {
    fn flag(self) -> Option<&'static str> {
        match self {
            Self::Scene => None,
            Self::Bucket => Some("-parameterOverride=SettingsImageSampler::type=1"),
            Self::Progressive => Some("-parameterOverride=SettingsImageSampler::type=3"),
        }
    }

    fn confirmed_by(self, signals: usize) -> bool {
        match self {
            Self::Scene => true,
            Self::Bucket => signals & (SAMPLER_OVERRIDE_ACK | BUCKET_ACTIVE | PROGRESSIVE_ACTIVE)
                == (SAMPLER_OVERRIDE_ACK | BUCKET_ACTIVE),
            Self::Progressive => signals & (SAMPLER_OVERRIDE_ACK | BUCKET_ACTIVE | PROGRESSIVE_ACTIVE)
                == (SAMPLER_OVERRIDE_ACK | PROGRESSIVE_ACTIVE),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CameraName(String);

impl CameraName {
    pub fn parse(name: &str) -> Result<Option<Self>, String> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        if trimmed.chars().count() > 128
            || name.chars().any(char::is_control)
            || trimmed.contains(['"', ';'])
        {
            return Err(
                "Enter one camera scene name, up to 128 characters, without quotes or semicolons."
                    .into(),
            );
        }
        Ok(Some(Self(trimmed.into())))
    }
}

/// One explicitly supplied per-job folder substitution for V-Ray Standalone.
#[derive(Clone, Debug, PartialEq, Eq)]
struct RenderAssetRemap {
    from: String,
    to: String,
}

impl RenderAssetRemap {
    fn parse(from: &str, to: &str) -> Result<Option<Self>, String> {
        if from.trim().is_empty() && to.trim().is_empty() {
            return Ok(None);
        }
        if from.trim().is_empty() || to.trim().is_empty() {
            return Err("Enter both the original and the new asset folder, or clear the mapping.".into());
        }
        let from = checked_asset_folder(from)?;
        let to = checked_asset_folder(to)?;
        if from == to || (drive_folder(&from) && drive_folder(&to) && from.eq_ignore_ascii_case(&to)) {
            return Err("The original and new asset folders must be different.".into());
        }
        Ok(Some(Self { from, to }))
    }

    fn validate_destination(&self) -> Result<(), String> {
        #[cfg(windows)]
        if !drive_folder(&self.to) {
            return Err("Choose a folder on a Windows drive, for example D:/Projects/Textures.".into());
        }
        let path = Path::new(&self.to);
        if !path.is_absolute() {
            return Err("The new asset folder must be an absolute path on this computer.".into());
        }
        let resolved = path.canonicalize().map_err(|_| "The new asset folder is not available.")?;
        #[cfg(windows)]
        if !matches!(resolved.components().next(), Some(std::path::Component::Prefix(prefix))
            if matches!(prefix.kind(), std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)))
        {
            return Err("The new asset folder must resolve to a Windows drive, not a network share.".into());
        }
        if !resolved.is_dir() {
            return Err("The new asset path must be an existing folder.".into());
        }
        Ok(())
    }

    fn flag(&self) -> OsString {
        format!("-remapPath={}={}", self.from, self.to).into()
    }
}

pub const MAX_RENDER_ASSET_REMAPS: usize = 4;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RenderAssetRemaps(Vec<RenderAssetRemap>);

impl RenderAssetRemaps {
    pub fn parse<'a>(pairs: impl IntoIterator<Item = (&'a str, &'a str)>) -> Result<Self, String> {
        let mut rules: Vec<RenderAssetRemap> = Vec::new();
        for (index, (from, to)) in pairs.into_iter().enumerate() {
            let Some(rule) = RenderAssetRemap::parse(from, to)
                .map_err(|reason| format!("Mapping {}: {reason}", index + 1))? else { continue };
            if rules.len() == MAX_RENDER_ASSET_REMAPS {
                return Err(format!("Use at most {MAX_RENDER_ASSET_REMAPS} asset folder mappings."));
            }
            if rules.iter().any(|other| asset_roots_overlap(&rule.from, &other.from)) {
                return Err(format!("Mapping {}: original folders must not duplicate or contain one another.", index + 1));
            }
            rules.push(rule);
        }
        // Keep each substitution independent of parser order and prevent cascades.
        for (index, rule) in rules.iter().enumerate() {
            if rules.iter().any(|other| asset_roots_overlap(&rule.to, &other.from)) {
                return Err(format!("Mapping {}: the new folder must not overlap an original folder.", index + 1));
            }
        }
        Ok(Self(rules))
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn apply(&self, command: &mut Command) -> Result<(), String> {
        for (index, rule) in self.0.iter().enumerate() {
            rule.validate_destination().map_err(|reason| format!("Mapping {}: {reason}", index + 1))?;
        }
        if !self.is_empty() {
            command.env_remove("VRAY_PATH_REMAP_FILEPATH");
            command.args(self.0.iter().map(RenderAssetRemap::flag));
        }
        Ok(())
    }
}

fn asset_roots_overlap(left: &str, right: &str) -> bool {
    fn contains(root: &str, other: &str) -> bool {
        other.strip_prefix(root).is_some_and(|tail| tail.is_empty() || tail.starts_with('/'))
    }
    if drive_folder(left) && drive_folder(right) {
        let left = left.to_lowercase();
        let right = right.to_lowercase();
        contains(&left, &right) || contains(&right, &left)
    } else {
        contains(left, right) || contains(right, left)
    }
}

fn drive_folder(value: &str) -> bool {
    matches!(value.as_bytes(), [letter, b':', b'/', ..] if letter.is_ascii_alphabetic())
}

fn checked_asset_folder(raw: &str) -> Result<String, String> {
    let folder = raw.trim().replace('\\', "/");
    if folder.chars().count() > 1024
        || raw.chars().any(char::is_control)
        || folder.contains(['=', ';', '"', '<', '>', '|', '?', '*'])
    {
        return Err("Enter an ordinary folder path without quotes, wildcard, = or ; characters.".into());
    }
    let remainder = if drive_folder(&folder) {
        &folder[3..]
    } else if let Some(rest) = folder.strip_prefix('/').filter(|value| !value.starts_with('/')) {
        rest
    } else {
        return Err("Use an absolute folder path rather than a relative path or network share.".into());
    };
    let remainder = remainder.trim_end_matches('/');
    if remainder.is_empty() || remainder.contains(':')
        || remainder.split('/').any(|part| part.is_empty() || matches!(part, "." | "..")
            || (drive_folder(&folder) && part.ends_with(['.', ' '])))
    {
        return Err("Choose a specific folder without empty, dot, or parent path components.".into());
    }
    Ok(folder.trim_end_matches('/').to_owned())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RenderDenoiserMode {
    #[default]
    Scene,
    Off,
    Vray,
    Nvidia,
    Intel,
}

impl RenderDenoiserMode {
    fn flags(self) -> &'static [&'static str] {
        const OFF: &str = "-parameterOverride=RenderChannelDenoiser::enabled=0";
        const ON: &str = "-parameterOverride=RenderChannelDenoiser::enabled=1";
        const MODE: &str = "-parameterOverride=RenderChannelDenoiser::mode=2";
        const MEMORY: &str = "-parameterOverride=SettingsOutput::img_rawFileVFB=1";
        match self {
            Self::Scene => &[],
            Self::Off => &[OFF],
            Self::Vray => &[ON, MODE, MEMORY, "-parameterOverride=RenderChannelDenoiser::engine=0"],
            Self::Nvidia => &[ON, MODE, MEMORY, "-parameterOverride=RenderChannelDenoiser::engine=1",
                "-parameterOverride=RenderChannelDenoiser::temporal_mode=0",
                "-parameterOverride=RenderChannelDenoiser::optix_use_upscale=0"],
            Self::Intel => &[ON, MODE, MEMORY, "-parameterOverride=RenderChannelDenoiser::engine=2"],
        }
    }

    fn verify(self, signals: usize, generated: &Path) -> Result<(), String> {
        if self == Self::Scene {
            return Ok(());
        }
        // Standalone returns zero and writes an image even when an override
        // was ignored or the denoiser was disabled after parsing the scene.
        if signals & DENOISER_ENABLED_ACK == 0 {
            return Err("V-Ray did not confirm the Denoiser override. Export a scene with an existing Denoiser render element, or select From scene. No result was published.".into());
        }
        let engine = match self {
            Self::Scene | Self::Off => 0,
            Self::Vray => VRAY_DENOISER_RAN,
            Self::Nvidia => OPTIX_PROCESSED,
            Self::Intel => INTEL_DENOISER_RAN,
        };
        if self != Self::Off &&
            (signals & (DENOISER_MODE_ACK | DENOISER_ENGINE_ACK | DENOISER_BUFFER_ACK | engine)
                != (DENOISER_MODE_ACK | DENOISER_ENGINE_ACK | DENOISER_BUFFER_ACK | engine)
                || signals & (RENDER_DENOISER_FAILED | DENOISER_ABORTED) != 0
                || (self == Self::Nvidia && signals & OPTIX_LOAD_FAILED != 0))
        {
            return Err("V-Ray did not confirm the requested denoiser ran. Check the job log, or use From scene. No result was published.".into());
        }
        let layer = crate::exr_windows::has_denoiser_layer(generated)
            .map_err(|err| format!("Could not check the denoiser layer in the EXR: {err}. No result was published."))?;
        if layer != (self != Self::Off) {
            return Err("The EXR denoiser layer did not match the chosen setting. Check the job log. No result was published.".into());
        }
        Ok(())
    }
}

/// None leaves the corresponding V-Ray setting untouched.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RenderOverrides {
    pub size: Option<[u32; 2]>,
    pub threads: Option<u16>,
    pub area: RenderArea,
    pub engine: RenderEngine,
    pub sampler: RenderSamplerMode,
    pub denoiser: RenderDenoiserMode,
}

impl RenderOverrides {
    pub fn validate(self) -> Result<(), String> {
        if self.denoiser != RenderDenoiserMode::Scene && self.engine != RenderEngine::Cpu {
            return Err("Choose the CPU render engine to override the scene denoiser.".into());
        }
        if self.sampler != RenderSamplerMode::Scene && self.engine != RenderEngine::Cpu {
            return Err("Select the CPU engine to override the image sampler, or keep the scene setting.".into());
        }
        if let Some([width, height]) = self.size
            && (!(1..=MAX_RENDER_EDGE).contains(&width)
                || !(1..=MAX_RENDER_EDGE).contains(&height)
                || u64::from(width) * u64::from(height) > MAX_RENDER_PIXELS)
        {
            return Err(
                "Choose dimensions of 1–16384 px per side and up to 67,108,864 pixels total."
                    .into(),
            );
        }
        if let Some(threads) = self.threads
            && !(1..=MAX_RENDER_THREADS).contains(&threads)
        {
            return Err("Choose 1–256 rendering threads, or leave the count automatic.".into());
        }
        if let RenderArea::Region([x0, y0, x1, y1]) | RenderArea::Crop([x0, y0, x1, y1]) = self.area
        {
            let [width, height] = self.size.unwrap_or([MAX_RENDER_EDGE; 2]);
            if x0 >= x1 || y0 >= y1 || x1 > width || y1 > height {
                return Err(
                    "Use ordered pixel edges. Right and Bottom are exclusive and can equal the image size.".into(),
                );
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct Request {
    pub tool: Tool,
    pub executable: PathBuf,
    pub input: PathBuf,
    pub output: PathBuf,
    pub options: Options,
}

pub struct Job {
    pub events: Receiver<Event>,
    pub cancel: Arc<AtomicBool>,
    /// A single latest reading for this job, kept separately from the log.
    /// None if not a standalone render, before spawn, or after completion.
    pub telemetry: Arc<Mutex<Option<RenderTelemetry>>>,
    pub progress: ProgressSlot,
    pub timing: Option<TimingSlot>,
}

type TimingSlot = Arc<Mutex<Option<crate::render_timing::RenderTiming>>>;
type ProgressSlot = Arc<Mutex<Option<crate::render_progress::RenderProgress>>>;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RenderTelemetry {
    /// PID of the child owned by this job, not a system-wide process-name match.
    pub pid: u32,
    /// Monotonic timestamp of the OS read, for graphs keyed to real samples.
    pub sampled_at: Instant,
    /// Percentage of all logical processors, available after two valid samples.
    pub cpu_percent: Option<f32>,
    /// Current resident working set in bytes, not committed virtual memory.
    pub ram_bytes: Option<u64>,
    /// Busiest OS GPU engine for this PID, not overall adapter utilization.
    pub gpu_engine_percent: Option<f32>,
    /// Dedicated GPU memory attributed to this PID, excluding shared system RAM.
    pub vram_bytes: Option<u64>,
}

#[derive(Clone, Copy)]
struct LocalRender {
    frame: u32,
    show_vfb: bool,
    overrides: RenderOverrides,
}

#[derive(Debug)]
pub enum Event {
    Log(String),
    Done(Result<PathBuf, String>),
}

/// Look only in a selected installation/folder, official installation roots,
/// and explicitly configured V-Ray bin paths. Never use the working directory
/// or execute a program merely to discover it.
pub fn discover(tool: Tool, directory: Option<&Path>) -> Option<PathBuf> {
    if let Some(selected) = directory {
        let selected = absolute(selected).ok()?;
        if selected.is_file() {
            return is_executable(tool, &selected).then_some(selected);
        }
        // An explicit path overrides auto-detection instead of silently choosing
        // a different version if that path does not contain the selected tool.
        return locate(tool, vec![selected]);
    }

    let mut roots = Vec::new();
    for key in ["VRAY_BIN", "VRAY_TOOLS_PATH"] {
        if let Some(path) = env::var_os(key)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
        {
            roots.push(path);
        }
    }

    if let Some(executable) = locate(tool, roots) {
        return Some(executable);
    }

    #[cfg(windows)]
    {
        let mut program_files = HashSet::new();
        let mut cinema = Vec::new();
        let mut fallback = Vec::new();
        for key in ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"] {
            let Some(root) = env::var_os(key)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
            else {
                continue;
            };
            if !program_files.insert(root.clone()) {
                continue;
            }
            cinema.extend(
                sorted_directories(&root)
                    .into_iter()
                    .chain(sorted_directories(&root.join("Maxon")))
                    .filter(|path| cinema_install_year(path).is_some()),
            );
            // Vantage and other Chaos apps may ship same-named tools from
            // another build. Scan the documented V-Ray product trees only.
            fallback.extend(["Chaos", "Chaos Group"].map(|p| root.join(p).join("V-Ray")));
        }
        if let Some(executable) = locate(tool, cinema_tool_dirs(tool, cinema)) {
            return Some(executable);
        }
        if let Some(data) = env::var_os("ProgramData")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
        {
            fallback.extend(
                sorted_directories(&data.join("Autodesk").join("ApplicationPlugins"))
                    .into_iter()
                    .filter(|path| {
                        path.file_name()
                            .and_then(OsStr::to_str)
                            .is_some_and(|name| name.to_ascii_lowercase().starts_with("vray3dsmax"))
                    }),
            );
        }
        locate(tool, fallback)
    }

    #[cfg(not(windows))]
    locate(
        tool,
        ["/usr/Chaos", "/opt/Chaos", "/Applications/Chaos"]
            .map(PathBuf::from)
            .to_vec(),
    )
}

#[cfg(any(windows, test))]
fn cinema_install_year(path: &Path) -> Option<u16> {
    let name = path.file_name()?.to_str()?.to_ascii_lowercase();
    let suffix = name
        .strip_prefix("maxon cinema 4d ")
        .or_else(|| name.strip_prefix("cinema 4d "))?;
    suffix
        .split(|c: char| !c.is_ascii_digit())
        .next()?
        .parse()
        .ok()
}

#[cfg(any(windows, test))]
fn cinema_tool_dirs(tool: Tool, mut installations: Vec<PathBuf>) -> Vec<PathBuf> {
    // Prefer the Cinema 4D 2026 distribution RayKit targets. Other Cinema
    // 4D installs remain discoverable in descending version order.
    installations.sort_by_key(|p| {
        let year = cinema_install_year(p).unwrap_or_default();
        std::cmp::Reverse((year == 2026, year))
    });
    installations
        .into_iter()
        .flat_map(|path| {
            let v = path.join("plugins").join("V-Ray");
            let tools = v.join("tools");
            let runtime = v.join("res").join("libs").join("win64");
            if tool == Tool::Render {
                [runtime, tools]
            } else {
                [tools, runtime]
            }
        })
        .collect()
}

fn locate(tool: Tool, roots: Vec<PathBuf>) -> Option<PathBuf> {
    let mut seen = HashSet::new();
    let mut queue: VecDeque<(PathBuf, usize)> = roots.into_iter().map(|p| (p, 0)).collect();
    while let Some((path, depth)) = queue.pop_front() {
        if seen.len() >= 2_048 {
            break;
        }
        if !seen.insert(path.clone()) {
            continue;
        }

        #[cfg(windows)]
        let names = [format!("{}.exe", tool.executable_stem())];
        #[cfg(not(windows))]
        let names = [
            tool.executable_stem().to_string(),
            format!("{}.bin", tool.executable_stem()),
        ];

        for name in names {
            let app = path.join(name);
            if is_executable(tool, &app) {
                return Some(app);
            }
        }
        if depth < 7 {
            queue.extend(
                sorted_directories(&path)
                    .into_iter()
                    .map(|p| (p, depth + 1)),
            );
        }
    }
    None
}

fn sorted_directories(path: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(path) else {
        return Vec::new();
    };
    let mut dirs: Vec<_> = entries
        .take(320)
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
        .collect();
    // Prefer recent version-named siblings, with a deterministic tie-breaker.
    dirs.sort_unstable_by(|a, b| b.cmp(a));
    dirs
}

fn is_executable(tool: Tool, path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(OsStr::to_str) else {
        return false;
    };
    let stem = tool.executable_stem();
    #[cfg(windows)]
    let correct_name = name.eq_ignore_ascii_case(&format!("{stem}.exe"));
    #[cfg(not(windows))]
    let correct_name = name == stem || name == format!("{stem}.bin");
    if !correct_name {
        return false;
    }
    let Ok(metadata) = path.metadata() else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o111 == 0 {
            return false;
        }
    }
    true
}

fn absolute(path: &Path) -> Result<PathBuf, String> {
    std::path::absolute(path).map_err(|error| format!("Invalid path '{}': {error}", path.display()))
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(OsStr::to_str)
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn has_wildcards(path: &Path) -> bool {
    let display = path.as_os_str().to_string_lossy();
    // Extended-length Windows prefix is not a wildcard.
    let literal_path = display.strip_prefix(r"\\?\").unwrap_or(display.as_ref());
    literal_path.contains(['*', '?'])
}

fn destination_available(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(_) => Err(format!(
            "'{}' already exists. Choose a new destination; RayKit will not replace it.",
            path.display()
        )),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("Can't inspect '{}': {e}", path.display())),
    }
}

fn validate(request: Request, render_frame: Option<u32>) -> Result<Request, String> {
    validate_destination(request, render_frame, true)
}

fn validate_destination(
    mut request: Request,
    render_frame: Option<u32>,
    require_free: bool,
) -> Result<Request, String> {
    if request.tool == Tool::Render && render_frame.is_none() {
        return Err("Standalone rendering needs explicit confirmation that you trust this scene and its referenced files.".into());
    }
    request.executable = absolute(&request.executable)?;
    if !is_executable(request.tool, &request.executable) {
        return Err(format!(
            "Choose the installed {} executable.",
            request.tool.executable_stem()
        ));
    }
    request.input = absolute(&request.input)?;
    request.output = absolute(&request.output)?;
    if has_wildcards(&request.input) || has_wildcards(&request.output) {
        return Err(
            "Choose a specific file. Wildcards and sequences are not enabled for this job.".into(),
        );
    }
    if !request.input.is_file() {
        return Err(format!(
            "Input file '{}' could not be found.",
            request.input.display()
        ));
    }
    let input_ext = extension(&request.input);
    if !request
        .tool
        .input_extensions()
        .contains(&input_ext.as_str())
    {
        return Err(format!(
            "Unsupported input. Choose one of: {}.",
            request
                .tool
                .input_extensions()
                .iter()
                .map(|e| format!(".{e}"))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    let expected_ext = match request.tool {
        Tool::Denoise => input_ext.as_str(),
        Tool::Mesh => "vrmesh",
        Tool::Vrimg | Tool::Tiled | Tool::Deep | Tool::Render => "exr",
    };
    if extension(&request.output) != expected_ext {
        return Err(format!("Save this result as a .{expected_ext} file."));
    }
    if require_free {
        destination_available(&request.output)?;
    }
    if !request.output.parent().is_some_and(Path::is_dir) {
        return Err("The destination folder does not exist. Choose an existing folder.".into());
    }
    if request.tool == Tool::Denoise {
        validate_denoiser_options(&mut request.options)?;
        if request.options.nvidia_upscale_2x && input_ext == "vrimg" {
            let verifier = request.options.vrimg_upscale_verifier.as_ref().ok_or(
                "NVIDIA 2× for VRIMG needs the V-Ray VRIMG to OpenEXR converter. Connect it in Settings.",
            )?;
            let verifier = absolute(verifier)?;
            if !is_executable(Tool::Vrimg, &verifier) {
                return Err("The selected VRIMG to OpenEXR converter cannot verify NVIDIA 2×. Check your V-Ray installation in Settings.".into());
            }
            request.options.vrimg_upscale_verifier = Some(verifier);
        }
    }
    if request.tool == Tool::Tiled {
        if let Some(size) = request.options.tile_size {
            if !matches!(size, 16 | 32 | 64 | 128 | 256 | 512 | 1024) {
                return Err("Choose a tile size from 16, 32, 64, 128, 256, 512, or 1024.".into());
            }
        }
    }
    Ok(request)
}

pub fn valid_denoise_element(name: &str) -> bool {
    crate::vrimg_export::PassName::new(name).is_some()
        && !name.contains([';', '*', '?', '[', ']'])
        && !name.eq_ignore_ascii_case("all")
}

fn validate_denoiser_options(options: &mut Options) -> Result<(), String> {
    if let DenoiseElements::Named(names) = &options.denoise_elements
        && (names.is_empty() || names.len() > 32 || names.iter().any(|name| !valid_denoise_element(name)))
    {
        return Err("Select up to 32 named color elements without separators or wildcards.".into());
    }
    if options.denoiser_engine != DenoiserEngine::Vray
        && (options.preset.is_some() || options.no_gpu || options.vray_custom.is_some())
    {
        return Err("Strength, radius and CPU only apply to the V-Ray engine in RayKit.".into());
    }
    if options.nvidia_upscale_2x && options.denoiser_engine != DenoiserEngine::Nvidia {
        return Err("2× upscaling requires the NVIDIA AI engine.".into());
    }
    if options.intel_prefilter && options.denoiser_engine != DenoiserEngine::Intel {
        return Err("The extra filter pass requires the Intel Open Image Denoise engine.".into());
    }
    if options
        .vray_custom
        .is_some_and(|c| !c.valid() || options.preset.is_some())
    {
        return Err(
            "Custom uses RayKit's 0.1–4 strength and 1–50 px radius ranges, without a preset."
                .into(),
        );
    }
    if let Some(preset) = &mut options.preset {
        *preset = preset.trim().to_ascii_lowercase();
        if !matches!(preset.as_str(), "default" | "mild" | "strong") {
            return Err("Choose a supported denoiser preset: Mild, Default, or Strong.".into());
        }
    }
    Ok(())
}

const MAX_LIVE_LINES: usize = 160;
const MAX_TAIL_LINES: usize = 48;
const MAX_EVENT_BUFFER: usize = MAX_LIVE_LINES + MAX_TAIL_LINES + 12;

/// Validate immediately, then perform copying, conversion, and publishing on a
/// worker. The bounded receiver holds the live log, tail, and terminal event
/// even if the UI is briefly paused. Each job emits exactly one Done.
pub fn start(request: Request) -> Result<Job, String> {
    start_job(request, None)
}

/// Start a single local V-Ray render without requesting any render hosts or
/// server mode. This does not prevent V-Ray from accessing networked assets
/// or an existing licence server.
/// The caller must collect a fresh affirmative trust decision for this scene.
/// This does not verify that the scene or its plug-ins are safe.
pub fn start_local_render(
    request: Request,
    frame: u32,
    acknowledge_scene_io: bool,
    show_vfb: bool,
) -> Result<Job, String> {
    if request.tool != Tool::Render {
        return Err("Choose a standalone render request.".into());
    }
    if !acknowledge_scene_io {
        return Err(LOCAL_RENDER_NOTICE.into());
    }
    if frame > MAX_RENDER_FRAME {
        return Err(format!("Choose one frame from 0 to {MAX_RENDER_FRAME}."));
    }
    let overrides = request.options.render_overrides;
    overrides.validate()?;
    if request.options.render_profiler != RenderProfiler::Off && overrides.engine != RenderEngine::Cpu {
        return Err("Select the CPU engine to profile a single frame, or turn the profiler off.".into());
    }
    if request.options.render_detailed_timing && overrides.engine != RenderEngine::Cpu {
        return Err("Select the CPU engine for detailed timing, or turn detailed timing off.".into());
    }
    start_job(
        request,
        Some(LocalRender {
            frame,
            show_vfb,
            overrides,
        }),
    )
}

fn start_job(request: Request, local_render: Option<LocalRender>) -> Result<Job, String> {
    let request = validate(request, local_render.map(|r| r.frame))?;
    let (tx, events) = mpsc::sync_channel(MAX_EVENT_BUFFER);
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel = Arc::clone(&cancel);
    let telemetry = Arc::new(Mutex::new(None));
    let worker_telemetry = Arc::clone(&telemetry);
    let progress = Arc::new(Mutex::new(None));
    let worker_progress = Arc::clone(&progress);
    let timing = (local_render.is_some() && request.options.render_detailed_timing)
        .then(|| Arc::new(Mutex::new(None)));
    let worker_timing = timing.clone();
    thread::Builder::new()
        .name("raykit-job".into())
        .spawn(move || {
            let result = run(
                &request,
                local_render,
                &worker_cancel,
                &tx,
                &worker_telemetry,
                &worker_progress,
                worker_timing.as_ref(),
            );
            if local_render.is_some() {
                // Clear the last sample before announcing any terminal result.
                if let Ok(mut latest) = worker_telemetry.lock() {
                    *latest = None;
                }
            }
            clear_progress(&worker_progress);
            let _ = tx.send(Event::Done(result));
        })
        .map_err(|e| format!("Can't start RayKit's job worker: {e}"))?;
    Ok(Job {
        events,
        cancel,
        telemetry,
        progress,
        timing,
    })
}

struct Stage(PathBuf);

impl Stage {
    fn new(parent: &Path) -> io::Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        for _ in 0..64 {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = parent.join(format!(
                ".raykit-work-{:x}-{stamp:x}-{id:x}",
                std::process::id()
            ));
            // create_dir is atomic; never reopen a path we didn't create.
            match fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "couldn't reserve a unique job folder",
        ))
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(crate) fn publish_transcript(path: &Path, data: &str) -> Result<(), String> {
    if !path.is_absolute()
        || !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("txt"))
    {
        return Err("Choose a complete path ending in .txt.".into());
    }
    let parent = path.parent().ok_or("Choose an existing parent folder.")?;
    let stage = Stage::new(parent).map_err(|e| format!("Could not prepare transcript: {e}"))?;
    let temporary = stage.0.join("transcript.txt");
    let mut file = OpenOptions::new().write(true).create_new(true).open(&temporary)
        .map_err(|e| format!("Could not create transcript: {e}"))?;
    writeln!(file, "{data}").and_then(|()| file.sync_all())
        .map_err(|e| format!("Could not finish writing transcript: {e}"))?;
    drop(file);
    publish(&temporary, path).map_err(|e| {
        if fs::symlink_metadata(path).is_ok() {
            "That file already exists. Choose another name; RayKit will not replace it.".into()
        } else {
            format!("Could not publish the transcript: {e}")
        }
    })
}

fn cancel_check(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Acquire) {
        Err("Job cancelled. RayKit did not publish a result.".into())
    } else {
        Ok(())
    }
}

fn stage_copy(input: &Path, copy: &Path, cancel: &AtomicBool) -> Result<(), String> {
    let mut reader =
        File::open(input).map_err(|e| format!("Can't read '{}': {e}", input.display()))?;
    let mut writer = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(copy)
        .map_err(|e| format!("Can't reserve a working copy: {e}"))?;
    let mut buffer = vec![0_u8; 1024 * 1024];
    loop {
        cancel_check(cancel)?;
        let n = reader
            .read(&mut buffer)
            .map_err(|e| format!("Can't copy input: {e}"))?;
        if n == 0 {
            break;
        }
        writer
            .write_all(&buffer[..n])
            .map_err(|e| format!("Can't write the working copy: {e}"))?;
    }
    Ok(())
}

fn path_flag(prefix: &str, path: &Path) -> OsString {
    let mut token = OsString::from(prefix);
    token.push(path.as_os_str());
    token
}

fn command_args(request: &Request, input: &Path, staged_output: &Path) -> Vec<OsString> {
    match request.tool {
        Tool::Denoise => {
            let mut args = vec![
                path_flag("-inputFile=", input),
                path_flag("-outputDirectory=", staged_output),
                "-display=0".into(),
                "-skipExisting=1".into(),
            ];
            match &request.options.denoise_elements {
                DenoiseElements::Default => {}
                DenoiseElements::All => args.push("-denoiseElements=all".into()),
                DenoiseElements::Named(names) => args.push(format!("-denoiseElements={}", names.join(";")).into()),
            }
            if let Some(engine_flag) = request.options.denoiser_engine.explicit_cli_flag() {
                args.push(engine_flag.into());
                if request.options.nvidia_upscale_2x {
                    args.push("-upscaleMode=1".into());
                }
                if request.options.intel_prefilter {
                    args.push("-prefilter=1".into());
                }
            } else {
                if let Some(custom) = request.options.vray_custom {
                    args.push(format!("-strength={}", custom.strength).into());
                    args.push(format!("-radius={}", custom.radius).into());
                }
                if let Some(preset) = &request.options.preset {
                    args.push(format!("-mode={preset}").into());
                }
                args.push(
                    if request.options.no_gpu {
                        "-useGpu=0"
                    } else {
                        "-useGpu=2"
                    }
                    .into(),
                );
            }
            args
        }
        Tool::Vrimg | Tool::Mesh | Tool::Tiled => {
            let mut args = vec![
                input.as_os_str().to_owned(),
                staged_output.as_os_str().to_owned(),
            ];
            if request.tool == Tool::Vrimg {
                request.options.vrimg_export.append_args(&mut args);
            }
            if request.tool == Tool::Tiled {
                if let Some(size) = request.options.tile_size {
                    args.extend([OsString::from("-tileSize"), size.to_string().into()]);
                }
                request.options.tiled_encoding.append_args(&mut args);
            }
            args
        }
        Tool::Deep => vec![
            request.options.deep_compression.flag().into(),
            "-threads=2".into(),
            input.as_os_str().to_owned(),
            staged_output.as_os_str().to_owned(),
        ],
        Tool::Render => unreachable!("standalone rendering has a separate argument builder"),
    }
}

fn standalone_args(
    scene: &Path,
    staged_output: &Path,
    options: LocalRender,
    camera: Option<&CameraName>,
    profiler: Option<(RenderProfiler, &Path)>,
) -> Vec<OsString> {
    // Official V-Ray Standalone Command Line Options (115605774).
    // Use literal typed values, not command strings or a scene frame range.
    // The installed 7 Update 4 DR2 build does not advertise -distributed=N.
    // Do not request render hosts, distributed-udp, or server mode at all.
    let mut args = vec![
        path_flag("-sceneFile=", scene),
        path_flag("-imgFile=", staged_output),
        format!("-frames={}", options.frame).into(),
        "-noFrameNumbers=1".into(),
        if options.show_vfb {
            "-display=1"
        } else {
            "-display=0"
        }
        .into(),
        "-showProgress=2".into(),
        "-progressUseCR=0".into(),
        "-progressUseColor=0".into(),
        "-resume=0".into(),
        "-progressiveAutoSave=0".into(),
        profiler.map_or(RenderProfiler::Off, |(mode, _)| mode).flag().into(),
    ];
    if let Some((_, directory)) = profiler {
        args.push(render_profiler::output_flag(directory));
        args.push("-profilerMaxDepth=1".into());
    }
    if options.show_vfb {
        // The optional native VFB opens during rendering but won't block the
        // worker on a close click once V-Ray is done.
        args.push("-autoClose=1".into());
    }
    if let Some([width, height]) = options.overrides.size {
        args.push(format!("-imgWidth={width}").into());
        args.push(format!("-imgHeight={height}").into());
    }
    if let Some(threads) = options.overrides.threads {
        args.push(format!("-numThreads={threads}").into());
    }
    if let Some(flag) = options.overrides.engine.flag() {
        args.push(flag.into());
    }
    if let Some(flag) = options.overrides.sampler.flag() {
        args.push(flag.into());
    }
    args.extend(options.overrides.denoiser.flags().iter().copied().map(OsString::from));
    if let Some(camera) = camera {
        args.push(format!("-camera={}", camera.0).into());
    }
    match options.overrides.area {
        RenderArea::Scene => (),
        RenderArea::FullFrame => args.push("-region=none".into()),
        RenderArea::Region([x0, y0, x1, y1]) => {
            args.push(format!("-region={x0};{y0};{x1};{y1}").into())
        }
        RenderArea::Crop([x0, y0, x1, y1]) => {
            args.push("-region=none".into());
            args.push(format!("-crop={x0};{y0};{x1};{y1}").into());
        }
    }
    args
}

#[cfg(windows)]
fn add_denoise_library_path(command: &mut Command, executable: &Path) -> Result<(), String> {
    let Some(tool_dir) = executable.parent() else {
        return Ok(());
    };
    if !tool_dir
        .file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case("tools"))
    {
        return Ok(());
    }
    let Some(root) = tool_dir.parent() else {
        return Ok(());
    };
    let libs = root.join("res").join("libs").join("win64");
    // Only use the library directory next to the selected installation,
    // never borrow DLLs from an unrelated V-Ray or modify the desktop PATH.
    if !libs.join("vray_optix_denoiser.dll").is_file() {
        return Ok(());
    }
    let inherited = std::env::var_os("PATH").unwrap_or_default();
    let paths =
        std::env::join_paths(std::iter::once(libs).chain(std::env::split_paths(&inherited)))
            .map_err(|error| format!("Can't prepare the selected V-Ray library path: {error}"))?;
    command.env("PATH", paths);
    Ok(())
}

fn clear_progress(slot: &ProgressSlot) {
    if let Ok(mut guard) = slot.lock() { *guard = None; }
}

fn run(
    request: &Request,
    local_render: Option<LocalRender>,
    cancel: &AtomicBool,
    events: &SyncSender<Event>,
    telemetry: &Mutex<Option<RenderTelemetry>>,
    progress: &ProgressSlot,
    timing: Option<&TimingSlot>,
) -> Result<PathBuf, String> {
    cancel_check(cancel)?;
    if let Some(local) = local_render && let Ok(mut guard) = progress.lock() {
        *guard = Some(crate::render_progress::RenderProgress::preparing(local.frame));
    }
    let directory = request
        .output
        .parent()
        .ok_or("Invalid destination folder.")?;
    let stage = Stage::new(directory).map_err(|e| {
        format!(
            "Can't prepare a job folder in '{}': {e}",
            directory.display()
        )
    })?;
    let profiler = if local_render.is_some() && request.options.render_profiler != RenderProfiler::Off {
        let destination = render_profiler::destination(&request.output);
        match fs::symlink_metadata(&destination) {
            Ok(_) => return Err("A .profile.json file already exists for this output. Choose a new image name or turn off profiling.".into()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("Could not check the profile destination: {e}")),
        }
        let scratch_profile = stage.0.join("profile");
        fs::create_dir(&scratch_profile).map_err(|e| format!("Could not prepare the isolated profiler directory: {e}"))?;
        Some((scratch_profile, destination))
    } else {
        None
    };
    let input_extension = extension(&request.input);
    let (working_input, tool_output) = if request.tool == Tool::Denoise {
        // Old builds without -outputDirectory may write next to their input.
        // A private copy guards the original and any neighbouring files.
        let input_dir = stage.0.join("input");
        let output_dir = stage.0.join("result");
        for child in [&input_dir, &output_dir] {
            fs::create_dir(child).map_err(|e| format!("Can't prepare denoiser workspace: {e}"))?;
        }
        let copy = input_dir.join(format!("raykit_source.{input_extension}"));
        let _ = events.try_send(Event::Log(
            "Preparing a private denoiser input copy…".into(),
        ));
        stage_copy(&request.input, &copy, cancel)?;
        (copy, output_dir)
    } else if request.tool == Tool::Deep {
        // Guard older vendor tools that could default to writing beside the source.
        let copy = stage.0.join("raykit_source.vrst");
        let _ = events.try_send(Event::Log("Preparing a private VRST input copy…".into()));
        stage_copy(&request.input, &copy, cancel)?;
        (copy, stage.0.join("raykit_result.exr"))
    } else {
        (
            request.input.clone(),
            stage
                .0
                .join(format!("raykit_result.{}", extension(&request.output))),
        )
    };
    cancel_check(cancel)?;

    let vrimg_verifier = (request.tool == Tool::Denoise
        && request.options.nvidia_upscale_2x
        && input_extension == "vrimg")
        .then_some(request.options.vrimg_upscale_verifier.as_deref())
        .flatten();
    let upscale_source = if let Some(verifier) = vrimg_verifier {
        let temporary = stage.0.join("verify-source.exr");
        let _ = events.try_send(Event::Log("Reading NVIDIA 2× source dimensions…".into()));
        extract_vrimg_for_upscale(verifier, &working_input, &temporary, cancel, events)?;
        let source = crate::exr_windows::UpscaleSource::inspect(&temporary)?;
        fs::remove_file(&temporary).map_err(|e| format!("Could not clear temporary source verification: {e}"))?;
        Some(source)
    } else if request.tool == Tool::Denoise && request.options.nvidia_upscale_2x {
        Some(crate::exr_windows::UpscaleSource::inspect(&working_input)?)
    } else {
        None
    };

    let mut command = Command::new(&request.executable);
    if let Some(options) = local_render {
        // Keep CWD-relative side effects out of the install and project folders.
        // Scene/include/plugin I/O is still performed by V-Ray under the user.
        // Prevent vendor environment variables from injecting extra CLI options
        // (for example a second -imgFile or -server). Leave licensing intact.
        command
            .current_dir(&stage.0)
            .env_remove("VRAY_CMD_PREFIX")
            .env_remove("VRAY_CMD_PREFIX_x64")
            .env_remove("VRAY_CMD_SUFFIX")
            .env_remove("VRAY_CMD_SUFFIX_x64")
            .args(standalone_args(
                &working_input,
                &tool_output,
                options,
                request.options.render_camera.as_ref(),
                profiler.as_ref().map(|(path, _)| (request.options.render_profiler, path.as_path())),
            ));
        if timing.is_some() {
            command.arg("-detailedTiming=1");
        }
        request.options.render_includes.apply(&mut command)?;
        if !request.options.render_includes.folders().is_empty() {
            let _ = events.try_send(Event::Log("Using the explicitly selected scene include folders.".into()));
        }
        request.options.render_asset_remap.apply(&mut command)?;
        let mapping_count = request.options.render_asset_remap.len();
        if mapping_count != 0 {
            let _ = events.try_send(Event::Log(format!("Asset folder mappings passed to V-Ray: {mapping_count}.")));
        }
        let _ = events.try_send(Event::Log(format!(
            "Starting local render for frame {}{}.",
            options.frame,
            if options.show_vfb {
                " with the V-Ray Frame Buffer"
            } else {
                ""
            }
        )));
    } else {
        if let Some(directory) = request.executable.parent() {
            // Preserve vendor resource lookup behaviour across host installations.
            command.current_dir(directory);
        }
        #[cfg(windows)]
        if request.tool == Tool::Denoise {
            add_denoise_library_path(&mut command, &request.executable)?;
        }
        command.args(command_args(request, &working_input, &tool_output));
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }

    let child = command.spawn().map_err(|e| {
        format!(
            "Can't start {}: {e}. Check the selected V-Ray installation.",
            request.tool.executable_stem()
        )
    })?;
    let timing_reader = timing.and_then(|_| local_render)
        .map(|local| crate::render_timing::Reader::new(local.frame, &working_input));
    let (status, vendor_signals, timing_report) = monitor_with_timing(
        child, cancel, events,
        local_render.map(|_| telemetry),
        local_render.map(|local| (Arc::clone(progress), local.frame)),
        timing_reader,
        None,
    )?;
    cancel_check(cancel)?;
    if let Some(error) = oidn_handle_failure(
        request.tool,
        request.options.denoiser_engine,
        vendor_signals,
        status.success(),
    ) {
        return Err(error.into());
    }
    if !status.success() {
        return Err(tool_exit_error(
            request.tool,
            status,
            vendor_signals,
            local_render.is_some() && is_nonempty_regular(&tool_output),
        ));
    }
    if let Some(local) = local_render
        && !local.overrides.sampler.confirmed_by(vendor_signals)
    {
        return Err("V-Ray did not confirm the requested image sampler. Try From scene or check the in-app log. RayKit did not publish a result.".into());
    }

    if local_render.is_some() && let Ok(mut guard) = progress.lock() && let Some(state) = guard.as_mut() {
        state.saving();
    }
    let generated = if request.tool == Tool::Denoise {
        if vendor_signals & OPTIX_LOAD_FAILED != 0 && request.options.denoiser_engine == DenoiserEngine::Nvidia {
            return Err("V-Ray could not load NVIDIA OptiX. Check that the selected installation includes its matching OptiX libraries. RayKit did not publish a result.".into());
        }
        if vendor_signals & DENOISER_ABORTED != 0 {
            return Err("V-Ray aborted denoising. Check the log and export a multichannel EXR or VRIMG with the denoiser render elements. RayKit did not publish a result.".into());
        }
        find_denoise_result(&working_input, &tool_output, &input_extension)?
    } else {
        tool_output
    };
    if !is_nonempty_regular(&generated) {
        return Err("The tool exited successfully, but didn't produce a usable output file. See the in-app log.".into());
    }
    if request.tool == Tool::Vrimg {
        request.options.vrimg_export.verify_explicit_output(&generated)?;
    }
    if request.tool == Tool::Tiled {
        request.options.tiled_encoding.verify_output(&generated, request.options.tile_size)?;
    }
    if request.tool == Tool::Deep {
        request.options.deep_compression.verify(&generated)?;
    }
    if let Some(upscale_source) = upscale_source {
        if let Some(verifier) = vrimg_verifier {
            let temporary = stage.0.join("verify-result.exr");
            let _ = events.try_send(Event::Log("Checking that NVIDIA 2× wrote the full frame…".into()));
            extract_vrimg_for_upscale(verifier, &generated, &temporary, cancel, events)?;
            upscale_source.verify(&temporary)?;
        } else {
            upscale_source.verify(&generated)?;
        }
    }
    if local_render.is_some() && !has_openexr_signature(&generated) {
        return Err(
            "V-Ray did not write the expected OpenEXR image. RayKit did not publish a result."
                .into(),
        );
    }
    if let Some(local) = local_render {
        local.overrides.denoiser.verify(vendor_signals, &generated)?;
    }
    cancel_check(cancel)?;
    publish(&generated, &request.output).map_err(|error| {
        if fs::symlink_metadata(&request.output).is_ok() {
            format!(
                "'{}' became occupied while the job ran. The existing file was not replaced.",
                request.output.display()
            )
        } else {
            format!("Can't publish '{}': {error}", request.output.display())
        }
    })?;
    if let Some((scratch_profile, destination)) = profiler {
        let message = match render_profiler::trace(&scratch_profile) {
            Ok(trace) => match publish(&trace, &destination) {
                Ok(()) => format!("Saved render profile: {}", destination.display()),
                Err(_) if fs::symlink_metadata(&destination).is_ok() =>
                    "Image saved, but a profile file appeared during the render. It was not replaced.".into(),
                Err(e) => format!("Image saved; the profile trace could not be saved: {e}"),
            },
            Err(e) => format!("Image saved; no profile trace was saved. {e}"),
        };
        let _ = events.try_send(Event::Log(message));
    }
    if let Some(slot) = timing {
        if timing_report.is_none() {
            let _ = events.send(Event::Log("Image saved, but V-Ray did not report recognized detailed timings for this frame.".into()));
        }
        if let Ok(mut report) = slot.lock() {
            *report = timing_report;
        }
    }
    if local_render.is_some() && vendor_signals & MISSING_BITMAP != 0 {
        // Completion warnings must arrive even if the live transcript buffer was saturated.
        let _ = events.send(Event::Log(RENDER_MISSING_BITMAP.into()));
    }
    Ok(request.output.clone())
}

fn extract_vrimg_for_upscale(
    verifier: &Path,
    input: &Path,
    output: &Path,
    cancel: &AtomicBool,
    events: &SyncSender<Event>,
) -> Result<(), String> {
    cancel_check(cancel)?;
    let mut command = Command::new(verifier);
    if let Some(directory) = verifier.parent() {
        command.current_dir(directory);
    }
    command
        .args([input.as_os_str(), output.as_os_str()])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let child = command.spawn().map_err(|e| format!("Could not start the VRIMG verifier: {e}. No result was published."))?;
    let (status, _) = monitor(child, cancel, events, None, None, Some(Instant::now() + Duration::from_secs(300)))?;
    cancel_check(cancel)?;
    if !status.success() || !is_nonempty_regular(output) {
        return Err("V-Ray could not verify this VRIMG as an OpenEXR. No result was published.".into());
    }
    Ok(())
}

fn is_nonempty_regular(file: &Path) -> bool {
    fs::symlink_metadata(file).is_ok_and(|m| m.is_file() && m.len() > 0)
}

fn has_openexr_signature(file: &Path) -> bool {
    // Require more than the magic/version header, but do not decode large
    // render images here. This is a signature check, not full EXR validation.
    let mut header_and_first_byte = [0; 9];
    File::open(file)
        .and_then(|mut file| file.read_exact(&mut header_and_first_byte))
        .is_ok()
        && header_and_first_byte.starts_with(&OPENEXR_MAGIC)
}

fn find_denoise_result(input: &Path, destination: &Path, ext: &str) -> Result<PathBuf, String> {
    let mut results = Vec::new();
    // Accept only the single primary artifact. The source name is ours, so a
    // legacy build that ignores the output directory can only write in Stage.
    for directory in [Some(destination), input.parent()].into_iter().flatten() {
        for entry in fs::read_dir(directory)
            .map_err(|e| format!("Can't inspect the denoiser output: {e}"))?
        {
            let path = entry
                .map_err(|e| format!("Can't inspect a denoiser result: {e}"))?
                .path();
            if path != input && extension(&path) == ext && is_nonempty_regular(&path) {
                results.push(path);
            }
        }
    }
    match results.len() {
        1 => Ok(results.remove(0)),
        0 => Err("No denoised image was produced. Export a multichannel EXR or VRIMG with V-Ray's denoiser render elements, and check the in-app log.".into()),
        _ => Err("The denoiser produced multiple image candidates. RayKit won't publish one arbitrarily.".into()),
    }
}

#[cfg(windows)]
fn publish(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileW(existing: *const u16, new_name: *const u16) -> i32;
    }
    fn wide(path: &Path) -> io::Result<Vec<u16>> {
        let mut buffer: Vec<_> = path.as_os_str().encode_wide().collect();
        if buffer.contains(&0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "path contains a null byte",
            ));
        }
        buffer.push(0);
        Ok(buffer)
    }
    let from = wide(from)?;
    let to = wide(to)?;
    // SAFETY: both pointers reference allocated, NUL-terminated UTF-16 buffers
    // alive during the call. MoveFileW fails if the target name already exists.
    if unsafe { MoveFileW(from.as_ptr(), to.as_ptr()) } == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn publish(from: &Path, to: &Path) -> io::Result<()> {
    // Both paths are on the destination volume. link() atomically introduces the
    // final name without ever replacing another job's output; Stage removes the
    // private name afterward. A filesystem without links fails safely.
    fs::hard_link(from, to)
}

const RENDER_SAMPLE_PERIOD: Duration = Duration::from_millis(750);

pub(crate) struct RenderSampler {
    next: Instant,
    #[cfg(windows)]
    previous_cpu: Option<(Instant, u64)>,
    #[cfg(windows)]
    logical_processors: u32,
    #[cfg(windows)]
    gpu: Option<crate::gpu_metrics::Sampler>,
}

impl RenderSampler {
    pub(crate) fn new(_pid: u32) -> Self {
        Self {
            next: Instant::now(),
            #[cfg(windows)]
            previous_cpu: None,
            #[cfg(windows)]
            logical_processors: windows_process_metrics::logical_processors(),
            #[cfg(windows)]
            gpu: crate::gpu_metrics::Sampler::new(_pid),
        }
    }

    pub(crate) fn update(&mut self, child: &Child, latest: &Mutex<Option<RenderTelemetry>>) {
        let sampled_at = Instant::now();
        if sampled_at < self.next {
            return;
        }
        self.next = sampled_at + RENDER_SAMPLE_PERIOD;
        #[cfg(windows)]
        let (cpu_percent, ram_bytes) = {
            let current_cpu = windows_process_metrics::cpu_ticks(child);
            let cpu_percent =
                self.previous_cpu
                    .zip(current_cpu)
                    .and_then(|((prior_at, prior), current)| {
                        normalized_cpu(
                            prior,
                            current,
                            sampled_at.saturating_duration_since(prior_at),
                            self.logical_processors,
                        )
                    });
            self.previous_cpu = current_cpu.map(|ticks| (sampled_at, ticks));
            let ram_bytes = windows_process_metrics::working_set(child);
            (cpu_percent, ram_bytes)
        };
        #[cfg(not(windows))]
        let (cpu_percent, ram_bytes) = (None, None);
        #[cfg(windows)]
        let (gpu_engine_percent, vram_bytes) = self.gpu.as_mut()
            .map_or((None, None), |gpu| gpu.read(sampled_at));
        #[cfg(not(windows))]
        let (gpu_engine_percent, vram_bytes) = (None, None);
        if let Ok(mut value) = latest.try_lock() {
            *value = Some(RenderTelemetry {
                pid: child.id(),
                sampled_at,
                cpu_percent,
                ram_bytes,
                gpu_engine_percent,
                vram_bytes,
            });
        }
    }
}

#[cfg(any(windows, test))]
fn normalized_cpu(before: u64, after: u64, elapsed: Duration, processors: u32) -> Option<f32> {
    if elapsed.is_zero() || processors == 0 {
        return None;
    }
    let cpu_seconds = after.checked_sub(before)? as f64 / 10_000_000.0;
    let percent = 100.0 * cpu_seconds / elapsed.as_secs_f64() / f64::from(processors);
    // Scheduler/timer granularity can overshoot over a short interval.
    Some(percent.clamp(0.0, 100.0) as f32)
}

#[cfg(windows)]
mod windows_process_metrics {
    use std::{ffi::c_void, mem::size_of, os::windows::io::AsRawHandle, process::Child};

    #[repr(C)]
    #[derive(Default)]
    struct FileTime {
        low: u32,
        high: u32,
    }

    impl FileTime {
        fn ticks(&self) -> u64 {
            (u64::from(self.high) << 32) | u64::from(self.low)
        }
    }

    #[repr(C)]
    #[derive(Default)]
    struct ProcessMemoryCounters {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetActiveProcessorCount(group_number: u16) -> u32;
        fn GetProcessTimes(
            process: *mut c_void,
            creation: *mut FileTime,
            exit: *mut FileTime,
            kernel: *mut FileTime,
            user: *mut FileTime,
        ) -> i32;
        fn K32GetProcessMemoryInfo(
            process: *mut c_void,
            counters: *mut ProcessMemoryCounters,
            cb: u32,
        ) -> i32;
    }

    pub(crate) fn logical_processors() -> u32 {
        const ALL_PROCESSOR_GROUPS: u16 = 0xffff;
        // SAFETY: no pointer/handle arguments, just the documented group flag.
        unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) }
    }

    pub(crate) fn cpu_ticks(child: &Child) -> Option<u64> {
        let (mut creation, mut exit, mut kernel, mut user) = (
            FileTime::default(),
            FileTime::default(),
            FileTime::default(),
            FileTime::default(),
        );
        // SAFETY: the immutable borrowed Child owns its live Win32 handle, and
        // the result pointers reference separate correctly sized stack values.
        let ok = unsafe {
            GetProcessTimes(
                child.as_raw_handle(),
                &mut creation,
                &mut exit,
                &mut kernel,
                &mut user,
            )
        };
        if ok == 0 {
            return None;
        }
        // The kernel and user fields use 100-ns cumulative counts.
        kernel.ticks().checked_add(user.ticks())
    }

    pub(crate) fn working_set(child: &Child) -> Option<u64> {
        let cb = size_of::<ProcessMemoryCounters>() as u32;
        let mut counters = ProcessMemoryCounters {
            cb,
            ..ProcessMemoryCounters::default()
        };
        // SAFETY: borrowed live Child handle; counters layout follows PSAPI,
        // including pointer-sized SIZE_T fields, and cb matches the buffer.
        let ok = unsafe { K32GetProcessMemoryInfo(child.as_raw_handle(), &mut counters, cb) };
        (ok != 0).then_some(counters.working_set_size as u64)
    }
}

const PIPE_LIMIT: usize = 128;
const LOG_LINE_LIMIT: usize = 2048;
const OPTIX_LOAD_FAILED: usize = 1;
const DENOISER_ABORTED: usize = 2;
const SAMPLER_OVERRIDE_ACK: usize = 4;
const BUCKET_ACTIVE: usize = 8;
const PROGRESSIVE_ACTIVE: usize = 16;
const OPTIX_PROCESSED: usize = 32;
const OPTIX_FLOW_FAILED: usize = 64;
const MISSING_BITMAP: usize = 128;
const DENOISER_ENABLED_ACK: usize = 1 << 8;
const DENOISER_MODE_ACK: usize = 1 << 9;
const DENOISER_ENGINE_ACK: usize = 1 << 10;
const DENOISER_BUFFER_ACK: usize = 1 << 11;
const VRAY_DENOISER_RAN: usize = 1 << 12;
const INTEL_DENOISER_RAN: usize = 1 << 13;
const RENDER_DENOISER_FAILED: usize = 1 << 14;
const VFB_HISTORY_TEMP_FAILED: usize = 1 << 15;
const OIDN_HANDLE_FAILED: usize = 1 << 16;

fn oidn_handle_signal(line: &str) -> usize {
    if line.contains("[VUtils::OIDNDenoiser::denoise]") && line.trim_end().ends_with(": handle is null") {
        OIDN_HANDLE_FAILED
    } else {
        0
    }
}

fn oidn_handle_failure(
    tool: Tool,
    engine: DenoiserEngine,
    signals: usize,
    success: bool,
) -> Option<&'static str> {
    (tool == Tool::Denoise
        && engine == DenoiserEngine::Intel
        && signals & OIDN_HANDLE_FAILED != 0
        && (!success || signals & DENOISER_ABORTED != 0))
        .then_some(
            "Intel Open Image Denoise reported a processing device error. \
             Try the V-Ray engine with Use CPU only enabled, or check the log. \
             RayKit did not publish a result.",
        )
}

fn vfb_history_signal(line: &str) -> usize {
    if line.contains("[generateHistoryImageName] -1: Failed to generate temporary file name.") {
        VFB_HISTORY_TEMP_FAILED
    } else {
        0
    }
}

fn tool_exit_error(
    tool: Tool,
    status: impl std::fmt::Display,
    vendor_signals: usize,
    has_staged_frame: bool,
) -> String {
    if tool == Tool::Render && vendor_signals & VFB_HISTORY_TEMP_FAILED != 0 {
        let frame = if has_staged_frame {
            " V-Ray wrote a temporary frame before it exited."
        } else {
            ""
        };
        return format!(
            "V-Ray could not create a temporary file for Frame Buffer history ({status}).{frame} \
             RayKit did not publish a result. See the in-app log for details."
        );
    }
    format!(
        "{} exited unsuccessfully ({status}). See the in-app log for details.",
        tool.executable_stem()
    )
}

fn render_denoiser_signal(line: &str) -> usize {
    if let Some((_, parameter)) = line.split_once("Parameter '")
        && let Some(name) = parameter.strip_suffix("' overridden successfully.")
        && let Some((_, field)) = name.rsplit_once('.')
    {
        return match field {
            "enabled" => DENOISER_ENABLED_ACK,
            "mode" => DENOISER_MODE_ACK,
            "engine" => DENOISER_ENGINE_ACK,
            "img_rawFileVFB" => DENOISER_BUFFER_ACK,
            _ => 0,
        };
    }
    if line.contains("Denoiser cannot be used without a memory frame buffer")
        || line.contains("Cannot find parameter matching 'RenderChannelDenoiser::")
    {
        RENDER_DENOISER_FAILED
    } else if line.contains("Denoising complete in ") {
        VRAY_DENOISER_RAN
    } else if line.contains("OpenImageDenoise took ") {
        INTEL_DENOISER_RAN
    } else {
        0
    }
}

pub const RENDER_MISSING_BITMAP: &str =
    "Image saved, but V-Ray could not load a bitmap. Check texture paths and the render log.";

fn missing_bitmap_signal(line: &str) -> usize {
    if line.contains("Bitmap file \"") && line.contains("failed to load") {
        MISSING_BITMAP
    } else {
        0
    }
}


fn optix_sequence_signal(line: &str) -> usize {
    let line = line.trim();
    if line.contains("OptiX denoising took ") {
        OPTIX_PROCESSED
    } else if line.contains("Failed to copy Flow/Velocity values") {
        OPTIX_FLOW_FAILED
    } else {
        0
    }
}

fn sampler_signal(line: &str) -> usize {
    if line.split_once("Parameter '").is_some_and(|(_, value)| {
        value.split_once("' overridden successfully.").is_some_and(|(parameter, tail)| {
            parameter.ends_with(".type") && tail.trim().is_empty()
        })
    }) {
        return SAMPLER_OVERRIDE_ACK;
    }
    let memory_used = |tag| {
        line.split_once(tag).is_some_and(|(_, amount)| {
            let mut parts = amount.split_whitespace();
            let first = parts.next().unwrap_or_default();
            (first == "<" && parts.next() == Some("1"))
                || first.parse::<f64>().is_ok_and(|bytes| bytes.is_finite() && bytes > 0.)
        })
    };
    if memory_used("Peak memory for \"Bucket image sampler\":") {
        BUCKET_ACTIVE
    } else if memory_used("Peak memory for \"Progressive image sampler\":") {
        PROGRESSIVE_ACTIVE
    } else {
        0
    }
}

struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

fn monitor(
    child: Child,
    cancel: &AtomicBool,
    events: &SyncSender<Event>,
    telemetry: Option<&Mutex<Option<RenderTelemetry>>>,
    progress: Option<(ProgressSlot, u32)>,
    deadline: Option<Instant>,
) -> Result<(ExitStatus, usize), String> {
    monitor_with_timing(child, cancel, events, telemetry, progress, None, deadline)
        .map(|(status, signals, _)| (status, signals))
}

fn monitor_with_timing(
    child: Child,
    cancel: &AtomicBool,
    events: &SyncSender<Event>,
    telemetry: Option<&Mutex<Option<RenderTelemetry>>>,
    progress: Option<(ProgressSlot, u32)>,
    timing: Option<crate::render_timing::Reader>,
    deadline: Option<Instant>,
) -> Result<(ExitStatus, usize, Option<crate::render_timing::RenderTiming>), String> {
    let mut child = Running(child);
    let stdout = child
        .0
        .stdout
        .take()
        .ok_or("Couldn't capture V-Ray output.")?;
    let stderr = child
        .0
        .stderr
        .take()
        .ok_or("Couldn't capture V-Ray diagnostics.")?;
    let (tx, rx) = mpsc::sync_channel(PIPE_LIMIT);
    let dropped = Arc::new(AtomicUsize::new(0));
    let vendor_signals = Arc::new(AtomicUsize::new(0));
    let out = start_reader(
        stdout,
        "",
        tx.clone(),
        Arc::clone(&dropped),
        Arc::clone(&vendor_signals),
        progress,
        timing,
    )?;
    let err = start_reader(
        stderr,
        "Error output: ",
        tx,
        Arc::clone(&dropped),
        Arc::clone(&vendor_signals),
        None,
        None,
    )?;
    let mut tail = VecDeque::new();
    let mut seen = 0_usize;
    let mut sampler = telemetry.map(|_| RenderSampler::new(child.0.id()));
    if let (Some(sampler), Some(latest)) = (&mut sampler, telemetry) {
        sampler.update(&child.0, latest);
    }
    let mut handle_line = |line: String| {
        seen += 1;
        if seen <= MAX_LIVE_LINES {
            let _ = events.try_send(Event::Log(line));
        } else {
            if tail.len() == MAX_TAIL_LINES {
                tail.pop_front();
            }
            tail.push_back(line);
        }
    };
    let status = loop {
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            return Err("V-Ray image inspection timed out.".into());
        }
        if cancel.load(Ordering::Acquire) {
            if !matches!(child.0.try_wait(), Ok(Some(_))) {
                child
                    .0
                    .kill()
                    .map_err(|e| format!("Could not stop the V-Ray tool: {e}"))?;
            }
            // Do not touch staging files until the direct process has stopped.
            child
                .0
                .wait()
                .map_err(|e| format!("Could not wait for the V-Ray tool to stop: {e}"))?;
            break None;
        }
        for line in rx.try_iter().take(PIPE_LIMIT) {
            handle_line(line);
        }
        if let Some(status) = child
            .0
            .try_wait()
            .map_err(|e| format!("Can't read process status: {e}"))?
        {
            break Some(status);
        }
        if let (Some(sampler), Some(latest)) = (&mut sampler, telemetry) {
            sampler.update(&child.0, latest);
        }
        thread::sleep(Duration::from_millis(25));
    };

    let wait_until = Instant::now() + Duration::from_millis(500);
    while !(out.is_finished() && err.is_finished()) && Instant::now() < wait_until {
        for line in rx.try_iter().take(PIPE_LIMIT) {
            handle_line(line);
        }
        thread::sleep(Duration::from_millis(5));
    }
    // A descendant might inherit the vendor's log pipes. Never wait indefinitely
    // for that pipe to close; incomplete readers can observe disconnection.
    for line in rx.try_iter().take(PIPE_LIMIT) {
        handle_line(line);
    }
    let suppressed =
        seen.saturating_sub(MAX_LIVE_LINES + tail.len()) + dropped.load(Ordering::Relaxed);
    if suppressed > 0 {
        let _ = events.try_send(Event::Log(format!(
            "{suppressed} log entries omitted to keep the diagnostics bounded."
        )));
    }
    for line in tail {
        let _ = events.try_send(Event::Log(line));
    }
    match status {
        Some(status) => {
            let timing = if out.is_finished() { out.join().ok().flatten() } else { None };
            Ok((status, vendor_signals.load(Ordering::Acquire), timing))
        }
        None => Err("Job cancelled. RayKit did not publish a result.".into()),
    }
}

fn start_reader<R: Read + Send + 'static>(
    mut stream: R,
    prefix: &'static str,
    sender: SyncSender<String>,
    dropped: Arc<AtomicUsize>,
    vendor_signals: Arc<AtomicUsize>,
    progress: Option<(ProgressSlot, u32)>,
    mut timing: Option<crate::render_timing::Reader>,
) -> Result<thread::JoinHandle<Option<crate::render_timing::RenderTiming>>, String> {
    thread::Builder::new()
        .name("raykit-log".into())
        .spawn(move || {
            let mut buffer = [0_u8; 8192];
            let mut bytes = Vec::with_capacity(LOG_LINE_LIMIT);
            let mut truncated = false;
            let mut emit = |bytes: &mut Vec<u8>, truncated: &mut bool| {
                if bytes.is_empty() {
                    return true;
                }
                let content = String::from_utf8_lossy(bytes);
                let line = content
                    .chars()
                    .filter(|c| !c.is_control() || *c == '\t')
                    .collect::<String>();
                // This is checked independently of the bounded display log.
                if line.contains("Could not load vray_optix_denoiser") {
                    vendor_signals.fetch_or(OPTIX_LOAD_FAILED, Ordering::Release);
                }
                if line.trim().eq_ignore_ascii_case("Denoising is aborted!") {
                    vendor_signals.fetch_or(DENOISER_ABORTED, Ordering::Release);
                }
                // Capture confirmation before forwarding to the bounded transcript.
                if !*truncated {
                    if let Some(reader) = timing.as_mut() {
                        reader.line(&line);
                    }
                    let signal = sampler_signal(&line)
                        | optix_sequence_signal(&line)
                        | missing_bitmap_signal(&line)
                        | render_denoiser_signal(&line)
                        | vfb_history_signal(&line)
                        | oidn_handle_signal(&line);
                    if signal != 0 {
                        vendor_signals.fetch_or(signal, Ordering::Release);
                    }
                }
                if !*truncated
                    && (line.contains("Starting frame ") || line.contains("Rendering image"))
                    && let Some((slot, frame)) = &progress
                    && let Ok(mut guard) = slot.lock()
                    && let Some(state) = guard.as_mut().filter(|state| state.frame == *frame)
                {
                    state.read_line(&line);
                }
                let displayed = format!(
                    "{prefix}{}{}",
                    line.trim_end(),
                    if *truncated { "…" } else { "" }
                );
                bytes.clear();
                *truncated = false;
                match sender.try_send(displayed) {
                    Ok(()) => true,
                    Err(TrySendError::Full(_)) => {
                        dropped.fetch_add(1, Ordering::Relaxed);
                        true
                    }
                    Err(TrySendError::Disconnected(_)) => false,
                }
            };
            loop {
                match stream.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(n) => {
                        for &byte in &buffer[..n] {
                            if matches!(byte, b'\r' | b'\n') {
                                if !emit(&mut bytes, &mut truncated) {
                                    return None;
                                }
                            } else if bytes.len() < LOG_LINE_LIMIT {
                                bytes.push(byte);
                            } else {
                                truncated = true;
                            }
                        }
                    }
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
            emit(&mut bytes, &mut truncated);
            timing.and_then(crate::render_timing::Reader::finish)
        })
        .map_err(|e| format!("Can't start log capture: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oidn_failure_explains_engine_error_only_for_failed_intel_jobs() {
        let signal = oidn_handle_signal("error: [VUtils::OIDNDenoiser::denoise] 2: handle is null");
        assert_eq!(signal, OIDN_HANDLE_FAILED);
        assert_eq!(oidn_handle_signal("error: unrelated handle is null"), 0);
        let failed = signal | DENOISER_ABORTED;
        let message = oidn_handle_failure(Tool::Denoise, DenoiserEngine::Intel, failed, true).unwrap();
        assert!(message.contains("processing device"));
        assert!(message.contains("did not publish"));
        assert!(oidn_handle_failure(Tool::Denoise, DenoiserEngine::Intel, signal, false).is_some());
        assert!(oidn_handle_failure(Tool::Denoise, DenoiserEngine::Intel, signal, true).is_none());
        assert!(oidn_handle_failure(Tool::Denoise, DenoiserEngine::Nvidia, failed, false).is_none());
        assert!(oidn_handle_failure(Tool::Render, DenoiserEngine::Intel, failed, false).is_none());
        assert!(oidn_handle_failure(Tool::Denoise, DenoiserEngine::Intel, DENOISER_ABORTED, true).is_none());
    }

    #[test]
    fn reader_captures_vfb_history_failure_even_when_log_is_full() {
        let (tx, rx) = mpsc::sync_channel(1);
        let dropped = Arc::new(AtomicUsize::new(0));
        let signals = Arc::new(AtomicUsize::new(0));
        let stream = io::Cursor::new(
            b"Line already fills the transcript\n[generateHistoryImageName] -1: Failed to generate temporary file name.\n",
        );
        let worker = start_reader(
            stream,
            "Error output: ",
            tx,
            Arc::clone(&dropped),
            Arc::clone(&signals),
            None,
            None,
        )
        .unwrap();
        worker.join().unwrap();
        assert_eq!(rx.into_iter().count(), 1);
        assert_eq!(dropped.load(Ordering::Acquire), 1);
        assert_eq!(signals.load(Ordering::Acquire), VFB_HISTORY_TEMP_FAILED);
    }

    #[test]
    fn render_history_temp_failure_explains_abort_with_or_without_a_staged_frame() {
        let signal = vfb_history_signal(
            "[2026/Nov/30|20:48:08] [242 MB] error: [generateHistoryImageName] -1: Failed to generate temporary file name.",
        );
        assert_eq!(signal, VFB_HISTORY_TEMP_FAILED);
        assert_eq!(vfb_history_signal("Failed to generate temporary file name."), 0);
        let with_frame = tool_exit_error(Tool::Render, "exit code: 3", signal, true);
        assert!(with_frame.contains("Frame Buffer history (exit code: 3)"));
        assert!(with_frame.contains("wrote a temporary frame"));
        assert!(with_frame.contains("did not publish"));
        let without_frame = tool_exit_error(Tool::Render, "exit code: 3", signal, false);
        assert!(!without_frame.contains("wrote a temporary frame"));
        assert!(without_frame.contains("did not publish"));
        for (tool, signals) in [(Tool::Render, 0), (Tool::Denoise, signal)] {
            let other = tool_exit_error(tool, "exit code: 3", signals, false);
            assert!(other.contains("exited unsuccessfully"));
            assert!(!other.contains("history"));
        }
    }

    fn request(tool: Tool) -> Request {
        Request {
            tool,
            executable: format!("{}.exe", tool.executable_stem()).into(),
            input: "unused".into(),
            output: "unused".into(),
            options: Options::default(),
        }
    }

    #[test]
    fn cinema_branch_priority_tracks_target_host_and_correct_exe_directory() {
        let host_a = PathBuf::from("Maxon Cinema 4D 2027");
        let host_b = PathBuf::from("Maxon").join("Cinema 4D 2026");
        assert_eq!(cinema_install_year(&host_a), Some(2027));
        assert_eq!(cinema_install_year(Path::new("Vantage")), None);
        assert_eq!(
            cinema_tool_dirs(Tool::Mesh, vec![host_a.clone(), host_b.clone()])[0],
            host_b.join("plugins").join("V-Ray").join("tools")
        );
        assert_eq!(
            cinema_tool_dirs(Tool::Render, vec![host_a, host_b.clone()])[0],
            host_b
                .join("plugins")
                .join("V-Ray")
                .join("res")
                .join("libs")
                .join("win64")
        );
    }

    #[test]
    fn named_denoising_keeps_main_first_and_rejects_selector_syntax() {
        let mut req = request(Tool::Denoise);
        req.options.denoise_elements = DenoiseElements::Named(vec!["RGB color".into(), "VRay Reflection".into()]);
        assert!(validate_denoiser_options(&mut req.options).is_ok());
        let args = command_args(&req, Path::new("render.vrimg"), Path::new("result"));
        assert!(args.iter().any(|arg| arg == "-denoiseElements=RGB color;VRay Reflection"));
        req.options.denoise_elements = DenoiseElements::All;
        assert!(command_args(&req, Path::new("render.vrimg"), Path::new("result")).iter()
            .any(|arg| arg == "-denoiseElements=all"));
        for name in ["*", "all", "Diffuse;Reflection", "-display=1", "pass?"] {
            req.options.denoise_elements = DenoiseElements::Named(vec![name.into()]);
            assert!(validate_denoiser_options(&mut req.options).is_err(), "{name}");
        }
    }

    #[test]
    fn documented_denoise_arguments_keep_spaces_and_unicode_in_one_token() {
        let mut denoise = request(Tool::Denoise);
        denoise.options.preset = Some("mild".into());
        let args = command_args(
            &denoise,
            Path::new("my сцена.exr"),
            Path::new("renderer output"),
        );
        assert_eq!(
            args,
            [
                "-inputFile=my сцена.exr",
                "-outputDirectory=renderer output",
                "-display=0",
                "-skipExisting=1",
                "-mode=mild",
                "-useGpu=2"
            ]
            .map(OsString::from)
        );
        denoise.options.no_gpu = true;
        assert!(
            command_args(&denoise, Path::new("a.exr"), Path::new("out"))
                .contains(&"-useGpu=0".into())
        );
    }

    #[test]
    fn standalone_ai_denoisers_use_own_device_and_mode_defaults() {
        for (engine, flag) in [
            (DenoiserEngine::Nvidia, "-engine=nvidia"),
            (DenoiserEngine::Intel, "-engine=intel"),
        ] {
            let mut req = request(Tool::Denoise);
            req.options.denoiser_engine = engine;
            let args = command_args(&req, Path::new("source.exr"), Path::new("private results"));
            assert!(args.contains(&flag.into()));
            assert!(args.contains(&"-display=0".into()));
            assert!(args.iter().all(|arg| {
                let a = arg.to_string_lossy();
                !a.starts_with("-useGpu=") && !a.starts_with("-useCpu=") && !a.starts_with("-mode=")
            }));
        }
    }

    #[test]
    fn incompatible_or_out_of_range_denoiser_options_are_rejected() {
        let custom = VrayCustom {
            strength: 1.2,
            radius: 10,
        };
        for mut incompatible in [
            Options {
                nvidia_upscale_2x: true,
                ..Options::default()
            },
            Options {
                intel_prefilter: true,
                ..Options::default()
            },
            Options {
                vray_custom: Some(custom),
                preset: Some("mild".into()),
                ..Options::default()
            },
            Options {
                vray_custom: Some(VrayCustom {
                    strength: f32::NAN,
                    radius: 10,
                }),
                ..Options::default()
            },
            Options {
                denoiser_engine: DenoiserEngine::Intel,
                vray_custom: Some(custom),
                ..Options::default()
            },
        ] {
            assert!(validate_denoiser_options(&mut incompatible).is_err());
        }
    }

    #[test]
    fn custom_and_engine_specific_settings_map_to_installed_flags() {
        let mut req = request(Tool::Denoise);
        let custom = VrayCustom {
            strength: 1.45,
            radius: 13,
        };
        assert!(custom.valid());
        assert!(
            !VrayCustom {
                strength: f32::NAN,
                radius: 13
            }
            .valid()
        );
        assert!(
            !VrayCustom {
                strength: 1.0,
                radius: 51
            }
            .valid()
        );
        req.options.vray_custom = Some(custom);
        let args = command_args(&req, Path::new("one.exr"), Path::new("result"));
        assert!(args.contains(&"-strength=1.45".into()));
        assert!(args.contains(&"-radius=13".into()));
        assert!(
            !args
                .iter()
                .any(|a| a.to_string_lossy().starts_with("-mode="))
        );
        req.options = Options {
            denoiser_engine: DenoiserEngine::Nvidia,
            nvidia_upscale_2x: true,
            ..Options::default()
        };
        let args = command_args(&req, Path::new("one.exr"), Path::new("result"));
        assert!(args.contains(&"-upscaleMode=1".into()));
        assert!(!args.contains(&"-prefilter=1".into()));
        req.options = Options {
            denoiser_engine: DenoiserEngine::Intel,
            intel_prefilter: true,
            ..Options::default()
        };
        let args = command_args(&req, Path::new("one.exr"), Path::new("result"));
        assert!(args.contains(&"-prefilter=1".into()));
        assert!(!args.contains(&"-upscaleMode=1".into()));
    }

    #[test]
    fn converters_use_positional_files_and_tiled_has_documented_switch() {
        let mut tiled = request(Tool::Tiled);
        tiled.options.tile_size = Some(128);
        let output = Path::new("result file.exr");
        let input = Path::new("source file.png");
        assert_eq!(
            command_args(&tiled, input, output),
            ["source file.png", "result file.exr", "-tileSize", "128"].map(OsString::from)
        );
        assert_eq!(
            command_args(&request(Tool::Vrimg), Path::new("a.vrimg"), output),
            ["a.vrimg", "result file.exr"].map(OsString::from)
        );
        assert_eq!(
            command_args(
                &request(Tool::Mesh),
                Path::new("a.obj"),
                Path::new("b.vrmesh")
            ),
            ["a.obj", "b.vrmesh"].map(OsString::from)
        );
    }

    #[test]
    fn generic_start_cannot_launch_render_and_explicit_start_requires_consent() {
        assert!(
            validate(request(Tool::Render), None)
                .unwrap_err()
                .contains("explicit confirmation")
        );
        assert_eq!(
            start_local_render(request(Tool::Render), 0, false, false)
                .err()
                .unwrap(),
            LOCAL_RENDER_NOTICE,
        );
        assert!(
            start_local_render(request(Tool::Render), MAX_RENDER_FRAME + 1, true, false)
                .err()
                .unwrap()
                .contains("Choose one frame")
        );
    }


    #[test]
    fn scene_include_arguments_are_bounded_ordered_and_never_split() {
        let staged = Stage::new(&env::temp_dir()).unwrap();
        let mut folders = RenderIncludes::default();
        let a = staged.0.join("Look library \u{00e9}\u{4e16}");
        let b = staged.0.join("second folder");
        for p in [&a, &b] { fs::create_dir(p).unwrap(); assert!(folders.add(p.clone()).unwrap()); }
        assert!(!folders.add(a.clone()).unwrap());
        assert!(folders.add("relative".into()).is_err());
        assert!(folders.add(staged.0.join("one;two")).is_err());
        assert!(folders.add(staged.0.join("..").join("elsewhere")).is_err());
        let mut cmd = Command::new("vray");
        folders.apply(&mut cmd).unwrap();
        assert_eq!(cmd.get_args().collect::<Vec<_>>(), [
            path_flag("-include=", &a), path_flag("-include=", &b),
        ]);
        assert!(!folders.remove(99));
        assert!(folders.remove(0));
        let missing = staged.0.join("does not exist");
        assert!(folders.add(missing).unwrap());
        assert!(folders.apply(&mut Command::new("vray")).is_err());
    }

    #[test]
    fn standalone_arguments_preserve_paths_and_have_exactly_one_local_frame() {
        let args = standalone_args(
            Path::new("test scène.vrscene"),
            Path::new("private output.exr"),
            LocalRender {
                frame: 0,
                show_vfb: false,
                overrides: RenderOverrides::default(),
            },
            None,
            None,
        );
        assert_eq!(
            args,
            [
                "-sceneFile=test scène.vrscene",
                "-imgFile=private output.exr",
                "-frames=0",
                "-noFrameNumbers=1",
                "-display=0",
                "-showProgress=2",
                "-progressUseCR=0",
                "-progressUseColor=0",
                "-resume=0",
                "-progressiveAutoSave=0",
                "-profilerMode=0",
            ]
            .map(OsString::from)
        );
    }

    #[test]
    fn render_profiler_writes_one_explicit_mode_and_one_private_destination_argument() {
        let directory = Path::new("stage/profile with spaces");
        for (mode, expected) in [
            (RenderProfiler::System, "-profilerMode=3"),
            (RenderProfiler::All, "-profilerMode=2"),
        ] {
            let args = standalone_args(
                Path::new("triangle.vrscene"), Path::new("output.exr"),
                LocalRender { frame: 0, show_vfb: false, overrides: RenderOverrides::default() },
                None, Some((mode, directory)),
            );
            assert_eq!(args.iter().filter(|a| a.to_string_lossy().starts_with("-profilerMode=")).collect::<Vec<_>>(), vec![&OsString::from(expected)]);
            assert!(args.contains(&OsString::from("-profilerOutputDir=stage/profile with spaces")));
            assert!(args.contains(&OsString::from("-profilerMaxDepth=1")));
        }
    }

    #[test]
    fn profiles_are_rejected_in_non_cpu_and_queued_renders() {
        let request = Request {
            tool: Tool::Render,
            executable: PathBuf::new(),
            input: PathBuf::new(),
            output: PathBuf::new(),
            options: Options { render_profiler: RenderProfiler::All, ..Options::default() },
        };
        let single = start_local_render(request.clone(), 0, true, false).err();
        assert!(single.unwrap().contains("Select the CPU engine"));
        let queue = frame_queue::start(request, vec![0], true, false).err();
        assert!(queue.unwrap().contains("Turn it off"));
    }

    #[test]
    fn native_vfb_is_opt_in_and_auto_closes_after_render() {
        let args = standalone_args(
            Path::new("scene.vrscene"),
            Path::new("render.exr"),
            LocalRender {
                frame: 1,
                show_vfb: true,
                overrides: RenderOverrides::default(),
            },
            None,
            None,
        );
        assert!(args.contains(&"-display=1".into()));
        assert!(!args.contains(&"-display=0".into()));
        assert!(args.contains(&"-autoClose=1".into()));
    }

    #[test]
    fn renderer_engine_and_camera_have_limited_literal_arguments() {
        let camera = CameraName::parse("  Caméra 03 - Atrium  ")
            .unwrap()
            .unwrap();
        for (engine, expected) in [
            (RenderEngine::Scene, None),
            (RenderEngine::Cpu, Some("-rtEngine=0")),
            (RenderEngine::CpuRt, Some("-rtEngine=1")),
            (RenderEngine::Cuda, Some("-rtEngine=5")),
            (RenderEngine::Rtx, Some("-rtEngine=7")),
        ] {
            let args = standalone_args(
                Path::new("scene.vrscene"),
                Path::new("result.exr"),
                LocalRender {
                    frame: 0,
                    show_vfb: false,
                    overrides: RenderOverrides {
                        engine,
                        ..Default::default()
                    },
                },
                Some(&camera),
                None,
            );
            let explicit = args
                .iter()
                .find(|argument| argument.to_string_lossy().starts_with("-rtEngine="));
            assert_eq!(explicit.and_then(|token| token.to_str()), expected);
            assert_eq!(args.last().unwrap(), "-camera=Caméra 03 - Atrium");
        }
        assert!(CameraName::parse(" ").unwrap().is_none());
        for invalid in ["A;B", "A\n-server", "A\"B", &"A".repeat(129)] {
            assert!(CameraName::parse(invalid).is_err());
        }
    }

    #[test]
    fn render_area_tokens_preserve_defaults_and_exclude_combined_rectangles() {
        for (area, expected) in [
            (RenderArea::Scene, vec![]),
            (RenderArea::FullFrame, vec!["-region=none"]),
            (
                RenderArea::Region([2, 7, 20, 36]),
                vec!["-region=2;7;20;36"],
            ),
            (
                RenderArea::Crop([2, 7, 20, 36]),
                vec!["-region=none", "-crop=2;7;20;36"],
            ),
        ] {
            let overrides = RenderOverrides {
                area,
                ..Default::default()
            };
            assert!(overrides.validate().is_ok());
            let actual = standalone_args(
                Path::new("scene.vrscene"),
                Path::new("output.exr"),
                LocalRender {
                    frame: 0,
                    show_vfb: false,
                    overrides,
                },
                None,
                None,
            );
            assert_eq!(
                actual[11..],
                expected.iter().map(OsString::from).collect::<Vec<_>>()
            );
        }
        for coords in [[2, 7, 2, 9], [0, 30, 20, 2], [0, 0, 41, 40], [0, 0, 40, 41]] {
            let overrides = RenderOverrides {
                size: Some([40, 40]),
                area: RenderArea::Region(coords),
                ..Default::default()
            };
            assert!(overrides.validate().is_err());
        }
        for area in [RenderArea::Region([0, 0, 40, 40]), RenderArea::Crop([39, 39, 40, 40])] {
            let overrides = RenderOverrides { size: Some([40, 40]), area, ..Default::default() };
            assert!(overrides.validate().is_ok());
        }
    }

    #[test]
    fn render_override_limits_are_independent_and_bounded() {
        let valid = RenderOverrides {
            size: Some([8192, 8192]),
            threads: Some(MAX_RENDER_THREADS),
            area: RenderArea::Scene,
            engine: RenderEngine::Scene,
            sampler: RenderSamplerMode::Scene,
            denoiser: RenderDenoiserMode::Scene,
        };
        assert!(valid.validate().is_ok());
        for size in [[0, 1080], [1, MAX_RENDER_EDGE + 1], [8192, 8193]] {
            assert!(
                RenderOverrides {
                    size: Some(size),
                    ..valid
                }
                .validate()
                .is_err()
            );
        }
        for threads in [0, MAX_RENDER_THREADS + 1] {
            assert!(
                RenderOverrides {
                    threads: Some(threads),
                    ..valid
                }
                .validate()
                .is_err()
            );
        }
        assert!(RenderOverrides::default().validate().is_ok());
    }

    #[test]
    fn render_asset_mapping_is_one_argument_and_rejects_ambiguous_paths() {
        let remap = RenderAssetRemap::parse(r"D:\Old folder\проекты\", r"E:\New folder\текстуры")
            .unwrap().unwrap();
        assert_eq!(remap.flag(), "-remapPath=D:/Old folder/проекты=E:/New folder/текстуры");
        assert_eq!(RenderAssetRemap::parse("", "   "), Ok(None));
        for (from, to) in [
            ("C:/Old", ""), ("C:/Old", "C:/Old/"), ("c:/oLD", "C:/Old"),
            ("C:Old", "D:/New"), ("//host/share/Old", "D:/New"), ("C:/", "D:/New"),
            ("C:/Old", "D:/New/../Escape"), ("C:/Old;D:/Other", "D:/New"),
            ("C:/Old", "D:/New=Extra"), ("C:/Old\nNext", "D:/New"),
            ("C:/Old", "D:/New/Trailing. "), ("C:/Old", "D://New"),
        ] {
            assert!(RenderAssetRemap::parse(from, to).is_err(), "accepted {from:?} -> {to:?}");
        }
    }

    #[test]
    fn multiple_asset_remaps_limit_duplicates_and_chains() {
        let first = ("C:/Original maps", "D:/New maps");
        let second = ("C:/Original maps two", "D:/New maps/second");
        let rules = RenderAssetRemaps::parse([first, second]).unwrap();
        assert_eq!(rules.len(), 2);
        assert_eq!(rules.0.iter().map(|r| r.flag()).collect::<Vec<_>>(),
            ["-remapPath=C:/Original maps=D:/New maps", "-remapPath=C:/Original maps two=D:/New maps/second"]);
        assert!(RenderAssetRemaps::parse([first, ("c:/ORIGINAL MAPS/inside", "D:/Other")]).is_err());
        assert!(RenderAssetRemaps::parse([first, ("D:/new maps/again", "E:/Shift")]).is_err());
        assert!(RenderAssetRemaps::parse([first, ("", "D:/New sky")]).unwrap_err().starts_with("Mapping 2:"));
        assert!(RenderAssetRemaps::parse([("", "  ")]).unwrap().is_empty());
        let source: Vec<_> = (0..5).map(|i| format!("C:/Map {i}")).collect();
        assert!(RenderAssetRemaps::parse(source.iter().map(|from| (from.as_str(), "D:/Target"))).is_err());
    }

    #[test]
    fn explicit_cpu_sampler_flags_limit_applicability_and_keep_scene_default() {
        let build = |overrides| standalone_args(
            Path::new("scene.vrscene"), Path::new("output.exr"),
            LocalRender { frame: 0, show_vfb: false, overrides }, None, None
        );
        assert!(!build(RenderOverrides::default()).iter().any(|arg| arg.to_string_lossy().starts_with("-parameterOverride=")));
        for (sampler, ty) in [(RenderSamplerMode::Bucket, 1), (RenderSamplerMode::Progressive, 3)] {
            let overrides = RenderOverrides { engine: RenderEngine::Cpu, sampler, ..Default::default() };
            assert!(overrides.validate().is_ok());
            let args = build(overrides);
            let flag = OsString::from(format!("-parameterOverride=SettingsImageSampler::type={ty}"));
            assert_eq!(args.iter().filter(|arg| *arg == &flag).count(), 1);
            for engine in [RenderEngine::Scene, RenderEngine::CpuRt, RenderEngine::Cuda, RenderEngine::Rtx] {
                assert!(RenderOverrides { engine, ..overrides }.validate().is_err());
            }
        }
    }

    #[test]
    fn sampler_evidence_requires_override_and_expected_active_mode() {
        let ack = sampler_signal("[time] [227 MB] Parameter 'AA_Settings.type' overridden successfully.");
        let prog = sampler_signal("[time] [249 MB]   Peak memory for \"Progressive image sampler\": 5.34 MiB");
        let bucket = sampler_signal("[time] [239 MB] Peak memory for \"Bucket image sampler\": < 1 MiB");
        assert!(RenderSamplerMode::Progressive.confirmed_by(ack | prog));
        assert!(RenderSamplerMode::Bucket.confirmed_by(ack | bucket));
        assert!(!RenderSamplerMode::Progressive.confirmed_by(prog));
        assert!(!RenderSamplerMode::Progressive.confirmed_by(ack | bucket));
        assert!(!RenderSamplerMode::Progressive.confirmed_by(ack | prog | bucket));
        assert_eq!(sampler_signal("Peak memory for \"Progressive image sampler\": 0 B"), 0);
        assert_eq!(sampler_signal("Parameter 'anything.type' could not be overridden."), 0);
        assert!(RenderSamplerMode::Scene.confirmed_by(0));
    }

    #[test]
    fn cpu_counters_are_normalized_against_wall_time_and_logical_processors() {
        let seconds = Duration::from_secs(2);
        assert_eq!(
            normalized_cpu(10_000_000, 30_000_000, seconds, 4),
            Some(25.0)
        );
        assert_eq!(normalized_cpu(12, 12, seconds, 4), Some(0.0));
        assert_eq!(normalized_cpu(12, 10, seconds, 4), None);
        assert_eq!(normalized_cpu(0, 10, Duration::ZERO, 4), None);
        assert_eq!(normalized_cpu(0, 10, seconds, 0), None);
        assert_eq!(normalized_cpu(0, 90_000_000, seconds, 4), Some(100.0));
    }

    #[cfg(windows)]
    #[test]
    fn windows_sampler_reads_only_the_owned_child() {
        use std::os::windows::process::CommandExt;
        let executable = env::current_exe().expect("test executable");
        let mut command = Command::new(executable);
        let (_, module) = module_path!().split_once("::").expect("test module");
        let fixture = format!("{module}::windows_sampler_child_fixture");
        command
            .args(["--exact", &fixture])
            .env("RAYKIT_TELEMETRY_FIXTURE", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(0x0800_0000);
        let mut child = Running(command.spawn().expect("owned test process"));
        let mut sampler = RenderSampler::new(child.0.id());
        let latest = Mutex::new(None);
        sampler.update(&child.0, &latest);
        let first = latest.lock().unwrap().expect("initial sample");
        assert_eq!(first.pid, child.0.id());
        assert_eq!(first.cpu_percent, None);
        thread::sleep(RENDER_SAMPLE_PERIOD + Duration::from_millis(25));
        assert!(
            child.0.try_wait().unwrap().is_none(),
            "fixture exited too early"
        );
        sampler.update(&child.0, &latest);
        let next = latest.lock().unwrap().expect("second sample");
        assert_eq!(next.pid, child.0.id());
        assert!(next.sampled_at > first.sampled_at);
        assert!(next.ram_bytes.is_some_and(|bytes| bytes > 0));
        assert!(
            next.cpu_percent
                .is_some_and(|percent| (0.0..=100.0).contains(&percent))
        );
        // Running's Drop stops the disposable fixture if still active.
    }

    #[cfg(windows)]
    #[test]
    fn windows_sampler_child_fixture() {
        if env::var_os("RAYKIT_TELEMETRY_FIXTURE").as_deref() != Some(OsStr::new("1")) {
            return;
        }
        // Stay alive until the owning test drops the pipe or terminates this
        // process. A busy loop with a fixed deadline was flaky on loaded hosts.
        let mut byte = [0_u8; 1];
        let _ = io::stdin().read(&mut byte);
    }

    #[test]
    fn publish_is_no_clobber_even_if_destination_appears_after_preflight() {
        let temp = Stage::new(&env::temp_dir()).unwrap();
        let source = temp.0.join("stage.exr");
        let target = temp.0.join("existing.exr");
        fs::write(&source, "new bytes").unwrap();
        fs::write(&target, "original data").unwrap();
        assert!(publish(&source, &target).is_err());
        assert_eq!(fs::read_to_string(&target).unwrap(), "original data");
        let another = temp.0.join("other.exr");
        publish(&source, &another).unwrap();
        assert_eq!(fs::read_to_string(&another).unwrap(), "new bytes");
    }

    #[test]
    fn literal_file_only_rejects_chaos_wildcards() {
        assert!(has_wildcards(Path::new("anim_????.exr")));
        assert!(has_wildcards(Path::new("folder*/my render.exr")));
        assert!(!has_wildcards(Path::new("origin & result (full).exr")));
        assert!(!has_wildcards(Path::new(r"\\?\D:\renders\origin.exr")));
    }

    #[cfg(unix)]
    mod fake_binaries {
        use super::*;
        use std::{ops::Deref, os::unix::fs::PermissionsExt, sync::MutexGuard};

        struct Fixture {
            stage: Stage,
            // Another fork may briefly hold the script's writable FD before
            // execve closes it. Serialize fake script generation + launches
            // so this Linux ETXTBSY race cannot make the suite flaky.
            _serialized: MutexGuard<'static, ()>,
        }

        impl Deref for Fixture {
            type Target = Stage;
            fn deref(&self) -> &Self::Target {
                &self.stage
            }
        }

        fn setup(tool: Tool, ext: &str, output: &str, shell_body: &str) -> (Fixture, Request) {
            static SERIALIZE_SCRIPTS: Mutex<()> = Mutex::new(());
            let _serialized = SERIALIZE_SCRIPTS
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let temp = Stage::new(&env::temp_dir()).unwrap();
            let directory = temp.0.join("installed Tools");
            fs::create_dir(&directory).unwrap();
            let executable = directory.join(tool.executable_stem());
            fs::write(&executable, format!("#!/bin/sh\nset -eu\n{shell_body}\n")).unwrap();
            fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
            let input = temp.0.join(format!("source ; with spaces.{ext}"));
            fs::write(&input, "original data").unwrap();
            let target = temp.0.join(format!("result with spaces.{output}"));
            let mut request = request(tool);
            request.executable = executable;
            request.input = input;
            request.output = target;
            (
                Fixture {
                    stage: temp,
                    _serialized,
                },
                request,
            )
        }

        fn done(job: &Job) -> (Result<PathBuf, String>, Vec<String>) {
            let mut logs = vec![];
            loop {
                match job.events.recv_timeout(Duration::from_secs(8)).unwrap() {
                    Event::Done(result) => return (result, logs),
                    Event::Log(line) => logs.push(line),
                }
            }
        }

        fn assert_stage_clean(temp: &Stage) {
            assert!(
                !fs::read_dir(&temp.0)
                    .unwrap()
                    .filter_map(Result::ok)
                    .any(|e| { e.file_name().to_string_lossy().starts_with(".raykit-work-") })
            );
        }

        #[test]
        fn vrimg_inspection_runs_literal_read_only_command_in_private_folder() {
            let (temp, request)=setup(Tool::Vrimg,"vrimg","exr",r#"
                test "$#" -eq 2
                test "$1" = '-info'
                test "$(cat "$2")" = 'original data'
                test "${2%/*}" != "$PWD"
                printf 'Resolution: 96 x 64\nNumber of channels: 1\n    "RGB color";  type: RGB color;  alias: unknown\n'
            "#);
            let job=vrimg_info::start(request.executable.clone(),request.input.clone()).unwrap();
            let report=job.result.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
            assert_eq!(report.dimensions,Some([96,64]));
            assert_eq!(report.channels[0].name,"RGB color");
            assert_eq!(fs::read_to_string(&request.input).unwrap(),"original data");
            assert!(!request.output.exists());
            assert_stage_clean(&temp);
        }

        #[test]
        fn direct_conversion_discovery_publication_and_dual_stream_logs() {
            let (temp, request) = setup(
                Tool::Tiled,
                "png",
                "exr",
                r#"test "$3" = "-tileSize"
test "$4" = "128"
printf 'progress 90%%\rcomplete\n'
printf 'diagnostic\n' >&2
test "$(cat "$1")" = "original data"
printf '\166\057\061\001\002\002\000\000compression\000compression\000\001\000\000\000\003tiles\000tiledesc\000\011\000\000\000\200\000\000\000\200\000\000\000\021\000data' > "$2""#,
            );
            let mut request = request;
            request.options.tile_size = Some(128);
            assert_eq!(
                discover(Tool::Tiled, Some(&temp.0)),
                Some(request.executable.clone())
            );
            let job = start(request.clone()).unwrap();
            let (result, logs) = done(&job);
            assert_eq!(result.unwrap(), request.output);
            let output = crate::vrimg_export::read_exr_header(&request.output).unwrap();
            assert_eq!(output.tile_desc, Some(([128, 128], 1)));
            assert_eq!(fs::read_to_string(&request.input).unwrap(), "original data");
            let mut mismatch = request.clone();
            mismatch.options.tiled_encoding.compression = crate::vrimg_export::Compression::Piz;
            mismatch.output = temp.0.join("rejected.exr");
            let (result, _) = done(&start(mismatch.clone()).unwrap());
            assert!(result.unwrap_err().contains("PIZ"));
            assert!(!mismatch.output.exists());
            assert!(logs.iter().any(|line| line == "progress 90%"));
            assert!(logs.iter().any(|line| line == "complete"));
            assert!(logs.iter().any(|line| line == "Error output: diagnostic"));
            assert_stage_clean(&temp);
        }

        #[test]
        fn denoiser_legacy_adjacent_write_only_touches_private_copy() {
            let (temp, request) = setup(
                Tool::Denoise,
                "vrimg",
                "vrimg",
                r#"input="${1#-inputFile=}"
test "$3" = "-display=0"
test "$4" = "-skipExisting=1"
test "${input##*/}" = "raykit_source.vrimg"
printf 'fake result' > "${input%.vrimg}_denoised.vrimg"
printf 'vendor overwrote working copy' > "$input""#,
            );
            let (result, _) = done(&start(request.clone()).unwrap());
            assert_eq!(result.unwrap(), request.output);
            assert_eq!(fs::read_to_string(&request.input).unwrap(), "original data");
            assert_eq!(fs::read_to_string(&request.output).unwrap(), "fake result");
            assert_stage_clean(&temp);
        }

        #[test]
        fn nvidia_loader_warning_or_abort_blocks_even_written_output() {
            for (message, expected) in [
                (
                    "warning: Could not load vray_optix_denoiser, error 126",
                    "could not load NVIDIA OptiX",
                ),
                ("Denoising is aborted!", "aborted denoising"),
            ] {
                let script = format!(
                    "dest=\"${{2#-outputDirectory=}}\"\nprintf 'unprocessed' > \"$dest/raykit_source.exr\"\nprintf '%s\\n' '{message}' >&2"
                );
                let (temp, mut request) = setup(Tool::Denoise, "exr", "exr", &script);
                request.options.denoiser_engine = DenoiserEngine::Nvidia;
                let (result, _) = done(&start(request.clone()).unwrap());
                assert!(result.unwrap_err().contains(expected));
                assert!(!request.output.exists());
                assert_stage_clean(&temp);
            }
        }

        #[test]
        fn nvidia_vrimg_upscale_checks_both_windows_before_publishing() {
            let (temp, mut request) = setup(
                Tool::Denoise, "vrimg", "vrimg",
                r#"dest="${2#-outputDirectory=}"
printf 'vendor upscale' > "$dest/raykit_source.vrimg""#,
            );
            request.options.denoiser_engine = DenoiserEngine::Nvidia;
            request.options.nvidia_upscale_2x = true;
            assert!(start(request.clone()).err().unwrap().contains("converter"));
            let tools = request.executable.parent().unwrap();
            let checker = tools.join("vrimg2exr");
            fs::write(
                &checker,
                r#"#!/bin/sh
set -eu
if [ "$(cat "$1")" = "original data" ]; then cp original.exr "$2"; else cp result.exr "$2"; fi
"#,
            ).unwrap();
            fs::set_permissions(&checker, fs::Permissions::from_mode(0o700)).unwrap();
            request.options.vrimg_upscale_verifier = Some(checker);
            let fixture = crate::exr_windows::tests::fixture;
            let src = [0,0,127,95];
            let dbl = [0,0,255,191];
            fs::write(tools.join("original.exr"),fixture(src,src)).unwrap();
            fs::write(tools.join("result.exr"),fixture(dbl,src)).unwrap();
            let (failed,_) = done(&start(request.clone()).unwrap());
            assert!(failed.unwrap_err().contains("256 × 192 canvas with 128 × 96 pixels"));
            assert!(!request.output.exists());
            assert_eq!(fs::read_to_string(&request.input).unwrap(),"original data");
            assert_stage_clean(&temp);
            fs::write(tools.join("result.exr"),fixture(dbl,dbl)).unwrap();
            let (passed,logs) = done(&start(request.clone()).unwrap());
            assert_eq!(passed.unwrap(),request.output);
            assert_eq!(fs::read_to_string(&request.input).unwrap(),"original data");
            assert_eq!(fs::read_to_string(&request.output).unwrap(),"vendor upscale");
            assert!(logs.iter().any(|l| l.contains("wrote the full frame")));
            assert_stage_clean(&temp);
        }

        #[test]
        fn nvidia_upscale_refuses_to_publish_underfilled_exr_then_accepts_full_area() {
            let (temp, mut request) = setup(
                Tool::Denoise,
                "exr",
                "exr",
                r#"dest="${2#-outputDirectory=}"
cp scaled.exr "$dest/raykit_source.exr""#,
            );
            let source = [0, 0, 127, 95];
            let scaled = [0, 0, 255, 191];
            let fixture = crate::exr_windows::tests::fixture;
            request.options.denoiser_engine = DenoiserEngine::Nvidia;
            request.options.nvidia_upscale_2x = true;
            fs::write(&request.input, fixture(source, source)).unwrap();
            let vendor = request.executable.parent().unwrap().join("scaled.exr");
            fs::write(&vendor, fixture(scaled, source)).unwrap();
            let (failed, _) = done(&start(request.clone()).unwrap());
            assert!(
                failed
                    .unwrap_err()
                    .contains("256 × 192 canvas with 128 × 96 pixels")
            );
            assert!(!request.output.exists());
            assert_stage_clean(&temp);
            fs::write(&vendor, fixture(scaled, scaled)).unwrap();
            let (passed, _) = done(&start(request.clone()).unwrap());
            assert_eq!(passed.unwrap(), request.output);
            assert_stage_clean(&temp);
        }

        #[test]
        fn no_output_zero_byte_output_and_failed_process_all_leave_target_absent() {
            for script in [
                "exit 0",
                r#": > "$2""#,
                r#"printf 'partial' > "$2"; exit 7"#,
            ] {
                let (temp, request) = setup(Tool::Vrimg, "vrimg", "exr", script);
                let (result, _) = done(&start(request.clone()).unwrap());
                assert!(result.is_err());
                assert!(!request.output.exists());
                assert_stage_clean(&temp);
            }
        }

        #[test]
        fn cancellation_stops_a_running_tool_and_does_not_publish_partial_result() {
            let (temp, request) = setup(
                Tool::Mesh,
                "ply",
                "vrmesh",
                r#"printf 'partial' > "$2"
printf 'waiting\n'
exec /bin/sleep 60"#,
            );
            let job = start(request.clone()).unwrap();
            let first = job.events.recv_timeout(Duration::from_secs(6)).unwrap();
            assert!(matches!(first, Event::Log(text) if text == "waiting"));
            job.cancel.store(true, Ordering::Release);
            let (result, _) = done(&job);
            assert!(result.unwrap_err().contains("cancelled"));
            assert!(!request.output.exists());
            assert_stage_clean(&temp);
        }

        #[test]
        fn trusted_render_uses_stage_and_publishes_the_requested_exr_only() {
            let (temp, mut request) = setup(
                Tool::Render,
                "vrscene",
                "exr",
                r#"scene="${1#-sceneFile=}"
output="${2#-imgFile=}"
test "${output%/*}" = "$PWD"
test "$(cat "$scene")" = "original data"
test "$3" = "-frames=37"
test "$4" = "-noFrameNumbers=1"
test "$5" = "-display=0"
test "$6" = "-showProgress=2"
test "$#" = 14 || exit 7
test "${12}" = "-imgWidth=1920" || exit 8
test "${13}" = "-imgHeight=1080" || exit 9
test "${14}" = "-numThreads=4" || exit 10
printf '\166\057\061\001\002\000\000\000payload' > "$output"
printf 'additional data' > other-file.exr
printf 'Frame 37 finished\n'"#,
            );
            request.options.render_overrides = RenderOverrides {
                size: Some([1920, 1080]),
                threads: Some(4),
                area: RenderArea::Scene,
                engine: RenderEngine::Scene,
                sampler: RenderSamplerMode::Scene,
                denoiser: RenderDenoiserMode::Scene,
            };
            let (result, logs) =
                done(&start_local_render(request.clone(), 37, true, false).unwrap());
            assert_eq!(result.unwrap(), request.output);
            assert!(has_openexr_signature(&request.output));
            assert_eq!(fs::read_to_string(&request.input).unwrap(), "original data");
            assert!(!temp.0.join("other-file.exr").exists());
            assert!(logs.iter().any(|line| line == "Frame 37 finished"));
            assert_stage_clean(&temp);
        }

        #[test]
        fn sampler_override_requires_vendor_evidence_before_publish() {
            for (diagnostics, accepts) in [
                ("Peak memory for \"Progressive image sampler\": 5.34 MiB", false),
                ("Parameter 'aa.type' overridden successfully.\nPeak memory for \"Bucket image sampler\": 3.1 MiB", false),
                ("Parameter 'aa.type' overridden successfully.\nPeak memory for \"Progressive image sampler\": 5.34 MiB", true),
            ] {
                let (temp, mut request) = setup(Tool::Render, "vrscene", "exr", &format!(
                    r#"test "${{13}}" = "-parameterOverride=SettingsImageSampler::type=3" || exit 7
                    printf '%s\n' '{printed}'
                    printf '\166\057\061\001\002\000\000\000payload' > "${{2#-imgFile=}}"
                    "#,
                    printed=diagnostics.replace('\\', "\\\\").replace('\'', "'\"'\"'")
                ));
                request.options.render_overrides = RenderOverrides {
                    engine: RenderEngine::Cpu,
                    sampler: RenderSamplerMode::Progressive,
                    ..Default::default()
                };
                let (result, _) = done(&start_local_render(request.clone(), 0, true, false).unwrap());
                if accepts {
                    assert_eq!(result.unwrap(), request.output);
                } else {
                    assert!(result.unwrap_err().contains("did not confirm the requested image sampler"));
                }
                assert_eq!(request.output.exists(), accepts);
                assert_stage_clean(&temp);
            }
        }

        #[test]
        fn frame_queue_runs_ordered_and_stops_on_first_error() {
            use frame_queue::{FrameState, output_path};
            let (temp, request) = setup(Tool::Render, "vrscene", "exr", r#"
                if test "$3" = "-frames=7"; then exit 17; fi
                printf '\166\057\061\001\002\000\000\000%s' "$3" > "${2#-imgFile=}"
            "#);
            let frames = vec![12, 2, 7, 13];
            assert!(frame_queue::start(request.clone(), frames.clone(), false, false).is_err());
            let (job, report) = frame_queue::start(request.clone(), frames, true, false).unwrap();
            let (result, logs) = done(&job);
            assert!(result.unwrap_err().contains("frame 7"));
            let frames_started: Vec<_> = logs.iter().filter(|s| s.contains("Starting local render")).map(String::as_str).collect();
            assert_eq!(frames_started, [
                "Starting local render for frame 12.",
                "Starting local render for frame 2.",
                "Starting local render for frame 7.",
            ]);
            let report = report.lock().unwrap();
            assert_eq!(report[0].state, FrameState::Rendered);
            assert_eq!(report[1].state, FrameState::Rendered);
            assert!(matches!(report[2].state, FrameState::Failed(_)));
            assert_eq!(report[3].state, FrameState::Pending);
            assert!(output_path(&request.output, 12).unwrap().exists());
            assert!(!output_path(&request.output, 13).unwrap().exists());
            assert!(!request.output.exists());
            assert_stage_clean(&temp);
        }

        #[test]
        fn frame_queue_skips_only_decodable_exrs_by_opt_in() {
            use frame_queue::{FrameState, output_path};
            let (temp, request) = setup(Tool::Render, "vrscene", "exr", r#"
                printf '\166\057\061\001\002\000\000\000%s' "$3" > "${2#-imgFile=}"
            "#);
            let valid = output_path(&request.output, 5).unwrap();
            image::ImageBuffer::from_pixel(2, 2, image::Rgb([0.3f32, 0.5, 0.8])).save(&valid).unwrap();
            let bytes = fs::read(&valid).unwrap();
            let fake = output_path(&request.output, 9).unwrap();
            fs::write(&fake, b"\x76\x2f\x31\x01\x02\x00\x00\x00truncated").unwrap();
            let (job, _) = frame_queue::start(request.clone(), vec![3, 5], true, false).unwrap();
            assert!(done(&job).0.unwrap_err().contains("did not start"));
            assert!(!output_path(&request.output, 3).unwrap().exists());
            let (job, report) = frame_queue::start(request.clone(), vec![5, 3, 9], true, true).unwrap();
            assert!(done(&job).0.unwrap_err().contains("could not be verified"));
            assert_eq!(fs::read(&valid).unwrap(), bytes);
            assert_eq!(fs::read(&fake).unwrap(), b"\x76\x2f\x31\x01\x02\x00\x00\x00truncated");
            let report = report.lock().unwrap();
            assert_eq!(report[0].state, FrameState::Skipped);
            assert_eq!(report[1].state, FrameState::Rendered);
            assert!(matches!(report[2].state, FrameState::Failed(_)));
            assert_stage_clean(&temp);
        }

        #[test]
        fn owned_stdout_progress_survives_a_saturated_transcript_and_clears_on_stop() {
            let (temp, request) = setup(Tool::Render, "vrscene", "exr", r#"
                i=0
                while [ "$i" -lt 400 ]; do
                    printf 'log filler %s\n' "$i"
                    i=$((i + 1))
                done
                printf '[2026/Nov/29|16:58:25] [271 MB] Rendering image...: 41.00%% [ 0h 0m 0.2s] [ 0h 0m 0.3s est]\r'
                exec /bin/sleep 6
            "#);
            let job = start_local_render(request.clone(), 4, true, false).unwrap();
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                let p = *job.progress.lock().unwrap();
                if p.is_some_and(|p| p.percent == Some(41.)) {
                    assert_eq!(p.unwrap().frame, 4);
                    assert_eq!(p.unwrap().eta, Some(Duration::from_millis(300)));
                    break;
                }
                assert!(Instant::now() < deadline, "progress did not reach the owned slot");
                thread::sleep(Duration::from_millis(15));
            }
            job.cancel.store(true, Ordering::Release);
            assert!(done(&job).0.unwrap_err().contains("cancelled"));
            assert!(job.progress.lock().unwrap().is_none());
            assert!(!request.output.exists());
            assert_stage_clean(&temp);
        }

        #[test]
        fn frame_queue_cancellation_preserves_finished_and_discards_partial() {
            use frame_queue::{FrameState, output_path};
            let (temp, request) = setup(Tool::Render, "vrscene", "exr", r#"
                printf '\166\057\061\001\002\000\000\000%s' "$3" > "${2#-imgFile=}"
                if test "$3" = "-frames=2"; then printf 'second running\n'; exec /bin/sleep 30; fi
            "#);
            let (job, report) = frame_queue::start(request.clone(), vec![1, 2, 3], true, false).unwrap();
            loop {
                match job.events.recv_timeout(Duration::from_secs(6)).unwrap() {
                    Event::Log(s) if s == "second running" => break,
                    Event::Log(_) => (),
                    other => panic!("fixture failed: {other:?}"),
                }
            }
            job.cancel.store(true, Ordering::Release);
            assert!(done(&job).0.unwrap_err().contains("Completed frames were kept"));
            assert!(output_path(&request.output, 1).unwrap().exists());
            assert!(!output_path(&request.output, 2).unwrap().exists());
            let report = report.lock().unwrap();
            assert_eq!(report[0].state, FrameState::Rendered);
            assert_eq!(report[1].state, FrameState::Cancelled);
            assert_eq!(report[2].state, FrameState::Pending);
            assert_stage_clean(&temp);
        }

        #[test]
        fn unsafe_override_is_rejected_before_vendor_spawn() {
            let (temp, mut request) = setup(Tool::Render, "vrscene", "exr", "exit 11");
            request.options.render_overrides.size = Some([MAX_RENDER_EDGE, MAX_RENDER_EDGE]);
            let error = start_local_render(request.clone(), 0, true, false)
                .err()
                .unwrap();
            assert!(error.contains("dimensions"));
            assert!(!request.output.exists());
            assert_stage_clean(&temp);
        }

        #[test]
        fn render_refuses_non_exr_extension_existing_target_and_invalid_exr_output() {
            let (temp, request) = setup(
                Tool::Render,
                "vrscene",
                "exr",
                r#"printf 'not an EXR' > "${2#-imgFile=}""#,
            );
            let mut wrong_extension = request.clone();
            wrong_extension.output.set_extension("png");
            assert!(
                start_local_render(wrong_extension, 0, true, false)
                    .err()
                    .unwrap()
                    .contains(".exr")
            );
            fs::write(&request.output, "keep this").unwrap();
            assert!(
                start_local_render(request.clone(), 0, true, false)
                    .err()
                    .unwrap()
                    .contains("already exists")
            );
            assert_eq!(fs::read_to_string(&request.output).unwrap(), "keep this");
            fs::remove_file(&request.output).unwrap();
            let (result, _) = done(&start_local_render(request.clone(), 0, true, false).unwrap());
            assert!(result.unwrap_err().contains("expected OpenEXR"));
            assert!(!request.output.exists());
            assert_stage_clean(&temp);
        }

        #[test]
        fn cancelled_render_discards_its_private_exr_and_logs_truthfully() {
            let (temp, request) = setup(
                Tool::Render,
                "vrscene",
                "exr",
                r#"printf '\166\057\061\001\002\000\000\000partial' > "${2#-imgFile=}"
printf 'mock rendering\n'
exec /bin/sleep 60"#,
            );
            let job = start_local_render(request.clone(), 10, true, false).unwrap();
            loop {
                match job.events.recv_timeout(Duration::from_secs(6)).unwrap() {
                    Event::Log(line) if line == "mock rendering" => break,
                    Event::Log(_) => continue,
                    Event::Done(result) => {
                        panic!("fake renderer ended before cancellation: {result:?}")
                    }
                }
            }
            let reading = job.telemetry.lock().unwrap().expect("running child PID");
            assert!(reading.pid > 0);
            #[cfg(not(windows))]
            assert_eq!((reading.cpu_percent, reading.ram_bytes), (None, None));
            job.cancel.store(true, Ordering::Release);
            let (result, _) = done(&job);
            assert!(result.unwrap_err().contains("RayKit did not publish"));
            assert_eq!(*job.telemetry.lock().unwrap(), None);
            assert!(!request.output.exists());
            assert_stage_clean(&temp);
        }
    }
}

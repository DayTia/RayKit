//! Bounded V-Ray and NVIDIA sequences, using only staged EXR copies.
use super::*;
use std::sync::mpsc::TryRecvError;

pub const MAX_FRAMES: u16 = 120;
const MAX_SOURCE_BYTES: u64 = 32 * 1024 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct Request {
    pub executable: PathBuf,
    pub first: PathBuf,
    pub parent: PathBuf,
    pub count: u16,
    pub blend: bool,
    pub outside_context: bool,
    pub nvidia_temporal: bool,
    pub options: Options,
}

struct Sequence {
    sources: Vec<PathBuf>,
    selected: std::ops::Range<usize>,
    output: PathBuf,
}

/// Resolve just the frame at the playhead. This does not stage or launch a processing job.
pub fn preview_frame(first: &Path, offset: u32) -> Result<(u32, PathBuf), String> {
    if extension(first) != "exr" || has_wildcards(first) || offset >= u32::from(MAX_FRAMES) {
        return Err("Choose a numbered EXR and a frame inside the preview range.".into());
    }
    let stem = first.file_stem().and_then(OsStr::to_str)
        .ok_or("Use a numbered EXR with a readable file name.")?;
    let split = stem.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    let (prefix, digits) = stem.split_at(split);
    if digits.is_empty() || digits.len() > 9 {
        return Err("The first frame name must end in 1–9 digits, e.g. shot_0001.exr.".into());
    }
    let number = digits.parse::<u32>().map_err(|_| "Could not read the first frame number.")? + offset;
    let token = format!("{number:0width$}", width = digits.len());
    if token.len() != digits.len() { return Err("The playhead exceeds the number padding.".into()); }
    let suffix = first.extension().and_then(OsStr::to_str).ok_or("Choose an EXR file.")?;
    Ok((number, first.with_file_name(format!("{prefix}{token}.{suffix}"))))
}

fn plan(
    first: &Path,
    parent: &Path,
    count: u16,
    outside_context: bool,
) -> Result<Sequence, String> {
    if !(2..=MAX_FRAMES).contains(&count) {
        return Err(format!(
            "Choose between 2 and {MAX_FRAMES} contiguous frames."
        ));
    }
    let first = absolute(first)?;
    let parent = absolute(parent)?;
    if has_wildcards(&first) || has_wildcards(&parent) || !parent.is_dir() {
        return Err("Choose a numbered EXR file and an existing output folder.".into());
    }
    if extension(&first) != "exr" {
        return Err("Choose the first numbered EXR in the sequence.".into());
    }
    let stem = first
        .file_stem()
        .and_then(OsStr::to_str)
        .ok_or("Use a numbered EXR with a readable file name.")?;
    let split = stem.trim_end_matches(|c: char| c.is_ascii_digit()).len();
    let (prefix, digits) = stem.split_at(split);
    if digits.is_empty() || digits.len() > 9 {
        return Err("The first frame name must end in 1–9 digits, e.g. shot_0001.exr.".into());
    }
    let start = digits
        .parse::<u32>()
        .map_err(|_| "Could not read the first frame number.")?;
    let suffix = first
        .extension()
        .and_then(OsStr::to_str)
        .ok_or("Choose an EXR extension.")?;
    let output_prefix = prefix.trim_end_matches(['-', '_', '.', ' ']);
    let output = parent.join(format!(
        "{}-denoised",
        if output_prefix.is_empty() {
            "sequence"
        } else {
            output_prefix
        }
    ));
    match fs::symlink_metadata(&output) {
        Ok(_) => {
            return Err("The result folder already exists. Choose another output location.".into());
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("Could not check the result folder: {e}")),
    }
    let input_folder = first
        .parent()
        .ok_or("Choose a specific numbered input file.")?;
    let end = start + u32::from(count);
    let mut sources = Vec::with_capacity(usize::from(count) + 2);
    let mut total = 0u64;
    let mut add = |frame, optional| -> Result<bool, String> {
        let token = format!("{frame:0width$}", width = digits.len());
        if token.len() != digits.len() {
            return if optional {
                Ok(false)
            } else {
                Err("The selected range exceeds the number padding in the filename.".into())
            };
        }
        let name = format!("{prefix}{token}.{suffix}");
        let source = input_folder.join(&name);
        let meta = match fs::symlink_metadata(&source) {
            Ok(meta) => meta,
            Err(e) if optional && e.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Err(format!("A frame is missing from the sequence: {name}."));
            }
            Err(e) => return Err(format!("Could not inspect frame {name}: {e}")),
        };
        if !meta.is_file() || !has_openexr_signature(&source) {
            return Err(format!("{name} is not a regular OpenEXR file."));
        }
        total = total.saturating_add(meta.len());
        if total > MAX_SOURCE_BYTES {
            return Err("The selected range and context exceed the 32 GiB staging limit.".into());
        }
        sources.push(source);
        Ok(true)
    };
    let selected_start = if outside_context {
        match start.checked_sub(1) {
            Some(before) if add(before, true)? => 1,
            _ => 0,
        }
    } else {
        0
    };
    for frame in start..end {
        add(frame, false)?;
    }
    if outside_context {
        add(end, true)?;
    }
    let selected = selected_start..selected_start + usize::from(count);
    Ok(Sequence {
        sources,
        selected,
        output,
    })
}

pub struct Job {
    events: Receiver<Event>,
    cancel: Arc<AtomicBool>,
}

impl Job {
    pub fn poll(&self) -> Result<Event, TryRecvError> {
        self.events.try_recv()
    }
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel();
    }
}

pub fn start(request: Request, repaint: impl FnOnce() + Send + 'static) -> Result<Job, String> {
    let (tx, events) = mpsc::sync_channel(MAX_EVENT_BUFFER);
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel = Arc::clone(&cancel);
    thread::Builder::new()
        .name("raykit-denoise-sequence".into())
        .spawn(move || {
            let result = run(request, &worker_cancel, &tx);
            let _ = tx.send(Event::Done(result));
            repaint();
        })
        .map_err(|err| format!("Could not start the sequence worker: {err}"))?;
    Ok(Job { events, cancel })
}

fn run(
    request: Request,
    cancel: &AtomicBool,
    events: &SyncSender<Event>,
) -> Result<PathBuf, String> {
    cancel_check(cancel)?;
    let exe = absolute(&request.executable)?;
    if !is_executable(Tool::Denoise, &exe) {
        return Err("Choose the installed V-Ray Denoiser executable.".into());
    }
    let mut options = request.options;
    if options.nvidia_upscale_2x {
        return Err("Sequence processing does not use the single-frame 2× verification route.".into());
    }
    validate_denoiser_options(&mut options)?;
    let engine = options.denoiser_engine;
    if request.nvidia_temporal && engine != DenoiserEngine::Nvidia {
        return Err("Temporal mode requires the NVIDIA engine.".into());
    }
    let classic_blend = request.blend && engine == DenoiserEngine::Vray;
    let Sequence {
        sources,
        selected,
        output,
    } = plan(
        &request.first,
        &request.parent,
        request.count,
        classic_blend && request.outside_context,
    )?;
    let context_count = sources.len() - selected.len();
    if classic_blend && request.outside_context {
        let _ = events.try_send(Event::Log(format!(
            "Using {context_count} extra edge frames for blending. Only the selected frames will be saved."
        )));
    }
    let parent = output
        .parent()
        .ok_or("The result folder must have a parent.")?;
    let stage =
        Stage::new(parent).map_err(|e| format!("Could not prepare the sequence workspace: {e}"))?;
    let inputs = stage.0.join("inputs");
    let results = stage.0.join("results");
    for folder in [&inputs, &results] {
        fs::create_dir(folder)
            .map_err(|e| format!("Could not prepare the sequence workspace: {e}"))?;
    }
    let staged_name = |index| format!("frame_{:06}.exr", index + 1);
    let _ = events.try_send(Event::Log(format!(
        "Preparing {} private frame copies…",
        sources.len()
    )));
    for (i, source) in sources.iter().enumerate() {
        stage_copy(source, &inputs.join(staged_name(i)), cancel)?;
    }
    cancel_check(cancel)?;
    let vendor_request = super::Request {
        tool: Tool::Denoise,
        input: inputs.join("frame_??????.exr"),
        output: results.clone(),
        executable: exe.clone(),
        options,
    };
    let mut command = Command::new(&exe);
    command.current_dir(&stage.0)
        .env_remove("VRAY_CMD_PREFIX")
        .env_remove("VRAY_CMD_SUFFIX")
        .env_remove("VRAY_CMD_PREFIX_x64")
        .env_remove("VRAY_CMD_SUFFIX_x64")
        .args(command_args(&vendor_request, &vendor_request.input, &results));
    if request.nvidia_temporal { command.arg("-temporalMode=1"); }
    command.arg(if classic_blend { "-frameBlend=1" } else { "-frameBlend=0" });
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        add_denoise_library_path(&mut command, &exe)?;
        command.creation_flags(0x0800_0000);
    }
    let _ = events.try_send(Event::Log(format!("Denoising sequence with {engine:?}…")));
    let child = command
        .spawn()
        .map_err(|e| format!("Could not launch the V-Ray Denoiser: {e}"))?;
    let (status, signals) = monitor(
        child,
        cancel,
        events,
        None,
        None,
        Some(Instant::now() + Duration::from_secs(3600)),
    )?;
    cancel_check(cancel)?;
    if request.nvidia_temporal {
        verify_temporal(signals)?;
    }
    if let Some(error) = oidn_handle_failure(Tool::Denoise, engine, signals, status.success()) {
        return Err(error.into());
    }
    if signals & DENOISER_ABORTED != 0 || engine == DenoiserEngine::Nvidia && signals & OPTIX_LOAD_FAILED != 0 {
        return Err("V-Ray could not complete denoising with the selected engine. No result was published.".into());
    }
    if !status.success() {
        return Err("V-Ray could not denoise the sequence. No result was published.".into());
    }
    for i in selected.clone() {
        let frame = results.join(staged_name(i));
        if !is_nonempty_regular(&frame) || !has_openexr_signature(&frame) {
            return Err(format!(
                "V-Ray did not produce the expected EXR for frame {}. No result was published.",
                i + 1
            ));
        }
    }
    cancel_check(cancel)?;
    fs::create_dir(&output).map_err(|e| {
        format!("Could not create the new result folder. An existing folder was not replaced: {e}")
    })?;
    for i in selected {
        let source = &sources[i];
        let basename = source.file_name().ok_or("Missing original frame name.")?;
        publish(&results.join(staged_name(i)), &output.join(basename)).map_err(|e| {
            format!("Could not save every frame. Completed frames remain in '{}'; existing files were not replaced: {e}", output.display())
        })?;
    }
    Ok(output)
}

fn verify_temporal(signals: usize) -> Result<(), String> {
    if signals & OPTIX_LOAD_FAILED != 0 {
        return Err("V-Ray could not load NVIDIA OptiX. Check the selected installation and matching libraries. No result was published.".into());
    }
    if signals & OPTIX_FLOW_FAILED != 0 {
        return Err("NVIDIA Temporal requires a valid Velocity (motion vectors) channel in every frame. No result was published.".into());
    }
    if signals & DENOISER_ABORTED != 0 || signals & OPTIX_PROCESSED == 0 {
        return Err("V-Ray did not confirm an NVIDIA OptiX denoising pass. Check the sequence log. No result was published.".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temporal_does_not_accept_fallback_or_an_incomplete_pass() {
        assert!(verify_temporal(0).is_err());
        assert!(verify_temporal(OPTIX_PROCESSED | DENOISER_ABORTED).is_err());
        assert!(verify_temporal(OPTIX_PROCESSED | OPTIX_LOAD_FAILED).is_err());
        assert!(verify_temporal(OPTIX_PROCESSED | OPTIX_FLOW_FAILED).unwrap_err().contains("Velocity"));
        assert!(verify_temporal(OPTIX_PROCESSED).is_ok());
    }

    #[test]
    fn outside_context_wraps_but_does_not_expand_output_range() {
        let stage = Stage::new(&env::temp_dir()).unwrap();
        let first = stage.0.join("shot_02.exr");
        let mut header = OPENEXR_MAGIC.to_vec();
        header.resize(16, 0);
        for n in 1..=4 {
            fs::write(stage.0.join(format!("shot_{n:02}.exr")), &header).unwrap();
        }
        let plain = plan(&first, &stage.0, 2, false).unwrap();
        let with = plan(&first, &stage.0, 2, true).unwrap();
        assert_eq!(with.sources[with.selected.clone()], plain.sources);
        assert_eq!(with.selected, 1..3);
        assert_eq!(with.sources.len(), 4);
        let no_left = plan(&stage.0.join("shot_01.exr"), &stage.0, 2, true).unwrap();
        assert_eq!(no_left.selected, 0..2);
        assert_eq!(no_left.sources.len(), 3);
        fs::write(stage.0.join("shot_04.exr"), "Not an EXR").unwrap();
        assert!(plan(&first, &stage.0, 2, true).is_err());
        assert!(plan(&first, &stage.0, 2, false).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn sequence_uses_the_same_intel_options_as_single_frame() {
        use std::os::unix::fs::PermissionsExt;
        let root = Stage::new(&env::temp_dir()).unwrap();
        let first = root.0.join("shot.0001.exr");
        for n in 1..=2 {
            let mut bytes = OPENEXR_MAGIC.to_vec();
            bytes.resize(16, 0);
            fs::write(root.0.join(format!("shot.{n:04}.exr")), bytes).unwrap();
        }
        let exe = root.0.join("vdenoise");
        fs::write(&exe, r#"#!/bin/sh
engine=no; prefilter=no; pass=no; temporal=no; blend=no
for arg in "$@"; do
 case "$arg" in
  -inputFile=*) input=${arg#-inputFile=} ;;
  -outputDirectory=*) output=${arg#-outputDirectory=} ;;
  -engine=intel) engine=yes ;;
  -prefilter=1) prefilter=yes ;;
  '-denoiseElements=RGB color;Reflection') pass=yes ;;
  -temporalMode=*) temporal=yes ;;
  -frameBlend=0) blend=yes ;;
 esac
done
test "$engine/$prefilter/$pass/$temporal/$blend" = 'yes/yes/yes/no/yes' || exit 3
for name in frame_000001.exr frame_000002.exr; do cp -- "${input%/*}/$name" "$output/$name" || exit 4; done
"#).unwrap();
        fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
        let (events, _rx) = mpsc::sync_channel(MAX_EVENT_BUFFER);
        let out = run(Request {
            executable: exe, first, parent: root.0.clone(), count: 2,
            blend: true, outside_context: true, nvidia_temporal: false,
            options: Options { denoiser_engine: DenoiserEngine::Intel, intel_prefilter: true,
                denoise_elements: DenoiseElements::Named(vec!["RGB color".into(), "Reflection".into()]),
                ..Default::default()
            },
        }, &AtomicBool::new(false), &events).unwrap();
        assert!(out.join("shot.0001.exr").is_file() && out.join("shot.0002.exr").is_file());
    }

    #[test]
    fn bounded_plan_uses_contiguous_names_and_refuses_existing_destination() {
        let parent = env::temp_dir();
        let root = Stage::new(&parent).unwrap();
        let inputs = root.0.join("sources");
        fs::create_dir(&inputs).unwrap();
        let first = inputs.join("Scene é.0008.exr");
        let next = inputs.join("Scene é.0009.exr");
        let mut header = OPENEXR_MAGIC.to_vec();
        header.resize(16, 0);
        fs::write(&first, &header).unwrap();
        fs::write(&next, &header).unwrap();
        let ready = plan(&first, &root.0, 2, false).unwrap();
        assert_eq!(ready.sources, vec![first.clone(), next]);
        assert_eq!(ready.output, root.0.join("Scene é-denoised"));
        assert!(
            plan(&first, &root.0, 3, false)
                .err()
                .unwrap()
                .contains("missing")
        );
        assert!(plan(&first, &root.0, MAX_FRAMES + 1, false).is_err());
        assert!(plan(&inputs.join("Scene é.????.exr"), &root.0, 2, false).is_err());
        fs::create_dir(&ready.output).unwrap();
        assert!(
            plan(&first, &root.0, 2, false)
                .err()
                .unwrap()
                .contains("already exists")
        );
    }
}

//! An isolated, fixed-scene V-Ray snapshot of a static proxy, not an SDK viewer.
use super::{Event, MAX_EVENT_BUFFER, Stage, Tool, cancel_check, is_executable, monitor, path_flag};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, atomic::AtomicBool, mpsc::{self, Receiver}},
    thread,
    time::{Duration, Instant},
};

const SIDE: u32 = 256;
const LIMIT_BYTES: u64 = 128 * 1024 * 1024;
const PROXY: &str = "proxy.vrmesh";
const TIMEOUT: Duration = Duration::from_secs(45);

pub struct Preview {
    pub cancel: Arc<AtomicBool>,
    pub result: Receiver<Result<image::RgbaImage, String>>,
}

pub fn start(renderer: PathBuf, inspector: PathBuf, input: PathBuf) -> Result<Preview, String> {
    if !renderer.is_absolute() || !is_executable(Tool::Render, &renderer) {
        return Err("The selected V-Ray installation has no Standalone renderer.".into());
    }
    if !super::proxy_info::valid_input_path(&input) {
        return Err("Choose one local VRMesh file.".into());
    }
    let (send, result) = mpsc::sync_channel(1);
    let cancel = Arc::new(AtomicBool::new(false));
    let worker = Arc::clone(&cancel);
    thread::Builder::new().name("raykit-proxy-preview".into()).spawn(move || {
        let _ = send.send(render(&renderer, &inspector, &input, &worker));
    }).map_err(|_| "Couldn't start the preview worker.")?;
    Ok(Preview { cancel, result })
}

fn render(renderer: &Path, inspector: &Path, input: &Path, cancel: &AtomicBool)
    -> Result<image::RgbaImage, String>
{
    use std::sync::atomic::Ordering;
    cancel_check(cancel)?;
    let stage = Stage::new(&std::env::temp_dir()).map_err(|_| "Couldn't create a temporary preview folder.")?;
    let snapshot = stage.0.join(PROXY);
    snapshot_proxy(input, &snapshot, cancel)?;
    // Read bounds from the same content V-Ray will render; previously displayed
    // metadata can be stale if another program rewrote the selected proxy.
    let inspection = super::proxy_info::start(inspector.to_path_buf(), snapshot)?;
    let info = loop {
        if cancel.load(Ordering::Acquire) { inspection.cancel.store(true, Ordering::Release); }
        match inspection.result.recv_timeout(Duration::from_millis(40)) {
            Ok(result) => break result?,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err("V-Ray did not return proxy details.".into()),
        }
    };
    cancel_check(cancel)?;
    if info.frames != 1 || info.triangles == 0 {
        return Err("A rendered preview requires one static mesh with visible triangles.".into());
    }
    let bounds = info.bounds.ok_or("V-Ray returned no usable bounds for this proxy.")?;
    let scene = stage.0.join("preview.vrscene");
    let output = stage.0.join("preview.png");
    fs::write(&scene, scene_for(bounds)?).map_err(|_| "Couldn't write the temporary preview scene.")?;
    let mut cmd = Command::new(renderer);
    cmd.current_dir(&stage.0).env_remove("VRAY_CMD_PREFIX")
        .env_remove("VRAY_CMD_SUFFIX").env_remove("VRAY_CMD_PREFIX_x64")
        .env_remove("VRAY_CMD_SUFFIX_x64").env_remove("VRAY_PATH_REMAP_FILEPATH")
        .arg(path_flag("-sceneFile=", &scene)).arg(path_flag("-imgFile=", &output))
        .args(["-display=0", "-autoClose=1", "-rtEngine=0", "-numThreads=2",
               "-frames=0", "-noFrameNumbers=1", "-showProgress=0", "-verboseLevel=4"])
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let child = cmd.spawn().map_err(|_| "Couldn't start V-Ray Standalone for the preview.")?;
    let (tx, rx) = mpsc::sync_channel(MAX_EVENT_BUFFER);
    let (status, _) = monitor(child, cancel, &tx, None, None, Some(Instant::now() + TIMEOUT))
        .map_err(|_| "V-Ray did not finish the preview or it was cancelled.")?;
    cancel_check(cancel)?;
    let lines = rx.try_iter().filter_map(|e| match e { Event::Log(line) => Some(line), _ => None });
    if !status.success() || !confirmed_mesh(lines) {
        return Err("V-Ray did not confirm visible geometry for this proxy.".into());
    }
    decode_frame(&output)
}

fn snapshot_proxy(input: &Path, dest: &Path, cancel: &AtomicBool) -> Result<(), String> {
    let resolved = super::proxy_info::existing_local_proxy(input)?;
    let mut source = File::open(resolved).map_err(|_| "Couldn't read the selected VRMesh.")?;
    let length = source.metadata().map_err(|_| "Couldn't read the proxy size.")?.len();
    if !(1..=LIMIT_BYTES).contains(&length) {
        return Err("Rendered previews are limited to VRMesh files up to 128 MiB.".into());
    }
    let mut file = OpenOptions::new().write(true).create_new(true).open(dest)
        .map_err(|_| "Couldn't prepare a temporary proxy copy.")?;
    let mut remaining = length;
    let mut buf = vec![0; 256 * 1024];
    while remaining > 0 {
        cancel_check(cancel)?;
        let count = remaining.min(buf.len() as u64) as usize;
        source.read_exact(&mut buf[..count]).map_err(|_| "Couldn't copy the selected VRMesh.")?;
        file.write_all(&buf[..count]).map_err(|_| "Couldn't write the temporary VRMesh copy.")?;
        remaining -= count as u64;
    }
    if source.read(&mut [0]).map_err(|_| "Couldn't read the selected VRMesh.")? != 0 {
        return Err("The VRMesh changed while RayKit was preparing the preview.".into());
    }
    Ok(())
}

fn scene_for((min, max): ([f64; 3], [f64; 3])) -> Result<String, String> {
    let mid = std::array::from_fn::<_, 3, _>(|i| (min[i] + max[i]) * 0.5);
    let size = std::array::from_fn::<_, 3, _>(|i| max[i] - min[i]);
    let span = size.into_iter().fold(0.0_f64, f64::max);
    if min.into_iter().chain(max).any(|v| !v.is_finite() || v.abs() > 1.0e7)
        || size.into_iter().any(|v| v < 0.) || !(0.0001..=1.0e7).contains(&span)
    {
        return Err("The proxy bounds are outside the supported preview range.".into());
    }
    let scale = 2. / span;
    let offset = mid.map(|x| -x * scale);
    let vector = |v: [f64; 3]| format!("Vector({:.12},{:.12},{:.12})", v[0], v[1], v[2]);
    let basis = [0.7071067811865, 0., -0.7071067811865];
    let up = [-0.2357022603955, 0.9428090415821, -0.2357022603955];
    let back = [0.6666666666667, 0.3333333333333, 0.6666666666667];
    let axis = format!("Vector({scale:.12},0,0),Vector(0,{scale:.12},0),Vector(0,0,{scale:.12})");
    Ok(format!(r#"
SettingsOutput output {{ img_width={SIDE}; img_height={SIDE}; anim_start=0; anim_end=0; frames_per_second=24; }}
RenderView camera {{ transform=Transform(Matrix({},{},{}),{}); fov=0.785398; }}
GeomMeshFile geometry {{ file="{PROXY}"; anim_type=3; }}
BRDFDiffuse clay {{ color=Color(0.62,0.68,0.74); }}
MtlSingleBRDF material {{ brdf=clay; }}
Node proxyNode {{ geometry=geometry; material=material; transform=Transform(Matrix({axis}),{}); }}
LightOmni key {{ transform=Transform(Matrix(Vector(1,0,0),Vector(0,1,0),Vector(0,0,1)),Vector(4,3,4)); color=Color(1,1,1); intensity=4; }}
LightOmni fill {{ transform=Transform(Matrix(Vector(1,0,0),Vector(0,1,0),Vector(0,0,1)),Vector(-3,2,2)); color=Color(1,1,1); intensity=1.5; }}
"#, vector(basis), vector(up), vector(back), vector(back.map(|x| x * 6.)), vector(offset)))
}

fn confirmed_mesh(lines: impl Iterator<Item = String>) -> bool {
    let mut linked = false;
    let mut primitive = false;
    for line in lines {
        if line.contains("Could not load mesh file") { return false; }
        linked |= line.trim() == "Mesh file \"proxy.vrmesh\" linked successfully.";
        primitive |= line.rsplit_once("Number of intersectable primitives: ")
            .and_then(|(_, count)| count.trim().parse::<u64>().ok()).is_some_and(|n| n > 0);
    }
    linked && primitive
}

fn decode_frame(output: &Path) -> Result<image::RgbaImage, String> {
    let bad = "V-Ray did not produce a usable proxy preview.";
    let mut bytes = Vec::new();
    File::open(output).map_err(|_| bad)?.take(1024 * 1024).read_to_end(&mut bytes).map_err(|_| bad)?;
    let reader = || image::ImageReader::with_format(io::Cursor::new(&bytes), image::ImageFormat::Png);
    if reader().into_dimensions().ok() != Some((SIDE, SIDE)) { return Err(bad.into()); }
    let frame = reader().decode().map_err(|_| bad)?.into_rgba8();
    let covered = frame.pixels().filter(|px| px.0[..3].iter().any(|v| *v > 8)).take(4).count();
    if covered < 4 { return Err("The proxy was not visible in the rendered frame.".into()); }
    Ok(frame)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_scene_has_only_a_fixed_relative_proxy_reference() {
        let scene = scene_for(([999., 1000., -4.], [1001., 1005., -4.])).unwrap();
        assert!(scene.contains("file=\"proxy.vrmesh\""));
        assert!(scene.contains("Vector(-400.000000000000,-401.000000000000,1.600000000000)"));
        assert!(scene_for(([0.; 3], [0.; 3])).is_err());
        assert!(scene_for(([f64::NAN, 0., 0.], [1.; 3])).is_err());
        assert!(scene_for(([1., 1., 1.], [0., 2., 2.])).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn child_protocol_is_bounded_and_failed_link_never_publishes_a_frame() {
        use std::os::unix::fs::PermissionsExt;
        let stage = Stage::new(&std::env::temp_dir()).unwrap();
        let input = stage.0.join("readonly user's proxy.vrmesh");
        fs::write(&input, b"synthetic geometry").unwrap();
        let png = stage.0.join("test-image.png");
        image::RgbaImage::from_pixel(SIDE, SIDE, image::Rgba([45, 50, 52, 255]))
            .save(&png).unwrap();

        let inspector = stage.0.join("ply2vrmesh");
        fs::write(&inspector, r#"#!/bin/sh
test "$2" = '-info' || exit 7
test "$(cat -- "$1")" = 'synthetic geometry' || exit 8
printf 'Information for "%s"\n' "$1"
printf '%s\n' 'Number of frames: 1' 'Number of voxels: 2' 'Total number of triangles: 4' 'File bounding box: [-1.000, -1.000, -1.000] - [1.000, 1.000, 1.000]'
"#).unwrap();
        fs::set_permissions(&inspector, fs::Permissions::from_mode(0o700)).unwrap();

        let renderer = stage.0.join("vray");
        for linked in [false, true] {
            let evidence = if linked {
                r#"printf '%s\n' 'Mesh file "proxy.vrmesh" linked successfully.' 'Number of intersectable primitives: 1'"#
            } else {
                r#"printf '%s\n' 'Could not load mesh file(s) "proxy.vrmesh"!' 'Number of intersectable primitives: 0'"#
            };
            fs::write(&renderer, format!(r#"#!/bin/sh
for arg in "$@"; do
    case "$arg" in
        -display=0) quiet=1 ;;
        -imgFile=*) out=${{arg#-imgFile=}} ;;
        -sceneFile=*) scene=${{arg#-sceneFile=}} ;;
    esac
done
test "$quiet" = 1 && test -n "$out" && test -n "$scene" || exit 10
grep -F 'file="proxy.vrmesh"' "$scene" >/dev/null || exit 11
test "$(cat proxy.vrmesh)" = 'synthetic geometry' || exit 12
cp -- '{}' "$out" || exit 13
{}
"#, png.display(), evidence)).unwrap();
            fs::set_permissions(&renderer, fs::Permissions::from_mode(0o700)).unwrap();
            let job = start(renderer.clone(), inspector.clone(), input.clone()).unwrap();
            let result = job.result.recv_timeout(Duration::from_secs(5)).unwrap();
            assert_eq!(result.is_ok(), linked);
            assert_eq!(fs::read(&input).unwrap(), b"synthetic geometry");
        }
    }

    #[test]
    fn a_black_or_unlinked_result_is_not_success() {
        let success = "Mesh file \"proxy.vrmesh\" linked successfully.";
        let rays = "[2026/Nov/30|01:18:57] [240 MB] Number of intersectable primitives: 1";
        let fail = "warning: Could not load mesh file(s) \"proxy.vrmesh\"!";
        assert!(confirmed_mesh([success, rays].into_iter().map(str::to_owned)));
        assert!(!confirmed_mesh([rays].into_iter().map(str::to_owned)));
        assert!(!confirmed_mesh([success, rays, fail].into_iter().map(str::to_owned)));
        let scratch = Stage::new(&std::env::temp_dir()).unwrap();
        let output = scratch.0.join("test.png");
        image::RgbaImage::from_pixel(SIDE,SIDE,image::Rgba([0,0,0,255])).save(&output).unwrap();
        assert!(decode_frame(&output).is_err());
        image::RgbaImage::from_pixel(SIDE,SIDE,image::Rgba([32,32,32,255])).save(&output).unwrap();
        assert!(decode_frame(&output).is_ok());
    }
}

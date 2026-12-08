//! Opt-in smoke tests using local Chaos executables and disposable synthetic inputs.
//! Never scans user scenes; rendering tests use isolated generated scenes only.
use crate::core::{Event, Options, Request, Tool, discover, start};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[cfg(windows)]
mod headless_render_acceptance;

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("raykit-acceptance-{}-{now}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        Self(root)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run(tool: Tool, input: &Path, output: &Path, options: Options) -> PathBuf {
    let directory = PathBuf::from(
        std::env::var_os("RAYKIT_CHAOS_TOOLS")
            .expect("set RAYKIT_CHAOS_TOOLS to the folder with the installed Chaos tools"),
    );
    let executable = discover(tool, Some(&directory)).expect("tool should be installed");
    eprintln!("Detected: {}", executable.display());
    let job = start(Request {
        tool,
        executable,
        input: input.to_path_buf(),
        output: output.to_path_buf(),
        options,
    })
    .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        match job.events.recv_timeout(left) {
            Ok(Event::Log(line)) => eprintln!("{line}"),
            Ok(Event::Done(result)) => {
                return result.unwrap_or_else(|e| panic!("Chaos job failed: {e}"));
            }
            Err(e) => {
                job.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                panic!("Timed out waiting for Chaos job: {e}");
            }
        }
    }
}

#[test]
#[ignore = "requires local Chaos binaries; set RAYKIT_CHAOS_TOOLS"]
fn chaos_tiled_exr_real_cli() {
    use crate::tiled_export::{ColorTreatment, Encoding, Precision};
    use crate::vrimg_export::{Compression, read_exr_header};
    let s = Scratch::new();
    let input = s.0.join("test image.png");
    image::RgbImage::from_fn(128, 128, |x, y| image::Rgb([x as u8, y as u8, 120]))
        .save(&input)
        .unwrap();
    let original = std::fs::read(&input).unwrap();
    for (name, color, compression, id, tile, precision, pixel_type) in [
        ("default", ColorTreatment::Auto, Compression::Default, 3, None, Precision::Auto, 1),
        ("data map", ColorTreatment::Preserve, Compression::Piz, 4, Some(32), Precision::Half, 1),
        ("linear color", ColorTreatment::SrgbToLinear, Compression::Zip, 3, Some(64), Precision::Full, 2),
    ] {
        let output = s.0.join(format!("{name}.exr"));
        let path = run(
            Tool::Tiled, &input, &output,
            Options {
                tile_size: tile,
                tiled_encoding: Encoding { compression, precision, color },
                ..Options::default()
            },
        );
        assert_eq!(path, output);
        let header = read_exr_header(&path).unwrap();
        assert!(header.tiled);
        let edge = tile.unwrap_or(64);
        assert_eq!(header.tile_desc, Some(([edge, edge], 1)));
        assert_eq!(header.compression, id);
        assert_eq!(header.uniform_pixel_type, Some(pixel_type));
    }
    assert_eq!(std::fs::read(&input).unwrap(), original);
}

#[test]
#[ignore = "requires local Chaos binaries; set RAYKIT_CHAOS_TOOLS"]
fn chaos_proxy_mesh_real_cli() {
    let s = Scratch::new();
    let input = s.0.join("test mesh.ply");
    let output = s.0.join("proxy result.vrmesh");
    std::fs::write(&input, "ply\nformat ascii 1.0\nelement vertex 4\nproperty float x\nproperty float y\nproperty float z\nelement face 4\nproperty list uchar int vertex_indices\nend_header\n0 0 0\n1 0 0\n0 1 0\n0 0 1\n3 0 2 1\n3 0 1 3\n3 1 2 3\n3 2 0 3\n").unwrap();
    let path = run(Tool::Mesh, &input, &output, Options::default());
    assert_eq!(path, output);
    assert!(std::fs::metadata(path).unwrap().len() > 64);
}

#[test]
#[ignore = "requires local Chaos binaries; set RAYKIT_CHAOS_TOOLS"]
fn chaos_denoise_real_cli() {
    let s = Scratch::new();
    let input = s.0.join("noisy image.exr");
    let output = s.0.join("denoised result.exr");
    image::Rgba32FImage::from_fn(96, 64, |x, y| {
        let base = if x < 48 { 0.15 } else { 0.55 };
        let variation = ((x * 17 + y * 31) % 11) as f32 * 0.009;
        image::Rgba([
            base + variation,
            base * 0.7 + variation,
            0.4 + variation,
            1.0,
        ])
    })
    .save(&input)
    .unwrap();
    let path = run(
        Tool::Denoise,
        &input,
        &output,
        Options {
            no_gpu: true,
            ..Options::default()
        },
    );
    assert_eq!(path, output);
    let pixels = image::ImageReader::open(path).unwrap().decode().unwrap();
    assert_eq!((pixels.width(), pixels.height()), (96, 64));
}

fn test_denoise_config(label: &str, options: Options, scale: u32) {
    let s = Scratch::new();
    let input = s.0.join("reference frame.exr");
    let output = s.0.join(format!("{label} result.exr"));
    image::Rgba32FImage::from_fn(256, 160, |x, y| {
        let base = if x < 128 { 0.12 } else { 0.63 };
        let fine = if (x / 3 + y / 3) % 2 == 0 { 0.055 } else { 0.0 };
        let noise = ((x * 173 + y * 37) % 19) as f32 * 0.007;
        image::Rgba([base + fine + noise, base * 0.7 + noise, 0.4 + noise, 1.0])
    })
    .save(&input)
    .unwrap();
    let path = run(Tool::Denoise, &input, &output, options);
    assert_eq!(path, output);
    let pixels = image::ImageReader::open(path).unwrap().decode().unwrap();
    assert_eq!(
        (pixels.width(), pixels.height()),
        (256 * scale, 160 * scale)
    );
}

#[test]
#[ignore = "requires local Chaos binaries; set RAYKIT_CHAOS_TOOLS"]
fn chaos_config_vray_custom() {
    test_denoise_config(
        "vray-custom",
        Options {
            vray_custom: Some(crate::core::VrayCustom {
                strength: 1.45,
                radius: 13,
            }),
            no_gpu: true,
            ..Default::default()
        },
        1,
    );
}

#[test]
#[ignore = "requires local Chaos binaries; set RAYKIT_CHAOS_TOOLS"]
fn chaos_config_intel_prefilter() {
    test_denoise_config(
        "intel-prefilter",
        Options {
            denoiser_engine: crate::core::DenoiserEngine::Intel,
            intel_prefilter: true,
            ..Default::default()
        },
        1,
    );
}

#[test]
#[ignore = "requires local Chaos binaries and compatible NVIDIA GPU; set RAYKIT_CHAOS_TOOLS"]
fn chaos_config_nvidia_upscale() {
    test_denoise_config(
        "nvidia-upscale",
        Options {
            denoiser_engine: crate::core::DenoiserEngine::Nvidia,
            nvidia_upscale_2x: true,
            ..Default::default()
        },
        2,
    );
}

#[test]
#[ignore = "requires local Chaos binaries; set RAYKIT_CHAOS_TOOLS"]
fn chaos_batch_textures_real_cli() {
    use crate::core::texture_batch::{FileState, start};
    use crate::tiled_export::{ColorTreatment, Encoding, Precision};
    use crate::vrimg_export::{Compression, read_exr_header};
    let scratch = Scratch::new();
    let output = scratch.0.join("output");
    std::fs::create_dir(&output).unwrap();
    let exe = discover(Tool::Tiled, Some(&PathBuf::from(std::env::var_os("RAYKIT_CHAOS_TOOLS").unwrap()))).unwrap();
    let inputs = [1001, 1002].map(|tile| {
        let input = scratch.0.join(format!("brick_srgb.{tile}.png"));
        image::RgbImage::from_pixel(128, 128, image::Rgb([120, 80, (tile - 950) as u8])).save(&input).unwrap();
        input
    });
    let original = inputs.each_ref().map(|p| std::fs::read(p).unwrap());
    let options = Options {
        tile_size: Some(32),
        tiled_encoding: Encoding {
            color: ColorTreatment::Preserve, compression: Compression::Piz, precision: Precision::Full,
        },
        ..Options::default()
    };
    let batch = start(&exe, &inputs, &output, &options).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(12);
    let result = loop {
        for event in batch.logs.try_iter().take(64) {
            if let Event::Log(line) = event { eprintln!("{line}"); }
        }
        let status = batch.status();
        if status.finished { break status; }
        assert!(std::time::Instant::now() < deadline, "{status:?}");
        std::thread::sleep(Duration::from_millis(15));
    };
    assert!(!result.cancelled);
    for (i, row) in result.files.iter().enumerate() {
        assert_eq!(row.state, FileState::Written);
        assert_eq!(row.input, inputs[i]);
        assert!(row.output.ends_with(format!("brick_srgb_tiled.{}.exr", 1001+i)));
        let header = read_exr_header(&row.output).unwrap();
        assert_eq!(header.tile_desc, Some(([32,32], 1)));
        assert_eq!(header.compression, 4);
        assert_eq!(header.uniform_pixel_type, Some(2));
        assert_eq!(std::fs::read(&inputs[i]).unwrap(), original[i]);
    }
    assert!(start(&exe, &inputs, &output, &options).is_err());
}

#[test]
#[ignore = "requires the isolated vendor-generated GI fixtures; set RAYKIT_CHAOS_TOOLS and RAYKIT_GI_FIXTURES"]
fn chaos_gi_maps_real_cli() {
    use crate::core::gi::{Request, discover, start};
    let root = PathBuf::from(std::env::var_os("RAYKIT_CHAOS_TOOLS").unwrap());
    let fixtures = PathBuf::from(std::env::var_os("RAYKIT_GI_FIXTURES").unwrap());
    let s = Scratch::new();
    let exe = discover(&root).unwrap();
    let a = s.0.join("copied one.vrmap");
    let b = s.0.join("copied two.vrmap");
    std::fs::copy(fixtures.join("one.vrmap"), &a).unwrap();
    std::fs::copy(fixtures.join("two.vrmap"), &b).unwrap();
    let original = [&a, &b].map(|p| std::fs::read(p).unwrap());
    let run = |request| {
        let job = start(&exe, request).unwrap();
        let result = job.result.recv_timeout(Duration::from_secs(15)).unwrap();
        for line in job.logs.try_iter() {
            if let Event::Log(line) = line {
                eprintln!("{line}");
            }
        }
        result
    };
    assert_eq!(run(Request::Inspect(a.clone())).unwrap().samples, 13);
    let merged = s.0.join("merged result.vrmap");
    let merge = || Request::Merge { inputs: vec![a.clone(), b.clone()], output: merged.clone() };
    let result = run(merge()).unwrap();
    assert_eq!(result.samples, 25);
    assert_eq!(result.output.as_deref(), Some(merged.as_path()));
    assert!(run(merge()).unwrap_err().contains("already exists"));
    for rgb in [false, true] {
        let output = s.0.join(if rgb { "points with rgb.pts" } else { "points.pts" });
        let result = run(Request::Export { input: merged.clone(), output: output.clone(), rgb }).unwrap();
        assert_eq!(result.samples, 25);
        assert_eq!(result.points.len(), 25);
        assert!(result.points.iter().all(|p| p[2].abs() < 0.001));
        assert_eq!(result.output.as_deref(), Some(output.as_path()));
    }
    let bad = s.0.join("broken.vrmap");
    std::fs::write(&bad, "Not a V-Ray map").unwrap();
    let bad_output = s.0.join("must not appear.vrmap");
    assert!(run(Request::Merge { inputs: vec![a.clone(), bad], output: bad_output.clone() }).is_err());
    assert!(!bad_output.exists());
    assert_eq!([&a, &b].map(|p| std::fs::read(p).unwrap()), original);
}

#[test]
#[ignore = "requires local Chaos binaries and a genuine .vrst produced by V-Ray"]
fn chaos_deep_scanline_real_cli() {
    use crate::deep_exr::Compression;
    let tmp = Scratch::new();
    let fixture = PathBuf::from(std::env::var_os("RAYKIT_VRST_FIXTURE")
        .expect("set RAYKIT_VRST_FIXTURE to the genuine vendor-generated VRST"));
    let input = tmp.0.join("test deep frame.vrst");
    std::fs::copy(fixture, &input).unwrap();
    let original = std::fs::read(&input).unwrap();
    for (name, c) in [
        ("default", Compression::Zips), ("uncompressed", Compression::Uncompressed),
        ("rle", Compression::Rle)
    ] {
        let path = tmp.0.join(format!("deep result {name}.exr"));
        assert_eq!(run(Tool::Deep, &input, &path, Options{deep_compression:c,..Options::default()}),path);
        c.verify(&path).unwrap();
        assert!(std::fs::metadata(&path).unwrap().len() > 1024);
    }
    assert_eq!(std::fs::read(&input).unwrap(), original);
    let executable = discover(Tool::Deep, Some(&PathBuf::from(std::env::var_os("RAYKIT_CHAOS_TOOLS").unwrap()))).unwrap();
    let original_output = tmp.0.join("deep result default.exr");
    let saved = std::fs::read(&original_output).unwrap();
    assert!(start(Request{tool:Tool::Deep, executable,input,output:original_output.clone(),options:Options::default()}).is_err());
    assert_eq!(std::fs::read(original_output).unwrap(), saved);
}

#[test]
#[ignore = "requires an RTX GPU, installed Chaos tools, and a guided V-Ray .vrimg"]
fn chaos_nvidia_upscale_guided_vrimg_real_cli() {
    let tmp = Scratch::new();
    let fixture = PathBuf::from(std::env::var_os("RAYKIT_GUIDED_VRIMG")
        .expect("set RAYKIT_GUIDED_VRIMG to a V-Ray VRIMG with NVIDIA guides"));
    let directory = PathBuf::from(std::env::var_os("RAYKIT_CHAOS_TOOLS").unwrap());
    let converter = discover(Tool::Vrimg, Some(&directory)).expect("installed matching converter");
    let input = tmp.0.join("frames with guides.vrimg");
    let output = tmp.0.join("scaled with guides.vrimg");
    std::fs::copy(fixture, &input).unwrap();
    let original = std::fs::read(&input).unwrap();
    assert_eq!(run(Tool::Denoise, &input, &output, Options {
        denoiser_engine: crate::core::DenoiserEngine::Nvidia,
        nvidia_upscale_2x: true,
        vrimg_upscale_verifier: Some(converter),
        ..Options::default()
    }), output);
    assert!(std::fs::metadata(&output).unwrap().len() > 1024);
    assert_eq!(std::fs::read(input).unwrap(), original);
}

#[test]
#[ignore = "requires installed Chaos tools and a V-Ray .exr with Intel guides"]
fn chaos_intel_prefilter_guided_exr_real_cli() {
    let tmp = Scratch::new();
    let fixture = PathBuf::from(std::env::var_os("RAYKIT_GUIDED_INTEL_EXR")
        .expect("set RAYKIT_GUIDED_INTEL_EXR to a V-Ray EXR with Intel guides"));
    let input = tmp.0.join("frames with guides.exr");
    let output = tmp.0.join("prefiltered with guides.exr");
    std::fs::copy(fixture, &input).unwrap();
    let original = std::fs::read(&input).unwrap();
    let result = run(Tool::Denoise, &input, &output, Options {
        denoiser_engine: crate::core::DenoiserEngine::Intel,
        intel_prefilter: true,
        ..Options::default()
    });
    let size = |p: &Path| image::ImageReader::open(p).unwrap().into_dimensions().unwrap();
    assert_eq!(size(&result),size(&input));
    assert_eq!(std::fs::read(input).unwrap(), original);
}

#[test]
#[ignore = "requires licensed V-Ray Standalone and renders an isolated synthetic triangle"]
fn chaos_lens_map_native_export_changes_camera_render() {
    use crate::core::{RenderEngine, RenderOverrides, start_local_render, uv_map};
    let s = Scratch::new();
    let toolroot = PathBuf::from(std::env::var_os("RAYKIT_CHAOS_TOOLS").unwrap());
    let executable = discover(Tool::Render, Some(&toolroot)).expect("installed V-Ray Standalone");
    let edge_samples = crate::core::lens_fit::tests::edges(2048, 2048, 0.36);
    let fit = crate::core::lens_fit::fit(2048, 2048, &edge_samples).unwrap();
    assert!((fit.k1 - 0.36).abs() < 0.001);
    let mut centers = vec![];
    let mut areas = vec![];
    for (label, shift, k1) in [("identity", 0., 0.), ("shifted", 0.16, 0.), ("fitted", 0., fit.k1)] {
        let warp = s.0.join(format!("{label}-lens.exr"));
        uv_map::export(uv_map::Recipe { width: 128, height: 128, shift_x: shift, k1, ..Default::default() }, warp.clone())
            .unwrap().result.recv_timeout(Duration::from_secs(15)).unwrap().unwrap();
        let texture = warp.to_string_lossy().replace('\\', "/");
        let scene = s.0.join(format!("{label}.vrscene"));
        let image = s.0.join(format!("{label}.exr"));
        std::fs::write(&scene, format!(r#"
SettingsOutput output {{ img_width=128; img_height=128; anim_start=0; anim_end=0; frames_per_second=24; }}
RenderView camera {{ transform=Transform(Matrix(Vector(1,0,0),Vector(0,1,0),Vector(0,0,1)),Vector(0,0,5)); fov=0.785398; }}
CameraPhysical optics {{ type=0; exposure=0; film_width=36; focal_length=42; distortion_type=3; distortion_tex=warpTexture; }}
BitmapBuffer bmp {{ file="{texture}"; gamma=1; color_space=0; filter_type=0; }}
TexBitmap warpTexture {{ bitmap=bmp; }}
GeomStaticMesh triangle {{ vertices=ListVector(Vector(-1,-0.8,0), Vector(1,-0.8,0), Vector(0,1,0)); faces=ListInt(0,1,2); normals=ListVector(Vector(0,0,1)); faceNormals=ListInt(0,0,0); }}
BRDFDiffuse green {{ color=Color(0.1,0.7,0.3); }}
MtlSingleBRDF material {{ brdf=green; }}
Node marker {{ geometry=triangle; material=material; transform=Transform(Matrix(Vector(1,0,0),Vector(0,1,0),Vector(0,0,1)),Vector(0,0,0)); }}
LightOmni lamp {{ transform=Transform(Matrix(Vector(1,0,0),Vector(0,1,0),Vector(0,0,1)),Vector(0,0,3)); color=Color(1,1,1); intensity=2; }}
"#)).unwrap();
        let job = start_local_render(Request {
            tool: Tool::Render, executable: executable.clone(), input: scene, output: image.clone(),
            options: Options { render_overrides: RenderOverrides { threads: Some(2), engine: RenderEngine::Cpu, ..Default::default() }, ..Default::default() },
        }, 0, true, false).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(45);
        loop {
            match job.events.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())) {
                Ok(Event::Done(result)) => { assert_eq!(result.unwrap(), image); break; }
                Ok(Event::Log(line)) => eprintln!("{line}"),
                Err(e) => { job.cancel.store(true,std::sync::atomic::Ordering::Relaxed); panic!("timed out: {e}"); }
            }
        }
        let rgb = image::ImageReader::open(image).unwrap().decode().unwrap().to_rgb32f();
        let (mut count,mut sum_x) = (0_u32,0_u64);
        for (x,_y,px) in rgb.enumerate_pixels() {
            let [r,g,b] = px.0;
            if g > r*1.12+0.015 && g > b*1.12+0.015 {
                count += 1; sum_x += u64::from(x);
            }
        }
        assert!(count > 30);
        centers.push(sum_x as f64 / f64::from(count));
        areas.push(count);
    }
    eprintln!("Markers at x={:.3} and x={:.3}",centers[0],centers[1]);
    assert!(centers[0] - centers[1] > 8.0, "The known UV shift did not change camera sampling");
    eprintln!("Fitted K1 {:.4}: image marker area {} -> {} pixels", fit.k1, areas[0], areas[2]);
    assert!((centers[0] - centers[2]).abs() < 1.0, "A centered radial fit shifted the marker");
    assert!(areas[2] + 25 < areas[0], "The fitted radial map did not alter the expected marker extent");
}

#[test]
#[ignore = "requires licensed V-Ray Standalone and renders only isolated synthetic inputs"]
fn chaos_cpu_sampler_override_renders_both_modes() {
    use crate::core::{RenderEngine, RenderOverrides, RenderSamplerMode, start_local_render};
    let s = Scratch::new();
    let toolroot = PathBuf::from(std::env::var_os("RAYKIT_CHAOS_TOOLS").unwrap());
    let executable = discover(Tool::Render, Some(&toolroot)).expect("installed V-Ray Standalone");
    for (label, starting_type, sampler) in [
        ("bucket", 3, RenderSamplerMode::Bucket),
        ("progressive", 1, RenderSamplerMode::Progressive),
    ] {
        let path = s.0.join(format!("{label}.vrscene"));
        let output = s.0.join(format!("{label}.exr"));
        let original = standalone_profile_triangle(starting_type);
        std::fs::write(&path, &original).unwrap();
        let job = start_local_render(Request {
            tool: Tool::Render, executable: executable.clone(), input: path.clone(), output: output.clone(),
            options: Options { render_overrides: RenderOverrides { threads: Some(2), engine: RenderEngine::Cpu, sampler, ..Default::default() }, ..Default::default() },
        }, 0, true, false).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(45);
        loop {
            match job.events.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())) {
                Ok(Event::Done(result)) => { assert_eq!(result.unwrap(), output); break; }
                Ok(Event::Log(line)) => eprintln!("{line}"),
                Err(e) => { job.cancel.store(true,std::sync::atomic::Ordering::Relaxed); panic!("timed out: {e}"); }
            }
        }
        let rgb = image::ImageReader::open(output).unwrap().decode().unwrap().to_rgb32f();
        assert_eq!(rgb.dimensions(), (96, 64));
        assert!(rgb.pixels().any(|p| p.0[1] > 0.1 && p.0[1] > (p.0[0] + p.0[2]) / 2.));
        assert_eq!(std::fs::read_to_string(path).unwrap(), original);
    }
}

fn standalone_profile_triangle(starting_type: u32) -> String {
    format!(r#"
SettingsOutput output {{ img_width=96; img_height=64; anim_start=0; anim_end=0; frames_per_second=24; }}
RenderView camera {{ transform=Transform(Matrix(Vector(1,0,0),Vector(0,1,0),Vector(0,0,1)),Vector(0,0,5)); fov=0.785398; }}
GeomStaticMesh geometry {{ vertices=ListVector(Vector(-1,-0.8,0), Vector(1,-0.8,0), Vector(0,1,0)); faces=ListInt(0,1,2); normals=ListVector(Vector(0,0,1)); faceNormals=ListInt(0,0,0); }}
BRDFDiffuse diffuse {{ color=Color(0.1,0.7,0.3); }}
MtlSingleBRDF material {{ brdf=diffuse; }}
Node marker {{ geometry=geometry; material=material; transform=Transform(Matrix(Vector(1,0,0),Vector(0,1,0),Vector(0,0,1)),Vector(0,0,0)); }}
LightOmni lamp {{ transform=Transform(Matrix(Vector(1,0,0),Vector(0,1,0),Vector(0,0,1)),Vector(0,0,3)); color=Color(1,1,1); intensity=2; }}
SettingsImageSampler aa {{ type={starting_type}; progressive_maxSubdivs=2; progressive_maxTime=0.02; dmc_maxSubdivs=2; }}
"#)
}

#[test]
#[ignore = "requires genuine V-Ray Standalone and renders three 96x64 CPU frames"]
fn chaos_cpu_profiler_exports_only_json() {
    use crate::core::{RenderEngine, RenderOverrides, RenderProfiler, start_local_render};
    let s = Scratch::new();
    let root = PathBuf::from(std::env::var_os("RAYKIT_CHAOS_TOOLS").expect("installed tool root"));
    let executable = discover(Tool::Render, Some(&root)).expect("installed V-Ray Standalone");
    let scene = s.0.join("triangle fixture.vrscene");
    let original = standalone_profile_triangle(1);
    std::fs::write(&scene, &original).unwrap();
    for (name, mode, blocked) in [
        ("off", RenderProfiler::Off, false),
        ("system", RenderProfiler::System, false),
        ("all", RenderProfiler::All, false),
        ("occupied", RenderProfiler::All, true),
    ] {
        let output = s.0.join(format!("{name} frame.exr"));
        let profile = output.with_extension("profile.json");
        if blocked {
            std::fs::write(&profile, "existing file").unwrap();
        }
        let job = start_local_render(Request {
            tool: Tool::Render,
            executable: executable.clone(),
            input: scene.clone(),
            output: output.clone(),
            options: Options {
                render_profiler: mode,
                render_overrides: RenderOverrides { threads: Some(2), engine: RenderEngine::Cpu, ..Default::default() },
                ..Default::default()
            },
        }, 0, true, false).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(45);
        loop {
            match job.events.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())) {
                Ok(Event::Done(result)) => {
                    if blocked {
                        assert!(result.unwrap_err().contains("already exists"));
                    } else {
                        assert_eq!(result.unwrap(), output);
                    }
                    break;
                }
                Ok(Event::Log(line)) => {
                    if line.contains("profile") || line.contains("Profiler") { eprintln!("{line}"); }
                }
                Err(e) => { job.cancel.store(true, std::sync::atomic::Ordering::Relaxed); panic!("{name} timed out: {e}"); }
            }
        }
        if blocked {
            assert!(!output.exists());
            assert_eq!(std::fs::read_to_string(profile).unwrap(), "existing file");
        } else {
            assert_eq!(image::ImageReader::open(output).unwrap().decode().unwrap().to_rgb32f().dimensions(), (96,64));
            if mode == RenderProfiler::Off {
                assert!(!profile.exists());
            } else {
                let trace = std::fs::read_to_string(profile).unwrap();
                assert!(trace.contains("\"traceEvents\"") && trace.contains("\"product\""));
            }
        }
        assert_eq!(std::fs::read_to_string(&scene).unwrap(), original);
    }
    assert!(!std::fs::read_dir(&s.0).unwrap().any(|entry| entry.unwrap().path().extension().is_some_and(|ext| ext == "html")));
}

#[test]
#[ignore = "requires real V-Ray Standalone; verifies one synthetic scene with zero, one and two asset mappings"]
fn chaos_render_assets_use_the_new_local_folder() {
    use crate::core::{RenderAssetRemaps, RenderEngine, RenderOverrides, start_local_render, uv_map};
    let s = Scratch::new();
    let root = PathBuf::from(std::env::var_os("RAYKIT_CHAOS_TOOLS").unwrap());
    let executable = discover(Tool::Render, Some(&root)).expect("installed V-Ray Standalone");
    let from = s.0.join("old folder");
    let to = s.0.join("new asset folder");
    std::fs::create_dir(&to).unwrap();
    let map = to.join("custom image.exr");
    uv_map::export(uv_map::Recipe { width: 128, height: 128, shift_x: 0.16, ..Default::default() }, map.clone())
        .unwrap().result.recv_timeout(Duration::from_secs(15)).unwrap().unwrap();
    let before_map = std::fs::read(&map).unwrap();
    let old_sky = s.0.join("old background");
    let new_sky = s.0.join("new background");
    std::fs::create_dir(&new_sky).unwrap();
    let sky = new_sky.join("custom sky.exr");
    image::Rgb32FImage::from_pixel(16,16,image::Rgb([0.65,0.10,0.25])).save(&sky).unwrap();
    let before_sky = std::fs::read(&sky).unwrap();
    let missing_sky = old_sky.join("custom sky.exr").to_string_lossy().replace(char::from(92), "/");
    let input = s.0.join("borrowed-scene.vrscene");
    let missing = from.join("custom image.exr").to_string_lossy().replace('\\', "/");
    let scene = format!(r#"
SettingsOutput output {{ img_width=128; img_height=128; anim_start=0; anim_end=0; frames_per_second=24; }}
RenderView camera {{ transform=Transform(Matrix(Vector(1,0,0),Vector(0,1,0),Vector(0,0,1)),Vector(0,0,5)); fov=0.785398; }}
CameraPhysical optics {{ type=0; exposure=0; film_width=36; focal_length=42; distortion_type=3; distortion_tex=warpTexture; }}
BitmapBuffer bmp {{ file="{missing}"; gamma=1; color_space=0; filter_type=0; }}
TexBitmap warpTexture {{ bitmap=bmp; }}
BitmapBuffer skyBmp {{ file="{missing_sky}"; gamma=1; color_space=0; }}
TexBitmap skyTexture {{ bitmap=skyBmp; }}
LightDome skyLight {{ transform=Transform(Matrix(Vector(1,0,0),Vector(0,1,0),Vector(0,0,1)),Vector(0,0,0)); enabled=1; dome_spherical=1; use_dome_tex=1; dome_tex=skyTexture; intensity=1; }}
GeomStaticMesh triangle {{ vertices=ListVector(Vector(-1,-0.8,0), Vector(1,-0.8,0), Vector(0,1,0)); faces=ListInt(0,1,2); normals=ListVector(Vector(0,0,1)); faceNormals=ListInt(0,0,0); }}
BRDFDiffuse green {{ color=Color(0.1,0.7,0.3); }}
MtlSingleBRDF material {{ brdf=green; }}
Node marker {{ geometry=triangle; material=material; transform=Transform(Matrix(Vector(1,0,0),Vector(0,1,0),Vector(0,0,1)),Vector(0,0,0)); }}
LightOmni lamp {{ transform=Transform(Matrix(Vector(1,0,0),Vector(0,1,0),Vector(0,0,1)),Vector(0,0,3)); color=Color(1,1,1); intensity=2; }}
"#);
    std::fs::write(&input, &scene).unwrap();
    let mut images = vec![];
    let pairs = [(from.to_string_lossy(), to.to_string_lossy()), (old_sky.to_string_lossy(), new_sky.to_string_lossy())];
    for (name, count) in [("unmapped",0),("one",1),("both",2)] {
        let output = s.0.join(format!("{name}.exr"));
        let job = start_local_render(Request {
            tool: Tool::Render, executable: executable.clone(), input: input.clone(), output: output.clone(),
            options: Options {
                render_overrides: RenderOverrides { threads: Some(2), engine: RenderEngine::Cpu, ..Default::default() },
                render_asset_remap: RenderAssetRemaps::parse(pairs[..count].iter().map(|(from,to)| (from.as_ref(),to.as_ref()))).unwrap(),
                ..Default::default()
            }
        }, 0, true, false).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(45);
        let mut expected = [false;2];
        let mut reported_warning = false;
        loop {
            match job.events.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())) {
                Ok(Event::Done(result)) => { assert_eq!(result.unwrap(), output); break; }
                Ok(Event::Log(line)) => {
                    if line.to_ascii_lowercase().contains("error") || line.to_ascii_lowercase().contains("warning") { eprintln!("{line}"); }
                    reported_warning |= line == crate::core::RENDER_MISSING_BITMAP;
                    for (index, (file, original, destination)) in [
                        ("custom image.exr", "old folder", "new asset folder"),
                        ("custom sky.exr", "old background", "new background"),
                    ].into_iter().enumerate() {
                        if line.contains("Bitmap file") && line.contains(file) {
                            expected[index] |= if index < count {
                                line.contains(destination) && line.contains("loaded.") && !line.contains("failed")
                            } else {
                                line.contains(original) && line.contains("failed to load")
                            };
                            eprintln!("{name}: {line}");
                        }
                    }
                }
                Err(error) => { job.cancel.store(true,std::sync::atomic::Ordering::Relaxed); panic!("{name} timed out: {error}"); }
            }
        }
        assert_eq!(reported_warning, count != 2, "missing bitmap status must match vendor evidence");
        assert_eq!(expected, [true,true], "V-Ray did not confirm the expected bitmap condition: {name}");
        let rgba = image::ImageReader::open(output).unwrap().decode().unwrap().to_rgb32f();
        assert_eq!(rgba.dimensions(), (128,128));
        images.push(rgba.into_raw());
    }
    assert_ne!(images[0], images[1]);
    assert_eq!(std::fs::read_to_string(&input).unwrap(), scene);
    assert_eq!(std::fs::read(&map).unwrap(), before_map);
    assert_ne!(images[1], images[2]);
    assert_eq!(std::fs::read(&sky).unwrap(), before_sky);
    assert!(!from.exists() && !old_sky.exists());
}

#[test]
#[ignore = "uses the real installed classic V-Ray Denoiser with a synthetic 3-frame sequence"]
fn chaos_denoise_numbered_sequence() {
    use crate::core::denoise_sequence;
    let fixture = Scratch::new();
    let root = PathBuf::from(std::env::var_os("RAYKIT_CHAOS_TOOLS").expect("tool root"));
    let executable = discover(Tool::Denoise, Some(&root)).expect("Denoiser executable");
    let images: Vec<_> = (1..=3).map(|frame| {
        let path = fixture.0.join(format!("shot_{frame:04}.exr"));
        image::Rgba32FImage::from_fn(96, 64, |x,y| {
            let base = if x < 45 + frame { 0.15f32 } else { 0.55 };
            let noise = ((x * 173 + y * 37 + frame * 13) % 19) as f32 * 0.007;
            image::Rgba([base + noise, base * 0.7 + noise, 0.4 + noise, 1.0])
        }).save(&path).unwrap();
        (path.clone(), std::fs::read(&path).unwrap())
    }).collect();
    let mut middle_frames = Vec::new();
    for blend in [false, true] {
        let parent = fixture.0.join(if blend { "with neighbors" } else { "single passes" });
        std::fs::create_dir(&parent).unwrap();
        let request = denoise_sequence::Request { executable: executable.clone(), first: images[0].0.clone(), parent: parent.clone(), count: 3, blend, outside_context: false, nvidia_temporal: false,
            options: crate::core::Options { preset: Some("mild".into()), no_gpu: true, ..Default::default() } };
        let wait = |req| {
            let job = denoise_sequence::start(req, || {}).unwrap();
            let timeout = std::time::Instant::now() + Duration::from_secs(60);
            loop {
                match job.poll() {
                    Ok(Event::Done(result)) => break result,
                    Ok(Event::Log(line)) => {
                        if line.contains("Denoising complete") { eprintln!("{line}"); }
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => {
                        assert!(std::time::Instant::now() < timeout);
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    Err(e) => panic!("sequence worker ended unexpectedly: {e}"),
                }
            }
        };
        let destination = wait(request.clone()).unwrap();
        assert_eq!(destination, parent.join("shot-denoised"));
        assert_eq!(std::fs::read_dir(&destination).unwrap().count(), 3);
        for (i, (input, original)) in images.iter().enumerate() {
            let result = destination.join(input.file_name().unwrap());
            let picture = image::ImageReader::open(result).unwrap().decode().unwrap().to_rgba32f();
            assert_eq!(picture.dimensions(), (96, 64));
            if i == 1 { middle_frames.push(picture.into_raw()); }
            assert_eq!(&std::fs::read(input).unwrap(), original);
        }
        let incumbent = std::fs::read(destination.join("shot_0001.exr")).unwrap();
        assert!(wait(request).unwrap_err().contains("already exists"));
        assert_eq!(std::fs::read(destination.join("shot_0001.exr")).unwrap(), incumbent);
    }
    let changed = middle_frames[0].iter().zip(&middle_frames[1]).filter(|(a,b)| (*a - *b).abs() > 1e-5).count();
    eprintln!("Middle frame components changed by blend option: {changed}");

}

#[test]
#[ignore = "uses installed classic V-Ray Denoiser and compares a crop of a five-frame sequence"]
fn chaos_denoise_with_outside_context() {
    use crate::core::denoise_sequence::{self, Request};
    let s = Scratch::new();
    let tools = PathBuf::from(std::env::var_os("RAYKIT_CHAOS_TOOLS").unwrap());
    let executable = discover(Tool::Denoise, Some(&tools)).unwrap();
    let mut originals = Vec::new();
    for frame in 1..=5 {
        let path = s.0.join(format!("shot_{frame:04}.exr"));
        image::Rgba32FImage::from_fn(96, 64, |x, y| {
            let base = if x < 35 + frame * 4 { 0.15f32 } else { 0.55 };
            let noise = ((x * 173 + y * 37 + frame * 13) % 19) as f32 * 0.007;
            image::Rgba([base + noise, base * 0.7 + noise, 0.4 + noise, 1.0])
        }).save(&path).unwrap();
        originals.push((path.clone(), std::fs::read(path).unwrap()));
    }
    let run = |label, first, count, blend, outside_context| {
        let parent = s.0.join(label);
        std::fs::create_dir(&parent).unwrap();
        let job = denoise_sequence::start(Request {
            executable: executable.clone(),
            first: s.0.join(format!("shot_{first:04}.exr")),
            parent,
            count,
            blend,
            outside_context,
            nvidia_temporal: false,
            options: crate::core::Options { preset: Some("mild".into()), no_gpu: true, ..Default::default() },
        }, || {}).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(45);
        let folder = loop {
            match job.poll() {
                Ok(Event::Done(result)) => break result.unwrap(),
                Ok(Event::Log(line)) if line.contains("extra edge") => eprintln!("{label}: {line}"),
                Ok(Event::Log(_)) => (),
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    assert!(std::time::Instant::now() < deadline, "{label} timed out");
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(e) => panic!("{e}"),
            }
        };
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), count as usize);
        for frame in 1..=5 {
            assert_eq!(
                folder.join(format!("shot_{frame:04}.exr")).exists(),
                (first..first + u32::from(count)).contains(&frame)
            );
        }
        [2,4].map(|frame| image::ImageReader::open(folder.join(format!("shot_{frame:04}.exr")))
            .unwrap().decode().unwrap().to_rgba32f().into_raw())
    };
    let full = run("full", 1, 5, true, false);
    let cropped = run("crop", 2, 3, true, false);
    let padded = run("with context", 2, 3, true, true);
    assert_ne!(full[0], cropped[0], "left edge must exercise blending");
    assert_ne!(full[1], cropped[1], "right edge must exercise blending");
    assert_eq!(full, padded, "both selected edges should match the full run");
    eprintln!("Both selected edge frames match the complete five-frame render; the two context inputs were not published.");
    for (file, bytes) in originals {
        assert_eq!(std::fs::read(file).unwrap(), bytes);
    }
}

#[test]
#[ignore = "requires a real NVIDIA GPU and vendor-rendered EXRs; set RAYKIT_CHAOS_TOOLS and RAYKIT_TEMPORAL_FIXTURES"]
fn chaos_nvidia_temporal_sequence_real_cli() {
    use crate::core::denoise_sequence::{self, Request};
    let scratch = Scratch::new();
    let tools = PathBuf::from(std::env::var_os("RAYKIT_CHAOS_TOOLS").unwrap());
    let fixture = PathBuf::from(std::env::var_os("RAYKIT_TEMPORAL_FIXTURES").unwrap());
    let exe = discover(Tool::Denoise, Some(&tools)).unwrap();
    let originals: Vec<_> = (1..=5).map(|n| {
        let p = fixture.join(format!("motion.{n:04}.exr"));
        (p.clone(), std::fs::read(p).unwrap())
    }).collect();

    let run = |first, parent| {
        let job = denoise_sequence::start(Request {
            executable: exe.clone(), first, parent, count: 5,
            blend: true, outside_context: true, nvidia_temporal: true,
            options: crate::core::Options { denoiser_engine: crate::core::DenoiserEngine::Nvidia, ..Default::default() },
        }, || {}).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(30);
        loop {
            match job.poll() {
                Ok(Event::Done(result)) => break result,
                Ok(_) => {}
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    assert!(std::time::Instant::now() < deadline, "sequence timed out");
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(e) => panic!("sequence worker stopped: {e}"),
            }
        }
    };

    let output = run(originals[0].0.clone(), scratch.0.clone()).unwrap();
    assert_eq!(std::fs::read_dir(&output).unwrap().count(), 5);
    let load_image = |path: &Path| image::open(path).unwrap().to_rgba32f();
    let mut changed = 0;
    for (path, original) in originals {
        let name = path.file_name().unwrap();
        let wrapped = load_image(&output.join(name));
        assert_eq!(wrapped.dimensions(), (128, 96));
        assert_eq!(wrapped, load_image(&fixture.join("motion1").join(name)));
        let spatial = load_image(&fixture.join("motion0").join(name));
        changed += wrapped.pixels().zip(spatial.pixels()).filter(|(a,b)| {
            (0..3).any(|c| (a[c] - b[c]).abs() > 1e-6)
        }).count();
        assert_eq!(std::fs::read(path).unwrap(), original);
    }
    println!("pixels different from the spatial pass: {changed}");
    assert!(changed > 0);

    let err = run(fixture.join("shot-0001.exr"), scratch.0.clone()).unwrap_err();
    assert!(err.contains("Velocity"), "{err}");
    assert!(!scratch.0.join("shot-denoised").exists());
}

#[cfg(windows)]
#[test]
#[ignore = "requires licensed Windows V-Ray Standalone and opens a disposable local port"]
fn windows_dr2_textured_loopback() {
    use crate::server::{ServerConfig, ServerController, ServerPhase};
    use std::{fs, net::{Ipv4Addr, TcpListener}, os::windows::process::CommandExt, process::{Command, Stdio}, time::Instant};
    let scratch = Scratch::new();
    let root = PathBuf::from(std::env::var_os("RAYKIT_CHAOS_TOOLS").unwrap());
    let exe = discover(Tool::Render, Some(&root)).unwrap();
    let client_dir = scratch.0.join("client");
    let cache = scratch.0.join("node cache");
    fs::create_dir(&client_dir).unwrap();
    let texture = client_dir.join("shifted lens fixture.exr");
    crate::core::uv_map::export(crate::core::uv_map::Recipe {
        width: 128, height: 128, shift_x: 0.16, ..Default::default()
    }, texture.clone()).unwrap().result.recv_timeout(Duration::from_secs(15)).unwrap().unwrap();
    let original_texture = fs::read(&texture).unwrap();
    let scene_path = client_dir.join("DR textured fixture.vrscene");
    let file = texture.to_string_lossy().replace('\\', "/");
    let scene = format!(r#"
SettingsOutput output {{ img_width=160; img_height=120; anim_start=0; anim_end=0; frames_per_second=24; }}
SettingsImageSampler aa {{ type=1; dmc_maxSubdivs=3; }}
RenderView camera {{ transform=Transform(Matrix(Vector(1,0,0),Vector(0,1,0),Vector(0,0,1)),Vector(0,0,5)); fov=0.785398; }}
CameraPhysical optics {{ type=0; exposure=0; film_width=36; focal_length=42; distortion_type=3; distortion_tex=surfaceTexture; }}
BitmapBuffer imageFile {{ file="{file}"; gamma=1; color_space=0; filter_type=0; }}
TexBitmap surfaceTexture {{ bitmap=imageFile; }}
GeomStaticMesh plane {{
 vertices=ListVector(Vector(-1.1,-1,0),Vector(1.1,-1,0),Vector(0,1.1,0));
 faces=ListInt(0,1,2); normals=ListVector(Vector(0,0,1)); faceNormals=ListInt(0,0,0);
}}
BRDFDiffuse surface {{ color=Color(0.1,0.7,0.3); }}
MtlSingleBRDF material {{ brdf=surface; }}
Node sample {{ geometry=plane; material=material; transform=Transform(Matrix(Vector(1,0,0),Vector(0,1,0),Vector(0,0,1)),Vector(0,0,0)); }}
LightOmni lamp {{ transform=Transform(Matrix(Vector(1,0,0),Vector(0,1,0),Vector(0,0,1)),Vector(0,0,3)); color=Color(1,1,1); intensity=2; }}
"#);
    fs::write(&scene_path, &scene).unwrap();

    let reservation = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = reservation.local_addr().unwrap().port();
    drop(reservation);
    let server = ServerController::new();
    server.start(ServerConfig {
        executable: exe.clone(), port, auto_restart: false,
        idle_close_minutes: 0, assets_cache: Some(cache.clone()),
    }).unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    while server.snapshot().phase != ServerPhase::Listening {
        assert!(Instant::now() < deadline, "node did not start: {:?}", server.recent_logs());
        std::thread::sleep(Duration::from_millis(50));
    }

    let output = client_dir.join("distributed.png");
    let log = client_dir.join("client.log");
    let error_log = client_dir.join("client.err");
    let client_cache = client_dir.join("client cache");
    fs::create_dir(&client_cache).unwrap();
    let mut client = Command::new(exe);
    client.current_dir(&client_dir).creation_flags(0x0800_0000)
        .env("VRAY_ASSETS_CACHE_PATH", client_cache)
        .args(["-display=0", "-autoClose=1", "-numThreads=2", "-distributed=2",
            "-renderhost=127.0.0.1", "-transferAssets=2"])
        .arg(format!("-portNumber={port}"))
        .arg(format!("-sceneFile={}", scene_path.display()))
        .arg(format!("-imgFile={}", output.display()))
        .stdin(Stdio::null())
        .stdout(fs::File::create(&log).unwrap())
        .stderr(fs::File::create(&error_log).unwrap());
    for key in ["VRAY_CMD_PREFIX", "VRAY_CMD_SUFFIX", "VRAY_CMD_PREFIX_x64", "VRAY_CMD_SUFFIX_x64"] {
        client.env_remove(key);
    }
    let mut child = client.spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            other => {
                let _ = child.kill();
                let _ = child.wait();
                panic!("client timed out or failed to poll: {other:?}\n{}\n{:?}", fs::read_to_string(&log).unwrap_or_default(), server.recent_logs());
            }
        }
    };
    let transcript = fs::read_to_string(&log).unwrap();
    let errors = fs::read_to_string(&error_log).unwrap();
    let server_log = server.recent_logs().join("\n");
    assert!(status.success(), "{transcript}\n{errors}\n{server_log}");
    let img = image::open(output).unwrap().to_rgb8();
    assert_eq!(img.dimensions(), (160, 120));
    let green = img.pixels().filter(|p| p[1] > 42 && f32::from(p[1]) > f32::from(p[0]) * 1.25 && f32::from(p[1]) > f32::from(p[2]) * 1.25).count();
    assert!(transcript.contains(&format!("Connected to render server 127.0.0.1:{port}")), "{transcript}");
    assert!(server_log.lines().any(|line| line.contains("Receiving") && line.contains(".vrscene")), "{server_log}");
    assert!(server_log.lines().any(|line| {
        line.contains("Bitmap file") && line.contains("shifted lens fixture.exr") && line.ends_with("loaded.")
    }), "the node did not load the test bitmap: {server_log}");
    let rays = server_log.lines().filter_map(|line| {
        line.split_once("Camera rays: ")?.1.split_whitespace().next()?.parse::<u64>().ok()
    }).max().unwrap_or(0);
    assert!(rays > 0, "the node did not contribute to the render: {server_log}");
    assert_eq!(server.activity().map(|(kind, _)| kind), Some(crate::server::ServerActivity::RaysReported));

    assert!(green > 300, "expected rendered triangle");
    assert!(cache.join(format!("dr2_cache_{port}.txt")).is_file());
    println!("local DR2 proof: node loaded the EXR texture and traced {rays} rays; saved {green} green pixels");
    assert_eq!(fs::read(texture).unwrap(), original_texture);
    assert_eq!(fs::read_to_string(scene_path).unwrap(), scene);
    server.stop().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while server.snapshot().phase != ServerPhase::Stopped {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(50));
    }
}


#[cfg(windows)]
#[test]
#[ignore = "requires licensed Windows V-Ray Standalone and RTX GPU; checks 3 engines, Off and missing render element"]
fn windows_chaos_in_render_denoiser_real_cli() {
    use crate::core::{RenderDenoiserMode, RenderEngine, RenderOverrides, start_local_render};
    let s = Scratch::new();
    let root = PathBuf::from(std::env::var_os("RAYKIT_CHAOS_TOOLS").unwrap());
    let executable = discover(Tool::Render, Some(&root)).unwrap();
    let absent = s.0.join("without denoiser.vrscene");
    let scene = s.0.join("existing denoiser.vrscene");
    let base = standalone_profile_triangle(1).replace(
        "img_width=96;", "img_width=96; img_rawFile=1; img_rawFileVFB=0;",
    );
    let with_denoiser = format!("{base}\nRenderChannelDenoiser fixtureDenoiser {{ enabled=1; engine=0; mode=0; generate_render_elements=1; }}\n");
    std::fs::write(&absent, &base).unwrap();
    std::fs::write(&scene, &with_denoiser).unwrap();
    for (label, mode, input, expected) in [
        ("vray", RenderDenoiserMode::Vray, &scene, Some(true)),
        ("nvidia", RenderDenoiserMode::Nvidia, &scene, Some(true)),
        ("intel", RenderDenoiserMode::Intel, &scene, Some(true)),
        ("off", RenderDenoiserMode::Off, &scene, Some(false)),
        ("missing", RenderDenoiserMode::Intel, &absent, None),
    ] {
        let output = s.0.join(format!("{label}.exr"));
        let job = start_local_render(Request {
            tool: Tool::Render, executable: executable.clone(), input: input.clone(), output: output.clone(),
            options: Options {
                render_overrides: RenderOverrides { threads: Some(2), engine: RenderEngine::Cpu, denoiser: mode, ..Default::default() },
                ..Default::default()
            },
        }, 0, true, false).unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(45);
        let mut transcript = Vec::new();
        let result = loop {
            match job.events.recv_timeout(until.saturating_duration_since(std::time::Instant::now())) {
                Ok(Event::Log(line)) => transcript.push(line),
                Ok(Event::Done(result)) => break result,
                Err(error) => {
                    job.cancel.store(true, std::sync::atomic::Ordering::Release);
                    panic!("{label} timed out: {error}");
                }
            }
        };
        if let Some(layer) = expected {
            assert_eq!(result.unwrap_or_else(|e| panic!("{label}: {e}\n{}", transcript.join("\n"))), output);
            assert_eq!(crate::exr_windows::has_denoiser_layer(&output).unwrap(), layer);
            assert_eq!(image::open(&output).unwrap().to_rgba32f().dimensions(), (96,64));
        } else {
            assert!(result.unwrap_err().contains("existing Denoiser render element"));
            assert!(!output.exists(), "incomplete output must not be published");
        }
        println!("V-Ray in-render mode {label} passed");
    }
    assert_eq!(std::fs::read_to_string(scene).unwrap(), with_denoiser);
    assert_eq!(std::fs::read_to_string(absent).unwrap(), base);
}

#[cfg(windows)]
#[test]
#[ignore = "requires licensed Windows V-Ray Standalone; renders isolated external scene fragments"]
fn windows_chaos_include_folders_real_cli() {
    use crate::core::{RenderIncludes, RenderOverrides, start_local_render};
    let s = Scratch::new();
    let root = PathBuf::from(std::env::var_os("RAYKIT_CHAOS_TOOLS").unwrap());
    let exe = discover(Tool::Render, Some(&root)).unwrap();
    let a = s.0.join("Look library \u{00e9}\u{4e16}");
    let b = s.0.join("Lighting include");
    std::fs::create_dir(&a).unwrap();
    std::fs::create_dir(&b).unwrap();
    let material = "BRDFDiffuse diffuse { color=Color(0.1,0.7,0.3); }";
    let lights = "LightOmni lamp { transform=Transform(Matrix(Vector(1,0,0),Vector(0,1,0),Vector(0,0,1)),Vector(0,0,3)); color=Color(1,1,1); intensity=2; }";
    let material_file = a.join("material fragment.vrscene");
    let lights_file = b.join("light fragment.vrscene");
    std::fs::write(&material_file, material).unwrap();
    std::fs::write(&lights_file, lights).unwrap();
    let original = standalone_profile_triangle(1)
        .replace(material, "#include \"material fragment.vrscene\"")
        .replace(lights, "#include \"light fragment.vrscene\"");
    assert_eq!(original.matches("#include").count(), 2);
    let scene = s.0.join("main.vrscene");
    std::fs::write(&scene, &original).unwrap();
    let mut folders = RenderIncludes::default();
    assert!(folders.add(a).unwrap());
    assert!(folders.add(b).unwrap());
    for (name, includes) in [("missing", RenderIncludes::default()), ("included", folders)] {
        let output = s.0.join(format!("{name}.exr"));
        let job = start_local_render(Request {
            tool: Tool::Render, executable: exe.clone(), input: scene.clone(), output: output.clone(),
            options: Options {
                render_includes: includes,
                render_overrides: RenderOverrides { threads: Some(2), ..Default::default() },
                ..Default::default()
            },
        }, 0, true, false).unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(45);
        let mut log = Vec::new();
        let result = loop {
            match job.events.recv_timeout(until.saturating_duration_since(std::time::Instant::now())) {
                Ok(Event::Log(line)) => log.push(line),
                Ok(Event::Done(result)) => break result,
                Err(e) => {
                    job.cancel.store(true, std::sync::atomic::Ordering::Release);
                    panic!("{name}: {e}");
                }
            }
        };
        if name == "missing" {
            assert!(result.is_err() && !output.exists());
            assert!(log.iter().any(|line| line.contains("No file") && line.contains("material fragment.vrscene")));
        } else {
            assert_eq!(result.unwrap_or_else(|e| panic!("{e}\n{}", log.join("\n"))), output);
            for fragment in ["material fragment.vrscene", "light fragment.vrscene"] {
                assert!(log.iter().any(|line| line.contains(fragment) && line.contains("done")), "{fragment}: {log:?}");
            }
            let image = image::open(&output).unwrap().to_rgba32f();
            assert_eq!(image.dimensions(), (96, 64));
            assert!(image.pixels().filter(|p| p[1] > 0.05 && p[1] > p[0] * 1.5).count() > 100);
        }
        println!("Scene include fixture {name} passed.");
    }
    assert_eq!(std::fs::read_to_string(scene).unwrap(), original);
    assert_eq!(std::fs::read_to_string(material_file).unwrap(), material);
    assert_eq!(std::fs::read_to_string(lights_file).unwrap(), lights);
}

#[test]
#[ignore = "requires licensed V-Ray Standalone; verifies real end-of-run timing with the option off and on"]
fn chaos_cpu_detailed_timings_are_final_and_opt_in() {
    use crate::core::{RenderEngine, RenderOverrides, start_local_render};
    use crate::render_timing::TimingStage;
    let scratch = Scratch::new();
    let root = PathBuf::from(std::env::var_os("RAYKIT_CHAOS_TOOLS").unwrap());
    let executable = discover(Tool::Render, Some(&root)).unwrap();
    let input = scratch.0.join("timing fixture.vrscene");
    let scene = r#"
SettingsOutput output { img_width=96; img_height=64; anim_start=0; anim_end=0; frames_per_second=24; }
RenderView camera { transform=Transform(Matrix(Vector(1,0,0),Vector(0,1,0),Vector(0,0,1)),Vector(0,0,5)); fov=0.785398; }
GeomStaticMesh triangle { vertices=ListVector(Vector(-1,-0.8,0), Vector(1,-0.8,0), Vector(0,1,0)); faces=ListInt(0,1,2); normals=ListVector(Vector(0,0,1)); faceNormals=ListInt(0,0,0); }
BRDFDiffuse green { color=Color(0.1,0.7,0.3); }
MtlSingleBRDF material { brdf=green; }
Node marker { geometry=triangle; material=material; transform=Transform(Matrix(Vector(1,0,0),Vector(0,1,0),Vector(0,0,1)),Vector(0,0,0)); }
LightOmni lamp { transform=Transform(Matrix(Vector(1,0,0),Vector(0,1,0),Vector(0,0,1)),Vector(0,0,3)); color=Color(1,1,1); intensity=2; }
"#;
    std::fs::write(&input, scene).unwrap();
    for timing in [false, true] {
        let output = scratch.0.join(format!("timing-{timing}.exr"));
        let job = start_local_render(Request {
            tool: Tool::Render, executable: executable.clone(), input: input.clone(), output: output.clone(),
            options: Options {
                render_overrides: RenderOverrides { threads: Some(2), engine: RenderEngine::Cpu, ..Default::default() },
                render_detailed_timing: timing,
                ..Default::default()
            }
        }, 0, true, false).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(55);
        let mut runtime_block = false;
        loop {
            match job.events.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())) {
                Ok(Event::Done(result)) => { assert_eq!(result.unwrap(), output); break; }
                Ok(Event::Log(line)) => runtime_block |= line.trim_end().ends_with("] Runtimes:"),
                Err(e) => { job.cancel.store(true, std::sync::atomic::Ordering::Release); panic!("V-Ray timing fixture timed out: {e}"); }
            }
        }
        assert_eq!(runtime_block, timing);
        assert_eq!(job.timing.is_some(), timing);
        if let Some(slot) = &job.timing {
            let guard = slot.lock().unwrap();
            let report = guard.as_ref().expect("real Standalone timing report");
            assert_eq!(report.frame, 0);
            for expected in [TimingStage::SceneRead, TimingStage::SceneSetup, TimingStage::FrameSetup,
                TimingStage::CompileGeometry, TimingStage::BuildAccelerator, TimingStage::RenderImage,
                TimingStage::ClearGeometry] {
                assert!(report.rows.iter().any(|(stage, _)| *stage == expected), "missing {expected:?}: {report:?}");
            }
            eprintln!("V-Ray timing report: {report:?}");
        }
        assert_eq!(image::ImageReader::open(output).unwrap().into_dimensions().unwrap(), (96,64));
    }
    assert_eq!(std::fs::read_to_string(&input).unwrap(), scene);
}

#[test]
#[ignore = "requires a licensed V-Ray Standalone and ply2vrmesh; uses synthetic isolated files"]
fn chaos_static_proxy_preview_renders_the_selected_geometry() {
    use crate::core::proxy_preview;
    let s = Scratch::new();
    let root = PathBuf::from(std::env::var_os("RAYKIT_CHAOS_TOOLS").expect("V-Ray root"));
    let renderer = discover(Tool::Render, Some(&root)).expect("Standalone");
    let inspector = discover(Tool::Mesh, Some(&root)).expect("ply2vrmesh");
    let source = s.0.join("test shape.obj");
    let proxy = s.0.join("proxy space.vrmesh");
    let triangle_source = s.0.join("triangle.obj");
    let triangle_proxy = s.0.join("triangle.vrmesh");
    let bad = s.0.join("damaged.vrmesh");
    std::fs::write(&source, "v 20 -7 11\nv 22 -7 11\nv 22 -4 11\nv 20 -4 11\nf 1 2 3\nf 1 3 4\n").unwrap();
    // The triangle and the quad share exactly the same bounds. A changed
    // camera frame or proxy filename alone must not make the test pass.
    std::fs::write(
        &triangle_source,
        "v 20 -7 11\nv 22 -7 11\nv 22 -4 11\nf 1 2 3\n",
    ).unwrap();
    std::fs::write(&bad, b"bad proxy").unwrap();
    assert_eq!(run(Tool::Mesh, &source, &proxy, Options::default()), proxy);
    assert_eq!(
        run(Tool::Mesh, &triangle_source, &triangle_proxy, Options::default()),
        triangle_proxy
    );
    let triangle_original = std::fs::read(&triangle_proxy).unwrap();
    let original = std::fs::read(&proxy).unwrap();
    let launch = |path| {
        let job = proxy_preview::start(renderer.clone(), inspector.clone(), path).unwrap();
        match job.result.recv_timeout(Duration::from_secs(75)) {
            Ok(result) => result,
            Err(error) => {
                job.cancel.store(true,std::sync::atomic::Ordering::Release);
                panic!("preview test timed out: {error}");
            }
        }
    };
    let frame = launch(proxy.clone()).unwrap();
    let triangle_frame = launch(triangle_proxy.clone()).unwrap();
    let foreground = |pixel: &image::Rgba<u8>| pixel.0[..3].iter().any(|v| *v > 8);
    assert_eq!(frame.dimensions(), (256, 256));
    assert_eq!(triangle_frame.dimensions(), frame.dimensions());
    let quad_pixels = frame.pixels().filter(|p| foreground(p)).count();
    let triangle_pixels = triangle_frame.pixels().filter(|p| foreground(p)).count();
    assert!(triangle_pixels > 100, "second preview must contain geometry");
    // In this fixture the rectangle fills roughly twice the area. Use a
    // generous margin for antialiasing and implementation differences.
    assert!(
        quad_pixels * 4 > triangle_pixels * 5,
        "equal-bounds previews did not follow mesh coverage: quad={quad_pixels}, triangle={triangle_pixels}"
    );
    assert_eq!(std::fs::read(&triangle_proxy).unwrap(), triangle_original);
    assert_eq!(std::fs::read(&proxy).unwrap(), original);
    assert!(launch(bad).is_err());
}

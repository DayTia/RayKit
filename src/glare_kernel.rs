//! Procedural, neutral glare kernels. A native approximation, not Chaos optics.
use super::{
    Stage, absolute, cancel_check, destination_available, extension, has_wildcards, publish,
};
use image::{Rgb, codecs::hdr::HdrEncoder};
use std::{
    fs::File,
    io::BufWriter,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Recipe {
    pub side: u16,
    pub spread: f32,
    pub rays: u8,
    pub strength: f32,
    pub angle_degrees: f32,
}

impl Default for Recipe {
    fn default() -> Self {
        Self {
            side: 257,
            spread: 0.18,
            rays: 6,
            strength: 0.45,
            angle_degrees: 0.,
        }
    }
}

impl Recipe {
    fn validate(self) -> Result<(), String> {
        if !(65..=513).contains(&self.side) || self.side.is_multiple_of(2) {
            return Err("Choose an odd kernel size from 65 to 513 pixels.".into());
        }
        if !(0.06..=0.35).contains(&self.spread)
            || !matches!(self.rays, 0 | 4 | 6 | 8)
            || !(0. ..=1.).contains(&self.strength)
            || !(-180. ..=180.).contains(&self.angle_degrees)
        {
            return Err("The glare controls are outside the supported range.".into());
        }
        Ok(())
    }
}

pub fn generate(recipe: Recipe, cancel: &AtomicBool) -> Result<Vec<Rgb<f32>>, String> {
    recipe.validate()?;
    let side = usize::from(recipe.side);
    let center = (side / 2) as f32;
    let angle = recipe.angle_degrees.to_radians();
    let mut pixels = Vec::with_capacity(side * side);
    let mut energy = 0_f64;
    for y in 0..side {
        cancel_check(cancel)?;
        for x in 0..side {
            let dx = (x as f32 - center) / center;
            let dy = (center - y as f32) / center;
            let r = dx.hypot(dy);
            // Smoothly fade the filter to black near the sampling boundary.
            let t = ((1. - r) / 0.25).clamp(0., 1.);
            let edge = t * t * (3. - 2. * t);
            let core = (-0.5 * (r / recipe.spread).powi(2)).exp();
            let streak = if recipe.rays != 0 && recipe.strength != 0. {
                let a = dy.atan2(dx) - angle;
                let line = (a * (f32::from(recipe.rays) * 0.5)).cos().abs().powi(18);
                // Rays meet continuously at the origin, regardless of their angle.
                let mix = (r / 0.12).clamp(0., 1.);
                recipe.strength * (1. - mix * (1. - line)) * (-r / (1.7 * recipe.spread)).exp()
            } else {
                0.
            };
            let value = edge * (core + streak);
            energy += f64::from(value);
            pixels.push(Rgb([value; 3]));
        }
    }
    for Rgb(channels) in &mut pixels {
        *channels = [(f64::from(channels[0]) / energy) as f32; 3];
    }
    Ok(pixels)
}

/// Intended to be called on the app's worker, never from the UI paint loop.
pub fn export(recipe: Recipe, output: &Path, cancel: &AtomicBool) -> Result<PathBuf, String> {
    recipe.validate()?;
    let output = absolute(output)?;
    if has_wildcards(&output) || extension(&output) != "hdr" {
        return Err("Choose a specific Radiance HDR (.hdr) filename.".into());
    }
    destination_available(&output)?;
    let parent = output
        .parent()
        .filter(|p| p.is_dir())
        .ok_or("Choose an existing folder.")?;
    let values = generate(recipe, cancel)?;
    let stage = Stage::new(parent).map_err(|_| "Could not create a temporary output folder.")?;
    let temporary = stage.0.join("glare.hdr");
    let file = File::create(&temporary).map_err(|_| "Could not open the temporary HDR file.")?;
    let mut writer = BufWriter::new(file);
    let side = usize::from(recipe.side);
    HdrEncoder::new(&mut writer)
        .encode(&values, side, side)
        .map_err(|err| format!("Could not write the HDR filter: {err}"))?;
    std::io::Write::flush(&mut writer).map_err(|_| "Could not finish writing the HDR filter.")?;
    drop(writer);
    cancel_check(cancel)?;
    publish(&temporary, &output)
        .map_err(|_| "Could not save the HDR filter. Existing files are not replaced.")?;
    Ok(output)
}

/// Worker result for a UI panel. Use try_recv on the UI thread.
pub struct Job<T> {
    pub result: mpsc::Receiver<Result<T, String>>,
    cancel: Arc<AtomicBool>,
}

impl<T> Job<T> {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }
}

impl<T> Drop for Job<T> {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn background<T: Send + 'static>(
    task: impl FnOnce(&AtomicBool) -> Result<T, String> + Send + 'static,
    wake: impl FnOnce() + Send + 'static,
) -> Result<Job<T>, String> {
    let (send, result) = mpsc::sync_channel(1);
    let cancel = Arc::new(AtomicBool::new(false));
    let token = Arc::clone(&cancel);
    thread::Builder::new()
        .name("raykit-glare-kernel".into())
        .spawn(move || {
            let outcome = task(&token);
            if send.send(outcome).is_ok() {
                wake();
            }
        })
        .map_err(|_| "Could not start the glare worker.")?;
    Ok(Job { result, cancel })
}

/// A fixed-size, display-only preview. Keep just one job in flight and
/// discard its result if the recipe changed before it finished.
pub fn begin_preview(
    recipe: Recipe,
    wake: impl FnOnce() + Send + 'static,
) -> Result<Job<Vec<Rgb<f32>>>, String> {
    recipe.validate()?;
    background(
        move |cancel| {
            generate(
                Recipe {
                    side: 129,
                    ..recipe
                },
                cancel,
            )
        },
        wake,
    )
}

pub fn begin_export(
    recipe: Recipe,
    output: PathBuf,
    wake: impl FnOnce() + Send + 'static,
) -> Result<Job<PathBuf>, String> {
    recipe.validate()?;
    background(move |cancel| export(recipe, &output, cancel), wake)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_vfb_filters(folder: &Path) {
        for (angle, name) in [(0., "glare-rays-00.hdr"), (30., "glare-rays-30.hdr")] {
            export(
                Recipe {
                    side: 257,
                    spread: 0.18,
                    rays: 4,
                    strength: 0.85,
                    angle_degrees: angle,
                },
                &folder.join(name),
                &AtomicBool::new(false),
            )
            .unwrap();
        }
    }

    #[test]
    fn vendor_fixture_hdrs_have_a_measurable_30_degree_separation() {
        let temp = Stage::new(&std::env::temp_dir()).unwrap();
        write_vfb_filters(&temp.0);
        let direction = |name| {
            let kernel = image::ImageReader::open(temp.0.join(name))
                .unwrap()
                .decode()
                .unwrap()
                .to_rgb32f();
            assert_eq!(kernel.dimensions(), (257, 257));
            let mut real = 0_f64;
            let mut imag = 0_f64;
            for (x, y, pixel) in kernel.enumerate_pixels() {
                let (dx, dy) = (f64::from(x) - 128., 128. - f64::from(y));
                let r = dx.hypot(dy);
                if (30. ..=90.).contains(&r) {
                    let a = 4. * dy.atan2(dx);
                    let w = f64::from(pixel.0[0]);
                    real += w * a.cos();
                    imag += w * a.sin();
                }
            }
            assert!(real.hypot(imag) > 0.01, "fixture streaks were too weak");
            imag.atan2(real).to_degrees() / 4.
        };
        let change = direction("glare-rays-30.hdr") - direction("glare-rays-00.hdr");
        assert!((change - 30.).abs() < 1., "decoded rotation: {change}");
    }

    #[test]
    #[ignore = "explicitly generates a fresh pair of HDR inputs for later vendor QA"]
    fn emit_vfb_glare_fixture() {
        let folder =
            PathBuf::from(std::env::var_os("RAYKIT_GLARE_FIXTURE_DIR").expect("new folder"));
        assert!(folder.is_absolute());
        std::fs::create_dir(&folder).expect("fixture folder must not exist");
        write_vfb_filters(&folder);
    }

    #[test]
    fn radial_kernel_is_centered_symmetric_and_normalized() {
        let recipe = Recipe {
            side: 65,
            rays: 0,
            ..Recipe::default()
        };
        let values = generate(recipe, &AtomicBool::new(false)).unwrap();
        let value = |x: usize, y: usize| {
            let Rgb([r, _, _]) = values[y * 65 + x];
            r
        };
        assert_eq!(values.len(), 65 * 65);
        assert_eq!(value(32, 24), value(24, 32));
        assert_eq!(value(32, 24), value(32, 40));
        assert!(value(32, 32) > value(32, 24) && value(32, 24) > value(32, 16));
        assert_eq!(value(0, 0), 0.);
        let energy: f64 = values.iter().map(|p| f64::from(p.0[0])).sum();
        assert!((energy - 1.).abs() < 1e-6);
        assert!(
            values
                .iter()
                .all(|p| p.0.iter().all(|x| x.is_finite() && *x >= 0.))
        );
    }

    #[test]
    fn four_rays_rotate_without_repositioning_the_center() {
        let recipe = Recipe {
            side: 129,
            rays: 4,
            strength: 1.,
            ..Recipe::default()
        };
        for (turn, axis_is_brighter) in [(0., true), (45., false)] {
            let pixels = generate(
                Recipe {
                    angle_degrees: turn,
                    ..recipe
                },
                &AtomicBool::new(false),
            )
            .unwrap();
            let at = |x: usize, y: usize| {
                let Rgb([r, _, _]) = pixels[y * 129 + x];
                r
            };
            assert_eq!(at(93, 64) > at(85, 85), axis_is_brighter);
            assert!(pixels.iter().all(|p| p.0[0] <= at(64, 64)));
        }
    }

    #[test]
    fn preview_worker_uses_a_fixed_canvas_without_changing_export_size() {
        use std::time::Duration;
        let recipe = Recipe {
            side: 65,
            ..Recipe::default()
        };
        let (wake, notified) = mpsc::channel();
        let preview = begin_preview(recipe, move || wake.send(()).unwrap()).unwrap();
        notified.recv_timeout(Duration::from_secs(2)).unwrap();
        let values = preview.result.try_recv().unwrap().unwrap();
        assert_eq!(values.len(), 129 * 129);
        let temp = Stage::new(&std::env::temp_dir()).unwrap();
        let out = temp.0.join("background.hdr");
        let job = begin_export(recipe, out.clone(), || {}).unwrap();
        assert_eq!(
            job.result
                .recv_timeout(Duration::from_secs(3))
                .unwrap()
                .unwrap(),
            out
        );
        assert_eq!(
            image::ImageReader::open(out)
                .unwrap()
                .into_dimensions()
                .unwrap(),
            (65, 65)
        );
    }

    #[test]
    fn dropping_a_worker_cancels_before_publication() {
        use std::time::Duration;
        let temp = Stage::new(&std::env::temp_dir()).unwrap();
        let out = temp.0.join("cancelled.hdr");
        let (start, hold) = mpsc::channel();
        let (done, observed) = mpsc::channel();
        let dest = out.clone();
        let job = background(
            move |cancel| {
                hold.recv().unwrap();
                let outcome = export(Recipe::default(), &dest, cancel);
                done.send(outcome.is_err()).unwrap();
                outcome
            },
            || {},
        )
        .unwrap();
        drop(job);
        start.send(()).unwrap();
        assert!(observed.recv_timeout(Duration::from_secs(2)).unwrap());
        assert!(!out.exists());
    }

    #[test]
    fn real_rgbe_round_trip_keeps_size_energy_and_exclusive_output() {
        let temp = Stage::new(&std::env::temp_dir()).unwrap();
        let out = temp.0.join("glare filter.hdr");
        let recipe = Recipe {
            side: 65,
            ..Recipe::default()
        };
        let running = AtomicBool::new(false);
        assert_eq!(export(recipe, &out, &running).unwrap(), out);
        let img = image::ImageReader::open(&out)
            .unwrap()
            .decode()
            .unwrap()
            .to_rgb32f();
        assert_eq!(img.dimensions(), (65, 65));
        let energy: f64 = img.pixels().map(|p| f64::from(p.0[0])).sum();
        assert!((0.97..=1.03).contains(&energy), "RGBE energy={energy}");
        let original = std::fs::read(&out).unwrap();
        assert!(export(recipe, &out, &running).is_err());
        assert_eq!(std::fs::read(&out).unwrap(), original);
        let canceled = temp.0.join("cancelled.hdr");
        assert!(export(recipe, &canceled, &AtomicBool::new(true)).is_err());
        assert!(!canceled.exists());
        assert!(
            generate(
                Recipe {
                    spread: f32::NAN,
                    ..recipe
                },
                &running
            )
            .is_err()
        );
        assert!(
            generate(
                Recipe {
                    side: 514,
                    ..recipe
                },
                &running
            )
            .is_err()
        );
    }
}

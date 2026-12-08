//! Native rectangular red/green UV map authoring. This is an explicit manual
//! warp, not lens calibration or a decoder for vendor .vrlens profiles.
use super::{
    Stage, absolute, cancel_check, destination_available, extension, has_wildcards, publish,
};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool, mpsc},
    thread,
};

const MIN_EDGE: u32 = 64;
const MAX_EDGE: u32 = 4096;
const MAX_PIXELS: u64 = 8_388_608;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Recipe {
    pub width: u32,
    pub height: u32,
    pub k1: f32,
    pub k2: f32,
    pub shift_x: f32,
    pub shift_y: f32,
    pub clamp: bool,
}

impl Default for Recipe {
    fn default() -> Self {
        Self {
            width: 1024,
            height: 1024,
            k1: 0.,
            k2: 0.,
            shift_x: 0.,
            shift_y: 0.,
            clamp: true,
        }
    }
}

impl Recipe {
    pub fn validate(self) -> Result<(), String> {
        if ![self.width, self.height]
            .into_iter()
            .all(|v| (MIN_EDGE..=MAX_EDGE).contains(&v))
            || u64::from(self.width) * u64::from(self.height) > MAX_PIXELS
        {
            return Err(
                "Use 64–4096 pixels per edge and up to 8.39 million pixels per map.".into(),
            );
        }
        if ![self.k1, self.k2]
            .into_iter()
            .all(|v| (-0.75..=0.75).contains(&v))
            || ![self.shift_x, self.shift_y]
                .into_iter()
                .all(|v| (-0.25..=0.25).contains(&v))
        {
            return Err(
                "Use radial values between −0.75 and 0.75, and shifts between −0.25 and 0.25."
                    .into(),
            );
        }
        let derivative = |r2: f32| 1. + 3. * self.k1 * r2 + 5. * self.k2 * r2 * r2;
        let mut slowest = derivative(0.).min(derivative(1.));
        if self.k2 > 0. {
            let r2 = (-3. * self.k1 / (10. * self.k2)).clamp(0., 1.);
            slowest = slowest.min(derivative(r2));
        }
        if slowest <= 0.02 {
            return Err("These radial settings fold the grid. Reduce the negative correction before exporting.".into());
        }
        Ok(())
    }

    /// A backward sampling coordinate. u/v both increase in image space
    /// horizontally/right and vertically/up, matching the V-Ray camera input.
    pub fn sample(self, u: f32, v: f32) -> [f32; 2] {
        let (dx, dy) = (u - 0.5, v - 0.5);
        let (w, h) = (self.width.max(1) as f32, self.height.max(1) as f32);
        let diag = w * w + h * h;
        let r2 = 4. * ((w * dx) * (w * dx) + (h * dy) * (h * dy)) / diag;
        let scale = 1. + self.k1 * r2 + self.k2 * r2 * r2;
        let mapped = [
            0.5 + dx * scale + self.shift_x,
            0.5 + dy * scale + self.shift_y,
        ];
        if self.clamp {
            mapped.map(|k| k.clamp(0., 1.))
        } else {
            mapped
        }
    }
}

pub struct Job {
    pub result: mpsc::Receiver<Result<PathBuf, String>>,
    pub cancel: Arc<AtomicBool>,
}

pub fn export(recipe: Recipe, output: PathBuf) -> Result<Job, String> {
    recipe.validate()?;
    let output = absolute(&output)?;
    if has_wildcards(&output) || extension(&output) != "exr" {
        return Err("Choose a specific OpenEXR (.exr) output filename.".into());
    }
    if !output.parent().is_some_and(Path::is_dir) {
        return Err("The destination folder does not exist.".into());
    }
    destination_available(&output)?;
    let (tx, rx) = mpsc::sync_channel(1);
    let cancel = Arc::new(AtomicBool::new(false));
    let task_cancel = cancel.clone();
    thread::Builder::new()
        .name("raykit-uv-map".into())
        .spawn(move || {
            let _ = tx.send(write(recipe, &output, &task_cancel));
        })
        .map_err(|e| format!("Cannot start the UV map export: {e}"))?;
    Ok(Job { result: rx, cancel })
}

fn write(recipe: Recipe, output: &Path, cancel: &AtomicBool) -> Result<PathBuf, String> {
    cancel_check(cancel)?;
    let dir = output.parent().ok_or("Missing output folder.")?;
    let stage =
        Stage::new(dir).map_err(|e| format!("Cannot prepare a private output folder: {e}"))?;
    let temporary = stage.0.join("lens-map.exr");
    let mut img = image::Rgb32FImage::new(recipe.width, recipe.height);
    let (w, h) = (recipe.width as f32, recipe.height as f32);
    for (y, row) in img.rows_mut().enumerate() {
        cancel_check(cancel)?;
        let v = 1. - (y as f32 + 0.5) / h;
        for (x, pixel) in row.enumerate() {
            let u = (x as f32 + 0.5) / w;
            let [r, g] = recipe.sample(u, v);
            *pixel = image::Rgb([r, g, 0.]);
        }
    }
    cancel_check(cancel)?;
    img.save_with_format(&temporary, image::ImageFormat::OpenExr)
        .map_err(|e| format!("Cannot encode the UV map: {e}"))?;
    let head = crate::vrimg_export::read_exr_header(&temporary)
        .map_err(|e| format!("Cannot verify the exported OpenEXR: {e}"))?;
    if head.uniform_pixel_type != Some(2) {
        return Err("The export did not retain 32-bit float channels. No file was saved.".into());
    }
    cancel_check(cancel)?;
    publish(&temporary, output).map_err(|e| {
        if output.exists() {
            "That filename became occupied. The existing file was not changed.".into()
        } else {
            format!("Cannot publish the UV map: {e}")
        }
    })?;
    Ok(output.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, time::Duration};

    #[test]
    fn normalized_mapping_has_correct_axis_signs_and_optional_border_clamp() {
        let r = Recipe::default();
        assert!(Recipe { k1: -0.5, ..r }.validate().is_err());
        assert_eq!(r.sample(0.25, 0.75), [0.25, 0.75]);
        assert_eq!(
            Recipe {
                shift_x: 0.125,
                shift_y: -0.125,
                ..r
            }
            .sample(0.25, 0.75),
            [0.375, 0.625]
        );
        assert_eq!(
            Recipe {
                k1: 0.5,
                k2: 0.25,
                clamp: false,
                ..r
            }
            .sample(1., 1.),
            [1.375, 1.375]
        );
        assert_eq!(
            Recipe {
                k1: 0.5,
                k2: 0.25,
                ..r
            }
            .sample(1., 1.),
            [1., 1.]
        );
        assert!(Recipe { k1: f32::NAN, ..r }.validate().is_err());
        assert!(
            Recipe {
                width: 4096,
                height: 4096,
                ..r
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn fitted_reference_maps_to_ideal_source_coordinates_in_exported_exr() {
        let temp = Stage::new(&std::env::temp_dir()).unwrap();
        for (w, h, coefficient) in [(320, 192, -0.24), (192, 320, 0.34)] {
            let observed = crate::core::lens_fit::tests::edges(w, h, coefficient);
            let fit = crate::core::lens_fit::fit(w, h, &observed).unwrap();
            let recipe = Recipe {
                width: w,
                height: h,
                k1: fit.k1,
                ..Recipe::default()
            };
            let out = temp.0.join(format!("fit-{w}x{h}.exr"));
            export(recipe, out.clone())
                .unwrap()
                .result
                .recv_timeout(Duration::from_secs(10))
                .unwrap()
                .unwrap();
            let image = image::ImageReader::open(out)
                .unwrap()
                .decode()
                .unwrap()
                .to_rgb32f();
            assert_eq!(image.dimensions(), (w, h));
            let (width, height) = (f64::from(w), f64::from(h));
            let ideal = crate::core::lens_fit::tests::edges(w, h, 0.);
            let mut uncorrected2 = 0.;
            let mut mapped2 = 0.;
            for (&[u, v], &[expected_u, expected_v]) in
                observed.iter().flatten().zip(ideal.iter().flatten())
            {
                // Sampling decoded pixels verifies both backward direction and EXR row order.
                let (x, y) = (u * width - 0.5, (1. - v) * height - 0.5);
                let (ix, iy) = (x.floor() as u32, y.floor() as u32);
                let (fx, fy) = (x.fract(), y.fract());
                let read = |dx, dy, channel: usize| {
                    f64::from(image.get_pixel(ix + dx, iy + dy).0[channel])
                };
                let sample = |c| {
                    (1. - fy) * ((1. - fx) * read(0, 0, c) + fx * read(1, 0, c))
                        + fy * ((1. - fx) * read(0, 1, c) + fx * read(1, 1, c))
                };
                uncorrected2 +=
                    ((u - expected_u) * width).powi(2) + ((v - expected_v) * height).powi(2);
                mapped2 += ((sample(0) - expected_u) * width).powi(2)
                    + ((sample(1) - expected_v) * height).powi(2);
            }
            assert!(uncorrected2 > 2.);
            assert!(
                mapped2 < uncorrected2 / 100.,
                "{w}x{h}: {mapped2} vs {uncorrected2}"
            );
        }
    }

    #[test]
    fn exports_real_float_exr_with_bottom_left_origin_and_no_overwrite() {
        let temp = Stage::new(&std::env::temp_dir()).unwrap();
        let out = temp.0.join("map with spaces.exr");
        let r = Recipe {
            width: 64,
            height: 64,
            shift_x: 0.125,
            ..Recipe::default()
        };
        assert_eq!(
            export(r, out.clone())
                .unwrap()
                .result
                .recv_timeout(Duration::from_secs(10))
                .unwrap()
                .unwrap(),
            out
        );
        let img = image::ImageReader::open(&out)
            .unwrap()
            .decode()
            .unwrap()
            .to_rgb32f();
        let top = img.get_pixel(0, 0).0;
        let bottom = img.get_pixel(0, 63).0;
        assert_eq!(top, [0.1328125, 0.9921875, 0.]);
        assert_eq!(bottom, [0.1328125, 0.0078125, 0.]);
        let before = fs::read(&out).unwrap();
        assert!(export(r, out.clone()).is_err());
        assert_eq!(fs::read(&out).unwrap(), before);
        let cancelled = temp.0.join("cancelled.exr");
        assert!(write(r, &cancelled, &AtomicBool::new(true)).is_err());
        assert!(!cancelled.exists());
    }
}

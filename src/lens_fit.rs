//! Estimate a single radial warp by straightening manually sampled photo edges.
//! Uses the same centered, corner-normalized radius as the UV map exporter.

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fit {
    pub k1: f32,
    pub before_px: f64,
    pub after_px: f64,
}

struct Guide {
    points: Vec<[f64; 2]>,
    // Covariance orientation used only to validate distributed line directions.
    angle: f64,
}

const MIN_K1: f64 = -0.32; // stays clear of radial folds with k2=0
const MAX_K1: f64 = 0.75;

pub fn fit(width: u32, height: u32, lines: &[Vec<[f64; 2]>]) -> Result<Fit, String> {
    if width < 64 || height < 64 || !(3..=12).contains(&lines.len()) {
        return Err("Mark at least three known straight edges on the reference image.".into());
    }
    let w = f64::from(width);
    let h = f64::from(height);
    let diagonal = w.hypot(h);
    let scale = [w / diagonal, h / diagonal];
    let mut guides = Vec::with_capacity(lines.len());
    let mut distant = 0;
    for row in lines {
        if !(3..=24).contains(&row.len())
            || row
                .iter()
                .flatten()
                .any(|value| !(0. ..=1.).contains(value))
        {
            return Err("Each edge needs 3–24 distinct points inside the reference image.".into());
        }
        let points: Vec<_> = row
            .iter()
            .map(|[u, v]| [(u - 0.5) * scale[0], (v - 0.5) * scale[1]])
            .collect();
        for (i, point) in points.iter().enumerate() {
            if points[..i]
                .iter()
                .any(|other| (point[0] - other[0]).hypot(point[1] - other[1]) < 0.002)
            {
                return Err(
                    "Spread the points along the edge, rather than repeating a spot.".into(),
                );
            }
        }
        let (mean, [xx, xy, yy]) = covariance(&points, 0.);
        let angle = (2. * xy).atan2(xx - yy) * 0.5;
        let (sin, cos) = angle.sin_cos();
        if xx + yy < 0.0015 {
            return Err("Mark edges that span more of the image for a reliable fit.".into());
        }
        if (cos * mean[1] - sin * mean[0]).abs() >= 0.05 {
            distant += 1;
        }
        guides.push(Guide { points, angle });
    }
    if distant < 2
        || !guides.iter().any(|a| {
            guides
                .iter()
                .any(|b| (a.angle - b.angle).sin().abs() > 0.35)
        })
    {
        return Err(
            "Use different edge directions, with at least two edges away from the image center."
                .into(),
        );
    }
    let score = |k| {
        guides
            .iter()
            .map(|guide| {
                let (_, [xx, xy, yy]) = covariance(&guide.points, k);
                let trace = xx + yy;
                let major = (trace + (xx - yy).hypot(2. * xy)) * 0.5;
                // det / major is more stable than subtracting two nearly equal numbers.
                (xx * yy - xy * xy).max(0.) / major.max(f64::MIN_POSITIVE)
            })
            .sum::<f64>()
            / (guides.len() as f64)
    };
    let before = score(0.).sqrt() * diagonal;
    if before < 0.35 {
        return Err(
            "The marked lines are already nearly straight. No clear radial correction was found."
                .into(),
        );
    }

    const STEPS: usize = 160;
    let step = (MAX_K1 - MIN_K1) / STEPS as f64;
    let mut best = (0., score(0.));
    for i in 0..=STEPS {
        let k = MIN_K1 + (i as f64) * step;
        let err = score(k);
        if err < best.1 {
            best = (k, err);
        }
    }
    let (mut low, mut high) = ((best.0 - step).max(MIN_K1), (best.0 + step).min(MAX_K1));
    for _ in 0..30 {
        let a = low + (high - low) / 3.;
        let b = high - (high - low) / 3.;
        if score(a) < score(b) {
            high = b;
        } else {
            low = a;
        }
    }
    let k1 = (low + high) / 2.;
    let after = score(k1).sqrt() * diagonal;
    if k1 < MIN_K1 + 0.0005 || k1 > MAX_K1 - 0.0005 {
        return Err(
            "The reference needs a stronger warp than this single radial model supports.".into(),
        );
    }
    if after > before * 0.8 || after > (0.004 * diagonal).max(2.) {
        return Err("The marked edges do not agree on one radial fit. Check your points or try a different image.".into());
    }
    Ok(Fit {
        k1: k1 as f32,
        before_px: before,
        after_px: after,
    })
}

fn covariance(points: &[[f64; 2]], k: f64) -> ([f64; 2], [f64; 3]) {
    let warp = |[x, y]: [f64; 2]| {
        let scale = 1. + 4. * k * (x * x + y * y);
        [x * scale, y * scale]
    };
    let n = points.len() as f64;
    let mean = points
        .iter()
        .copied()
        .map(warp)
        .fold([0., 0.], |a, b| [a[0] + b[0] / n, a[1] + b[1] / n]);
    let cov = points
        .iter()
        .copied()
        .map(warp)
        .fold([0., 0., 0.], |a, [x, y]| {
            let (x, y) = (x - mean[0], y - mean[1]);
            [a[0] + x * x / n, a[1] + x * y / n, a[2] + y * y / n]
        });
    (mean, cov)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    fn inverse(w: u32, h: u32, ideal: [f64; 2], k: f64) -> [f64; 2] {
        let (w, h) = (f64::from(w), f64::from(h));
        let [x, y] = [ideal[0] - 0.5, ideal[1] - 0.5];
        let r2 = 4. * ((x * w).powi(2) + (y * h).powi(2)) / (w * w + h * h);
        let mut lo = 0.6;
        let mut hi = 1.5;
        for _ in 0..50 {
            let f = (lo + hi) / 2.;
            if f * (1. + k * r2 * f * f) < 1. {
                lo = f;
            } else {
                hi = f;
            }
        }
        let f = (lo + hi) / 2.;
        [0.5 + x * f, 0.5 + y * f]
    }
    pub(crate) fn edges(w: u32, h: u32, k: f64) -> Vec<Vec<[f64; 2]>> {
        let t = [0.17, 0.34, 0.49, 0.67, 0.82];
        vec![
            t.iter().map(|&x| inverse(w, h, [x, 0.20], k)).collect(),
            t.iter().map(|&x| inverse(w, h, [x, 0.77], k)).collect(),
            t.iter().map(|&y| inverse(w, h, [0.22, y], k)).collect(),
            t.iter().map(|&y| inverse(w, h, [0.79, y], k)).collect(),
        ]
    }
    #[test]
    fn recovers_symmetric_barrel_and_pincushion_at_different_aspects() {
        for (w, h) in [(2048, 2048), (1920, 1080), (1080, 1920)] {
            for k in [-0.27, 0.11, 0.36] {
                let result = fit(w, h, &edges(w, h, k)).unwrap();
                assert!(
                    (f64::from(result.k1) - k).abs() < 0.0001,
                    "{result:?} expected {k}"
                );
                assert!(result.before_px > 1. && result.after_px < 0.02);
            }
        }
    }
    #[test]
    fn rejects_already_straight_repeated_parallel_or_invalid_guides() {
        let (w, h) = (1920, 1080);
        assert!(fit(w, h, &edges(w, h, 0.)).is_err());
        let mut rows = edges(w, h, 0.22);
        let parallel = vec![rows[0].clone(), rows[0].clone(), rows[1].clone()];
        assert!(fit(w, h, &parallel).is_err());
        rows[0][0] = rows[0][1];
        assert!(fit(w, h, &rows).is_err());
        rows[0][0] = [f64::NAN, 0.];
        assert!(fit(w, h, &rows).is_err());
        assert!(fit(w, h, &rows[..2]).is_err());
    }

    #[test]
    fn handles_pixel_rounding_and_rejects_inconsistent_edges() {
        let (w, h) = (1008, 672);
        let mut rows = edges(w, h, 0.22);
        for row in &mut rows {
            for [u, v] in row {
                *u = (*u * f64::from(w)).round() / f64::from(w);
                *v = (*v * f64::from(h)).round() / f64::from(h);
            }
        }
        let result = fit(w, h, &rows).unwrap();
        assert!((result.k1 - 0.22).abs() < 0.015, "{result:?}");
        assert!(result.after_px < 0.6 && result.before_px > 3.);
        rows[0][2][1] += 0.15;
        rows[1][2][1] -= 0.1;
        assert!(fit(w, h, &rows).is_err());
    }
}

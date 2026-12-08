//! Display-only conversion from a retained, bounded linear preview buffer.
pub(super) fn rgba_for_display(rgba: &[f32], ev: i8) -> Vec<u8> {
    let scale = 2_f32.powi(i32::from(ev.clamp(-6, 6)));
    let quantize = |x: f32| (255. * x.clamp(0., 1.)).round() as u8;
    let mut out = Vec::with_capacity(rgba.len());
    for p in rgba.chunks_exact(4) {
        for &linear in &p[..3] {
            // Guard NaN and infinities in source data. Saturate only in the
            // display transform, never in the retained preview data.
            let x = if linear.is_finite() {
                (linear * scale).clamp(0., 1.)
            } else {
                0.
            };
            out.push(quantize(if x <= 0.0031308 {
                12.92 * x
            } else {
                1.055 * x.powf(1. / 2.4) - 0.055
            }));
        }
        out.push(quantize(p[3]));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn negative_exposure_recovers_highlight_detail_and_leaves_alpha_alone() {
        let pixels = [4., 2., 1., 0.5, 1., 0.5, 0.25, 1.];
        assert_eq!(&rgba_for_display(&pixels, 0)[..4], &[255, 255, 255, 128]);
        assert_eq!(&rgba_for_display(&pixels, -3)[..4], &[188, 137, 99, 128]);
        assert_eq!(&rgba_for_display(&pixels, 1)[4..], &[255, 255, 188, 255]);
    }

    #[test]
    fn out_of_range_stops_and_invalid_input_are_bounded() {
        let p = [f32::NAN, f32::INFINITY, -1., 1.];
        assert_eq!(rgba_for_display(&p, 127), [0, 0, 0, 255]);
        let p = [0.001, 0.005, 0.01, 1.];
        assert_eq!(rgba_for_display(&p, 127), rgba_for_display(&p, 6));
    }
}

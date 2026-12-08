//! Fit, bounded pointer-anchored zoom, and pan shared by both sides of the wipe.
use eframe::egui::*;

const STEP: f32 = 1.25;
const MAX_FIT_ZOOM: f32 = 16.;

#[derive(Clone, Copy, Debug)]
pub(super) struct Navigation {
    zoom: f32,
    pan: Vec2,
    one_to_one: bool,
}

impl Default for Navigation {
    fn default() -> Self {
        Self {
            zoom: 1.,
            pan: Vec2::ZERO,
            one_to_one: false,
        }
    }
}

impl Navigation {
    pub(super) fn fit_size(bounds: Rect, aspect: f32) -> Vec2 {
        vec2(
            (bounds.height() * aspect).min(bounds.width()),
            (bounds.width() / aspect).min(bounds.height()),
        )
    }

    pub(super) fn display_size(
        bounds: Rect,
        original: [u32; 2],
        raster: [usize; 2],
        ppp: f32,
    ) -> (Vec2, f32) {
        let fit = Self::fit_size(bounds, original[0] as f32 / original[1] as f32);
        (fit, (raster[0] as f32 / ppp / fit.x.max(0.001)).max(0.001))
    }

    fn limits(actual: f32) -> (f32, f32) {
        (0.25_f32.min(actual), MAX_FIT_ZOOM.max(actual))
    }

    pub(super) fn percent(&self, actual: f32) -> u32 {
        (self.zoom / actual * 100.).round().max(1.) as u32
    }

    pub(super) fn zoom_availability(&self, actual: f32) -> (bool, bool) {
        let (min, max) = Self::limits(actual);
        (self.zoom < max, self.zoom > min)
    }

    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }

    pub(super) fn actual(&mut self, bounds: Rect, fit: Vec2, actual: f32) {
        self.set_zoom(bounds, fit, actual, actual, bounds.center());
        self.one_to_one = true;
    }

    pub(super) fn reflow(&mut self, bounds: Rect, fit: Vec2, actual: f32) {
        if self.one_to_one && self.zoom != actual {
            self.actual(bounds, fit, actual);
        }
    }

    pub(super) fn step(&mut self, bounds: Rect, fit: Vec2, actual: f32, up: bool) {
        self.scale(
            bounds,
            fit,
            actual,
            if up { STEP } else { 1. / STEP },
            bounds.center(),
        );
    }

    pub(super) fn scale(
        &mut self,
        bounds: Rect,
        fit: Vec2,
        actual: f32,
        factor: f32,
        anchor: Pos2,
    ) {
        if factor.is_finite() && factor > 0. && (factor - 1.).abs() > f32::EPSILON {
            self.one_to_one = false;
            self.set_zoom(bounds, fit, actual, self.zoom * factor, anchor);
        }
    }

    fn set_zoom(&mut self, bounds: Rect, fit: Vec2, actual: f32, zoom: f32, anchor: Pos2) {
        let (min, max) = Self::limits(actual);
        let zoom = zoom.clamp(min, max);
        let from_center = anchor - bounds.center();
        self.pan = from_center + (self.pan - from_center) * (zoom / self.zoom);
        self.zoom = zoom;
        self.limit_pan(bounds, fit);
    }

    pub(super) fn pan_by(&mut self, bounds: Rect, fit: Vec2, delta: Vec2) {
        self.pan += delta;
        self.limit_pan(bounds, fit);
    }

    fn limit_pan(&mut self, bounds: Rect, fit: Vec2) {
        let space = ((fit * self.zoom - bounds.size()) * 0.5).max(Vec2::ZERO);
        self.pan = self.pan.clamp(-space, space);
    }

    pub(super) fn image_rect(&mut self, bounds: Rect, fit: Vec2) -> Rect {
        self.limit_pan(bounds, fit);
        Rect::from_center_size(bounds.center() + self.pan, fit * self.zoom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn bounds() -> Rect {
        Rect::from_min_size(Pos2::ZERO, vec2(400., 300.))
    }

    #[test]
    fn zoom_keeps_the_same_image_coordinate_under_pointer() {
        let mut v = Navigation::default();
        let b = bounds();
        let fit = Navigation::fit_size(b, 1.35);
        let anchor = pos2(174., 122.);
        let before = v.image_rect(b, fit);
        v.scale(b, fit, 2., 2., anchor);
        let after = v.image_rect(b, fit);
        for (q, l, w, m, n) in [
            (
                anchor.x,
                before.left(),
                before.width(),
                after.left(),
                after.width(),
            ),
            (
                anchor.y,
                before.top(),
                before.height(),
                after.top(),
                after.height(),
            ),
        ] {
            assert!(((q - l) / w - (q - m) / n).abs() < 0.0001);
        }
    }

    #[test]
    fn no_blank_edges_or_lost_image_after_large_pan_and_resize() {
        let mut v = Navigation::default();
        let b = bounds();
        let fit = Navigation::fit_size(b, 1.0);
        v.scale(b, fit, 2., 4., b.center());
        v.pan_by(b, fit, vec2(10000., -10000.));
        let r = v.image_rect(b, fit);
        assert!(r.contains_rect(b));
        v.reset();
        assert_eq!(v.image_rect(b, fit).center(), b.center());
    }

    #[test]
    fn actual_size_accounts_for_hi_dpi_and_preview_resolution() {
        let mut v = Navigation::default();
        let b = bounds();
        let (fit, actual) = Navigation::display_size(b, [3840, 2160], [1536, 864], 2.);
        v.actual(b, fit, actual);
        assert_eq!(v.percent(actual), 100);
        assert!((v.image_rect(b, fit).width() - 768.).abs() < 0.01);
        let resized = Rect::from_min_size(Pos2::ZERO, vec2(900., 500.));
        let (fit, actual) = Navigation::display_size(resized, [3840, 2160], [1536, 864], 2.);
        v.reflow(resized, fit, actual);
        assert_eq!(v.percent(actual), 100);
        assert!((v.image_rect(resized, fit).width() - 768.).abs() < 0.01);
    }
}

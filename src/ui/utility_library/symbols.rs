use eframe::egui::{self, Color32, Painter, Rect, Shape, Stroke};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Symbol {
    Library,
    Imaging,
    Scene,
    Textures,
    Optics,
    Open,
}

/// Quiet wayfinding marks, distinct from the colored tool illustrations.
/// The marks share a 16-unit optical box and scale with the native UI.
pub(super) fn draw(painter: &Painter, rect: Rect, symbol: Symbol, color: Color32) {
    let scale = rect.width().min(rect.height()) / 16.0;
    if !scale.is_finite() || scale <= 0.0 {
        return;
    }
    let origin = rect.center() - egui::Vec2::splat(8.0 * scale);
    let point = |x, y| origin + egui::vec2(x * scale, y * scale);
    let stroke = Stroke::new(1.35 * scale, color);
    let line = |path: &[(f32, f32)]| {
        painter.add(Shape::line(
            path.iter().map(|&(x, y)| point(x, y)).collect(),
            stroke,
        ));
    };
    let foreground = color.gamma_multiply(0.16);
    match symbol {
        Symbol::Library => {
            // A toolbox with a handle, not another app-grid/window icon.
            line(&[(5.5, 5.0), (5.5, 3.1), (10.5, 3.1), (10.5, 5.0)]);
            let body = Rect::from_min_max(point(1.7, 5.2), point(14.3, 13.0));
            painter.rect_filled(body, 2, foreground);
            painter.rect_stroke(body, 2, stroke, egui::StrokeKind::Middle);
            line(&[(2.2, 8.3), (13.8, 8.3)]);
            line(&[(8.0, 7.6), (8.0, 9.7)]);
        }
        Symbol::Imaging => {
            let frame = Rect::from_min_max(point(1.7, 2.6), point(14.3, 13.4));
            painter.rect_filled(frame, 2, foreground);
            painter.rect_stroke(frame, 2, stroke, egui::StrokeKind::Middle);
            line(&[(2.9, 11.3), (6.0, 8.0), (8.0, 10.0), (11.1, 6.4), (13.1, 8.5)]);
        }
        Symbol::Scene => {
            // Three faces read as a scene volume, even at navigation size.
            let hull = [(8.0, 1.5), (14.0, 5.0), (14.0, 11.2),
                        (8.0, 14.5), (2.0, 11.2), (2.0, 5.0)];
            painter.add(Shape::convex_polygon(
                hull.iter().map(|&(x, y)| point(x, y)).collect(),
                foreground,
                stroke,
            ));
            line(&[(2.0, 5.0), (8.0, 8.3), (14.0, 5.0)]);
            line(&[(8.0, 8.3), (8.0, 14.0)]);
        }
        Symbol::Textures => {
            let sheet = [(8.0, 2.5), (14.4, 6.2), (8.0, 9.8), (1.6, 6.2)];
            painter.add(Shape::convex_polygon(
                sheet.iter().map(|&(x, y)| point(x, y)).collect(),
                foreground,
                stroke,
            ));
            line(&[(1.8, 9.4), (8.0, 13.1), (14.2, 9.4)]);
        }
        Symbol::Optics => {
            // Profile of an optical lens and collimated rays.
            let lens = [(7.4, 1.7), (9.1, 4.0), (9.9, 8.0), (9.1, 12.0),
                        (7.4, 14.3), (5.7, 12.0), (4.9, 8.0), (5.7, 4.0)];
            painter.add(Shape::convex_polygon(
                lens.iter().map(|&(x, y)| point(x, y)).collect(),
                foreground,
                stroke,
            ));
            line(&[(1.3, 5.1), (4.9, 5.1)]);
            line(&[(1.3, 10.9), (4.9, 10.9)]);
            line(&[(10.0, 5.2), (14.5, 8.0), (10.0, 10.8)]);
        }
        Symbol::Open => {
            // Same-window navigation. Avoid the diagonal external-link arrow.
            line(&[(2.6, 8.0), (12.9, 8.0)]);
            line(&[(8.8, 3.8), (13.1, 8.0), (8.8, 12.2)]);
        }
    }
}

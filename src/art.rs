//! Original RayKit workspace artwork. Chrome glyphs stay vector-crisp.
use eframe::egui::{self, Color32, Rect, Stroke, Vec2};

pub fn app_icon() -> Option<egui::IconData> {
    let image = image::load_from_memory(include_bytes!("../assets/icons/brand.png"))
        .ok()?
        .into_rgba8();
    let (width, height) = image.dimensions();
    Some(egui::IconData {
        rgba: image.into_raw(),
        width,
        height,
    })
}

pub fn icon(ui: &mut egui::Ui, key: &str, rect: Rect) {
    let bytes: Option<&[u8]> = match key {
        "brand" => Some(include_bytes!("../assets/icons/brand.png")),
        "viewer-heading" => Some(include_bytes!("../assets/icons/viewer-heading.png")),
        "denoise" => Some(include_bytes!("../assets/icons/denoise.png")),
        "vrimg" | "viewer" => Some(include_bytes!("../assets/icons/vrimg.png")),
        "mesh" => Some(include_bytes!("../assets/icons/mesh.png")),
        "tiled" => Some(include_bytes!("../assets/icons/tiled.png")),
        "render" => Some(include_bytes!("../assets/icons/render.png")),
        "source" => Some(include_bytes!("../assets/icons/source.png")),
        "result" => Some(include_bytes!("../assets/icons/result.png")),
        "processing" => Some(include_bytes!("../assets/icons/processing.png")),
        "compare" => Some(include_bytes!("../assets/icons/compare.png")),
        "diagnostics" => Some(include_bytes!("../assets/icons/diagnostics.png")),
        "toolchain" => Some(include_bytes!("../assets/icons/toolchain.png")),
        _ => None,
    };
    if rect.size().min_elem() >= 26.0 || key == "viewer-heading" || key == "brand" {
        if let Some(bytes) = bytes {
            let cache_key = egui::Id::new(("raykit-original-icon", key));
            let cached = ui
                .ctx()
                .data(|data| data.get_temp::<egui::TextureHandle>(cache_key));
            let texture = cached.or_else(|| {
                let image = image::load_from_memory(bytes).ok()?.into_rgba8();
                let (w, h) = image.dimensions();
                let texture = ui.ctx().load_texture(
                    key,
                    egui::ColorImage::from_rgba_unmultiplied(
                        [w as usize, h as usize],
                        image.as_raw(),
                    ),
                    egui::TextureOptions::LINEAR,
                );
                ui.ctx()
                    .data_mut(|data| data.insert_temp(cache_key, texture.clone()));
                Some(texture)
            });
            if let Some(texture) = texture {
                let target =
                    Rect::from_center_size(rect.center(), Vec2::splat(rect.size().min_elem()));
                ui.painter().image(
                    texture.id(),
                    target,
                    Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
                return;
            }
        }
    }
    if let Some(key) = match key {
        "source" => Some(Glyph::Source),
        "result" => Some(Glyph::Result),
        "processing" | "preferences" => Some(Glyph::Tune),
        "compare" => Some(Glyph::Compare),
        "diagnostics" => Some(Glyph::Pulse),
        "toolchain" => Some(Glyph::Chain),
        _ => None,
    } {
        return glyph(ui, key, rect, Color32::from_rgb(111, 200, 246));
    }
    let p = ui.painter();
    let s = rect.size().min_elem();
    let c = rect.center();
    let color = Color32::from_rgb(111, 200, 246);
    let stroke = Stroke::new((s / 20.0).max(1.0), color);
    let pt = |x: f32, y: f32| c + Vec2::new(x * s, y * s);
    let path = |coords: &[(f32, f32)]| {
        egui::Shape::line(coords.iter().map(|&(x, y)| pt(x, y)).collect(), stroke)
    };
    match key {
        "gi" => {
            // An isometric cache volume: lit planes against a sparse sample lattice.
            let top = [pt(0., -0.37), pt(0.36, -0.17), pt(0., 0.03), pt(-0.36, -0.17)];
            let left = [pt(-0.36, -0.17), pt(0., 0.03), pt(0., 0.38), pt(-0.36, 0.17)];
            let right = [pt(0., 0.03), pt(0.36, -0.17), pt(0.36, 0.17), pt(0., 0.38)];
            for (face, fill) in [
                (left, Color32::from_rgb(37, 66, 91)),
                (right, Color32::from_rgb(35, 92, 119)),
                (top, Color32::from_rgb(52, 125, 153)),
            ] {
                p.add(egui::Shape::convex_polygon(face.to_vec(), fill, stroke));
            }
            for (x, y) in [(-0.16, -0.16), (0., -0.25), (0., -0.17), (0.16, -0.16), (0., -0.08), (0.12, 0.12), (0.25, 0.04), (-0.18, 0.16)] {
                p.circle_filled(pt(x, y), (s * 0.026).max(0.8), color);
            }
        }
        "mesh" => {
            p.add(path(&[
                (0., -0.34),
                (0.32, -0.17),
                (0.32, 0.17),
                (0., 0.34),
                (-0.32, 0.17),
                (-0.32, -0.17),
                (0., -0.34),
            ]));
            p.add(path(&[(-0.32, -0.17), (0., 0.), (0.32, -0.17)]));
            p.line_segment([c, pt(0., 0.34)], stroke);
        }
        "denoise" => {
            p.add(path(&[
                (0., -0.36),
                (0.11, -0.11),
                (0.36, 0.),
                (0.11, 0.11),
                (0., 0.36),
                (-0.11, 0.11),
                (-0.36, 0.),
                (-0.11, -0.11),
                (0., -0.36),
            ]));
        }
        "tiled" => {
            for (x, y) in [(-0.18, -0.18), (0.18, -0.18), (-0.18, 0.18), (0.18, 0.18)] {
                p.rect_stroke(
                    Rect::from_center_size(pt(x, y), Vec2::splat(s * 0.28)),
                    2.,
                    stroke,
                    egui::StrokeKind::Inside,
                );
            }
        }
        "render" => {
            p.circle_stroke(c, s * 0.34, stroke);
            p.add(path(&[
                (-0.09, -0.16),
                (0.16, 0.),
                (-0.09, 0.16),
                (-0.09, -0.16),
            ]));
        }
        "vrimg" | "viewer" => {
            p.rect_stroke(
                Rect::from_center_size(c, Vec2::new(s * 0.68, s * 0.54)),
                3.,
                stroke,
                egui::StrokeKind::Inside,
            );
            p.add(path(&[
                (-0.26, 0.13),
                (-0.11, -0.04),
                (0.02, 0.09),
                (0.14, -0.09),
                (0.26, 0.12),
            ]));
        }
        _ => {
            p.add(path(&[
                (-0.30, 0.24),
                (0., -0.31),
                (0.30, 0.24),
                (-0.30, 0.24),
            ]));
            p.line_segment([pt(-0.17, 0.02), pt(0.18, 0.02)], stroke);
        }
    }
}

/// Native-pixel control glyphs. A matching optical box and stroke keep
/// all label baselines and hit targets unchanged across icon switches.
#[derive(Clone, Copy)]
pub enum Glyph {
    Source,
    Result,
    Tune,
    Compare,
    Pulse,
    Chain,
    Info,
    Folder,
    Save,
    Play,
    Convert,
    Inspect,
    Refresh,
    Log,
    Stop,
    JobStop,
    Expand,
    Collapse,
    Trash,
    Warning,
    Check,
    Frame,
    FrameRange,
    FrameList,
    PointCloud,
    ExportPoints,
    Copy,
    Lock,
}
pub fn glyph(ui: &egui::Ui, key: Glyph, rect: Rect, color: Color32) {
    glyph_on(ui.painter(), key, rect, color);
}

pub(crate) fn glyph_on(p: &egui::Painter, key: Glyph, rect: Rect, color: Color32) {
    let size = rect.size().min_elem();
    let mid = rect.center();
    let pos = |x: f32, y: f32| mid + Vec2::new(x * size, y * size);
    let pen = Stroke::new((size / 10.7).clamp(1.25, 2.1), color);
    let ring = |x, y, radius: f32| {
        p.circle_stroke(pos(x, y), size * radius, pen);
    };
    let line = |points: &[(f32, f32)]| {
        p.add(egui::Shape::line(
            points.iter().map(|&(x, y)| pos(x, y)).collect(),
            pen,
        ));
    };
    let panel = |x0, y0, x1, y1, r| {
        p.rect_stroke(
            Rect::from_min_max(pos(x0, y0), pos(x1, y1)),
            r,
            pen,
            egui::StrokeKind::Inside,
        );
    };
    match key {
        Glyph::JobStop => {
            let body = Rect::from_center_size(mid, Vec2::splat(size * 0.55));
            p.rect_filled(body, 2, color);
        }

        Glyph::Lock => {
            panel(-0.31, -0.01, 0.31, 0.36, 2.);
            line(&[(-0.19, -0.01), (-0.19, -0.20), (-0.11, -0.31),
                (0.11, -0.31), (0.19, -0.20), (0.19, -0.01)]);
            p.circle_filled(pos(0., 0.16), pen.width * 0.50, color);
        }
        Glyph::Frame => panel(-0.38, -0.29, 0.38, 0.29, 2.),
        Glyph::FrameRange => {
            panel(-0.43, -0.28, 0.43, 0.28, 2.);
            for x in [-0.14, 0.14] {
                line(&[(x, -0.23), (x, 0.23)]);
            }
        }
        Glyph::FrameList => {
            for y in [-0.24, 0., 0.24] {
                line(&[(-0.10, y), (0.39, y)]);
                p.circle_filled(pos(-0.31, y), pen.width * 0.53, color);
            }
        }
        Glyph::Source | Glyph::Result => {
            let input = matches!(key, Glyph::Source);
            line(&[
                (-0.32, -0.21),
                (-0.39, -0.21),
                (-0.39, 0.32),
                (0.39, 0.32),
                (0.39, -0.21),
                (0.32, -0.21),
            ]);
            let y = if input { 1. } else { -1. };
            line(&[(0., -0.41 * y), (0., 0.12 * y)]);
            line(&[(-0.13, -0.02 * y), (0., 0.12 * y), (0.13, -0.02 * y)]);
        }
        Glyph::Tune => {
            for (x, y) in [(-0.25, -0.13), (0., 0.15), (0.25, -0.01)] {
                line(&[(x, -0.38), (x, y - 0.09)]);
                line(&[(x, y + 0.09), (x, 0.38)]);
                ring(x, y, 0.075);
            }
        }
        Glyph::Compare => {
            panel(-0.41, -0.31, 0.41, 0.31, 2.);
            line(&[(0., -0.38), (0., 0.38)]);
            line(&[(-0.15, -0.12), (-0.27, 0.), (-0.15, 0.12)]);
            line(&[(0.15, -0.12), (0.27, 0.), (0.15, 0.12)]);
        }
        Glyph::Pulse => {
            line(&[
                (-0.43, 0.02),
                (-0.23, 0.02),
                (-0.12, -0.28),
                (0.06, 0.29),
                (0.21, 0.02),
                (0.43, 0.02),
            ]);
        }
        Glyph::Chain => {
            line(&[
                (-0.1, -0.08),
                (0.09, -0.27),
                (0.27, -0.27),
                (0.38, -0.16),
                (0.38, 0.02),
                (0.2, 0.2),
            ]);
            line(&[
                (0.1, 0.08),
                (-0.09, 0.27),
                (-0.27, 0.27),
                (-0.38, 0.16),
                (-0.38, -0.02),
                (-0.2, -0.2),
            ]);
            line(&[(-0.13, 0.13), (0.13, -0.13)]);
        }
        Glyph::Info => {
            ring(0., 0., 0.36);
            line(&[(0., -0.03), (0., 0.18)]);
            p.circle_filled(pos(0., -0.18), pen.width * 0.53, color);
        }
        Glyph::Folder => {
            line(&[
                (-0.39, 0.28),
                (-0.39, -0.26),
                (-0.04, -0.26),
                (0.06, -0.15),
                (0.36, -0.15),
                (0.36, 0.28),
                (-0.39, 0.28),
            ]);
            line(&[(-0.24, 0.03), (0.23, 0.03)]);
        }
        Glyph::Save => {
            line(&[
                (-0.35, -0.35),
                (0.18, -0.35),
                (0.35, -0.18),
                (0.35, 0.35),
                (-0.35, 0.35),
                (-0.35, -0.35),
            ]);
            line(&[(-0.19, -0.35), (-0.19, -0.09), (0.15, -0.09), (0.15, -0.35)]);
            line(&[(-0.19, 0.35), (-0.19, 0.09), (0.19, 0.09), (0.19, 0.35)]);
        }
        Glyph::Play => {
            p.add(egui::Shape::convex_polygon(
                vec![pos(-0.21, -0.31), pos(0.34, 0.), pos(-0.21, 0.31)],
                color,
                Stroke::NONE,
            ));
        }
        Glyph::Convert => {
            line(&[(-0.35, -0.15), (0.32, -0.15)]);
            line(&[(0.17, -0.30), (0.32, -0.15), (0.17, 0.)]);
            line(&[(0.35, 0.17), (-0.32, 0.17)]);
            line(&[(-0.17, 0.02), (-0.32, 0.17), (-0.17, 0.32)]);
        }
        Glyph::PointCloud | Glyph::ExportPoints => {
            let export = matches!(key, Glyph::ExportPoints);
            let offset = if export { -0.17 } else { 0. };
            let scale = if export { 0.68 } else { 1. };
            for (x, y) in [(-0.32, -0.05), (-0.15, -0.29), (-0.06, 0.12),
                (0.13, -0.08), (0.26, -0.28), (0.31, 0.14), (0.07, 0.31), (-0.27, 0.28)]
            {
                p.circle_filled(pos(x * scale + offset, y * scale), (size * 0.068).max(0.9), color);
            }
            if export {
                line(&[(0.10, 0.04), (0.44, 0.04)]);
                line(&[(0.30, -0.10), (0.44, 0.04), (0.30, 0.18)]);
            }
        }
        Glyph::Copy => {
            line(&[(-0.31, 0.16), (-0.39, 0.16), (-0.39, -0.36),
                (0.12, -0.36), (0.12, -0.27)]);
            panel(-0.20, -0.18, 0.38, 0.37, 2.);
        }
        Glyph::Inspect => {
            ring(-0.07, -0.08, 0.24);
            line(&[(0.10, 0.1), (0.34, 0.34)]);
        }
        Glyph::Refresh => {
            let arc: Vec<_> = (0..=18)
                .map(|n| {
                    let theta = -0.66 + (n as f32 / 18.) * 5.3;
                    (theta.cos() * 0.32, theta.sin() * 0.32)
                })
                .collect();
            line(&arc);
            line(&[(-0.26, -0.27), (-0.027, -0.32), (-0.14, -0.49)]);
        }
        Glyph::Log => {
            panel(-0.39, -0.31, 0.39, 0.31, 2.);
            line(&[(-0.24, -0.13), (-0.08, 0.), (-0.24, 0.13)]);
            line(&[(0.0, 0.12), (0.22, 0.12)]);
        }
        Glyph::Stop => {
            p.rect_filled(
                Rect::from_min_max(pos(-0.23, -0.23), pos(0.23, 0.23)),
                1.5,
                color,
            );
        }
        Glyph::Expand | Glyph::Collapse => {
            let y = if matches!(key, Glyph::Expand) {
                1.
            } else {
                -1.
            };
            line(&[(-0.25, -0.11 * y), (0., 0.16 * y), (0.25, -0.11 * y)]);
        }
        Glyph::Trash => {
            line(&[(-0.34, -0.22), (0.34, -0.22)]);
            line(&[(-0.13, -0.23), (-0.13, -0.34), (0.13, -0.34), (0.13, -0.23)]);
            line(&[(-0.23, -0.13), (-0.19, 0.31), (0.19, 0.31), (0.23, -0.13)]);
            line(&[(0., -0.12), (0., 0.19)]);
        }
        Glyph::Warning => {
            line(&[(0., -0.36), (0.4, 0.33), (-0.4, 0.33), (0., -0.36)]);
            line(&[(0., -0.12), (0., 0.08)]);
            p.circle_filled(pos(0., 0.21), pen.width * 0.53, color);
        }
        Glyph::Check => line(&[(-0.31, -0.01), (-0.1, 0.21), (0.34, -0.22)]),
    }
}

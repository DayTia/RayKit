//! Lightweight orthographic studio view for source meshes, not a renderer for
//! the exported proxy. Decode and triangulation run entirely on the worker.
use super::{C, P};
use eframe::egui::*;

pub(super) const MAX_POLYGON: usize = 32;
pub(super) const MAX_POLYGON_INDICES: usize = 18_000;
pub(super) const MAX_TRIANGLES: usize = 8_000;

pub(super) fn cross(a: P, b: P) -> P {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: P, b: P) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn area(a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> f32 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

pub(super) fn triangulate(ids: &[usize], points: &[P], tris: &mut Vec<[usize; 3]>) -> bool {
    let start = tris.len();
    if !(3..=MAX_POLYGON).contains(&ids.len()) {
        return false;
    }
    let normal = ids
        .iter()
        .zip(ids.iter().cycle().skip(1))
        .fold([0f32; 3], |mut n, (&a, &b)| {
            let c = cross(points[a], points[b]);
            for d in 0..3 {
                n[d] += c[d];
            }
            n
        });
    let skip = (0..3)
        .max_by(|&a, &b| normal[a].abs().total_cmp(&normal[b].abs()))
        .unwrap();
    let axes = [(skip + 1) % 3, (skip + 2) % 3];
    let project = |i: usize| {
        let p = points[ids[i]];
        [p[axes[0]], p[axes[1]]]
    };
    let polygon: Vec<_> = (0..ids.len()).map(project).collect();
    let winding = normal[skip].signum();
    let eps = normal[skip].abs() * 1.0e-6;
    if eps < 1.0e-15 {
        return false;
    }
    // Refuse self-intersections and duplicate corner locations instead of
    // inventing a triangle fill. Project along the dominant face normal.
    for i in 0..ids.len() {
        let a = polygon[i];
        let b = polygon[(i + 1) % ids.len()];
        if a == b {
            return false;
        }
        for j in (i + 2)..ids.len() {
            let k = (j + 1) % ids.len();
            if k == i {
                continue;
            }
            let c = polygon[j];
            let d = polygon[k];
            if a == c || a == d || b == c || b == d {
                return false;
            }
            if area(a, b, c) * area(a, b, d) < 0. && area(c, d, a) * area(c, d, b) < 0. {
                return false;
            }
        }
    }
    let mut remaining: Vec<_> = (0..ids.len()).collect();
    while remaining.len() > 3 {
        let ear = (0..remaining.len()).find(|&i| {
            let len = remaining.len();
            let a = remaining[(i + len - 1) % len];
            let b = remaining[i];
            let c = remaining[(i + 1) % len];
            let [pa, pb, pc] = [polygon[a], polygon[b], polygon[c]];
            area(pa, pb, pc) * winding > eps
                && !remaining.iter().any(|&o| {
                    if o == a || o == b || o == c {
                        return false;
                    }
                    let q = polygon[o];
                    area(pa, pb, q) * winding >= -eps
                        && area(pb, pc, q) * winding >= -eps
                        && area(pc, pa, q) * winding >= -eps
                })
        });
        let Some(ear) = ear else {
            tris.truncate(start);
            return false;
        };
        let len = remaining.len();
        tris.push([
            ids[remaining[(ear + len - 1) % len]],
            ids[remaining[ear]],
            ids[remaining[(ear + 1) % len]],
        ]);
        remaining.remove(ear);
    }
    if area(
        polygon[remaining[0]],
        polygon[remaining[1]],
        polygon[remaining[2]],
    ) * winding
        <= eps
    {
        tris.truncate(start);
        return false;
    }
    tris.push([ids[remaining[0]], ids[remaining[1]], ids[remaining[2]]]);
    true
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Mode {
    #[default]
    Shaded,
    Wire,
    Points,
}

pub(super) struct View {
    pub(super) mode: Mode,
    yaw: f32,
    pitch: f32,
    zoom: f32,
    cache: Option<(Rect, Vec<Shape>)>,
}
impl Default for View {
    fn default() -> Self {
        Self {
            mode: Mode::Shaded,
            yaw: 0.53,
            pitch: 0.40,
            zoom: 1.,
            cache: None,
        }
    }
}
impl View {
    pub(super) fn reset(&mut self) {
        let mode = self.mode;
        *self = Self {
            mode,
            ..Self::default()
        };
    }
    pub(super) fn set_mode(&mut self, mode: Mode) {
        if self.mode != mode {
            self.mode = mode;
            self.cache = None;
        }
    }
    pub(super) fn zoom_scale(&self) -> f32 { self.zoom }

    pub(super) fn step_zoom(&mut self, index: i32) {
        let next = (self.zoom * 1.2_f32.powi(index)).clamp(0.22, 5.);
        if next != self.zoom {
            self.zoom = next;
            self.cache = None;
        }
    }

    pub(super) fn controls(&mut self, ui: &mut Ui, r: &Response) {
        if r.double_clicked() {
            self.reset();
        }
        if r.clicked() || r.drag_started() {
            r.request_focus();
        }
        let drag = if r.dragged() {
            ui.input(|i| i.pointer.delta())
        } else {
            Vec2::ZERO
        };
        // Capture wheel only over the model. Outside the canvas, the workbench
        // can still scroll normally at the minimum window height.
        let scroll = if r.hovered() {
            ui.input_mut(|i| {
                let delta = i.smooth_scroll_delta.y;
                i.smooth_scroll_delta.y = 0.;
                delta
            })
        } else {
            0.
        };
        let (keyboard, zoom) = if r.has_focus() {
            ui.input(|i| {
                let pressed = |k| i.key_pressed(k) as i8 as f32;
                (
                    vec2(
                        pressed(Key::ArrowRight) - pressed(Key::ArrowLeft),
                        pressed(Key::ArrowDown) - pressed(Key::ArrowUp),
                    ) * 8.,
                    (pressed(Key::Plus) - pressed(Key::Minus)) * 56.,
                )
            })
        } else {
            (Vec2::ZERO, 0.)
        };
        if drag != Vec2::ZERO || scroll != 0. || keyboard != Vec2::ZERO || zoom != 0. {
            self.yaw = (self.yaw + (drag.x + keyboard.x) * 0.012).rem_euclid(std::f32::consts::TAU);
            self.pitch = (self.pitch + (drag.y + keyboard.y) * 0.012).clamp(-1.53, 1.53);
            self.zoom = (self.zoom * ((scroll + zoom) * 0.0019).exp()).clamp(0.22, 5.);
            self.cache = None;
        }
    }
    pub(super) fn paint(&mut self, p: &Painter, r: Rect, g: &super::Cloud) {
        if !p.clip_rect().is_positive() || !r.is_positive() {
            return;
        }
        if self.cache.as_ref().is_none_or(|(old, _)| *old != r) {
            self.cache = Some((r, self.build(r, g)));
        }
        for shape in &self.cache.as_ref().unwrap().1 {
            p.add(shape.clone());
        }
    }
    fn build(&self, r: Rect, g: &super::Cloud) -> Vec<Shape> {
        let mut shapes = Vec::new();
        let center = r.center() - vec2(0., r.height() * 0.02);
        let spacing = r.width().min(r.height()) * 0.34 * self.zoom;
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        let transform = |[x, y, z]: P| -> P {
            let xx = x * cy + z * sy;
            let zz = -x * sy + z * cy;
            [xx, y * cp - zz * sp, y * sp + zz * cp]
        };
        let project = |x: P| center + vec2(x[0], -x[1]) * spacing;
        let ground = g.points.iter().map(|v| v[1]).fold(f32::INFINITY, f32::min);
        for k in -5i8..=5 {
            let color = if k == 0 {
                C::from_rgb(49, 67, 84)
            } else {
                C::from_rgb(36, 49, 62)
            };
            let axis = k as f32 * 0.36;
            for (a, b) in [
                ([axis, ground, -1.8], [axis, ground, 1.8]),
                ([-1.8, ground, axis], [1.8, ground, axis]),
            ] {
                shapes.push(Shape::line_segment(
                    [project(transform(a)), project(transform(b))],
                    Stroke::new(1.0_f32, color),
                ));
            }
        }
        let transformed: Vec<_> = g.points.iter().map(|p| transform(*p)).collect();
        let projected: Vec<_> = transformed.iter().map(|p| project(*p)).collect();
        let mode = match self.mode {
            Mode::Shaded if g.triangles.is_empty() && !g.edges.is_empty() => Mode::Wire,
            Mode::Shaded | Mode::Wire if g.edges.is_empty() => Mode::Points,
            m => m,
        };
        match mode {
            Mode::Shaded => {
                // Painter sort by average depth is approximate on intersecting
                // surfaces; it is not a material or full-depth renderer.
                let mut depth: Vec<_> = g
                    .triangles
                    .iter()
                    .map(|&t| {
                        let [a, b, c] = t.map(|i| transformed[i]);
                        (a[2] + b[2] + c[2], t)
                    })
                    .collect();
                depth.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
                let mut mesh = Mesh::default();
                for (_, ids) in depth {
                    let [a, b, c] = ids.map(|i| transformed[i]);
                    let n = cross(sub(b, a), sub(c, a));
                    let len = dot(n, n).sqrt();
                    if len < 1e-12 {
                        continue;
                    }
                    let shade = (dot(n, [-0.37, 0.64, 0.67]) * n[2].signum() / len).clamp(0., 1.);
                    let rim = (1. - n[2].abs() / len).clamp(0., 1.) * 0.12;
                    let albedo = shade * 0.69 + rim + 0.17;
                    let color = C::from_rgb(
                        (44. + 97. * albedo) as u8,
                        (76. + 128. * albedo) as u8,
                        (100. + 149. * albedo) as u8,
                    );
                    let i = mesh.vertices.len() as u32;
                    for j in ids {
                        mesh.colored_vertex(projected[j], color);
                    }
                    mesh.add_triangle(i, i + 1, i + 2);
                }
                shapes.push(Shape::mesh(mesh));
            }
            Mode::Wire => {
                let mut mesh = Mesh::default();
                for &(a, b) in &g.edges {
                    let strength =
                        ((transformed[a][2] + transformed[b][2]) * 0.25 + 0.66).clamp(0.25, 1.);
                    let color = C::from_rgb(
                        (108. * strength) as u8,
                        (189. * strength) as u8,
                        (233. * strength) as u8,
                    );
                    let a = projected[a];
                    let b = projected[b];
                    let offset = (b - a).normalized().rot90() * 0.5;
                    let i = mesh.vertices.len() as u32;
                    for p in [a - offset, a + offset, b + offset, b - offset] {
                        mesh.colored_vertex(p, color);
                    }
                    mesh.add_triangle(i, i + 1, i + 2);
                    mesh.add_triangle(i, i + 2, i + 3);
                }
                shapes.push(Shape::mesh(mesh));
            }
            Mode::Points => {
                let mut mesh = Mesh::default();
                let size = if g.points.len() > 2000 { 2. } else { 4. };
                for (&point, model) in projected.iter().zip(transformed) {
                    let strength = (0.63 + model[2] * 0.23).clamp(0.25, 1.);
                    let color = C::from_rgb(
                        (147. * strength) as u8,
                        (209. * strength) as u8,
                        (250. * strength) as u8,
                    );
                    mesh.add_colored_rect(Rect::from_center_size(point, vec2(size, size)), color);
                }
                shapes.push(Shape::mesh(mesh));
            }
        }
        let axis = r.left_bottom() + vec2(34., -35.);
        for (model, color) in [
            ([1., 0., 0.], C::from_rgb(227, 136, 125)),
            ([0., 1., 0.], C::from_rgb(131, 206, 178)),
            ([0., 0., 1.], C::from_rgb(111, 180, 239)),
        ] {
            let [x, y, _] = transform(model);
            let tip = axis + vec2(x, -y) * 19.;
            shapes.push(Shape::line_segment(
                [axis, tip],
                Stroke::new(1.4_f32, color),
            ));
            shapes.push(Shape::circle_filled(tip, 2., color));
            // The tick colours follow X/Y/Z consistently. Labels appear in the tooltip in the UI.
        }
        shapes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn concave_face_preserves_notch_and_both_windings() {
        let p = [
            [0., 0., 0.],
            [2., 0., 0.],
            [2., 2., 0.],
            [1., 1., 0.],
            [0., 2., 0.],
        ];
        for ids in [[0, 1, 2, 3, 4], [4, 3, 2, 1, 0]] {
            let mut out = vec![];
            assert!(triangulate(&ids, &p, &mut out));
            assert_eq!(out.len(), 3);
            let covered = out
                .iter()
                .map(|ids| {
                    let [a, b, c] = ids.map(|i| p[i]);
                    cross(sub(b, a), sub(c, a))[2].abs() * 0.5
                })
                .sum::<f32>();
            assert_eq!(covered, 3.);
        }
    }
    #[test]
    fn self_crossing_and_degenerate_faces_do_not_get_fake_surfaces() {
        let p = [[0., 0., 0.], [1., 1., 0.], [1., 0., 0.], [0., 1., 0.]];
        let mut out = vec![[0, 1, 2]];
        assert!(!triangulate(&[0, 1, 2, 3], &p, &mut out));
        assert!(!triangulate(&[0, 1, 1], &p, &mut out));
        assert_eq!(out, [[0, 1, 2]]);
    }
    #[test]
    fn mode_changes_create_distinct_paint_geometry_and_reset_keeps_the_mode() {
        let g = super::super::obj(&mut std::io::Cursor::new(
            b"v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n",
        ))
        .unwrap();
        let r = Rect::from_min_size(Pos2::ZERO, vec2(600., 400.));
        let mut v = View::default();
        let vertices = |v: &View| {
            v.build(r, &g)
                .iter()
                .filter_map(|s| match s {
                    Shape::Mesh(mesh) => Some(mesh.vertices.len()),
                    _ => None,
                })
                .sum::<usize>()
        };
        assert_eq!(vertices(&v), 3);
        v.set_mode(Mode::Wire);
        assert_eq!(vertices(&v), 12);
        v.set_mode(Mode::Points);
        assert_eq!(vertices(&v), 12);
        v.yaw = 0.7;
        v.reset();
        assert!(v.mode == Mode::Points);
        assert_eq!(v.yaw, View::default().yaw);
    }
}

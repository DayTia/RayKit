//! Workspace transitions and interaction timing for RayKit’s immediate-mode controls.
use super::{BG, SIDE, Page, Tool, mix};
use eframe::egui::{self, Color32, Context, Id, LayerId, Pos2, Rect, Ui, Vec2, pos2, vec2};
use egui::emath::TSTransform;
use egui::layers::ShapeIdx;

const ENTER: f64 = 0.36;
const SETTINGS_ENTER: f64 = 0.43;
const CARD_ENTER: f64 = 0.50;
const GLINT: f64 = 0.38;

#[derive(Clone, Copy)]
struct Flight {
    page: Page,
    at: f64,
    direction: f32,
    source: Option<Rect>,
    settings: bool,
    returning: bool,
    phase_at_start: f32,
}
#[derive(Clone, Copy)]
pub(super) struct Card {
    page: Page,
    at: f64,
    rect: Rect,
}
fn key(part: &'static str) -> Id {
    Id::new(("raykit-motion", part))
}
fn now(ctx: &Context) -> f64 {
    ctx.input(|input| input.time)
}
#[cfg(test)]
pub(crate) fn set_test_reduced_motion(ctx: &Context, reduced: bool) {
    ctx.data_mut(|d| d.insert_temp(key("test-motion-preference"), reduced));
}

pub(super) fn sync_preferences(ctx: &Context) {
    #[cfg(windows)]
    let reduced = !super::window_chrome::client_animation() || super::native_live_resize();
    #[cfg(not(windows))]
    let reduced = false;
    #[cfg(test)]
    let reduced = ctx.data_mut(|d| d.get_temp::<bool>(key("test-motion-preference"))).unwrap_or(reduced);
    let prior = ctx.data_mut(|d| {
        let entry = d.get_temp_mut_or_default::<Option<bool>>(key("instant-motion"));
        entry.replace(reduced)
    });
    if prior != Some(reduced) && (prior.is_some() || reduced) {
        ctx.style_mut(|s| s.animation_time = if reduced { 0. } else { 0.18 });
    }
}

pub(crate) fn instant(ctx: &Context) -> bool {
    super::native_live_resize() || ctx.style().animation_time <= 0.
}

pub(crate) fn blend(ctx: &Context, id: Id, value: bool, duration: f32) -> f32 {
    ctx.animate_bool_with_time(id, value, if instant(ctx) { 0. } else { duration })
}

const SELECTION_TIME: f64 = 0.18;
const FRAME_INTERVAL: std::time::Duration = std::time::Duration::from_millis(13);

#[derive(Clone, Copy)]
struct Selection {
    item: usize,
    start: Rect,
    end: Rect,
    at: f64,
}

impl Selection {
    fn sample(self, time: f64) -> Rect {
        let t = ease(progress(time - self.at, SELECTION_TIME));
        Rect::from_min_max(self.start.min.lerp(self.end.min, t), self.start.max.lerp(self.end.max, t))
    }
}

/// Reserve one paint slot below the fixed hit targets and labels. Store
/// geometry relative to the rail, so scrolling never animates its position.
pub(crate) struct Indicator {
    id: Id,
    shape: ShapeIdx,
    origin: Pos2,
}

impl Indicator {
    pub(crate) fn new(ui: &Ui, salt: &'static str, origin: Pos2) -> Self {
        Self {
            id: ui.id().with((ui.ctx().viewport_id(), "selection", salt)),
            shape: ui.painter().add(egui::Shape::Noop),
            origin,
        }
    }

    pub(crate) fn paint(&self, ui: &Ui, item: usize, rect: Rect, radius: u8, fill: Color32) {
        let target = rect.translate(-self.origin.to_vec2());
        let ctx = ui.ctx();
        let time = now(ctx);
        let snap = instant(ctx);
        let (paint, moving) = ctx.data_mut(|d| {
            let settled = Selection { item, start: target, end: target, at: time - SELECTION_TIME };
            let state = d.get_temp_mut_or_insert_with(self.id, || settled);
            if snap || (state.item == item && state.end != target) {
                *state = settled;
            } else if state.item != item {
                *state = Selection { item, start: state.sample(time), end: target, at: time };
            }
            let moving = state.start != state.end && time < state.at + SELECTION_TIME;
            if !moving { state.start = state.end; }
            (if moving { state.sample(time) } else { state.end }, moving)
        });
        ui.painter().set(self.shape, egui::Shape::rect_filled(paint.translate(self.origin.to_vec2()), radius, fill));
        if moving { ctx.request_repaint_after(FRAME_INTERVAL); }
    }
}

/// The same clipped height controls layout, paint and pointer interaction.
/// Closing content immediately gives up its input, even while still visible.
pub(crate) fn reveal<R>(ui: &mut Ui, salt: &'static str, open: bool, body: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    let id = ui.make_persistent_id(("field-reveal", salt));
    let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, open);
    state.set_open(open);
    let amount = state.openness(ui.ctx());
    state.show_body_unindented(ui, |ui| {
        if !open { ui.disable(); }
        if amount < 1. { ui.multiply_opacity(0.42 + amount * 0.58); }
        body(ui)
    }).map(|r| r.inner)
}

#[derive(Clone, Copy)]
struct BodySize {
    item: usize,
    start: f32,
    height: f32,
    shown: f32,
    at: f64,
}

/// Mutually exclusive forms only execute the active branch. Keep allocating
/// the interpolated height so subsequent rows follow it in both directions.
pub(super) fn replacing<R>(ui: &mut Ui, salt: &'static str, item: usize, body: impl FnOnce(&mut Ui) -> R) -> R {
    let id = ui.make_persistent_id(("replacement", salt));
    let time = now(ui.ctx());
    let mut state = ui.ctx().data(|d| d.get_temp::<BodySize>(id))
        .unwrap_or(BodySize { item, start: 0., height: 0., shown: 0., at: time - 1. });
    if state.item != item {
        state.item = item;
        state.start = state.shown;
        state.at = time;
    }
    let t = if instant(ui.ctx()) { 1. } else { ease(progress(time - state.at, 0.16)) };
    let mut child = ui.new_child(egui::UiBuilder::new().id_salt((salt, item)).max_rect(ui.available_rect_before_wrap()));
    let mut clip = child.clip_rect();
    let shown = egui::lerp(state.start..=state.height, t);
    if t < 1. {
        clip.max.y = clip.max.y.min(child.max_rect().top() + shown);
        child.set_clip_rect(clip);
        child.multiply_opacity(0.42 + 0.58 * t);
        ui.ctx().request_repaint_after(FRAME_INTERVAL);
    }
    let result = body(&mut child);
    let mut rect = child.min_rect();
    state.height = rect.height();
    state.shown = if t < 1. { shown } else { state.height };
    rect.max.y = rect.min.y + state.shown;
    ui.advance_cursor_after_rect(rect);
    ui.ctx().data_mut(|d| d.insert_temp(id, state));
    result
}

fn nav_rank(page: Page) -> i8 {
    match page {
        Page::Flow(Tool::Render) => 0,
        Page::Server => 1,
        Page::Viewer => 3,
        Page::Profiler => 4,
        Page::Jobs => 5,
        Page::Settings => 6,
        _ => 2,
    }
}
fn smooth(t: f32) -> f32 {
    1. - (1. - t).powi(3)
}
fn ease(t: f32) -> f32 {
    // Symmetric onset and landing, with no velocity kink at either end.
    let t = t.clamp(0., 1.);
    let head = |x: f32| x * x * x * (x * (x * 6. - 15.) + 10.);
    // Evaluate the short half of the curve on either side; the quintic's
    // original single expression can overshoot 1 by an f32 ULP near landing.
    if t <= 0.5 { head(t) } else { 1. - head(1. - t) }
}
fn duration(flight: Flight) -> f64 {
    if flight.source.is_some() {
        CARD_ENTER * f64::from(if flight.returning { flight.phase_at_start } else { 1. - flight.phase_at_start })
    }
    else if flight.settings { SETTINGS_ENTER }
    else { ENTER }
}
fn card_phase(flight: Flight, age: f64) -> f32 {
    let elapsed = (age / CARD_ENTER) as f32;
    (flight.phase_at_start + if flight.returning { -elapsed } else { elapsed }).clamp(0., 1.)
}

fn crossfade(t: f32) -> (f32, f32) {
    // The outgoing page leads, so two sets of text are never simultaneously
    // at reading contrast. Both curves start and settle without a jump.
    (1. - ease(t / 0.68), ease((t - 0.18) / 0.64))
}
fn progress(age: f64, duration: f64) -> f32 {
    (age / duration).clamp(0., 1.) as f32
}

pub(super) fn paint_start(ui: &Ui) -> ShapeIdx {
    ui.ctx().graphics_mut(|g| g.entry(ui.layer_id()).next_idx())
}

type Snapshot = std::sync::Arc<[egui::epaint::ClippedShape]>;

pub(super) fn capture_workspace(ui: &Ui, start: ShapeIdx) -> Snapshot {
    ui.ctx().graphics(|g| g.get(ui.layer_id()).map_or_else(
        || Vec::new().into(),
        |list| list.all_entries().skip(start.0).cloned().collect::<Vec<_>>().into(),
    ))
}

pub(super) fn remember_outgoing(ctx: &Context, shapes: Snapshot) {
    ctx.data_mut(|d| d.insert_temp(key("outgoing-page"), shapes));
}

fn tint(shape: &mut egui::Shape, opacity: f32) {
    if opacity < 1. {
        egui::epaint::shape_transform::adjust_colors(shape, move |color| {
            if *color != Color32::PLACEHOLDER { *color = color.gamma_multiply(opacity); }
        });
    }
}

fn draw_snapshot(p: &egui::Painter, shapes: &Snapshot, bounds: Rect, transform: TSTransform, amount: f32) {
    if amount <= 0. { return; }
    for original in shapes.iter() {
        let clip = transform.mul_rect(original.clip_rect).intersect(bounds).intersect(p.clip_rect());
        if !clip.is_positive() { continue; }
        let mut shape = original.shape.clone();
        shape.transform(transform);
        tint(&mut shape, amount);
        p.with_clip_rect(clip).add(shape);
    }
}

pub(super) fn utility_position(ctx: &Context, page: Page, rect: Rect) {
    ctx.data_mut(|d| d.insert_temp(key("card-position").with(super::tool_page(page)), rect));
}

pub(super) fn card_reachable(ctx: &Context, page: Page, pointer: Option<Pos2>) -> bool {
    let Some(pointer) = pointer else { return true; };
    let (flight, card, bounds) = ctx.data(|d| (
        d.get_temp::<Flight>(key("page")), d.get_temp::<Card>(key("last-card")),
        d.get_temp::<Rect>(key("return-bounds")),
    ));
    if let (Some(flight), Some(card), Some(bounds)) = (flight, card, bounds)
        && flight.returning && page != card.page {
        let source = ctx.data(|d| d.get_temp::<Rect>(key("card-position").with(super::tool_page(card.page)))).unwrap_or(card.rect);
        return !card_bounds(source, bounds, card_phase(flight, now(ctx) - flight.at)).contains(pointer);
    }
    true
}

pub(super) fn utility_source(ctx: &Context, page: Page, rect: Rect) {
    let at = now(ctx);
    ctx.data_mut(|d| d.insert_temp(key("utility-source"), Card { page, at, rect }));
}

pub(super) fn page_changed(ctx: &Context, from: Page, page: Page) {
    let at = now(ctx);
    ctx.data_mut(|d| {
        let clicked = d.get_temp::<Card>(key("utility-source"))
            .filter(|card| from == Page::Studio && card.page == page && (at - card.at).abs() < 0.12);
        let returning = page == Page::Studio && d.get_temp::<Card>(key("last-card")).is_some_and(|card| card.page == from);
        let card = if returning { d.get_temp::<Card>(key("last-card")) } else { clicked };
        let mut phase_at_start = if returning { 1. } else { 0. };
        if let (Some(card), Some(prior)) = (card, d.get_temp::<Flight>(key("page")))
            && prior.source.is_some() && prior.page == from && prior.returning != returning
            && d.get_temp::<Card>(key("last-card")).is_some_and(|last| last.page == card.page)
        {
            phase_at_start = card_phase(prior, at - prior.at);
        }
        d.remove::<Snapshot>(key("outgoing-page"));
        d.remove::<Card>(key("utility-source"));
        if let Some(card) = card { d.insert_temp(key("last-card"), card); }
        else { d.remove::<Card>(key("last-card")); }
        let direction = (nav_rank(page) - nav_rank(from)).signum() as f32;
        d.insert_temp(key("page"), Flight {
            page, at, direction, source: card.map(|c| c.rect), returning, phase_at_start,
            settings: from == Page::Settings || page == Page::Settings,
        });
    });
}

fn utility_surface(source: Rect, bounds: Rect, t: f32) -> (Rect, f32, f32) {
    let t = t.clamp(0., 1.);
    let grow = ease(t);
    if grow >= 1. { return (bounds, 1., 1.); }
    let start = (source.width() / bounds.width()).clamp(0.18, 0.32);
    let scale = (start + (1. - start) * grow).min(1.);
    let size = bounds.size() * scale;
    // Clamp relative offsets with symmetric limits. Adding and subtracting
    // half the size from absolute edges can reverse the float bounds at
    // fractional DPI, even at a valid scale of exactly 1.
    let room = ((bounds.size() - size) * 0.5).max(Vec2::ZERO);
    let offset = ((source.center() - bounds.center()) * (1. - grow)).clamp(-room, room);
    let surface = Rect::from_center_size(bounds.center() + offset, size);
    (surface, scale, ease((t / 0.80).clamp(0., 1.)))
}

fn paint_motion(flight: Flight, age: f64, bounds: Rect) -> (Vec2, f32, f32) {
    let t = progress(age, duration(flight));
    if let Some(source) = flight.source {
        let (surface, scale, opacity) = utility_surface(source, bounds, card_phase(flight, age));
        (surface.center() - bounds.center(), scale, opacity)
    } else {
        let remaining = 1. - ease(t);
        let travel = if flight.settings { 14. } else { (bounds.width() * 0.035).clamp(15., 34.) };
        let visible = ease((t / 0.84).clamp(0., 1.));
        (vec2(flight.direction * travel * remaining, 0.), 1., 0.28 + 0.72 * visible)
    }
}

fn card_bounds(source: Rect, bounds: Rect, phase: f32) -> Rect {
    let t = ease(phase);
    Rect::from_min_max(source.min.lerp(bounds.min, t), source.max.lerp(bounds.max, t)).intersect(bounds)
}

fn transform(pivot: Pos2, offset: Vec2, scale: f32) -> TSTransform {
    TSTransform { translation: offset + pivot.to_vec2() * (1. - scale), scaling: scale }
}

fn card_face(p: &egui::Painter, rect: Rect, phase: f32) {
    let color = mix(SIDE, BG, ease(phase)).gamma_multiply(ease(phase / 0.18));
    p.rect_filled(rect, (8. * (1. - ease(phase))).round() as u8, color);
}

#[must_use = "Keep the guard alive until the workspace has been painted"]
pub(super) enum Workspace {
    Still,
    Content(Context, LayerId, ShapeIdx, Rect, TSTransform, f32),
    Return(egui::Painter, Rect, Card, f32, Option<Snapshot>),
}

impl Drop for Workspace {
    fn drop(&mut self) {
        match self {
            Self::Still => {}
            Self::Content(ctx, layer, start, bounds, transform, alpha) => ctx.graphics_mut(|g| {
                let list = g.entry(*layer);
                for index in start.0..list.next_idx().0 {
                    list.mutate_shape(ShapeIdx(index), |item| {
                        item.shape.transform(*transform);
                        tint(&mut item.shape, *alpha);
                        item.clip_rect = transform.mul_rect(item.clip_rect).intersect(*bounds);
                    });
                }
            }),
            Self::Return(p, bounds, card, phase, shapes) => {
                let source = p.ctx().data(|d| d.get_temp::<Rect>(key("card-position").with(super::tool_page(card.page)))).unwrap_or(card.rect);
                let face = card_bounds(source, *bounds, *phase);
                card_face(p, face, *phase);
                if let Some(shapes) = shapes {
                    let (surface, scale, opacity) = utility_surface(source, *bounds, *phase);
                    let tx = transform(bounds.center(), surface.center() - bounds.center(), scale);
                    draw_snapshot(p, shapes, face, tx, opacity);
                }
            }
        }
    }
}

pub(super) fn workspace(ui: &mut Ui, bounds: Rect, page: Page) -> Workspace {
    if !bounds.is_finite() || !bounds.is_positive() { return Workspace::Still; }
    let ctx = ui.ctx().clone();
    let Some(flight) = ctx.data(|d| d.get_temp::<Flight>(key("page"))).filter(|f| f.page == page) else {
        return Workspace::Still;
    };
    let age = now(&ctx) - flight.at;
    if instant(&ctx) || age >= duration(flight) {
        ctx.data_mut(|d| {
            d.remove::<Flight>(key("page"));
            d.remove::<Snapshot>(key("outgoing-page"));
        });
        return Workspace::Still;
    }
    let snapshot = ctx.data(|d| d.get_temp::<Snapshot>(key("outgoing-page")));
    let (offset, scale, mut opacity) = paint_motion(flight, age, bounds);
    let t = progress(age, duration(flight));
    let mut clip = bounds;
    if let Some(source) = flight.source {
        let phase = card_phase(flight, age);
        if flight.returning {
            let card = ctx.data(|d| d.get_temp::<Card>(key("last-card")));
            if let Some(card) = card {
                ctx.data_mut(|d| d.insert_temp(key("return-bounds"), bounds));
                ctx.request_repaint_after(FRAME_INTERVAL);
                return Workspace::Return(ui.painter_at(bounds), bounds, card, phase, snapshot);
            }
        }
        if let Some(shapes) = snapshot {
            draw_snapshot(ui.painter(), &shapes, bounds, TSTransform::IDENTITY, 1.);
        }
        clip = card_bounds(source, bounds, phase);
        card_face(ui.painter(), clip, phase);
        // A visibly scaled button has no second, invisible full-size hit target.
        // Fixed chrome and navigation stay responsive throughout the flight.
        if scale < 0.99 { ui.disable(); }
    } else if let Some(shapes) = snapshot.filter(|s| !s.is_empty()) {
        let (outgoing, incoming) = crossfade(t);
        let tx = TSTransform::from_translation(vec2(-flight.direction * 12. * ease(t), 0.));
        draw_snapshot(ui.painter(), &shapes, bounds, tx, outgoing);
        opacity = incoming;
    }
    paint_guard(ui, clip, bounds.center(), offset, scale, opacity)
}

pub(super) fn panel(ui: &mut Ui, bounds: Rect, direction: f32, progress: f32) -> Workspace {
    if progress >= 1. || instant(ui.ctx()) {
        return Workspace::Still;
    }
    let remaining = 1. - ease(progress);
    let mut clip = bounds;
    if direction >= 0. { clip.min.x += 5. * remaining; } else { clip.max.x -= 5. * remaining; }
    ui.set_clip_rect(ui.clip_rect().intersect(clip));
    paint_guard(ui, clip, bounds.center(), Vec2::ZERO, 1., 1. - 0.24 * remaining)
}

fn paint_guard(ui: &mut Ui, bounds: Rect, pivot: Pos2, offset: Vec2, scale: f32, opacity: f32) -> Workspace {
    let ctx = ui.ctx().clone();
    ctx.request_repaint_after(FRAME_INTERVAL);
    let layer = ui.layer_id();
    let start = ctx.graphics_mut(|g| g.entry(layer).next_idx());
    Workspace::Content(ctx, layer, start, bounds, transform(pivot, offset, scale), opacity)
}
fn glint_position(bounds: Rect, direction: f32, t: f32) -> f32 {
    let head = bounds.left() - bounds.width() * 0.28;
    let tail = bounds.right() + bounds.width() * 0.28;
    let t = t.clamp(0., 1.);
    if direction > 0. { egui::lerp(head..=tail, t) }
    else { egui::lerp(head..=tail, 1. - t) }
}

/// Paint the light pass after the workspace has been drawn. It is clipped
/// to the page below the navigation, never to the top tab or the chrome.
pub(super) fn workspace_glint(ui: &Ui, bounds: Rect, page: Page) {
    if instant(ui.ctx()) || !bounds.is_positive() { return; }
    let ctx = ui.ctx();
    let Some(flight) = ctx.data(|d| d.get_temp::<Flight>(key("page"))) else { return; };
    if flight.page != page { return; }
    let direction = if let Some(source) = flight.source {
        let side = if source.center().x < bounds.center().x { 1. } else { -1. };
        if flight.returning { -side } else { side }
    } else { flight.direction };
    if direction == 0. { return; }
    let age = now(ctx) - flight.at;
    if age >= GLINT + 0.035 { return; }
    ctx.request_repaint_after(std::time::Duration::from_millis(16));
    let t = progress(age - 0.035, GLINT);
    let r = bounds;
    let x = glint_position(r, direction, t);
    let alpha = ((std::f32::consts::PI * t).sin() * if flight.source.is_some() { 3. } else { 5. }).round() as u8;
    if alpha == 0 { return; }
    let crest = Color32::from_rgba_premultiplied(alpha.saturating_sub(1), alpha, alpha, alpha);
    let mut mesh = egui::Mesh::default();
    let width = r.width() * 0.22;
    let slant = r.width().min(r.height()) * 0.09;
    for (dx, color) in [(-width, Color32::TRANSPARENT), (0., crest), (width, Color32::TRANSPARENT)] {
        mesh.colored_vertex(pos2(x + dx + slant, r.top()), color);
        mesh.colored_vertex(pos2(x + dx - slant, r.bottom()), color);
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 3, 2);
    mesh.add_triangle(2, 3, 4);
    mesh.add_triangle(3, 5, 4);
    ui.painter().with_clip_rect(r.intersect(ui.clip_rect())).add(mesh);
}

#[derive(Clone, Copy)]
struct Fade {
    from: f32,
    open: bool,
    at: f64,
}

impl Fade {
    fn sample(self, time: f64, duration: f64) -> f32 {
        let goal = if self.open { 1. } else { 0. };
        egui::lerp(self.from..=goal, ease(progress(time - self.at, duration)))
    }
}

pub(crate) fn visibility(ctx: &Context, id: Id, open: bool, duration: f64) -> f32 {
    let time = now(ctx);
    let snap = instant(ctx);
    let goal = if open { 1. } else { 0. };
    let value = ctx.data_mut(|d| {
        let state = d.get_temp_mut_or_insert_with(id, || Fade { from: 0., open: false, at: time });
        if snap {
            *state = Fade { from: goal, open, at: time };
        } else if open != state.open {
            *state = Fade { from: state.sample(time, duration), open, at: time };
        }
        state.sample(time, duration)
    });
    if value != goal { ctx.request_repaint_after(FRAME_INTERVAL); }
    value
}

#[derive(Clone)]
struct MenuPaint {
    bounds: Rect,
    below: bool,
    shapes: Snapshot,
}

fn menu_clip(bounds: Rect, below: bool, amount: f32) -> Rect {
    let mut clip = bounds;
    if below { clip.max.y = egui::lerp(bounds.top()..=bounds.bottom(), amount); }
    else { clip.min.y = egui::lerp(bounds.bottom()..=bounds.top(), amount); }
    clip
}

/// Native ComboBox owns selection, scrolling, focus and dismissal. Rows are
/// registered inside the same clip used to paint them. A dismissed menu
/// leaves a short, non-interactive paint snapshot.
pub(crate) fn combo<R>(ui: &mut Ui, widget: egui::ComboBox, body: impl FnOnce(&mut Ui) -> R) -> egui::Response {
    let trigger = ui.next_widget_position();
    let result = widget.show_ui(ui, |menu| {
        let id = menu.layer_id().id;
        let amount = visibility(menu.ctx(), id.with("reveal"), true, 0.14);
        if let Some(bounds) = menu.memory(|m| m.area_rect(id)) {
            let clip = menu_clip(bounds, bounds.center().y >= trigger.y, amount);
            menu.set_clip_rect(menu.clip_rect().intersect(clip));
        }
        body(menu)
    });
    let response = result.response;
    let ctx = ui.ctx();
    let id = response.id.with("popup");
    let layer = LayerId::new(egui::Order::Foreground, id);
    let cache = id.with("menu-paint");
    let open = egui::ComboBox::is_open(ctx, response.id);
    let amount = visibility(ctx, id.with("reveal"), open, 0.14);
    if result.inner.is_some() && let Some(bounds) = ctx.memory(|m| m.area_rect(id)) {
        let below = bounds.center().y >= response.rect.center().y;
        let clip = menu_clip(bounds, below, amount);
        let shapes: Snapshot = ctx.graphics_mut(|g| {
            let list = g.entry(layer);
            let shapes = list.all_entries().cloned().collect::<Vec<_>>().into();
            for index in 0..list.next_idx().0 {
                list.mutate_shape(ShapeIdx(index), |item| {
                    item.clip_rect = item.clip_rect.intersect(clip);
                    tint(&mut item.shape, 0.55 + 0.45 * amount);
                });
            }
            shapes
        });
        ctx.data_mut(|d| d.insert_temp(cache, MenuPaint { bounds, below, shapes }));
    } else if !open && amount > 0. && !ctx.memory(|m| m.any_popup_open())
        && let Some(menu) = ctx.data(|d| d.get_temp::<MenuPaint>(cache))
    {
        let clip = menu_clip(menu.bounds, menu.below, amount);
        draw_snapshot(&ctx.layer_painter(layer), &menu.shapes, clip, TSTransform::IDENTITY, amount);
    }
    if !open && amount <= 0. { ctx.data_mut(|d| d.remove::<MenuPaint>(cache)); }
    response
}

pub(super) fn viewer_detached_surface(ui: &mut Ui, bounds: Rect) -> Workspace {
    let ctx = ui.ctx().clone();
    let time = now(&ctx);
    let at = ctx.data_mut(|d| *d.get_temp_mut_or_insert_with(key("viewer-appear"), || time));
    let t = progress(time - at, 0.30);
    if t >= 1. || instant(&ctx) {
        return Workspace::Still;
    }
    let remaining = 1. - smooth(t);
    // Reveal the new viewport’s content from its own top-right corner.
    // The real OS window and the interactive canvas keep their final geometry.
    let clip = Rect::from_min_max(
        bounds.min + vec2(bounds.width() * 0.035 * remaining, 0.),
        bounds.max - vec2(0., bounds.height() * 0.035 * remaining),
    );
    ui.set_clip_rect(ui.clip_rect().intersect(clip));
    paint_guard(ui, clip, bounds.right_top(), Vec2::ZERO, 1., 1. - 0.34 * remaining)
}

pub(super) fn viewer_docked(ctx: &Context) {
    ctx.data_mut(|d| d.remove::<f64>(key("viewer-appear")));
}
pub(super) fn check_points(center: Pos2, amount: f32) -> [Pos2; 3] {
    let a = center + vec2(-4., 0.);
    let b = center + vec2(-1.3, 2.7);
    let c = center + vec2(4.2, -3.);
    [a, a.lerp(b, (amount * 2.9).clamp(0., 1.)), b.lerp(c, ((amount - 0.345) / 0.655).clamp(0., 1.))]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_transitions_run_in_both_directions_and_settle_exactly() {
        let bounds = Rect::from_min_size(Pos2::ZERO, vec2(1000., 650.));
        for direction in [-1., 1.] {
            let f = Flight { page: Page::Viewer, at: 0., direction, source: None, settings: false, returning: false, phase_at_start: 0. };
            let (start, _, _) = paint_motion(f, 0., bounds);
            let (mid, _, opacity) = paint_motion(f, 0.09, bounds);
            assert_eq!(start.x, direction * 34.);
            assert!(mid.x.abs() < start.x.abs() && mid.x.signum() == direction);
            assert!(opacity > 0.28 && opacity < 1.);
            assert_eq!(paint_motion(f, ENTER, bounds), (Vec2::ZERO, 1., 1.));
        }
        assert!(nav_rank(Page::Viewer) > nav_rank(Page::Studio));
        assert_eq!(nav_rank(Page::GiMaps), nav_rank(Page::Studio));
    }

    #[test]
    fn utility_open_projects_from_source_not_center() {
        let bounds = Rect::from_min_size(Pos2::ZERO, vec2(1000., 650.));
        let source = Rect::from_min_size(pos2(720., 470.), vec2(200., 35.));
        let flight = Flight { page: Page::GiMaps, at: 0., direction: 0., source: Some(source), settings: false, returning: false, phase_at_start: 0. };
        let (initial, scale, _) = paint_motion(flight, 0., bounds);
        let (midway, _, _) = paint_motion(flight, 0.11, bounds);
        assert!(initial.x > midway.x && midway.x > 0. && initial.y > midway.y && midway.y > 0.);
        assert!((0.18..=0.32).contains(&scale));
        let (start, _, _) = utility_surface(source, bounds, 0.);
        assert_eq!(start.center(), source.center());
        assert_eq!(utility_surface(source, bounds, 1.).0, bounds);
        for index in 0..=40 {
            let (surface, scale, _) = utility_surface(source, bounds, index as f32 / 40.);
            assert!(bounds.expand(0.001).contains_rect(surface));
            assert!((surface.size() - bounds.size() * scale).length() < 0.001);
        }
        assert_eq!(paint_motion(flight, CARD_ENTER, bounds), (Vec2::ZERO, 1., 1.));
    }

    #[test]
    fn workspace_moves_only_paint_and_finishes_without_layout_drift() {
        let ctx = Context::default();
        let test_rect = Rect::from_min_size(pos2(48., 60.), vec2(120., 32.));
        let workspace_bounds = Rect::from_min_size(Pos2::ZERO, vec2(450., 300.));
        let screen = Some(workspace_bounds);
        for (index, time) in [1., 1.12, 1.45].into_iter().enumerate() {
            let output = ctx.run(egui::RawInput { time: Some(time), screen_rect: screen, ..Default::default() }, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    if index == 0 {
                        page_changed(ctx, Page::Studio, Page::Viewer);
                    }
                    let layer = ui.layer_id();
                    let before = ctx.graphics_mut(|g| g.entry(layer).next_idx());
                    ui.painter().rect_filled(test_rect.translate(vec2(0., 100.)), 0, Color32::WHITE);
                    let guard = workspace(ui, workspace_bounds, Page::Viewer);
                    let target = ui.interact(test_rect, Id::new("motion-test-hit"), egui::Sense::click());
                    assert_eq!(target.rect, test_rect);
                    ui.painter().rect_filled(test_rect, 0, Color32::WHITE);
                    drop(guard);
                    ctx.graphics_mut(|g| {
                        let list = g.entry(layer);
                        let (mut prior, mut drawn) = (Rect::NOTHING, Rect::NOTHING);
                        list.mutate_shape(before, |s| prior = s.shape.visual_bounding_rect());
                        list.mutate_shape(ShapeIdx(list.next_idx().0 - 1), |s| {
                            drawn = s.shape.visual_bounding_rect();
                            assert!(workspace_bounds.contains_rect(s.clip_rect));
                        });
                        assert!((prior.left() - test_rect.left()).abs() < 0.01);
                        if index == 0 {
                            assert!((drawn.left() - test_rect.left() - 15.75).abs() < 0.01);
                        } else if index == 1 {
                            assert!(drawn.left() > test_rect.left() && drawn.left() < test_rect.left() + 15.75);
                        } else {
                            assert!((drawn.left() - test_rect.left()).abs() < 0.01);
                        }
                    });
                });
            });
            assert!(!output.shapes.is_empty());
        }
    }
    #[test]
    fn utility_animation_lands_safely_at_fractional_dpi_and_frame_times() {
        for (x, y, width, height) in [
            (30., 113., 1040., 605.),
            (30.3, 111.6, 1035.4, 579.6),
            (20.4, 113.7, 619.2, 334.8),
            (30.75, 112.25, 1887.6, 953.2),
        ] {
            let bounds = Rect::from_min_size(pos2(x, y), vec2(width, height));
            for source in [
                Rect::from_min_size(bounds.min + vec2(12., 66.), vec2(310., 49.)),
                Rect::from_min_size(bounds.right_bottom() - vec2(225., 63.), vec2(210., 49.)),
            ] {
                // Native repaint times don't land on the even time steps used
                // by the preview video. Sample densely across the last 1%.
                for step in 0..=10_000 {
                    let time = 0.99 + step as f32 * 0.000_001;
                    let (surface, scale, _) = utility_surface(source, bounds, time);
                    assert!(bounds.expand(0.002).contains_rect(surface), "{time}: {surface:?}");
                    assert!((0.18..=1.).contains(&scale));
                }
            }
        }
    }

    #[test]
    fn transition_never_puts_two_pages_at_reading_contrast() {
        assert_eq!(crossfade(0.), (1., 0.));
        assert_eq!(crossfade(1.), (0., 1.));
        for i in 0..=100 {
            let (out, incoming) = crossfade(i as f32 / 100.);
            assert!(out.min(incoming) < 0.34);
        }
    }

    #[test]
    fn glint_passes_beyond_both_edges_in_either_direction() {
        let rect = Rect::from_min_size(pos2(24., 110.), vec2(900., 565.));
        assert!(glint_position(rect, 1., 0.) < rect.left());
        assert!(glint_position(rect, 1., 1.) > rect.right());
        assert!(glint_position(rect, -1., 0.) > rect.right());
        assert!(glint_position(rect, -1., 1.) < rect.left());
        assert_eq!(glint_position(rect, 1., 0.5), rect.center().x);
    }

    #[test]
    fn checkbox_trace_has_both_stroke_segments() {
        let [a, b, c] = check_points(Pos2::ZERO, 1.);
        let [start, end, _] = check_points(Pos2::ZERO, 0.15);
        assert_eq!(a, start);
        assert!(end.x > a.x && end.x < b.x && c.x > b.x);
    }
}

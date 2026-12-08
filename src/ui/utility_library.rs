use super::*;

#[path = "utility_library/symbols.rs"]
mod symbols;
use symbols::Symbol;

pub(super) fn library_icon(p: &Painter, rect: Rect, color: Color32) {
    symbols::draw(p, rect, Symbol::Library, color);
}

const ICON_X: f32 = 28.;
const TEXT_X: f32 = 51.;

#[derive(Clone, Copy)]
struct Entry {
    page: Page,
    name: &'static str,
    detail: &'static str,
    key: &'static str,
}

const IMAGES: [Entry; 2] = [
    Entry { page: Page::Flow(Tool::Denoise), name: "Denoise", detail: "Remove render noise", key: "denoise" },
    Entry { page: Page::Flow(Tool::Vrimg), name: "VRIMG to OpenEXR", detail: "Convert a V-Ray image", key: "vrimg" },
];
const TEXTURES: [Entry; 2] = [
    Entry { page: Page::Flow(Tool::Tiled), name: "Tiled OpenEXR", detail: "Build tiled textures", key: "tiled" },
    Entry { page: Page::Flow(Tool::Deep), name: "Deep EXR", detail: "Convert .vrst for compositing", key: "deep" },
];
const SCENE: [Entry; 2] = [
    Entry { page: Page::Flow(Tool::Mesh), name: "Mesh proxy", detail: "Build a .vrmesh proxy", key: "mesh" },
    Entry { page: Page::GiMaps, name: "GI Maps", detail: "Inspect and merge irradiance maps", key: "gi" },
];
const OPTICS: [Entry; 2] = [
    Entry { page: Page::LensMaps, name: "Lens maps", detail: "Create a distortion map", key: "lens" },
    Entry { page: Page::GlareKernel, name: "Glare filter", detail: "Create an HDR diffraction filter", key: "glare" },
];

struct Group {
    name: &'static str,
    symbol: Symbol,
    entries: &'static [Entry; 2],
}

const GROUPS: [Group; 4] = [
    Group { name: "Imaging", symbol: Symbol::Imaging, entries: &IMAGES },
    Group { name: "Scene", symbol: Symbol::Scene, entries: &SCENE },
    Group { name: "Textures & depth", symbol: Symbol::Textures, entries: &TEXTURES },
    Group { name: "Optics", symbol: Symbol::Optics, entries: &OPTICS },
];

const TITLE_HEIGHT: f32 = 44.;
const GROUP_TITLE_HEIGHT: f32 = 23.;
const ENTRY_GAP: f32 = 4.;

#[derive(Clone, Copy)]
struct Metrics {
    compact: bool,
    scale: f32,
}

impl Metrics {
    fn px(self, value: f32) -> f32 {
        (value * self.scale).round()
    }

    fn entry_height(self) -> f32 {
        self.px(if self.compact { 43. } else { 51. })
    }
}

pub(super) fn show(ui: &mut Ui) -> Option<Page> {
    let viewport = ui.clip_rect();
    let origin = ui.cursor().min;
    let available_width = (viewport.right() - origin.x).min(ui.available_width());
    // Grow only when there is room on both axes; a short wide window
    // still needs the same density as a compact one.
    let width_room = ((available_width - 1040.) / 280.).clamp(0., 1.);
    let height_room = ((viewport.height() - 475.) / 185.).clamp(0., 1.);
    let compact = viewport.height() < 410.;
    let m = Metrics { compact, scale: 1. + 0.24 * width_room.min(height_room) };
    let width = available_width.clamp(1., m.px(1016.));
    let two_columns = width >= 570.;
    let rows = if two_columns { GROUPS.len() / 2 } else { GROUPS.len() };
    let title_gap = m.px(if compact { 10. } else { 16. });
    let section_gap = m.px(if compact { 12. } else { 20. });
    let spacing = ui.spacing().item_spacing.y;
    let group_height = m.px(GROUP_TITLE_HEIGHT) + 2. * (m.entry_height() + m.px(ENTRY_GAP));
    let content_height = m.px(TITLE_HEIGHT) + spacing + title_gap + rows as f32 * group_height
        + (rows - 1) as f32 * (section_gap + spacing);

    let left = origin.x + ((available_width - width) * 0.5).max(0.);
    let rect = Rect::from_min_size(pos2(left, origin.y + m.px(5.)), vec2(width, content_height));
    ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
        ui.set_width(width);
        let mut selected = None;
        heading(ui, "Utilities", Symbol::Library, 29., TITLE_HEIGHT, INK, m);
        ui.add_space(title_gap);
        if two_columns {
            ui.spacing_mut().item_spacing.x = m.px(if width < 720. { 14. } else { 24. });
            for (i, pair) in GROUPS.chunks_exact(2).enumerate() {
                if i != 0 {
                    ui.add_space(section_gap);
                }
                ui.columns(2, |cols| {
                    group(&mut cols[0], &pair[0], &mut selected, m);
                    group(&mut cols[1], &pair[1], &mut selected, m);
                });
            }
        } else {
            for (i, section) in GROUPS.iter().enumerate() {
                if i != 0 {
                    ui.add_space(section_gap);
                }
                group(ui, section, &mut selected, m);
            }
        }
        selected
    }).inner
}

fn heading(ui: &mut Ui, caption: &str, symbol: Symbol, size: f32, height: f32, color: Color32, m: Metrics) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), m.px(height)), Sense::hover());
    let p = ui.painter().with_clip_rect(ui.clip_rect().intersect(r));
    let icon_size = if matches!(symbol, Symbol::Library) { 25. } else { 16. };
    symbols::draw(&p, icon_rect(r, m.px(ICON_X), m.px(icon_size)), symbol, color);
    p.text(pos2(r.left() + m.px(TEXT_X), r.center().y), Align2::LEFT_CENTER, caption,
        FontId::proportional(m.px(size)), color);
}

fn icon_rect(r: Rect, offset: f32, size: f32) -> Rect {
    Rect::from_center_size(pos2(r.left() + offset, r.center().y), Vec2::splat(size))
}

fn group(ui: &mut Ui, group: &Group, selected: &mut Option<Page>, m: Metrics) {
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = m.px(ENTRY_GAP);
        heading(ui, group.name, group.symbol, 13., GROUP_TITLE_HEIGHT, SUB, m);
        for &entry in group.entries {
            let response = entry_row(ui, entry, m);
            super::motion::utility_position(ui.ctx(), entry.page, response.rect);
            if response.clicked() && super::motion::card_reachable(ui.ctx(), entry.page, response.interact_pointer_pos()) {
                super::motion::utility_source(ui.ctx(), entry.page, response.rect);
                *selected = Some(entry.page);
            }
        }
    });
}

fn entry_row(ui: &mut Ui, e: Entry, m: Metrics) -> Response {
    // A labelled egui Button keeps keyboard focus and activation semantics.
    // Its custom face keeps the icon, title and navigation affordance aligned.
    let r = ui.add_sized(
        [ui.available_width(), m.entry_height()],
        Button::new(RichText::new(e.name).color(Color32::TRANSPARENT)).frame(false),
    );
    let bounds = r.rect;
    let amount = super::motion::blend(ui.ctx(), r.id.with("utility-hover"), r.hovered() || r.has_focus(), 0.13);
    let painter = ui.painter().clone();
    painter.rect_filled(bounds, m.px(8.) as u8, mix(SIDE, CARD, amount));
    if r.has_focus() {
        painter.rect_stroke(bounds.shrink(1.), m.px(7.) as u8, Stroke::new(1., ACCENT), StrokeKind::Inside);
    }
    utility_icon(&painter, e.key, icon_rect(bounds, m.px(ICON_X), m.px(26.)));
    let text_clip = Rect::from_min_max(bounds.left_top() + vec2(m.px(TEXT_X), 0.), bounds.right_bottom() - vec2(m.px(31.), 0.));
    if text_clip.width() > 0. {
        let cp = painter.with_clip_rect(text_clip.intersect(ui.clip_rect()));
        let draw = |text: &str, size, color, y| {
            let mut job = egui::text::LayoutJob::simple(text.to_owned(), FontId::proportional(m.px(size)), color, text_clip.width());
            job.wrap.max_rows = 1;
            job.wrap.break_anywhere = true;
            cp.galley(pos2(text_clip.left(), bounds.top() + m.px(y)), cp.layout_job(job), color);
        };
        draw(e.name, 14., INK, if m.compact { 4. } else { 7. });
        draw(e.detail, 11., SUB, if m.compact { 22. } else { 26. });
    }
    symbols::draw(
        &painter,
        icon_rect(bounds, bounds.width() - m.px(17.), m.px(14.)),
        Symbol::Open,
        mix(QUIET, INK, amount),
    );
    r.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(e.detail)
}

// Soft-color utility glyphs. The eight silhouettes encode the action, so
// recognition does not depend on color; the tint helps scanning the list.
pub(super) fn utility_icon(p: &Painter, key: &str, r: Rect) {
    let main = match key {
        "denoise" => Color32::from_rgb(89, 229, 181),
        "vrimg" => Color32::from_rgb(117, 168, 255),
        "tiled" => Color32::from_rgb(74, 221, 245),
        "deep" => Color32::from_rgb(183, 135, 255),
        "mesh" => Color32::from_rgb(101, 194, 255),
        "gi" => Color32::from_rgb(255, 203, 102),
        "lens" => Color32::from_rgb(247, 143, 218),
        "glare" => Color32::from_rgb(255, 155, 103),
        _ => return,
    };
    let secondary = mix(main, INK, 0.27);
    let fill = mix(BG, main, 0.32);
    let s = r.width() / 28.;
    let width = 1.57;
    let origin = r.center() - vec2(14., 14.) * s;
    let point = |(x, y): (f32, f32)| origin + vec2(x, y) * s;
    let line = |vertices: &[(f32,f32)], col| {
        p.add(Shape::line(vertices.iter().copied().map(point).collect::<Vec<_>>(), Stroke::new(width * s, col)));
    };
    let polygon = |vertices: &[(f32, f32)], col| {
        p.add(Shape::convex_polygon(
            vertices.iter().copied().map(point).collect::<Vec<_>>(),
            col,
            Stroke::new(width * s, main),
        ));
    };
    let box_at = |x, y, w, h, color| polygon(&[(x,y),(x+w,y),(x+w,y+h),(x,y+h)], color);
    let node = |x, y, rad, c| {p.circle_filled(point((x,y)),rad*s,c);};
    match key {
        "denoise" => {
            box_at(3.,5.,22.,18.,fill);
            line(&[(14.,5.),(14.,23.)], secondary);
            for (x,y) in [(6.8,8.9),(10.6,11.4),(7.,14.4),(11.2,17.1),(6.6,19.7)] {node(x,y,0.85,main);}
            line(&[(16.5,18.),(19.8,13.),(23.,17.2)],main);
            node(21.7,9.4,0.95,secondary);
        }
        "vrimg" => {
            polygon(&[(3.,3.),(13.,3.),(17.,7.),(17.,24.),(3.,24.)],fill);
            line(&[(13.,3.),(13.,7.),(17.,7.)],secondary);
            line(&[(9.,16.),(25.,16.)],main);
            line(&[(21.,12.),(25.,16.),(21.,20.)],main);
        }
        "tiled" => {
            for y in [4.,15.] {for x in [4.,15.] {
                box_at(x,y,8.,8.,if x == y {mix(fill,secondary,0.52)} else {fill});
            }}
        }
        "deep" => {
            let layer = |y| [(3.,y),(14.,y-5.),(25.,y),(14.,y+5.)];
            for y in [20.,14.,8.] {polygon(&layer(y),fill);}
            line(&[(14.,8.),(19.,8.)], secondary);
        }
        "mesh" => {
            polygon(&[(14.,2.5),(24.,8.),(24.,20.),(14.,25.5),(4.,20.),(4.,8.)],fill);
            line(&[(4.,8.),(14.,13.5),(24.,8.)],main);
            line(&[(14.,13.5),(14.,25.5)],main);
            line(&[(14.,2.5),(14.,13.5),(4.,20.)],secondary);
            line(&[(14.,13.5),(24.,20.)],secondary);
        }
        "gi" => {
            line(&[(4.,10.),(4.,23.),(24.,23.)],main);
            line(&[(7.,6.),(14.,17.),(23.,8.)], main);
            line(&[(18.,8.),(23.,8.),(23.,13.)],main);
            line(&[(13.,20.),(21.,17.)],secondary);
            node(7.,6.,1.55,secondary);
        }
        "lens" => {
            let ring: Vec<_> = (0..28).map(|i| {
                let a = i as f32 * std::f32::consts::TAU / 28.;
                (14. + 10.5*a.cos(),14. + 10.5*a.sin())
            }).collect();
            polygon(&ring,fill);
            for b in [-4.,4.] {
                line(&[(14.+b,6.),(14.+b*0.67,11.),(14.+b*0.67,17.),(14.+b,22.)], secondary);
                line(&[(6.,14.+b),(11.,14.+b*0.67),(17.,14.+b*0.67),(22.,14.+b)], secondary);
            }
        }
        "glare" => {
            let rays = [(14.,3.),(16.6,11.4),(25.,14.),(16.6,16.6),(14.,25.),(11.4,16.6),(3.,14.),(11.4,11.4),(14.,3.)];
            for i in 0..8 {
                p.add(Shape::convex_polygon([point((14.,14.)),point(rays[i]),point(rays[i+1])].to_vec(),fill,Stroke::NONE));
            }
            line(&rays,main);
            for (a,b) in [(1.,1.),(1.,-1.),(-1.,1.),(-1.,-1.)] {line(&[(14.+6.3*a,14.+6.3*b),(14.+8.7*a,14.+8.7*b)],secondary);}
        }
        _ => {}
    }
}

#[cfg(test)]
#[path = "utility_library/capture.rs"]
mod capture;

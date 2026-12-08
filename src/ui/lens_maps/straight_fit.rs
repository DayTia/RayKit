//! Bounded photo loading, manual guide picking, and explicit application of a K1 fit.
use super::*;
use crate::core::lens_fit::{self, Fit};
use std::io::{Cursor, Read};

const MIN_GUIDES: usize = 3;
const MAX_GUIDES: usize = 12;
const MAX_POINTS: usize = 24;
const MAX_FILE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_SOURCE_PIXELS: u64 = 32_000_000;
const MAX_EDGE: u32 = 8192;

#[derive(Default)]
pub(super) struct StraightFit {
    reference: Option<Reference>,
    pending: Option<Loading>,
    draft: Vec<[f64; 2]>,
    guides: Vec<Vec<[f64; 2]>>,
    fitted: Option<Fit>,
    notice: Option<String>,
    confirm: bool,
    requested: bool,
}

struct Reference {
    name: String,
    size: [u32; 2],
    texture: TextureHandle,
}

struct Decoded {
    name: String,
    size: [u32; 2],
    image: ColorImage,
}

struct Loading {
    ctx: Context,
    result: mpsc::Receiver<Result<Decoded, String>>,
}

impl StraightFit {
    #[cfg(test)]
    pub(super) fn capture_has_reference(&self) -> bool { self.reference.is_some() }

    pub(super) fn take_pick_request(&mut self) -> bool {
        std::mem::take(&mut self.requested)
    }

    pub(super) fn set_reference(&mut self, ctx: &Context, path: PathBuf) {
        if self.pending.is_some() {
            return;
        }
        let (sender, result) = mpsc::sync_channel(1);
        let repaint = ctx.clone();
        self.notice = None;
        match thread::Builder::new()
            .name("raykit-lens-reference".into())
            .spawn(move || {
                let decoded = decode_reference(&path);
                let _ = sender.send(decoded);
                repaint.request_repaint();
            }) {
            Ok(_) => {
                self.pending = Some(Loading {
                    ctx: ctx.clone(),
                    result,
                })
            }
            Err(_) => self.notice = Some("Could not start loading the reference image.".into()),
        }
    }

    pub(super) fn tick(&mut self) {
        let Some(load) = &self.pending else { return };
        let decoded = match load.result.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Disconnected) => Err("Reference image loading stopped.".into()),
            Err(mpsc::TryRecvError::Empty) => return,
        };
        if let Ok(decoded) = decoded {
            let texture =
                load.ctx
                    .load_texture("lens-fit-reference", decoded.image, TextureOptions::LINEAR);
            self.reference = Some(Reference {
                name: decoded.name,
                size: decoded.size,
                texture,
            });
            self.clear_guides();
        } else {
            self.notice = decoded.err();
        }
        self.pending = None;
    }

    fn invalidate_fit(&mut self) {
        self.fitted = None;
        self.confirm = false;
        self.notice = None;
    }

    fn clear_guides(&mut self) {
        self.draft.clear();
        self.guides.clear();
        self.invalidate_fit();
    }

    fn undo(&mut self) {
        if self.draft.pop().is_none() {
            if let Some(last) = self.guides.pop() {
                self.draft = last;
            }
        }
        self.invalidate_fit();
    }

    fn mark(&mut self, point: [f64; 2], rect: Rect) {
        if self.guides.len() >= MAX_GUIDES || self.draft.len() >= MAX_POINTS {
            self.notice = Some("This guide is full. Add it or undo a point to continue.".into());
            return;
        }
        let pos = screen_point(rect, point);
        if self
            .draft
            .iter()
            .any(|&old| screen_point(rect, old).distance(pos) < 4.)
        {
            self.notice = Some("Place points farther apart along the same edge.".into());
            return;
        }
        self.invalidate_fit();
        self.draft.push(point);
    }

    fn commit(&mut self) {
        if self.draft.len() >= 3 && self.guides.len() < MAX_GUIDES {
            self.guides.push(std::mem::take(&mut self.draft));
            self.invalidate_fit();
        }
    }

    fn estimate(&mut self) {
        let Some([width, height]) = self.reference.as_ref().map(|reference| reference.size) else {
            return;
        };
        self.invalidate_fit();
        match lens_fit::fit(width, height, &self.guides) {
            Ok(fit) => self.fitted = Some(fit),
            Err(message) => self.notice = Some(message),
        }
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        short: bool,
        locked: bool,
        map: Recipe,
    ) -> Option<f32> {
        let width = ui.available_width();
        if width >= 555. {
            let gap = 16.;
            let panel_width = (width * if short { 0.47 } else { 0.36 }).clamp(280., 425.);
            let photo_width = width - panel_width - gap;
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                ui.allocate_ui_with_layout(
                    vec2(photo_width, 0.),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.set_width(photo_width);
                        self.photo(ui, short, locked);
                    },
                );
                ui.allocate_ui_with_layout(
                    vec2(panel_width, 0.),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.set_width(panel_width);
                        self.guide_panel(ui, short, locked);
                    },
                );
            });
        } else {
            self.photo(ui, true, locked);
            ui.add_space(6.);
            self.guide_panel(ui, true, locked);
        }
        self.apply_dialog(ui.ctx(), map)
    }

    fn photo(&mut self, ui: &mut Ui, short: bool, locked: bool) {
        frame(SIDE, if short { 9 } else { 14 }).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            frame(INSET, 6).corner_radius(8).show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    with_glyph(ui, Glyph::Inspect, "Reference photo", 14., INK);
                    ui.add_space(7.);
                    if export_controls::secondary_action(ui, "Choose photo", Glyph::Folder, 133.,
                        !locked && self.pending.is_none())
                        .on_hover_text("Choose a local PNG or JPEG. The photo is never modified.").clicked()
                    { self.requested = true; }
                });
            });
            let height = if short {
                (ui.ctx().screen_rect().height() - 296.).clamp(165., 270.)
            } else {
                (ui.ctx().screen_rect().height() - 328.).clamp(255., 490.)
            };
            let (canvas, response) =
                ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
            let painter = ui
                .painter()
                .with_clip_rect(canvas.intersect(ui.clip_rect()));
            painter.rect_filled(canvas, 8, Color32::from_rgb(14, 19, 26));
            let mut new_mark = None;
            match &self.reference {
                Some(reference) => {
                    let bounds = fit_rect(canvas.shrink(5.), reference.size);
                    painter.image(
                        reference.texture.id(),
                        bounds,
                        Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                        Color32::WHITE,
                    );
                    let overlay = painter.with_clip_rect(bounds.intersect(painter.clip_rect()));
                    for (i, guide) in self.guides.iter().enumerate() {
                        guide_points(&overlay, bounds, guide, guide_color(i), Some(i + 1));
                    }
                    guide_points(
                        &overlay,
                        bounds,
                        &self.draft,
                        guide_color(self.guides.len()),
                        None,
                    );
                    if self.pending.is_none()
                        && !locked
                        && let Some(point) = response.hover_pos().filter(|p| bounds.contains(*p))
                    {
                        ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
                        if response.clicked_by(PointerButton::Primary) {
                            new_mark = inside_uv(bounds, point);
                        }
                    }
                }
                None => {
                    let tile =
                        Rect::from_center_size(canvas.center() - vec2(0., 17.), vec2(35., 35.));
                    art::glyph(ui, Glyph::Source, tile, QUIET);
                    painter.text(
                        canvas.center() + vec2(0., 16.),
                        Align2::CENTER_CENTER,
                        if self.pending.is_some() {
                            "Opening reference…"
                        } else {
                            "Choose a PNG or JPEG"
                        },
                        FontId::proportional(13.),
                        SUB,
                    );
                }
            }
            if let Some(point) = new_mark {
                self.mark(
                    point,
                    fit_rect(canvas.shrink(5.), self.reference.as_ref().unwrap().size),
                );
            }
            ui.horizontal(|ui| {
                if self.pending.is_some() {
                    ui.spinner();
                    label(ui, "Opening reference…", 11.5, SUB);
                } else if let Some(reference) = &self.reference {
                    ui.add(
                        Label::new(RichText::new(&reference.name).size(11.5).color(SUB)).truncate(),
                    )
                    .on_hover_text(format!(
                        "{} · {} × {} px",
                        reference.name, reference.size[0], reference.size[1]
                    ));
                } else {
                    label(ui, "The reference stays local.", 11.5, SUB);
                }
            });
        });
    }

    fn guide_panel(&mut self, ui: &mut Ui, short: bool, locked: bool) {
        frame(SIDE, if short { 9 } else { 14 }).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            if short { ui.spacing_mut().item_spacing.y = 4.; }
            ui.spacing_mut().button_padding.x = if short { 8. } else { 12. };
            with_glyph(ui, Glyph::Tune, "Mark straight edges", 16., INK);
            ui.add(Label::new(RichText::new(
                "Use 3 edges that are straight in real life; mark 3+ points per edge. Mix horizontal and vertical edges near the outside.",
            ).size(11.5).color(SUB)).wrap());
            let editable = self.reference.is_some() && self.pending.is_none() && !locked;
            let ready = editable && self.guides.len() >= MIN_GUIDES && self.draft.is_empty();
            ui.horizontal_wrapped(|ui| {
                let color = guide_color(self.guides.len());
                let count = if self.guides.len() == MAX_GUIDES {
                    "Guide limit reached".to_owned()
                } else {
                    format!("Guide {} · {} pts", self.guides.len() + 1, self.draft.len())
                };
                label(ui, &count, 12., color);
                label(ui, &format!("{} added", self.guides.len()), 11.5, SUB);
            });
            let has_marks = editable && (!self.draft.is_empty() || !self.guides.is_empty());
            if export_controls::secondary_action(ui, "Add guide", Glyph::Check, 125.,
                editable && self.draft.len() >= 3)
                .on_hover_text("Save this edge before marking another one.").clicked()
            { self.commit(); }
            ui.horizontal(|ui| {
                if export_controls::secondary_action(ui, "Undo", Glyph::Collapse, 87., has_marks)
                    .on_hover_text("Undo the last point or reopen the last guide.").clicked()
                { self.undo(); }
                if export_controls::secondary_action(ui, "Clear", Glyph::Trash, 87., has_marks)
                    .on_hover_text("Clear marks only. The photo isn't modified.").clicked()
                { self.clear_guides(); }
            });
            ui.add_space(6.);
            let actions = |ui: &mut Ui| {
                if export_controls::export_action(ui, "Estimate K1", ready).clicked() { self.estimate(); }
                if export_controls::secondary_action(ui, "Apply to map", Glyph::Check, 136.,
                    editable && self.fitted.is_some()).clicked() { self.confirm = true; }
            };
            if ui.available_width() >= 336. { ui.horizontal(actions); } else { ui.vertical(actions); }
            if let Some(fit) = &self.fitted {
                frame(INSET, 7).show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    label(ui, &format!("K1 {:+.3}", fit.k1), 14., ACCENT);
                    label(ui, &format!("Guide error: {:.2} px to {:.2} px", fit.before_px, fit.after_px), 11.5, SUB);
                });
            } else if let Some(message) = &self.notice {
                ui.add(Label::new(RichText::new(message).size(11.5).color(WARN)).wrap());
            } else if self.guides.len() >= MIN_GUIDES && !self.draft.is_empty() {
                label(ui, "Add or undo the current guide before estimating.", 11.5, SUB);
            }
        });
    }

    fn apply_dialog(&mut self, ctx: &Context, map: Recipe) -> Option<f32> {
        let fit = self.fitted.filter(|_| self.confirm)?;
        let reference = self.reference.as_ref()?;
        let mut apply = false;
        let mut keep = false;
        let response = Modal::new(Id::new("raykit-apply-lens-fit"))
            .frame(frame(SIDE, 16))
            .show(ctx, |ui| {
            ui.set_width((ctx.screen_rect().width() - 70.).clamp(240., 435.));
            with_glyph(ui, Glyph::Tune, "Apply radial fit?", 20., INK);
            label(ui, &format!("Set the map’s K1 to {:+.3}. K2 and both shifts will reset to zero.", fit.k1), 13., SUB);
            let ref_ratio = reference.size[0] as f32 / reference.size[1] as f32;
            let map_ratio = map.width.max(1) as f32 / map.height.max(1) as f32;
            if (ref_ratio / map_ratio - 1.).abs() > 0.02 {
                let note = format!(
                    "The reference and map have different proportions. The map stays {} × {}. For the same fit, match Width and Height to the reference ratio ({} × {}).",
                    map.width, map.height, reference.size[0], reference.size[1],
                );
                ui.add(Label::new(RichText::new(note).size(12.).color(WARN)).wrap());
            }
            label(ui, "Only the map settings change. No photo or EXR is saved.", 12., SUB);
            let actions = |ui: &mut Ui| {
                keep = export_controls::secondary_action(ui, "Keep current map", Glyph::Collapse, 158., true).clicked();
                apply = export_controls::secondary_action(ui, "Apply K1", Glyph::Check, 114., true).clicked();
            };
            if ui.available_width() >= 285. { ui.horizontal(actions); } else { ui.vertical(actions); }
        });
        if apply || keep || response.should_close() {
            self.confirm = false;
        }
        apply.then_some(fit.k1)
    }
}

fn decode_reference(path: &Path) -> Result<Decoded, String> {
    if !path.extension().is_some_and(|ext| {
        ["png", "jpg", "jpeg"]
            .iter()
            .any(|name| ext.eq_ignore_ascii_case(name))
    }) {
        return Err("Choose a local PNG or JPEG reference image.".into());
    }
    if !path.is_file() {
        return Err("Choose an existing reference image file.".into());
    }
    let mut data = Vec::new();
    fs::File::open(path)
        .and_then(|file| file.take(MAX_FILE_BYTES + 1).read_to_end(&mut data))
        .map_err(|_| "Could not read the reference image.".to_owned())?;
    if data.len() as u64 > MAX_FILE_BYTES {
        return Err("The reference is larger than 32 MB.".into());
    }
    let format = image::guess_format(&data)
        .map_err(|_| "This reference is not a PNG or JPEG.".to_owned())?;
    if !matches!(format, image::ImageFormat::Png | image::ImageFormat::Jpeg) {
        return Err("This reference is not a PNG or JPEG.".into());
    }
    let reader = || image::ImageReader::with_format(Cursor::new(&data), format);
    let (w, h) = reader()
        .into_dimensions()
        .map_err(|_| "Could not read the reference size.".to_owned())?;
    if !(64..=MAX_EDGE).contains(&w)
        || !(64..=MAX_EDGE).contains(&h)
        || u64::from(w) * u64::from(h) > MAX_SOURCE_PIXELS
    {
        return Err(
            "Use a reference with 64–8192 pixels on each side and at most 32 million pixels."
                .into(),
        );
    }
    let mut image_reader = reader();
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_EDGE);
    limits.max_image_height = Some(MAX_EDGE);
    limits.max_alloc = Some(270 * 1024 * 1024);
    image_reader.limits(limits);
    let mut pixels = image_reader
        .decode()
        .map_err(|_| "The reference image could not be decoded.".to_owned())?;
    if w.max(h) > 1800 {
        pixels = pixels.thumbnail(1800, 1800);
    }
    let pixels = pixels.into_rgba8();
    Ok(Decoded {
        name: path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        size: [w, h],
        image: ColorImage::from_rgba_unmultiplied(
            [pixels.width() as usize, pixels.height() as usize],
            pixels.as_raw(),
        ),
    })
}

fn fit_rect(bounds: Rect, [w, h]: [u32; 2]) -> Rect {
    let aspect = w as f32 / h as f32;
    Rect::from_center_size(
        bounds.center(),
        vec2(
            bounds.width().min(bounds.height() * aspect),
            bounds.height().min(bounds.width() / aspect),
        ),
    )
}
fn inside_uv(bounds: Rect, point: Pos2) -> Option<[f64; 2]> {
    if !bounds.contains(point) {
        return None;
    }
    Some([
        f64::from(((point.x - bounds.left()) / bounds.width()).clamp(0., 1.)),
        f64::from(((bounds.bottom() - point.y) / bounds.height()).clamp(0., 1.)),
    ])
}
fn screen_point(bounds: Rect, [u, v]: [f64; 2]) -> Pos2 {
    pos2(
        bounds.left() + bounds.width() * u as f32,
        bounds.bottom() - bounds.height() * v as f32,
    )
}

fn guide_color(index: usize) -> Color32 {
    const COLORS: [Color32; 4] = [
        Color32::from_rgb(112, 222, 255),
        Color32::from_rgb(255, 200, 112),
        Color32::from_rgb(172, 233, 157),
        Color32::from_rgb(239, 171, 254),
    ];
    COLORS[index % COLORS.len()]
}
fn guide_points(
    painter: &Painter,
    bounds: Rect,
    points: &[[f64; 2]],
    color: Color32,
    number: Option<usize>,
) {
    let points = points
        .iter()
        .map(|&uv| screen_point(bounds, uv))
        .collect::<Vec<_>>();
    if points.len() > 1 {
        painter.add(Shape::line(
            points.clone(),
            Stroke::new(3.2_f32, Color32::from_black_alpha(185)),
        ));
        painter.add(Shape::line(points.clone(), Stroke::new(1.4_f32, color)));
    }
    for &point in &points {
        painter.circle(
            point,
            3.2,
            Color32::from_rgb(20, 28, 34),
            Stroke::new(1.35_f32, color),
        );
    }
    if let Some((number, first)) = number.zip(points.first()) {
        let chip = Rect::from_min_size(
            pos2(
                (first.x + 6.).clamp(bounds.left(), (bounds.right() - 20.).max(bounds.left())),
                (first.y - 15.).clamp(bounds.top(), (bounds.bottom() - 15.).max(bounds.top())),
            ),
            vec2(15., 15.),
        );
        painter.rect_filled(chip, 4, Color32::from_rgb(20, 28, 34));
        painter.text(
            chip.center(),
            Align2::CENTER_CENTER,
            number.to_string(),
            FontId::proportional(10.),
            color,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn photo_coordinates_are_bottom_left_and_deduplicate_clicks_before_guide_commit() {
        let bounds = Rect::from_min_max(pos2(10., 20.), pos2(410., 220.));
        assert_eq!(inside_uv(bounds, bounds.left_bottom()), Some([0., 0.]));
        assert_eq!(inside_uv(bounds, bounds.right_top()), Some([1., 1.]));
        assert_eq!(inside_uv(bounds, pos2(5., 30.)), None);
        let mut state = StraightFit::default();
        state.mark([0.2, 0.1], bounds);
        state.mark([0.201, 0.1], bounds);
        assert_eq!(state.draft.len(), 1);
        assert!(state.notice.is_some());
        for point in [[0.4, 0.13], [0.65, 0.12]] {
            state.mark(point, bounds);
        }
        state.commit();
        assert_eq!(state.guides.len(), 1);
        assert!(state.draft.is_empty());
        state.undo();
        assert_eq!(state.draft.len(), 3);
        state.undo();
        assert_eq!(state.draft.len(), 2);
        state.clear_guides();
        assert!(state.guides.is_empty() && state.draft.is_empty() && state.fitted.is_none());
    }

    #[test]
    fn real_png_and_jpeg_reference_decoders_keep_original_size_and_reject_tiny_inputs() {
        let test_dir =
            std::env::temp_dir().join(format!("raykit-lens-load-{}", std::process::id()));
        fs::create_dir(&test_dir).unwrap();
        for name in ["reference.png", "reference.jpg"] {
            let path = test_dir.join(name);
            image::RgbImage::from_pixel(96, 64, image::Rgb([20, 40, 80]))
                .save(&path)
                .unwrap();
            let loaded = decode_reference(&path).unwrap();
            assert_eq!(loaded.size, [96, 64]);
            assert_eq!(loaded.image.size, [96, 64]);
            assert_eq!(loaded.name, name);
        }
        let tiny = test_dir.join("tiny.png");
        image::RgbImage::new(8, 8).save(&tiny).unwrap();
        assert!(decode_reference(&tiny).is_err());
        fs::remove_dir_all(test_dir).unwrap();
    }
}

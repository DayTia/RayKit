use super::*;

#[derive(Clone, Copy)]
enum Icon {
    Render,
    Server,
    Utilities,
    Viewer,
    Profiler,
    Jobs,
    Settings,
}

const TABS: [(Page, &str, Icon); 7] = [
    (Page::Flow(Tool::Render), "Render", Icon::Render),
    (Page::Server, "Server", Icon::Server),
    (Page::Studio, "Utilities", Icon::Utilities),
    (Page::Viewer, "Viewer", Icon::Viewer),
    (Page::Profiler, "Profiler", Icon::Profiler),
    (Page::Jobs, "Jobs", Icon::Jobs),
    (Page::Settings, "Settings", Icon::Settings),
];

fn selected(page: Page, tab: Page) -> bool {
    page == tab
        || tab == Page::Studio
            && matches!(
                page,
                Page::Flow(Tool::Denoise | Tool::Vrimg | Tool::Mesh | Tool::Tiled | Tool::Deep)
                    | Page::GiMaps
                    | Page::LensMaps
                    | Page::GlareKernel
            )
}

pub(super) fn show(app: &mut App, ui: &mut Ui) -> Option<Page> {
    let mut next = None;
    let available = ui.available_width();
    let width = if available.is_finite() { available } else { 700. };
    #[cfg(windows)]
    let vfb_width = if width < 735. { 73. } else { 108. };
    #[cfg(windows)]
    let tabs_width = width - vfb_width - 9.;
    #[cfg(not(windows))]
    let tabs_width = width;
    let (font_size, icon_size, inset, gap, spacing) = if tabs_width < 555. {
        (12.5, 13., 5., 4., 3.)
    } else if tabs_width < 665. {
        (13.5, 15., 8., 5., 4.)
    } else {
        (14., 16., 10., 6., 6.)
    };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = spacing;
        let indicator = motion::Indicator::new(ui, "top-tabs", ui.next_widget_position());
        for (index, (page, text, icon)) in TABS.into_iter().enumerate() {
            let active = selected(app.page, page);
            let jobs_running = page == Page::Jobs && app.jobs.iter().any(|j| j.job.is_some());
            let accessible = if jobs_running { "Jobs (running)" } else { text };
            let font = FontId::proportional(font_size);
            let galley = ui.painter().layout_no_wrap(text.to_owned(), font.clone(), Color32::PLACEHOLDER);
            let width = (inset * 2. + icon_size + gap + galley.size().x).ceil();
            let r = ui.add_sized(
                [width, 31.],
                Button::new(RichText::new(accessible).font(font).color(Color32::TRANSPARENT))
                    .truncate()
                    .frame(false),
            ).on_hover_cursor(CursorIcon::PointingHand);
            let p = ui.painter();
            if active { indicator.paint(ui, index, r.rect, 7, SEL); }
            let hover = motion::blend(ui.ctx(), r.id.with("hover"), r.hovered(), 0.12);
            if hover > 0. { p.rect_filled(r.rect, 7, Color32::from_white_alpha((11. * hover) as u8)); }
            if r.has_focus() {
                p.rect_stroke(r.rect.shrink(1.), 7, Stroke::new(1., ACCENT), StrokeKind::Inside);
            }
            let icon_center = pos2(r.rect.left() + inset + icon_size / 2., r.rect.center().y);
            let tint = if active || jobs_running { ACCENT } else { SUB };
            draw_icon(p, Rect::from_center_size(icon_center, Vec2::splat(icon_size)), icon, tint);
            let text_pos = pos2(r.rect.left() + inset + icon_size + gap, r.rect.center().y - galley.size().y / 2.);
            p.galley_with_override_text_color(text_pos, galley, if active { INK } else { SUB });
            if jobs_running {
                let y = r.rect.bottom() - 3.;
                p.line_segment([pos2(icon_center.x - 3., y), pos2(icon_center.x + 3., y)], Stroke::new(1., ACCENT));
            }
            if r.on_hover_text(accessible).clicked() {
                next = Some(page);
            }
        }
    });
    #[cfg(windows)]
    if width.is_finite() {
        let bounds = ui.max_rect();
        let rect = Rect::from_min_size(
            pos2(bounds.right() - vfb_width, bounds.center().y - 15.5),
            vec2(vfb_width, 31.),
        );
        let compact = vfb_width < 80.;
        let opening = app.native_vfb.opening();
        let unconfirmed = app.native_vfb.startup_unconfirmed();
        let caption = match (opening, unconfirmed, compact) {
            (true, _, true) => "Wait…",
            (true, _, false) => "Opening…",
            (_, true, true) => "Check",
            (_, true, false) => "Check VFB",
            (_, _, true) => "VFB",
            _ => "Open VFB",
        };
        let accent = Color32::from_rgb(238, 193, 121);
        let response = ui.put(
            rect,
            Button::new(RichText::new(caption).color(Color32::TRANSPARENT))
                .fill(Color32::from_rgb(40, 34, 28))
                .stroke(Stroke::new(1., Color32::from_rgb(112, 85, 53)))
                .corner_radius(7),
        );
        let painter = ui.painter();
        let hover = motion::blend(ui.ctx(), response.id.with("native-vfb"), response.hovered(), 0.12);
        if hover > 0. {
            painter.rect_filled(rect.shrink(1.), 6, Color32::from_rgba_unmultiplied(238, 193, 121, (20. * hover) as u8));
        }
        if response.has_focus() {
            painter.rect_stroke(rect.shrink(1.), 6, Stroke::new(1., accent), StrokeKind::Inside);
        }
        if opening {
            let center = pos2(rect.left() + 19., rect.center().y);
            let reduced = motion::instant(ui.ctx());
            let angle = if reduced { 0. } else {
                ui.ctx().input(|input| (input.time.fract() * std::f64::consts::TAU) as f32)
            };
            let points: Vec<_> = (0..=16).map(|i| {
                let a = angle + i as f32 * 4.7 / 16.;
                center + vec2(a.cos(), a.sin()) * 6.2
            }).collect();
            painter.add(Shape::line(points, Stroke::new(1.7, accent)));
            if !reduced { ui.ctx().request_repaint_after(Duration::from_millis(16)); }
        } else {
            let o = pos2(rect.left() + 11., rect.center().y - 8.);
            // Three color channels inside a frame distinguish a VFB from Viewer or Detach.
            painter.rect_stroke(Rect::from_min_max(o + vec2(1.5, 2.5), o + vec2(14.5, 12.5)), 2,
                Stroke::new(1.2, accent), StrokeKind::Middle);
            for (x, color) in [(4.9, Color32::from_rgb(235, 119, 119)),
                (8.0, Color32::from_rgb(132, 218, 163)), (11.1, Color32::from_rgb(121, 171, 236))] {
                painter.line_segment([o + vec2(x, 5.3), o + vec2(x, 9.7)], Stroke::new(1.65, color));
            }
            painter.line_segment([o + vec2(5.7, 14.6), o + vec2(10.3, 14.6)], Stroke::new(1.2, accent));
        }
        painter.text(pos2(rect.left() + 34., rect.center().y), Align2::LEFT_CENTER, caption,
            FontId::proportional(13.), Color32::from_rgb(249, 224, 181));
        if response.on_hover_text(app.native_vfb.hint()).clicked() && !app.native_vfb.running() {
            let detected = app.tools[idx(Tool::Render)].clone();
            app.native_vfb.open(&app.saved_root, detected, ui.ctx());
            ui.ctx().request_repaint();
        }
    }
    next
}

pub(super) fn render_icon(p: &Painter, rect: Rect, color: Color32) {
    draw_icon(p, rect, Icon::Render, color);
}

pub(super) fn server_icon(p: &Painter, rect: Rect, color: Color32) {
    draw_icon(p, rect, Icon::Server, color);
}

fn draw_icon(p: &Painter, rect: Rect, icon: Icon, color: Color32) {
    let s = rect.width() / 16.;
    let point = |(x, y): (f32, f32)| rect.min + vec2(x, y) * s;
    let stroke = Stroke::new(1.35 * s, color);
    let line = |path: &[(f32, f32)]| {
        p.add(Shape::line(path.iter().copied().map(point).collect::<Vec<_>>(), stroke));
    };
    let frame = |start, end| p.rect_stroke(
        Rect::from_min_max(point(start), point(end)),
        2,
        stroke,
        StrokeKind::Middle,
    );
    match icon {
        Icon::Render => {
            // Four render-frame corners and a sample in the center.
            line(&[(2., 6.), (2., 2.5), (5.5, 2.5)]);
            line(&[(10.5, 2.5), (14., 2.5), (14., 6.)]);
            line(&[(2., 10.), (2., 13.5), (5.5, 13.5)]);
            line(&[(10.5, 13.5), (14., 13.5), (14., 10.)]);
            p.add(Shape::convex_polygon(
                [(8., 5.5), (10.5, 8.), (8., 10.5), (5.5, 8.)].into_iter().map(point).collect::<Vec<_>>(),
                color,
                Stroke::NONE,
            ));
        }
        Icon::Server => {
            frame((2., 2.5), (14., 6.5));
            frame((2., 9.5), (14., 13.5));
            for y in [4.5, 11.5] {
                line(&[(4.4, y), (6.9, y)]);
                line(&[(10.5, y), (11.5, y)]);
            }
        }
        Icon::Utilities => utility_library::library_icon(p, rect, color),
        Icon::Viewer => {
            frame((1.5, 2.5), (14.5, 13.5));
            line(&[(2.5, 11.5), (6., 7.7), (8.5, 10.), (11.3, 6.8), (13.5, 9.)]);
        }
        Icon::Profiler => {
            line(&[(2.3, 3.2), (2.3, 13.2), (14., 13.2)]);
            line(&[(5.2, 10.7), (5.2, 7.5)]);
            line(&[(8.8, 10.7), (8.8, 4.2)]);
            line(&[(12.3, 10.7), (12.3, 6.)]);
        }
        Icon::Jobs => {
            for y in [4., 8., 12.] {
                line(&[(2., y), (4., y)]);
            }
            line(&[(6.4, 4.), (14., 4.)]);
            line(&[(6.4, 8.), (12., 8.)]);
            line(&[(6.4, 12.), (14., 12.)]);
        }
        Icon::Settings => {
            for (x, y) in [(4., 6.), (8., 10.), (12., 5.)] {
                line(&[(x, 2.), (x, y - 1.6)]);
                line(&[(x, y + 1.6), (x, 14.)]);
                line(&[(x - 1.35, y), (x + 1.35, y)]);
            }
        }
    }
}

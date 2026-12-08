//! Docked Viewer workspace. File actions and color setup share the inspector;
//! inspection controls stay next to the canvas and never mutate source files.
use super::*;

impl App {
    pub(super) fn viewer(&mut self, ui: &mut Ui) {
        let width = ui.available_width();
        let id = Id::new("raykit-main-viewer-inspector-visible");
        let mut inspector_visible = ui
            .ctx()
            .data(|data| data.get_temp::<bool>(id).unwrap_or(true));
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(36.), Sense::hover());
            art::icon(ui, "viewer-heading", rect);
            label(ui, "Viewer", 28., INK);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let caption = if inspector_visible {
                    "Hide panel"
                } else {
                    "Show panel"
                };
                if btn(
                    ui,
                    caption,
                    if inspector_visible {
                        Glyph::Collapse
                    } else {
                        Glyph::Expand
                    },
                    false,
                )
                .on_hover_text("Show or hide the files and color inspector")
                .clicked()
                {
                    inspector_visible = !inspector_visible;
                    ui.ctx()
                        .data_mut(|data| data.insert_temp(id, inspector_visible));
                }
            });
        });
        ui.add_space(8.);
        if width >= 830. {
            let amount = motion::blend(ui.ctx(), id.with("width"), inspector_visible, 0.18);
            let inspector = (width * 0.28).clamp(315., 372.);
            let shown = inspector * amount;
            let gap = 14. * amount;
            let canvas = width - shown - gap;
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                ui.allocate_ui_with_layout(vec2(canvas, 0.), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(canvas);
                    self.viewer_canvas_panel(ui);
                });
                if shown > 0. {
                    let left = ui.cursor().left();
                    let mut child = ui.new_child(UiBuilder::new().id_salt("sliding-inspector")
                        .max_rect(Rect::from_min_size(ui.cursor().min, vec2(inspector, ui.available_height())))
                        .layout(Layout::top_down(Align::Min)));
                    child.set_width(inspector);
                    let mut clip = child.clip_rect();
                    clip.max.x = clip.right().min(left + shown);
                    child.set_clip_rect(clip);
                    if !inspector_visible { child.disable(); }
                    child.multiply_opacity(amount);
                    self.viewer_inspector(&mut child);
                    let rect = Rect::from_min_size(child.min_rect().min, vec2(shown, child.min_rect().height()));
                    ui.advance_cursor_after_rect(rect);
                }
            });
        } else {
            motion::reveal(ui, "viewer-inspector", inspector_visible, |ui| {
                self.viewer_inspector(ui);
                ui.add_space(8.);
            });
            self.viewer_canvas_panel(ui);
        }
    }

    fn viewer_inspector(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let picker_busy = self.core_picker_busy();
        let busy = picker_busy || self.viewer.loading() || self.viewer_sequence.scanning();
        frame(CARD, 12).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            with_glyph(ui, Glyph::Folder, "Files", 14., INK);
            let sequence = self.viewer_sequence.active();
            let source = self
                .viewer_sequence
                .source_file()
                .or_else(|| self.viewer.file_path(Slot::Source));
            let source_info = self.viewer_sequence.range_label().unwrap_or_else(|| {
                if self.viewer.has_mesh() {
                    "3D model".into()
                } else if source.is_some() {
                    "Source frame".into()
                } else {
                    "Image or 3D model".into()
                }
            });
            if file_slot(
                ui,
                "A",
                ACCENT,
                source,
                "Open source",
                &source_info,
                !busy,
                false,
            )
            .0
            {
                self.pick(
                    &ctx,
                    if sequence {
                        Pick::ViewerSequence
                    } else {
                        Pick::Viewer(Slot::Source)
                    },
                );
            }
            let comparison = self.viewer.file_path(Slot::Result);
            let compare_info = if sequence {
                "Available for still frames"
            } else if comparison.is_some() {
                "Comparison frame"
            } else if !self.viewer.has_image() {
                "Open a source image first"
            } else {
                "Second frame, same dimensions"
            };
            let (compare, clear) = file_slot(
                ui,
                "B",
                Color32::from_rgb(245, 186, 132),
                comparison,
                "Add comparison",
                compare_info,
                self.viewer.has_image() && !sequence && !busy,
                comparison.is_some() && !busy,
            );
            if compare {
                self.pick(&ctx, Pick::Viewer(Slot::Result));
            }
            if clear {
                self.viewer.clear_result();
            }
            ui.horizontal_wrapped(|ui| {
                let action = if sequence {
                    "Open still"
                } else {
                    "Open sequence"
                };
                if export_controls::secondary_action(
                    ui,
                    action,
                    if sequence {
                        Glyph::Frame
                    } else {
                        Glyph::FrameRange
                    },
                    135.,
                    !busy,
                )
                .on_hover_text(if sequence {
                    "Leave the sequence and open a still or model"
                } else {
                    "Choose the first numbered frame of an EXR or raster sequence"
                })
                .clicked()
                {
                    self.pick(
                        &ctx,
                        if sequence {
                            Pick::Viewer(Slot::Source)
                        } else {
                            Pick::ViewerSequence
                        },
                    );
                }
                self.viewer_sequence.info(ui);
            });
            if !self.viewer.has_image() && !self.viewer.has_mesh() {
                label(
                    ui,
                    "Drop a file here, or open it above. EXR, VRIMG, images and 3D models.",
                    11.5,
                    SUB,
                );
            }
        });
        ui.add_space(7.);
        frame(CARD, 9).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            let display = self.viewer.color_display_name().to_owned();
            render_disclosure::show(
                ui,
                "main-viewer-color",
                "Color management",
                &display,
                Glyph::Tune,
                false,
                |ui| {
                    let (config, tool) = ui
                        .add_enabled_ui(!picker_busy, |ui| {
                            self.viewer
                                .show_color_management_with_pickers(ui, true, true)
                        })
                        .inner;
                    if config {
                        self.pick(&ctx, Pick::ViewerOcioConfig);
                    }
                    if tool {
                        self.pick(&ctx, Pick::ViewerOcioTool);
                    }
                    label(ui, "Changes affect the preview only.", 11.5, SUB);
                },
            );
        });
    }

    fn viewer_canvas_panel(&mut self, ui: &mut Ui) {
        frame(CARD, 9).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            let mesh = self.viewer.has_mesh();
            let image = self.viewer.has_image();
            let docked = !self.viewer_detached;
            egui::Frame::NONE
                .fill(INSET)
                .corner_radius(8)
                .inner_margin(Margin::symmetric(8, 4))
                .show(ui, |ui| {
                    let width = ui.available_width();
                    ui.set_min_width(width);
                    ui.horizontal_top(|ui| {
                        let fields = (width - 32. - ui.spacing().item_spacing.x).max(90.);
                        ui.allocate_ui_with_layout(
                            vec2(fields, 32.),
                            Layout::top_down(Align::Min),
                            |ui| {
                                ui.set_width(fields);
                                ui.horizontal_wrapped(|ui| {
                                    if !docked {
                                        with_glyph(
                                            ui,
                                            Glyph::Compare,
                                            "Viewer is detached",
                                            13.,
                                            INK,
                                        );
                                    } else if mesh {
                                        self.viewer.geometry_display_picker(ui);
                                        if btn(ui, "Fit / reset", Glyph::Refresh, false).clicked() {
                                            self.viewer.fit_geometry();
                                        }
                                        label(ui, "Drag to orbit · scroll to zoom", 11.5, SUB);
                                    } else if image {
                                        self.viewer.layer_controls(ui, true);
                                        self.viewer.compact_exposure(ui);
                                    } else {
                                        with_glyph(
                                            ui,
                                            Glyph::Compare,
                                            "Image or 3D model",
                                            13.,
                                            INK,
                                        );
                                    }
                                });
                            },
                        );
                        ui.add_enabled_ui(image || mesh || !docked, |ui| {
                            if viewer_detach_icon(ui, !docked).clicked() {
                                self.viewer_detached = docked;
                                super::motion::viewer_docked(ui.ctx());
                                ui.ctx().request_repaint();
                            }
                        });
                    });
                });
            if !docked {
                ui.add_space(8.);
                label(
                    ui,
                    "Use the dock button to return the preview here.",
                    12.,
                    SUB,
                );
                return;
            }
            let reserved_status = if self.viewer.has_result() || self.viewer.loading() {
                73.
            } else if image || mesh {
                54.
            } else {
                30.
            };
            let timeline = !mesh && (image || self.viewer_sequence.active());
            let timeline_height = if timeline {
                if ui.available_width() >= 320. {
                    57.
                } else {
                    114.
                }
            } else {
                0.
            };
            let height = (ui.clip_rect().bottom()
                - ui.next_widget_position().y
                - reserved_status
                - timeline_height)
                .max(120.);
            self.viewer.show_canvas(ui, height);
            if timeline {
                self.viewer_sequence.timeline(ui, &mut self.viewer);
            }
            if let Some(summary) = self.viewer.geometry_summary() {
                label(ui, &summary, 11.5, SUB);
            }
        });
    }
}

fn file_slot(
    ui: &mut Ui,
    slot: &str,
    accent: Color32,
    path: Option<&Path>,
    empty: &str,
    subtitle: &str,
    enabled: bool,
    clear: bool,
) -> (bool, bool) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 48.), Sense::hover());
    let clear_rect =
        Rect::from_center_size(pos2(rect.right() - 17., rect.center().y), vec2(28., 30.));
    let main = if clear {
        Rect::from_min_max(rect.min, pos2(clear_rect.left() - 2., rect.bottom()))
    } else {
        rect
    };
    let name = path
        .and_then(Path::file_name)
        .map(|name| name.to_string_lossy());
    let caption = name.as_deref().unwrap_or(empty);
    let response = ui
        .add_enabled_ui(enabled, |ui| {
            ui.interact(
                main,
                ui.id().with(("viewer-source-slot", slot)),
                Sense::click(),
            )
        })
        .inner;
    response.widget_info(|| {
        WidgetInfo::labeled(WidgetType::Button, enabled, format!("{slot}: {caption}"))
    });
    let hover = motion::blend(ui.ctx(), response.id.with("hover"), response.hovered() && enabled, 0.12);
    let fill = mix(INSET, SEL, hover);
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 8, fill);
    if response.has_focus() {
        p.rect_stroke(
            main.shrink(1.),
            7,
            Stroke::new(1., ACCENT),
            egui::StrokeKind::Inside,
        );
    }
    let badge = Rect::from_center_size(pos2(rect.left() + 20., rect.center().y), Vec2::splat(24.));
    p.rect_filled(badge, 6, mix(INSET, accent, 0.16));
    p.text(
        badge.center(),
        Align2::CENTER_CENTER,
        slot,
        FontId::proportional(13.),
        accent,
    );
    let x = rect.left() + 40.;
    let right = main.right() - if clear { 4. } else { 31. };
    for (caption, y, font, color) in [
        (
            caption,
            rect.top() + 7.,
            FontId::proportional(13.),
            if enabled || path.is_some() { INK } else { SUB },
        ),
        (subtitle, rect.top() + 25., FontId::proportional(11.5), SUB),
    ] {
        let mut job = egui::text::LayoutJob::simple_singleline(caption.into(), font, color);
        job.wrap.max_width = (right - x).max(1.);
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        p.galley(pos2(x, y), p.layout_job(job), color);
    }
    if enabled && !clear {
        art::glyph_on(
            &p,
            Glyph::Folder,
            Rect::from_center_size(clear_rect.center(), Vec2::splat(14.)),
            SUB,
        );
    }
    let mut closed = false;
    if clear {
        let r = ui.interact(
            clear_rect,
            ui.id().with(("viewer-clear-slot", slot)),
            Sense::click(),
        );
        r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, "Clear comparison"));
        if r.hovered() {
            p.rect_filled(clear_rect, 6, SEL);
        }
        if r.has_focus() {
            p.rect_stroke(
                clear_rect,
                6,
                Stroke::new(1., ACCENT),
                egui::StrokeKind::Inside,
            );
        }
        glyph(
            ui,
            Rect::from_center_size(clear_rect.center(), Vec2::splat(15.)),
            "close",
            SUB,
        );
        closed = r.on_hover_text("Clear comparison").clicked();
    }
    let response = if enabled {
        response.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        response
    };
    let opened = response
        .on_hover_text(
            path.map(|path| path.to_string_lossy().into_owned())
                .unwrap_or_else(|| subtitle.to_owned()),
        )
        .clicked();
    (opened, closed)
}

fn viewer_detach_icon(ui: &mut Ui, dock: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(30., 30.), Sense::click());
    let title = if dock { "Dock viewer" } else { "Detach viewer" };
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, ui.is_enabled(), title));
    let hover = motion::blend(ui.ctx(), response.id.with("hover"), response.hovered() || response.has_focus(), 0.12);
    if hover > 0. { ui.painter().rect_filled(rect, 6, SEL.gamma_multiply(hover)); }
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect.shrink(1.),
            5,
            Stroke::new(1., ACCENT),
            egui::StrokeKind::Inside,
        );
    }
    denoise::draw_viewport_icon(
        ui,
        Rect::from_center_size(rect.center(), Vec2::splat(16.)),
        if ui.is_enabled() { INK } else { QUIET },
        dock,
    );
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(title)
}

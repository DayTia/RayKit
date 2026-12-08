//! Render-specific scene include folders. The caller owns the native folder picker.
use super::{INK, QUIET, SUB, btn, label, render_disclosure};
use crate::art::Glyph;
use eframe::egui::{Align, Color32, Label, Layout, Response, RichText, Ui, vec2};
use std::path::{Path, PathBuf};

const TITLE: &str = "Scene include folders";
const HELP: &str = "Resolve this scene’s #include files. This does not change texture paths.";
const MAX_FOLDERS: usize = 4;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Action {
    #[default]
    None,
    Add,
    Remove(usize),
}

pub(super) fn controls(ui: &mut Ui, folders: &[PathBuf], chooser_busy: bool) -> Action {
    let mut action = Action::None;
    let summary = match folders.len() {
        0 => "None added".to_owned(),
        1 => "1 folder".to_owned(),
        n => format!("{n} folders"),
    };
    render_disclosure::show(
        ui,
        "render-scene-include-folders",
        TITLE,
        &summary,
        Glyph::Folder,
        false,
        |ui| {
            ui.spacing_mut().item_spacing = vec2(7., 4.);
            ui.add(Label::new(RichText::new(HELP).size(11.5).color(SUB)).wrap());
            for (index, folder) in folders.iter().enumerate() {
                ui.push_id(index, |ui| {
                    if folder_row(ui, index, folder) {
                        action = Action::Remove(index);
                    }
                });
            }

            ui.horizontal_wrapped(|ui| {
                let blocked = if chooser_busy {
                    Some("Finish choosing a folder first.")
                } else if folders.len() >= MAX_FOLDERS {
                    Some("Remove a folder to add another. Up to four folders are allowed.")
                } else {
                    None
                };
                let add = ui
                    .add_enabled_ui(blocked.is_none(), |ui| {
                        folder_button(ui, "Add folder", Glyph::Folder)
                    })
                    .inner;
                if add
                    .on_hover_text("Choose an existing folder containing scene include files.")
                    .on_disabled_hover_text(blocked.unwrap_or_default())
                    .clicked()
                {
                    action = Action::Add;
                }
                label(
                    ui,
                    &format!("{} of {MAX_FOLDERS}", folders.len()),
                    11.5,
                    SUB,
                );
            });
        },
    );
    action
}

fn folder_row(ui: &mut Ui, index: usize, folder: &Path) -> bool {
    ui.horizontal(|ui| {
        label(ui, &(index + 1).to_string(), 11.5, QUIET);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let path = folder.display().to_string();
            let remove = folder_button(ui, "Remove", Glyph::Trash)
                .on_hover_text(format!(
                    "Remove folder {} from this render. The folder stays on disk.",
                    index + 1
                ))
                .clicked();
            ui.allocate_ui_with_layout(
                vec2(ui.available_width().max(0.), 27.),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.add(Label::new(RichText::new(&path).size(12.).color(INK)).truncate())
                        .on_hover_text(path);
                },
            );
            remove
        })
        .inner
    })
    .inner
}

fn folder_button(ui: &mut Ui, caption: &str, glyph: Glyph) -> Response {
    let response = btn(ui, caption, glyph, false);
    if response.has_focus() && response.enabled() {
        // Focus tint, rather than an extra border, matches the rest of the workbench.
        ui.painter()
            .rect_filled(response.rect, 8, Color32::from_white_alpha(17));
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{
        CentralPanel, Context, Event, FullOutput, Key, Modifiers, PointerButton, Pos2, RawInput,
        Rect, Shape,
    };

    fn paint(
        ctx: &Context,
        width: f32,
        folders: &[PathBuf],
        chooser_busy: bool,
        events: Vec<Event>,
    ) -> (FullOutput, Action) {
        let mut action = Action::None;
        let output = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 370.))),
                events,
                ..Default::default()
            },
            |ctx| {
                CentralPanel::default()
                    .show(ctx, |ui| action = controls(ui, folders, chooser_busy));
            },
        );
        (output, action)
    }

    fn captions(output: &FullOutput, needle: &str) -> Vec<Rect> {
        output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                Shape::Text(text)
                    if text.galley.text() == needle
                        && shape.clip_rect.contains_rect(text.visual_bounding_rect()) =>
                {
                    Some(text.visual_bounding_rect())
                }
                _ => None,
            })
            .collect()
    }

    fn caption(output: &FullOutput, needle: &str) -> Rect {
        *captions(output, needle)
            .first()
            .unwrap_or_else(|| panic!("{needle} is missing or clipped"))
    }

    fn click(pos: Pos2) -> Vec<Event> {
        let button = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        vec![Event::PointerMoved(pos), button(true), button(false)]
    }

    fn key(key: Key) -> Vec<Event> {
        let event = |pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        };
        vec![event(true), event(false)]
    }

    fn settle(ctx: &Context, width: f32, folders: &[PathBuf]) -> FullOutput {
        let mut output = paint(ctx, width, folders, false, vec![Event::PointerGone]).0;
        for _ in 0..12 {
            output = paint(ctx, width, folders, false, vec![]).0;
        }
        output
    }

    #[test]
    fn ordered_paths_and_actions_fit_in_a_narrow_disclosure() {
        let ctx = Context::default();
        let width = 244.;
        let first = "D:/Studio/Very-long-project-name-with-extremely-deep-render-folders/includes";
        let folders = [first, "D:/Shared/includes"].map(PathBuf::from);
        let (closed, _) = paint(&ctx, width, &folders, false, vec![]);
        assert!(captions(&closed, "Add folder").is_empty());
        let title = caption(&closed, TITLE).center();
        paint(&ctx, width, &folders, false, click(title));
        let open = settle(&ctx, width, &folders);
        let remove = captions(&open, "Remove");
        assert_eq!(remove.len(), 2);
        for (index, rect) in remove.iter().enumerate() {
            assert!(rect.right() < width - 8.);
            assert_eq!(
                paint(&ctx, width, &folders, false, click(rect.center())).1,
                Action::Remove(index)
            );
        }
        let first = caption(&open, first);
        assert!(first.right() < remove[0].left());
        let second = caption(&open, "D:/Shared/includes");
        assert!(second.top() > first.bottom());
        assert!((first.left() - second.left()).abs() < 2.);
        caption(&open, HELP);
        caption(&open, "2 of 4");
        let add = caption(&open, "Add folder").center();
        assert_eq!(
            paint(&ctx, width, &folders, false, click(add)).1,
            Action::Add
        );
        let (busy, _) = paint(&ctx, width, &folders, true, vec![]);
        assert_eq!(
            paint(
                &ctx,
                width,
                &folders,
                true,
                click(caption(&busy, "Add folder").center())
            )
            .1,
            Action::None
        );

        let full = ["D:/One", "D:/Two", "D:/Three", "D:/Four"].map(PathBuf::from);
        let open = settle(&ctx, width, &full);
        caption(&open, "4 of 4");
        assert_eq!(
            paint(
                &ctx,
                width,
                &full,
                false,
                click(caption(&open, "Add folder").center())
            )
            .1,
            Action::None
        );
        assert_eq!(
            paint(
                &ctx,
                width,
                &full,
                false,
                click(captions(&open, "Remove")[3].center())
            )
            .1,
            Action::Remove(3)
        );
    }

    #[test]
    fn disclosure_and_add_keep_native_keyboard_access() {
        let ctx = Context::default();
        let width = 400.;
        paint(&ctx, width, &[], false, vec![]);
        paint(&ctx, width, &[], false, key(Key::Tab));
        paint(&ctx, width, &[], false, key(Key::Enter));
        caption(&settle(&ctx, width, &[]), "Add folder");
        paint(&ctx, width, &[], false, key(Key::Tab));
        assert_eq!(
            paint(&ctx, width, &[], false, key(Key::Space)).1,
            Action::Add
        );
        assert_eq!(
            paint(&ctx, width, &[], true, key(Key::Space)).1,
            Action::None
        );
    }
}

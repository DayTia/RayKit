//! Shared asynchronous transcript saving with explicit destination and no overwrite.
use eframe::egui::Context;
use std::{path::PathBuf, sync::mpsc, thread};

type Outcome = Option<Result<PathBuf, String>>;

#[derive(Default)]
pub(super) struct TranscriptExport {
    task: Option<mpsc::Receiver<Outcome>>,
    notice: Option<(String, bool)>,
}

impl TranscriptExport {
    pub(super) fn is_busy(&self) -> bool {
        self.task.is_some()
    }

    pub(super) fn clear_notice(&mut self) {
        self.notice = None;
    }

    pub(super) fn notice(&self) -> Option<(&str, bool)> {
        self.notice.as_ref().map(|(text, error)| (text.as_str(), *error))
    }

    pub(super) fn copy_report(&mut self, ctx: &Context, text: String) {
        ctx.copy_text(text);
        self.notice = Some(("Installation report copied.".into(), false));
    }

    pub(super) fn start(&mut self, ctx: &Context, title: &'static str, filename: &'static str, data: String) {
        if self.is_busy() || data.is_empty() {
            return;
        }
        self.clear_notice();
        let ctx = ctx.clone();
        let (sender, receiver) = mpsc::sync_channel(1);
        match thread::Builder::new().name("raykit-transcript-export".into()).spawn(move || {
            let outcome = rfd::FileDialog::new()
                .set_title(title)
                .set_file_name(filename)
                .add_filter("Text document", &["txt"])
                .save_file()
                .map(|path| {
                    let path = if path.extension().is_none() { path.with_extension("txt") } else { path };
                    crate::core::publish_transcript(&path, &data).map(|()| path)
                });
            let _ = sender.send(outcome);
            ctx.request_repaint();
        }) {
            Ok(_) => self.task = Some(receiver),
            Err(err) => self.notice = Some((format!("Could not open the save dialog: {err}"), true)),
        }
    }

    pub(super) fn tick(&mut self) {
        let Some(task) = &self.task else { return };
        match task.try_recv() {
            Ok(outcome) => {
                self.task = None;
                self.notice = outcome.map(|item| match item {
                    Ok(path) => (format!("Saved {}", path.display()), false),
                    Err(err) => (err, true),
                });
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                self.task = None;
                self.notice = Some(("Transcript export stopped before it finished.".into(), true));
            }
            Err(mpsc::TryRecvError::Empty) => (),
        }
    }
}

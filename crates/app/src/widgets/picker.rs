//! Browse buttons: Windows' own file or folder picker (`fusionpc_win::picker`), run on a thread
//! of its own so the window keeps drawing while it is open. The page asks [`Picker::open`] and
//! takes the choice with [`Picker::chosen`] on a later frame.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};

use eframe::egui;
use fusionpc_win::picker::{self, Kind};

#[derive(Default)]
pub struct Picker {
    waiting: Option<Receiver<Result<Option<PathBuf>, String>>>,
}

impl Picker {
    /// Whether the picker is open.
    pub fn open_now(&self) -> bool {
        self.waiting.is_some()
    }

    /// Opens the picker over FusionPC's window, unless it is open already.
    pub fn open(&mut self, ctx: &egui::Context, kind: Kind, title: &str) {
        if self.waiting.is_some() {
            return;
        }
        let (send, receive) = channel();
        let ctx = ctx.clone();
        let title = title.to_string();
        std::thread::spawn(move || {
            let chosen = picker::pick(kind, &title, crate::shell::TITLE).map_err(|e| e.to_string());
            let _ = send.send(chosen);
            ctx.request_repaint();
        });
        self.waiting = Some(receive);
    }

    /// Once the picker closes: the path chosen, or why the picker could not open. Nothing while
    /// it is open, or when the person cancelled.
    pub fn chosen(&mut self) -> Option<Result<PathBuf, String>> {
        let answer = self.waiting.as_ref()?.try_recv().ok()?;
        self.waiting = None;
        answer.transpose()
    }
}

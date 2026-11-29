//! Right-click menu: the entries programs add to File Explorer's right-click menu
//! (`fusionpc_core::contextmenu`), commands first, then shell extensions, each with its
//! program's icon and a switch that hides it or shows it again. A hidden entry's program keeps
//! working. Windows' own entries are not listed.

use std::collections::HashMap;
use std::path::Path;
use std::sync::mpsc::{Receiver, channel};

use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions, Ui};
use fusionpc_core::contextmenu::{self, Entry, Kind};
use fusionpc_core::registry::SystemRegistry;

use crate::text::{Ink, Role, Text};
use crate::theme::Theme;
use crate::widgets::{Button, Row, Toggle, row};

/// What the page asks the shell to do.
pub enum Action {
    /// Start FusionPC again as administrator, on this page.
    RunAsAdmin,
}

#[derive(Default)]
pub struct ContextMenuPage {
    entries: Option<Vec<Entry>>,
    elevated: bool,
    /// What the last switch did, or why it could not.
    note: Option<Result<String, String>>,
    /// Each program's icon, by its path.
    icons: HashMap<String, TextureHandle>,
    loading: Option<Receiver<(String, ColorImage)>>,
}

impl ContextMenuPage {
    fn read(&mut self, ctx: &egui::Context) {
        let entries = contextmenu::scan(&SystemRegistry, &contextmenu::windows_dir());
        let programs: Vec<String> = entries.iter().map(|e| e.program.clone()).collect();
        self.entries = Some(entries);
        if self.loading.is_some() {
            return;
        }
        let (send, receive) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            for program in programs {
                let path = Path::new(&program);
                // A shell extension's DLL only has Windows' generic file icon; its glyph says more.
                let program_file = path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("exe"));
                if !program_file || !path.is_file() {
                    continue;
                }
                let Ok(icon) = fusionpc_win::icon::file_icon(path) else {
                    continue;
                };
                let size = [icon.width as usize, icon.height as usize];
                if icon.rgba.len() != size[0] * size[1] * 4 {
                    continue;
                }
                let image = ColorImage::from_rgba_unmultiplied(size, &icon.rgba);
                if send.send((program, image)).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
        });
        self.loading = Some(receive);
    }

    pub fn show(&mut self, ui: &mut Ui, text: &mut Text, t: &Theme) -> Option<Action> {
        if self.entries.is_none() {
            self.elevated = fusionpc_win::is_elevated() == Some(true);
            self.read(ui.ctx());
        }
        if let Some(loading) = &self.loading {
            while let Ok((program, image)) = loading.try_recv() {
                let name = format!("menu-{program}");
                let texture = ui.ctx().load_texture(name, image, TextureOptions::LINEAR);
                self.icons.insert(program, texture);
            }
        }
        let ground = t.window;
        let ink = Ink::new(t.text, ground);
        let quiet = Ink::new(t.secondary, ground);
        let wrap = ui.available_width();
        let entries = self.entries.clone().unwrap_or_default();
        text.label(
            ui,
            &contextmenu::subtitle(&entries),
            Role::Body,
            ink,
            Some(wrap),
        );
        let said = "Windows' own entries are not listed. A hidden entry's program keeps working; switch it back on to see it again.";
        text.label(ui, said, Role::Body, quiet, Some(wrap));
        let mut action = None;
        if !self.elevated && entries.iter().any(|e| e.needs_admin) {
            let said = "Entries added for every account need administrator rights to hide.";
            text.label(ui, said, Role::Body, quiet, Some(wrap));
            ui.add_space(8.0);
            if Button::new("Run as administrator")
                .shield(true)
                .show(ui, text, t)
                .clicked()
            {
                action = Some(Action::RunAsAdmin);
            }
        }
        if let Some(note) = &self.note {
            ui.add_space(8.0);
            let (line, color) = match note {
                Ok(line) => (line, t.text),
                Err(line) => (line, t.caution),
            };
            text.label(ui, line, Role::Body, Ink::new(color, ground), Some(wrap));
        }
        crate::widgets::body(ui, |ui| {
            let mut switched = None;
            let mut last_kind = "";
            for (index, entry) in entries.iter().enumerate() {
                let (kind, glyph) = kind_of(entry);
                if kind != last_kind {
                    last_kind = kind;
                    ui.add_space(20.0);
                    text.label(ui, kind, Role::BodyStrong, ink, None);
                    ui.add_space(8.0);
                }
                ui.spacing_mut().item_spacing.y = row::SPACING;
                let picture = self.icons.get(&entry.program).map(TextureHandle::id);
                let detail = contextmenu::detail(entry);
                let mut shown = !entry.hidden;
                let can = self.elevated || !entry.needs_admin;
                let (_, response) = Row::new(glyph, &entry.label, &detail)
                    .picture(picture)
                    .show(ui, text, t, |ui, text| {
                        Toggle::new(&mut shown, "")
                            .name(&entry.label)
                            .enabled(can)
                            .show(ui, text, t)
                    });
                if response.changed() {
                    switched = Some((index, shown));
                }
            }
            if let Some((index, shown)) = switched
                && let Some(entry) = entries.get(index)
            {
                self.note = Some(
                    match contextmenu::set_shown(&SystemRegistry, entry, shown) {
                        Ok(message) => Ok(format!(
                            "{message}. New File Explorer windows show the change."
                        )),
                        Err(error) => Err(format!(
                            "Could not change \u{201c}{}\u{201d}: {error}",
                            entry.label
                        )),
                    },
                );
                self.read(ui.ctx());
            }
            action
        })
    }
}

/// The heading an entry goes under, and the glyph that stands in for its program's icon.
fn kind_of(entry: &Entry) -> (&'static str, &'static str) {
    match entry.kind {
        Kind::Command { .. } => ("Commands", "\u{E756}"),
        Kind::Extension { .. } => ("Shell extensions", "\u{EA86}"),
    }
}

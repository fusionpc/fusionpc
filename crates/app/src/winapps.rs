//! The Windows apps on the Installed tab, which lists them in one table with the programs: the
//! apps that came with Windows or the Store, with the ones people often remove (promotions,
//! trials, extras) marked. They are removed for this account.
//! Parts of Windows (the shell, Store, security, settings and the runtimes other apps need) are
//! never offered (`fusionpc_core::apps`). A removed app can be installed again from the Microsoft
//! Store.

use std::collections::HashMap;
use std::path::Path;
use std::sync::mpsc::{Receiver, channel};

use eframe::egui::{self, Color32, ColorImage, TextureHandle, TextureOptions};
use fusionpc_core::apps::{self, App};
use fusionpc_core::scan::system_env;

use crate::widgets::Question;

/// What arrives from the threads.
enum Arrived {
    /// The removable apps, and how many were left out as parts of Windows.
    Listed(Result<(Vec<App>, usize), String>),
    /// An app's logo by full package name: its picture and the tile colour it sits on.
    Logo(String, u32, u32, Vec<u8>, Option<[u8; 3]>),
    Removed(String, Result<(), String>),
}

#[derive(Default)]
pub struct WinApps {
    /// `None` while Windows is asked.
    apps: Option<Result<(Vec<App>, usize), String>>,
    reading: Option<Receiver<Arrived>>,
    logos: HashMap<String, (TextureHandle, Option<Color32>)>,
    /// The app asked about, then being removed.
    asked: Option<App>,
    removing: Option<(String, Receiver<Arrived>)>,
    note: Option<Result<String, String>>,
}

impl WinApps {
    /// What this page is doing that closing FusionPC would cut short, in a few words; `None`
    /// when nothing is running or only reading.
    pub fn running_now(&self) -> Option<&'static str> {
        self.removing.as_ref().map(|_| "removing a Windows app")
    }

    /// Asks Windows for the apps installed for this account, with when each arrived and was last
    /// started, then their logos. Seconds; read-only.
    fn read(&mut self, ctx: &egui::Context) {
        let (send, receive) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let listed = apps::list().map_err(|e| e.to_string()).map(|mut list| {
                let usage = fusionpc_core::uninstall::usage(
                    &fusionpc_core::registry::SystemRegistry,
                    &system_env,
                );
                for app in &mut list {
                    app.last_used = fusionpc_core::uninstall::package_last_used(
                        &app.full_name,
                        app.install_location.as_deref().map(std::path::Path::new),
                        &usage,
                    );
                    app.installed = app
                        .install_location
                        .as_deref()
                        .and_then(|folder| std::fs::metadata(folder).ok()?.created().ok())
                        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|since| since.as_secs());
                }
                list
            });
            let removable = listed.as_ref().map(|list| {
                list.iter()
                    .filter(|a| a.can_remove())
                    .cloned()
                    .collect::<Vec<_>>()
            });
            let kept = listed
                .as_ref()
                .map_or(0, |list| list.iter().filter(|a| !a.can_remove()).count());
            let _ = send.send(Arrived::Listed(
                removable
                    .clone()
                    .map(|list| (list, kept))
                    .map_err(String::clone),
            ));
            ctx.request_repaint();
            for app in removable.unwrap_or_default() {
                let Some(logo) = app
                    .install_location
                    .as_deref()
                    .and_then(|folder| apps::logo(Path::new(folder)))
                else {
                    continue;
                };
                if let Some((w, h, rgba)) = crate::decode_png(&logo.png) {
                    let _ = send.send(Arrived::Logo(app.full_name.clone(), w, h, rgba, logo.plate));
                    ctx.request_repaint();
                }
            }
        });
        self.reading = Some(receive);
    }

    fn take_in(&mut self, ctx: &egui::Context) {
        if let Some(reading) = &self.reading {
            while let Ok(arrived) = reading.try_recv() {
                match arrived {
                    Arrived::Listed(listed) => self.apps = Some(listed),
                    Arrived::Logo(name, w, h, rgba, plate) => {
                        let size = [w as usize, h as usize];
                        if rgba.len() == size[0] * size[1] * 4 {
                            let image = ColorImage::from_rgba_unmultiplied(size, &rgba);
                            let texture = ctx.load_texture(
                                format!("winapp-{name}"),
                                image,
                                TextureOptions::LINEAR,
                            );
                            // The plate colour the app's own manifest names.
                            #[allow(clippy::disallowed_methods)]
                            let plate = plate.map(|[r, g, b]| Color32::from_rgb(r, g, b));
                            self.logos.insert(name, (texture, plate));
                        }
                    }
                    Arrived::Removed(..) => {}
                }
            }
        }
        let mut done = None;
        if let Some((_, removing)) = &self.removing
            && let Ok(Arrived::Removed(name, result)) = removing.try_recv()
        {
            done = Some((name, result));
        }
        if let Some((name, result)) = done {
            self.note = Some(match result {
                Ok(()) => Ok(format!(
                    "{name} was removed for this account. The Microsoft Store can install it again."
                )),
                Err(why) => Err(format!("{name} could not be removed: {why}.")),
            });
            self.removing = None;
            self.read(ctx);
        }
    }

    /// Whether an app was asked about (its removal waits for the answer).
    pub fn has_asked(&self) -> bool {
        self.asked.is_some()
    }

    /// Forgets the app asked about: the person said no, or asked about something else.
    pub fn forget_asked(&mut self) {
        self.asked = None;
    }

    /// Removes the app asked about, after the person said yes. Seconds to a minute, in the
    /// background.
    pub fn remove(&mut self, ctx: &egui::Context) {
        let Some(app) = self.asked.take() else {
            return;
        };
        if self.removing.is_some() {
            return;
        }
        let (send, receive) = channel();
        let name = display_name(&app);
        let shown = name.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = apps::remove(&app).map_err(|e| e.to_string());
            let _ = send.send(Arrived::Removed(shown, result));
            ctx.request_repaint();
        });
        self.note = None;
        self.removing = Some((name, receive));
    }

    /// Asks Windows the first time, then takes in what the threads sent. Called each frame the
    /// Installed tab shows.
    pub fn tick(&mut self, ctx: &egui::Context) {
        if self.apps.is_none() && self.reading.is_none() {
            self.read(ctx);
        }
        self.take_in(ctx);
    }

    /// The apps that can be removed and how many parts of Windows were left out; `None` while
    /// Windows is asked.
    pub fn listed(&self) -> Option<&Result<(Vec<App>, usize), String>> {
        self.apps.as_ref()
    }

    /// An app's logo and the tile colour it sits on, once read.
    pub fn logo(&self, full_name: &str) -> Option<(egui::TextureId, Option<Color32>)> {
        self.logos
            .get(full_name)
            .map(|(texture, plate)| (texture.id(), *plate))
    }

    /// The name of the app being removed.
    pub fn removing(&self) -> Option<&str> {
        self.removing.as_ref().map(|(name, _)| name.as_str())
    }

    /// What the last removal said.
    pub fn note(&self) -> Option<&Result<String, String>> {
        self.note.as_ref()
    }

    /// Forgets what the last removal said, when something else starts.
    pub fn clear_note(&mut self) {
        self.note = None;
    }

    /// Keeps `app` as the one asked about and returns the question; a yes comes back through
    /// [`WinApps::remove`].
    pub fn ask(&mut self, app: &App) -> Question {
        self.asked = Some(app.clone());
        question(&display_name(app))
    }
}

/// Who made the app, unless Windows only gives an id for that.
pub fn publisher(app: &App) -> String {
    if publisher_is_id(app) {
        String::new()
    } else {
        app.publisher.clone()
    }
}

/// An app's values under the Installed table's headings; Windows does not say an app's size.
pub fn values(app: &App) -> Vec<String> {
    vec![
        publisher(app),
        String::new(),
        app.installed
            .map(|s| fusionpc_core::dates::Date::local_seconds(s).to_string())
            .unwrap_or_default(),
        crate::apps::last_used(app.last_used),
    ]
}

fn question(name: &str) -> Question {
    Question::new(
        format!("Remove {name}?"),
        vec![
            format!("{name} is removed for this account."),
            "The Microsoft Store can install it again.".to_string(),
        ],
        "Remove",
    )
}

/// The name people know an app by: its description if FusionPC knows it, else the name its
/// manifest gives it, else its package name without the maker's prefix.
pub fn display_name(app: &App) -> String {
    if let Some(about) = app.about {
        return about.to_string();
    }
    if let Some(title) = &app.title {
        return title.clone();
    }
    let name = app.name.as_str();
    let short = name
        .strip_prefix("Microsoft.")
        .or_else(|| name.split_once('.').map(|(_, rest)| rest))
        .unwrap_or(name);
    short.to_string()
}

/// The line under an app: its package name when it shows by another name, who made it (unless
/// Windows only gives an id for that), and its version.
pub fn detail_line(app: &App) -> String {
    let mut parts: Vec<&str> = Vec::new();
    if app.about.is_some() || app.title.is_some() {
        parts.push(&app.name);
    }
    if !publisher_is_id(app) && !app.publisher.is_empty() {
        parts.push(&app.publisher);
    }
    parts.push(&app.version);
    parts.join(" \u{b7} ")
}

/// Whether Windows gives only an id (a GUID) for who made the app.
fn publisher_is_id(app: &App) -> bool {
    app.publisher.len() == 36
        && app
            .publisher
            .bytes()
            .all(|b| b.is_ascii_hexdigit() || b == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(name: &str, about: Option<&'static str>, often: bool) -> App {
        App {
            name: name.into(),
            full_name: format!("{name}_1.0_x64__8wekyb3d8bbwe"),
            publisher: "Microsoft Corporation".into(),
            version: "1.0".into(),
            removable: true,
            kept: None,
            about,
            title: None,
            often_removed: often,
            install_location: None,
            installed: None,
            last_used: None,
        }
    }

    #[test]
    fn apps_go_by_the_name_people_know() {
        assert_eq!(
            display_name(&app("Microsoft.BingNews", Some("News"), true)),
            "News"
        );
        assert_eq!(
            display_name(&app("Microsoft.SomethingNew", None, false)),
            "SomethingNew"
        );
        assert_eq!(display_name(&app("Maker.Tool", None, false)), "Tool");
        let mut posh = app("ohmyposh.cli", None, false);
        posh.title = Some("Oh My Posh".into());
        assert_eq!(display_name(&posh), "Oh My Posh");
        assert!(detail_line(&posh).starts_with("ohmyposh.cli \u{b7} "));
    }

    #[test]
    fn a_publisher_that_is_only_an_id_is_left_out() {
        let mut clip = app("Clipchamp.Clipchamp", Some("Clipchamp"), true);
        clip.publisher = "33F0F141-36F3-4EC2-A77D-51B53D0BA0E4".into();
        assert_eq!(detail_line(&clip), "Clipchamp.Clipchamp \u{b7} 1.0");
    }
}

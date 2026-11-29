//! The search box on the title row: finds a page or a single setting by what its name or
//! description says (`fusionpc_core::search`), with up to eight suggestions under it. Choosing
//! one, by click or Enter for the first, opens its page. Rows of the page that is open come
//! first, "on this page" (any row the page drew: a service, a program, an entry), and choosing
//! one scrolls to it. Ctrl+F puts the cursor in the box from anywhere. The index is built when typing starts,
//! from what the app has read: every page and tab, every optimization, the history lists, the
//! startup apps, and the protections and junk once their pages have read them.

use eframe::egui::{
    self, Area, CornerRadius, Frame, Id, Key, Margin, Modifiers, Order, Sense, Stroke, Ui, vec2,
};
use fusionpc_core::search::{self, Hit};

use crate::text::{Ink, Role, Text};
use crate::theme::Theme;
use crate::widgets::TextField;

/// What the index is built from, besides what it reads itself.
pub struct Sources<'a> {
    pub security: Option<&'a fusionpc_core::security::Findings>,
    pub junk: &'a [fusionpc_core::junk::Found],
    /// The installed programs, once Applications has read them.
    pub programs: &'a [fusionpc_core::uninstall::Program],
    /// The page that is open, whose rows are found first.
    pub here: &'static str,
}

/// What a row of the open page is called in the list; `highlight::title_of` finds the row
/// again from it.
const ON_THIS_PAGE: &str = "on this page";

/// The rows of the open page that match `query`, then what `index` finds, without the same row
/// twice; as many as the list shows.
fn found(index: &[Hit], rows: &[String], here: &'static str, query: &str) -> Vec<Hit> {
    let on_page: Vec<Hit> = rows
        .iter()
        .map(|title| Hit {
            label: format!("{title} \u{b7} {ON_THIS_PAGE}"),
            page: here,
            extra: String::new(),
            setting: None,
            is_page: false,
        })
        .collect();
    let mut list: Vec<Hit> = search::find(&on_page, query).into_iter().cloned().collect();
    let titles: Vec<String> = list
        .iter()
        .filter_map(|h| crate::widgets::highlight::title_of(&h.label).map(str::to_string))
        .collect();
    for hit in search::find(index, query) {
        let same = hit.page == here
            && crate::widgets::highlight::title_of(&hit.label)
                .is_some_and(|t| titles.iter().any(|seen| seen == t));
        if !same {
            list.push(hit.clone());
        }
    }
    list.truncate(search::SHOWN);
    list
}

/// The tabs of Applications, found by their names: the setting says which tab.
const APP_TABS: [(&str, usize); 4] = [
    ("Catalog", crate::apps::CATALOG),
    ("Windows features", crate::apps::FEATURES),
    ("Updates", crate::apps::UPDATES),
    ("Installed apps", crate::apps::INSTALLED),
];

#[derive(Default)]
pub struct SearchBox {
    query: String,
    index: Option<Vec<Hit>>,
}

/// Builds the index from the menu, the settings read now, and `sources`.
pub fn index(sources: &Sources) -> Vec<Hit> {
    let name_of = |tag: &str| crate::menu::label_of(tag).unwrap_or("");
    let mut hits: Vec<Hit> = crate::menu::pages()
        .into_iter()
        .map(|p| Hit::page(p.tag, p.label))
        .collect();
    hits.extend(APP_TABS.iter().map(|(name, tab)| Hit {
        setting: Some(format!("tab:{tab}")),
        ..Hit::page("apps", name)
    }));
    for entry in fusionpc_core::optimizations::read() {
        let extra = format!("{} {}", entry.description, entry.group);
        hits.push(Hit::item(
            "optimizations",
            name_of("optimizations"),
            &entry.name,
            &extra,
            Some(entry.id.to_string()),
        ));
    }
    for row in fusionpc_core::traces::read(&fusionpc_core::registry::SystemRegistry).rows {
        hits.push(Hit::item(
            "privacy",
            name_of("privacy"),
            row.name,
            row.description,
            None,
        ));
    }
    let startup = fusionpc_core::startup::list(
        &fusionpc_core::registry::SystemRegistry,
        &fusionpc_core::scan::system_env,
    );
    for entry in startup {
        hits.push(Hit::item(
            "startup",
            name_of("startup"),
            &entry.name,
            &entry.command,
            Some(entry.name.clone()),
        ));
    }
    // The Windows services Startup offers to start later, from FusionPC's own list.
    for candidate in fusionpc_core::tuning::CANDIDATES {
        hits.push(Hit::item(
            "startup",
            name_of("startup"),
            candidate.display,
            candidate.why,
            None,
        ));
    }
    for program in sources.programs {
        hits.push(Hit {
            setting: Some(format!("tab:{}", crate::apps::INSTALLED)),
            ..Hit::item(
                "apps",
                "Installed apps",
                &program.name,
                &program.publisher,
                None,
            )
        });
    }
    for found in sources.junk {
        hits.push(Hit::item(
            "cleanup",
            name_of("cleanup"),
            &found.name,
            &found.description,
            Some(found.id.clone()),
        ));
    }
    if let Some(findings) = sources.security {
        for (name, about) in fusionpc_core::security::searchable(findings) {
            hits.push(Hit::item(
                "security",
                name_of("security"),
                &name,
                &about,
                None,
            ));
        }
    }
    hits
}

impl SearchBox {
    /// Draws the box, `width` wide. Returns the hit chosen.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        text: &mut Text,
        t: &Theme,
        sources: &Sources,
        width: f32,
    ) -> Option<Hit> {
        let field = TextField::new(&mut self.query, "Find a page or a setting")
            .search()
            .width(width)
            .show(ui, text, t);
        // Ctrl+F, as in a browser: the cursor goes to the box from anywhere.
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::F)) {
            field.request_focus();
        }
        if self.query.trim().is_empty() {
            self.index = None;
            return None;
        }
        let index = self.index.get_or_insert_with(|| index(sources));
        let rows = crate::widgets::highlight::on_page(ui.ctx());
        let found = found(index, &rows, sources.here, &self.query);
        let mut chosen = None;
        let enter = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        if enter {
            chosen = found.first().cloned();
        }
        let escape = ui.input(|i| i.key_pressed(Key::Escape));
        if !found.is_empty() && chosen.is_none() && !escape {
            let at = field.rect.left_bottom() + vec2(0.0, 4.0);
            Area::new(Id::NULL.with("search-suggestions"))
                .order(Order::Foreground)
                .fixed_pos(at)
                .show(ui.ctx(), |ui| {
                    Frame::new()
                        .fill(t.card)
                        .stroke(Stroke::new(1.0, t.border))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::same(4))
                        .show(ui, |ui| {
                            ui.set_width(field.rect.width());
                            for hit in &found {
                                let (rect, response) = ui.allocate_exact_size(
                                    vec2(field.rect.width(), 32.0),
                                    Sense::click(),
                                );
                                if response.hovered() {
                                    ui.painter().rect_filled(
                                        rect,
                                        CornerRadius::same(4),
                                        t.selected,
                                    );
                                }
                                let ink = Ink::new(
                                    t.text,
                                    if response.hovered() {
                                        t.selected
                                    } else {
                                        t.card
                                    },
                                );
                                let room = rect.width() - 16.0;
                                let (label, _) =
                                    text.fit(ui.ctx(), &hit.label, Role::Body, ink, room);
                                let size = text.measure(ui.ctx(), &label, Role::Body, ink, None);
                                let pos =
                                    egui::pos2(rect.left() + 8.0, rect.center().y - size.y / 2.0);
                                text.paint(ui, pos, &label, Role::Body, ink, None);
                                response.widget_info(|| {
                                    egui::WidgetInfo::labeled(egui::Role::Button, true, &hit.label)
                                });
                                if response.clicked() {
                                    chosen = Some(hit.clone());
                                }
                            }
                        });
                });
        }
        if escape || chosen.is_some() {
            self.query.clear();
            self.index = None;
        }
        chosen
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_and_tabs_are_found_by_name() {
        let hits = index(&Sources {
            security: None,
            junk: &[],
            programs: &[],
            here: "home",
        });
        let first = |q: &str| {
            search::find(&hits, q)
                .first()
                .map(|h| (h.page, h.setting.clone()))
        };
        assert_eq!(first("drivers"), Some(("drivers", None)));
        assert_eq!(first("windows feat"), Some(("apps", Some("tab:1".into()))));
        assert_eq!(first("catalog"), Some(("apps", Some("tab:0".into()))));
        // A service Startup offers to start later, from any page.
        assert_eq!(first("downloaded maps"), Some(("startup", None)));
    }

    #[test]
    fn rows_of_the_open_page_come_first_and_lead_back_to_their_row() {
        let index = vec![
            Hit::page("startup", "Startup"),
            Hit::item("startup", "Startup", "Slack", "", None),
            Hit::item("security", "Security", "Smart App Control", "", None),
        ];
        let rows = vec!["Downloaded Maps Manager".to_string(), "Slack".to_string()];
        let labels = |q: &str| {
            found(&index, &rows, "startup", q)
                .into_iter()
                .map(|h| h.label)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            labels("maps"),
            ["Downloaded Maps Manager \u{b7} on this page"]
        );
        // The page's own row once, not again from the index.
        assert_eq!(labels("slack"), ["Slack \u{b7} on this page"]);
        // What is elsewhere is still found, after.
        assert_eq!(labels("smart"), ["Smart App Control \u{b7} Security"]);
        let hit = &found(&index, &rows, "startup", "maps")[0];
        assert_eq!(hit.page, "startup");
        assert_eq!(
            crate::widgets::highlight::title_of(&hit.label),
            Some("Downloaded Maps Manager")
        );
    }
}

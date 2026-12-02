//! The navigation pane, as Windows 11's: the app's name on top, the menu's pages and groups
//! under it (a group opens like a folder, its pages indented), and the footer pages pinned at the
//! bottom with a line above them. The open page is lit with an accent bar; a closed group that
//! holds it is lit instead. The middle scrolls when the window is short; the footer never does.
//!
//! In a narrow window the shell shows only a strip with Back and a menu button ([`rail_button`],
//! [`RAIL`]); the menu button opens this same pane over the page.
//!
//! Keyboard: the pane is one Tab stop. Up and Down (Home, End) move between the items in sight,
//! Right opens a group (or steps into an open one), Left closes it (or steps out to it from one
//! of its pages), and Enter or Space opens a page or opens and closes a group.

use eframe::egui::{
    self, Color32, CornerRadius, Id, Key, Rect, Response, ScrollArea, Sense, Stroke, Ui, pos2, vec2,
};

use super::{State, focus_ring};
use crate::menu::{self, Group, Page};
use crate::text::{Ink, Role, Text};
use crate::theme::{Mode, Theme};

/// The pane's width, and the strip's that stands for it in a narrow window.
pub const WIDTH: f32 = 280.0;
pub const RAIL: f32 = 48.0;

const ITEM: f32 = 36.0;
/// The space between an item's lit shape and the pane's edges, and between items.
const INSET_X: f32 = 4.0;
const INSET_Y: f32 = 2.0;
const ICON_X: f32 = 16.0;
const LABEL_X: f32 = 48.0;
/// How far a group's pages sit in from the group.
const INDENT: f32 = 28.0;
const CHEVRON_DOWN: &str = "\u{E70D}";
const CHEVRON_UP: &str = "\u{E70E}";

/// One line of the pane as it stands: a page or a group, how deep, and in which part.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Line {
    tag: &'static str,
    label: &'static str,
    glyph: &'static str,
    /// The group this is, or the group this page is in.
    group: Option<&'static str>,
    is_group: bool,
    footer: bool,
}

impl Line {
    fn page(p: &Page, group: Option<&'static str>, footer: bool) -> Self {
        Self {
            tag: p.tag,
            label: p.label,
            glyph: p.glyph,
            group,
            is_group: false,
            footer,
        }
    }

    fn group(g: &Group) -> Self {
        Self {
            tag: g.tag,
            label: g.label,
            glyph: g.glyph,
            group: Some(g.tag),
            is_group: true,
            footer: false,
        }
    }

    fn indented(&self) -> bool {
        self.group.is_some() && !self.is_group
    }
}

/// The lines in sight, top to bottom: a group's pages only while it is open.
fn lines(expanded: &[&str], dev: bool, admin: bool) -> Vec<Line> {
    let mut out: Vec<Line> = menu::TOP
        .iter()
        .map(|p| Line::page(p, None, false))
        .collect();
    for g in &menu::GROUPS {
        out.push(Line::group(g));
        if expanded.contains(&g.tag) {
            out.extend(g.pages.iter().map(|p| Line::page(p, Some(g.tag), false)));
        }
    }
    out.extend(
        menu::AFTER_GROUPS
            .iter()
            .map(|p| Line::page(p, None, false)),
    );
    let extra: &[Page] = if dev { &menu::DEV } else { &[] };
    let first: &[Page] = if admin {
        std::slice::from_ref(&menu::ADMIN)
    } else {
        &[]
    };
    out.extend(
        first
            .iter()
            .chain(menu::FOOTER.iter())
            .chain(extra)
            .map(|p| Line::page(p, None, true)),
    );
    out
}

/// What a key does on line `at`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Move {
    Focus(usize),
    Open(&'static str),
    Close(&'static str),
    Stay,
}

fn on_key(lines: &[Line], at: usize, key: Key, expanded: &[&str]) -> Move {
    let Some(line) = lines.get(at) else {
        return Move::Stay;
    };
    let last = lines.len().saturating_sub(1);
    match key {
        Key::ArrowDown if at < last => Move::Focus(at + 1),
        Key::ArrowUp if at > 0 => Move::Focus(at - 1),
        Key::Home => Move::Focus(0),
        Key::End => Move::Focus(last),
        Key::ArrowRight if line.is_group => {
            if expanded.contains(&line.tag) {
                Move::Focus((at + 1).min(last))
            } else {
                Move::Open(line.tag)
            }
        }
        Key::ArrowLeft if line.is_group && expanded.contains(&line.tag) => Move::Close(line.tag),
        Key::ArrowLeft if line.indented() => lines
            .iter()
            .position(|l| l.is_group && Some(l.tag) == line.group)
            .map_or(Move::Stay, Move::Focus),
        _ => Move::Stay,
    }
}

/// The pane. `open` is the open page's tag; `expanded` holds the open groups' tags.
pub struct Nav<'a> {
    open: &'a mut &'static str,
    expanded: &'a mut Vec<&'static str>,
    dev: bool,
    admin: Option<&'a mut bool>,
    back: Option<(&'a mut bool, bool)>,
    /// A short word in a pill on one page's line (its tag, the word): "Update" on About.
    badge: Option<(&'static str, &'a str)>,
}

impl<'a> Nav<'a> {
    pub fn new(open: &'a mut &'static str, expanded: &'a mut Vec<&'static str>) -> Self {
        Self {
            open,
            expanded,
            dev: false,
            admin: None,
            back: None,
            badge: None,
        }
    }

    /// Puts `word` in a small pill at the end of the line of the page `tag`, and adds it to what
    /// a screen reader hears for that line.
    pub fn badge(mut self, tag: &'static str, word: &'a str) -> Self {
        self.badge = Some((tag, word));
        self
    }

    /// Shows the back arrow before the app's name; pressing it sets `pressed`. Greyed out when
    /// there is no page to go back to (`enabled` false), so the name never moves.
    pub fn back(mut self, pressed: &'a mut bool, enabled: bool) -> Self {
        self.back = Some((pressed, enabled));
        self
    }

    /// Shows "Run as administrator" at the top of the footer; pressing it sets `pressed`.
    pub fn admin(mut self, pressed: &'a mut bool) -> Self {
        self.admin = Some(pressed);
        self
    }

    /// Adds the pages for checking the controls after the footer.
    pub fn dev(mut self, dev: bool) -> Self {
        self.dev = dev;
        self
    }

    /// Fills `ui`, which is the pane. `changed()` on the response says another page opened.
    pub fn show(self, ui: &mut Ui, text: &mut Text, t: &Theme) -> Response {
        let ctx = ui.ctx().clone();
        let id = ui.make_persistent_id("nav");
        let line_id = |tag: &str| id.with(("line", tag));
        let before = *self.open;
        let all = lines(self.expanded, self.dev, self.admin.is_some());

        // Keys: the line with focus moves it, opens or closes groups.
        let focused = all
            .iter()
            .position(|l| ctx.memory(|m| m.has_focus(line_id(l.tag))));
        let roving_key = id.with("roving");
        if let Some(at) = focused {
            if let Some(line) = all.get(at) {
                ctx.memory_mut(|m| {
                    m.set_focus_lock_filter(
                        line_id(line.tag),
                        egui::EventFilter {
                            horizontal_arrows: true,
                            vertical_arrows: true,
                            ..Default::default()
                        },
                    )
                });
            }
            let pressed = ui.input(|i| {
                [
                    Key::ArrowUp,
                    Key::ArrowDown,
                    Key::ArrowLeft,
                    Key::ArrowRight,
                    Key::Home,
                    Key::End,
                ]
                .into_iter()
                .find(|&k| i.key_pressed(k))
            });
            if let Some(key) = pressed {
                match on_key(&all, at, key, self.expanded) {
                    Move::Focus(next) => {
                        if let Some(line) = all.get(next) {
                            ctx.memory_mut(|m| m.request_focus(line_id(line.tag)));
                            ctx.data_mut(|d| d.insert_temp(roving_key, line.tag));
                        }
                    }
                    Move::Open(tag) => self.expanded.push(tag),
                    Move::Close(tag) => self.expanded.retain(|g| *g != tag),
                    Move::Stay => {}
                }
            }
        } else {
            ctx.data_mut(|d| d.remove::<&'static str>(roving_key));
        }
        let all = lines(self.expanded, self.dev, self.admin.is_some());
        // The one line Tab reaches: where the arrows went, else the lit one.
        let roving: &str = ctx
            .data(|d| d.get_temp::<&'static str>(roving_key))
            .filter(|tag| all.iter().any(|l| l.tag == *tag))
            .unwrap_or_else(|| lit_tag(&all, self.open, self.expanded));

        ui.add_space(12.0);
        let back = self.back;
        ui.horizontal(|ui| {
            let ink = Ink::new(t.text, t.pane);
            match back {
                Some((pressed, enabled)) => {
                    ui.add_space(4.0);
                    let response =
                        rail_button(ui, text, t, BACK, "Back", "Back (Alt+Left)", enabled);
                    if response.clicked() {
                        *pressed = true;
                    }
                    ui.add_space(4.0);
                }
                None => ui.add_space(ICON_X),
            }
            text.label(ui, "FusionPC", Role::BodyStrong, ink, None);
        });
        ui.add_space(16.0);

        let footer: Vec<Line> = all.iter().copied().filter(|l| l.footer).collect();
        let body: Vec<Line> = all.iter().copied().filter(|l| !l.footer).collect();
        let footer_height = footer.len() as f32 * ITEM + 9.0 + 8.0;
        let mut clicked: Option<Line> = None;
        let mut rects = Rect::NOTHING;
        let mut draw = |ui: &mut Ui, text: &mut Text, line: &Line| {
            let lit = lit_tag(&all, self.open, self.expanded) == line.tag;
            let expanded = line.is_group.then(|| self.expanded.contains(&line.tag));
            let sense = if line.tag == roving {
                Sense::click()
            } else {
                Sense::CLICK
            };
            let badge = self
                .badge
                .filter(|(tag, _)| *tag == line.tag)
                .map(|(_, word)| word);
            let r = item(
                ui,
                text,
                t,
                line_id(line.tag),
                sense,
                line,
                lit,
                expanded,
                badge,
            );
            rects = rects.union(r.rect);
            if r.clicked() {
                clicked = Some(*line);
            }
        };
        // A solid bar, not egui's one that shows only under the pointer: a short window hides the
        // last pages below the fold, and the bar is what says so.
        ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
        ScrollArea::vertical()
            .id_salt(id.with("scroll"))
            .max_height((ui.available_height() - footer_height).max(ITEM))
            .auto_shrink([false, true])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for line in &body {
                    draw(ui, text, line);
                }
            });
        // The footer sits at the bottom whatever the middle holds.
        let room = ui.available_height() - footer_height;
        if room > 0.0 {
            ui.add_space(room);
        }
        let (sep, _) = ui.allocate_exact_size(vec2(ui.available_width(), 9.0), Sense::hover());
        ui.painter().hline(
            sep.x_range().shrink(ICON_X),
            sep.center().y,
            Stroke::new(1.0, t.border_strong()),
        );
        ui.spacing_mut().item_spacing.y = 0.0;
        for line in &footer {
            draw(ui, text, line);
        }

        if let Some(line) = clicked {
            if line.is_group {
                if self.expanded.contains(&line.tag) {
                    self.expanded.retain(|g| *g != line.tag);
                } else {
                    self.expanded.push(line.tag);
                }
            } else if line.tag == menu::ADMIN.tag {
                if let Some(pressed) = self.admin {
                    *pressed = true;
                }
            } else {
                *self.open = line.tag;
            }
        }
        let mut response = ui.interact(rects, id, Sense::hover());
        if *self.open != before {
            response.mark_changed();
        }
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Tree, true, "Menu"));
        response
    }
}

/// The line that shows as chosen: the open page, or the closed group that holds it.
/// The glyphs of the back arrow and the menu button.
pub const BACK: &str = "\u{E72B}";
pub const MENU: &str = "\u{E700}";

/// A small square button of the pane, such as Back, or the menu button of the strip a narrow
/// window shows instead of the pane: a glyph, its name for screen readers, and its tooltip.
/// Greyed out when not `enabled`, but kept in its place.
pub fn rail_button(
    ui: &mut Ui,
    text: &mut Text,
    t: &Theme,
    glyph: &str,
    name: &str,
    tip: &str,
    enabled: bool,
) -> Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(vec2(36.0, 28.0), sense);
    if enabled && response.hovered() {
        ui.painter().rect_filled(rect, 4.0, t.selected);
    }
    focus_ring(ui, &response, rect, 4, t);
    let shade = if enabled {
        t.text
    } else {
        t.secondary.gamma_multiply(0.5)
    };
    let ink = Ink::new(shade, t.pane);
    let size = text.measure(ui.ctx(), glyph, Role::Icon, ink, None);
    text.paint(ui, rect.center() - size / 2.0, glyph, Role::Icon, ink, None);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, name));
    super::Tooltip::new(tip)
        .silent()
        .show(ui, &response, text, t);
    response
}

fn lit_tag(lines: &[Line], open: &str, expanded: &[&str]) -> &'static str {
    // A page in sight (the dev pages too), else what the menu makes of it.
    let chosen = if lines.iter().any(|l| !l.is_group && l.tag == open) {
        open
    } else {
        menu::chosen(open)
    };
    if let Some(page) = lines.iter().find(|l| !l.is_group && l.tag == chosen) {
        return page.tag;
    }
    menu::GROUPS
        .iter()
        .find(|g| menu::holds(g, chosen) && !expanded.contains(&g.tag))
        .map_or("home", |g| g.tag)
}

#[allow(clippy::too_many_arguments)]
fn item(
    ui: &mut Ui,
    text: &mut Text,
    t: &Theme,
    id: Id,
    sense: Sense,
    line: &Line,
    lit: bool,
    expanded: Option<bool>,
    badge: Option<&str>,
) -> Response {
    let ctx = ui.ctx().clone();
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ITEM), Sense::hover());
    let response = ui.interact(rect, id, sense);
    let shape = rect.shrink2(vec2(INSET_X, INSET_Y));
    let state = State::of(&response, true);
    let fill = fill(t, lit, state);
    if fill != Color32::TRANSPARENT {
        ui.painter().rect_filled(shape, CornerRadius::same(4), fill);
    }
    if lit {
        let bar =
            Rect::from_center_size(pos2(shape.left() + 1.5, shape.center().y), vec2(3.0, 16.0));
        ui.painter()
            .rect_filled(bar, CornerRadius::same(2), t.accent);
    }
    focus_ring(ui, &response, shape, 4, t);
    let ground = if fill == Color32::TRANSPARENT {
        t.pane
    } else {
        fill
    };
    // High contrast lights in cyan, which takes black text.
    let fg = if fill != Color32::TRANSPARENT && t.mode == Mode::HighContrast {
        t.on_accent
    } else {
        t.text
    };
    let ink = Ink::new(fg, ground);
    let indent = if line.indented() { INDENT } else { 0.0 };
    let icon = text.measure(&ctx, line.glyph, Role::Icon, ink, None);
    let y = rect.center().y;
    text.paint(
        ui,
        pos2(rect.left() + ICON_X + indent, y - icon.y / 2.0),
        line.glyph,
        Role::Icon,
        ink,
        None,
    );
    let label = text.measure(&ctx, line.label, Role::Body, ink, None);
    text.paint(
        ui,
        pos2(rect.left() + LABEL_X + indent, y - label.y / 2.0),
        line.label,
        Role::Body,
        ink,
        None,
    );
    if let Some(open) = expanded {
        let glyph = if open { CHEVRON_UP } else { CHEVRON_DOWN };
        let size = text.measure(&ctx, glyph, Role::IconSmall, ink, None);
        text.paint(
            ui,
            pos2(shape.right() - 12.0 - size.x, y - size.y / 2.0),
            glyph,
            Role::IconSmall,
            ink,
            None,
        );
    }
    if let Some(word) = badge {
        // A pill in the accent colour where a group's chevron would be; footer pages have none.
        let on = Ink::new(t.on_accent, t.accent);
        let size = text.measure(&ctx, word, Role::Caption, on, None);
        let pill = Rect::from_min_size(
            pos2(shape.right() - 8.0 - size.x - 12.0, y - 10.0),
            vec2(size.x + 12.0, 20.0),
        );
        ui.painter()
            .rect_filled(pill, CornerRadius::same(10), t.accent);
        text.paint(
            ui,
            pos2(pill.left() + 6.0, y - size.y / 2.0),
            word,
            Role::Caption,
            on,
            None,
        );
    }
    let name = match badge {
        Some(word) => format!("{}, {word}", line.label),
        None => line.label.to_string(),
    };
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TreeItem, true, &name));
    ctx.accesskit_node_builder(id, |node| {
        node.set_selected(lit);
        if let Some(open) = expanded {
            node.set_expanded(open);
        }
    });
    response
}

/// An item's fill: the selection colour when lit, a shade under the pointer.
fn fill(t: &Theme, lit: bool, state: State) -> Color32 {
    match (lit, state) {
        (true, _) | (_, State::Hover | State::Pressed) if t.mode == Mode::HighContrast => {
            t.selected
        }
        (true, State::Pressed) | (false, State::Pressed) => super::mix(t.pane, t.text, 0.08),
        (true, _) | (false, State::Hover) => t.selected,
        _ => Color32::TRANSPARENT,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::contrast;
    use eframe::egui::accesskit;

    fn tags(lines: &[Line]) -> Vec<&'static str> {
        lines.iter().map(|l| l.tag).collect()
    }

    #[test]
    fn a_group_shows_its_pages_only_while_open() {
        let closed = lines(&[], false, false);
        assert!(!tags(&closed).contains(&"disk"));
        assert!(tags(&closed).contains(&"group-speed"));
        assert!(!tags(&closed).contains(&"gallery"));
        let open = lines(&["group-speed"], true, false);
        let at = |tag| tags(&open).iter().position(|t| *t == tag);
        assert_eq!(at("startup"), at("group-speed").map(|i| i + 1));
        assert!(
            open.iter()
                .find(|l| l.tag == "disk")
                .is_some_and(Line::indented)
        );
        assert!(
            open.iter()
                .find(|l| l.tag == "about")
                .is_some_and(|l| l.footer)
        );
        assert_eq!(tags(&open).last(), Some(&"gallery"));
    }

    #[test]
    fn the_keys_move_open_and_close() {
        let ex = ["group-speed"];
        let all = lines(&ex, false, false);
        let at = |tag| all.iter().position(|l| l.tag == tag).unwrap_or(usize::MAX);
        assert_eq!(on_key(&all, 0, Key::ArrowDown, &ex), Move::Focus(1));
        assert_eq!(on_key(&all, 0, Key::ArrowUp, &ex), Move::Stay, "no wrap");
        assert_eq!(on_key(&all, 3, Key::End, &ex), Move::Focus(all.len() - 1));
        assert_eq!(
            on_key(&all, at("group-clean"), Key::ArrowRight, &ex),
            Move::Open("group-clean")
        );
        assert_eq!(
            on_key(&all, at("group-speed"), Key::ArrowRight, &ex),
            Move::Focus(at("startup")),
            "into an open group"
        );
        assert_eq!(
            on_key(&all, at("group-speed"), Key::ArrowLeft, &ex),
            Move::Close("group-speed")
        );
        assert_eq!(
            on_key(&all, at("disk"), Key::ArrowLeft, &ex),
            Move::Focus(at("group-speed")),
            "out to the group"
        );
        assert_eq!(on_key(&all, at("home"), Key::ArrowLeft, &ex), Move::Stay);
    }

    #[test]
    fn a_closed_group_is_lit_for_its_open_page() {
        let open = lines(&["group-speed"], false, false);
        assert_eq!(lit_tag(&open, "disk", &["group-speed"]), "disk");
        let closed = lines(&[], false, false);
        assert_eq!(lit_tag(&closed, "disk", &[]), "group-speed");
        assert_eq!(lit_tag(&closed, "nowhere", &[]), "home");
        assert_eq!(lit_tag(&closed, "about", &[]), "about");
        let dev = lines(&[], true, false);
        assert_eq!(
            lit_tag(&dev, "gallery", &[]),
            "gallery",
            "a dev page lights itself"
        );
    }

    #[test]
    fn run_as_administrator_tops_the_footer_only_when_asked_for_and_is_never_lit() {
        let without = lines(&[], false, false);
        assert!(without.iter().all(|l| l.tag != menu::ADMIN.tag));
        let with = lines(&[], false, true);
        let first_footer = with.iter().find(|l| l.footer).expect("a footer");
        assert_eq!(first_footer.tag, menu::ADMIN.tag);
        assert_eq!(with.len(), without.len() + 1);
        assert!(!menu::is_page(menu::ADMIN.tag), "not a page to open");
        assert_eq!(lit_tag(&with, "home", &[]), "home");
    }

    #[test]
    fn lit_and_hovered_items_can_be_read() {
        let blue = crate::theme::WINDOWS_BLUE;
        for t in [
            Theme::light(blue),
            Theme::dark(blue),
            Theme::high_contrast(),
        ] {
            for (lit, state) in [
                (true, State::Rest),
                (false, State::Hover),
                (true, State::Pressed),
            ] {
                let f = fill(&t, lit, state);
                assert_ne!(f, Color32::TRANSPARENT);
                let fg = if t.mode == Mode::HighContrast {
                    t.on_accent
                } else {
                    t.text
                };
                assert!(contrast(fg, f) >= 4.5, "{:?} {lit} {state:?}", t.mode);
            }
            assert_eq!(fill(&t, false, State::Rest), Color32::TRANSPARENT);
        }
    }

    /// The labels of the menu's lines in one AccessKit frame, with or without a badge on About.
    fn heard(badge: Option<&str>) -> Vec<String> {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let t = Theme::light(crate::theme::WINDOWS_BLUE);
        let mut text = Text::new();
        let mut open = "home";
        let mut expanded = Vec::new();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(280.0, 1200.0))),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            let mut nav = Nav::new(&mut open, &mut expanded);
            if let Some(word) = badge {
                nav = nav.badge("about", word);
            }
            nav.show(ui, &mut text, &t);
        });
        out.textures_delta.clear();
        let tree = out.platform_output.accesskit_update.expect("a tree");
        tree.nodes
            .iter()
            .filter(|(_, n)| n.role() == accesskit::Role::TreeItem)
            .filter_map(|(_, n)| n.label().map(str::to_string))
            .collect()
    }

    #[test]
    fn a_badge_marks_only_its_own_line_and_is_read_out() {
        let plain = heard(None);
        assert!(plain.iter().any(|l| l == "About"), "{plain:?}");
        let marked = heard(Some("Update"));
        assert!(marked.iter().any(|l| l == "About, Update"), "{marked:?}");
        assert!(!marked.iter().any(|l| l == "About"), "{marked:?}");
        assert_eq!(
            marked.iter().filter(|l| l.contains("Update")).count(),
            1,
            "{marked:?}"
        );
        assert_eq!(plain.len(), marked.len(), "no line comes or goes");
    }

    /// One AccessKit frame: a tree named Menu, groups saying whether they are open, the open
    /// page selected, and one keyboard stop.
    #[test]
    fn screen_readers_hear_the_menu_as_a_tree() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let t = Theme::light(crate::theme::WINDOWS_BLUE);
        let mut text = Text::new();
        let mut open = "disk";
        let mut expanded = vec!["group-speed"];
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(280.0, 1200.0))),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            Nav::new(&mut open, &mut expanded).show(ui, &mut text, &t);
        });
        // No renderer here takes the text textures; dropping them unread is the point.
        out.textures_delta.clear();
        let tree = out.platform_output.accesskit_update.expect("a tree");
        let node = |label: &str| {
            tree.nodes
                .iter()
                .find(|(_, n)| n.role() == accesskit::Role::TreeItem && n.label() == Some(label))
                .map(|(_, n)| n.clone())
        };
        assert!(
            tree.nodes
                .iter()
                .any(|(_, n)| n.role() == accesskit::Role::Tree)
        );
        assert_eq!(node("Disk").and_then(|n| n.is_selected()), Some(true));
        assert_eq!(node("Overview").and_then(|n| n.is_selected()), Some(false));
        assert_eq!(node("Speed").and_then(|n| n.is_expanded()), Some(true));
        assert_eq!(node("Clean up").and_then(|n| n.is_expanded()), Some(false));
        assert!(node("About").is_some(), "the footer");
        let stops = tree
            .nodes
            .iter()
            .filter(|(_, n)| {
                n.role() == accesskit::Role::TreeItem && n.supports_action(accesskit::Action::Focus)
            })
            .count();
        assert_eq!(stops, 1, "the pane is one keyboard stop");
    }
}

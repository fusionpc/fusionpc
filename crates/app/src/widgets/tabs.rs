//! A tab bar, as in Windows Settings: each tab an icon and a name, the open one in bold with a
//! short accent line under it. A click opens a tab. From the keyboard the bar is one stop:
//! Tab reaches the open tab, the arrow keys (and Home, End) move between tabs, and Enter or
//! Space opens the one with focus.

use eframe::egui::{
    self, Color32, CornerRadius, Id, Key, Layout, Rect, Response, Sense, Stroke, StrokeKind, Ui,
    UiBuilder, pos2, vec2,
};

use super::{State, focus_ring};
use crate::text::{Ink, Role, Text};
use crate::theme::{Mode, Theme, mix};

const HEIGHT: f32 = 32.0;
const PAD_X: f32 = 11.0;
const ICON_GAP: f32 = 8.0;
const SPACING: f32 = 4.0;
/// The accent line under the open tab, and the space above it.
const LINE: egui::Vec2 = egui::Vec2::new(16.0, 3.0);
const LINE_GAP: f32 = 2.0;

pub struct Tabs<'a> {
    id_salt: &'a str,
    open: &'a mut usize,
    tabs: &'a [(&'a str, &'a str)],
}

impl<'a> Tabs<'a> {
    /// `tabs` are (glyph, name) pairs; `open` is the index of the open tab (one outside the list
    /// leaves none open). `id_salt` tells bars on one page apart.
    pub fn new(id_salt: &'a str, open: &'a mut usize, tabs: &'a [(&'a str, &'a str)]) -> Self {
        Self {
            id_salt,
            open,
            tabs,
        }
    }

    /// `changed()` on the response says another tab was opened.
    pub fn show(self, ui: &mut Ui, text: &mut Text, t: &Theme) -> Response {
        let id = ui.make_persistent_id(self.id_salt);
        let count = self.tabs.len();
        let ctx = ui.ctx().clone();
        // The tab that takes keyboard focus: the one the arrows reached, else the open one.
        let roving_key = id.with("roving");
        let tab_id = |i: usize| id.with(("tab", i));
        let focused = (0..count).find(|&i| ctx.memory(|m| m.has_focus(tab_id(i))));
        let roving = focused
            .or(ctx.data(|d| d.get_temp::<usize>(roving_key)))
            .filter(|&i| i < count)
            .unwrap_or_else(|| (*self.open).min(count.saturating_sub(1)));
        if let Some(at) = focused {
            ctx.memory_mut(|m| {
                m.set_focus_lock_filter(
                    tab_id(at),
                    egui::EventFilter {
                        horizontal_arrows: true,
                        ..Default::default()
                    },
                )
            });
            let moved = ui.input(|i| {
                [Key::ArrowLeft, Key::ArrowRight, Key::Home, Key::End]
                    .into_iter()
                    .find(|&k| i.key_pressed(k))
            });
            if let Some(key) = moved {
                let next = step(at, count, key);
                ctx.memory_mut(|m| m.request_focus(tab_id(next)));
                ctx.data_mut(|d| d.insert_temp(roving_key, next));
            }
        } else {
            ctx.data_mut(|d| d.remove::<usize>(roving_key));
        }

        let before = *self.open;
        let mut bar = Rect::NOTHING;
        // The first icon lines up with the page's text, so the bar starts one padding to the
        // left of the column; only the space right of the column's edge is taken from the page,
        // or what follows would move left too.
        let start = ui.cursor().min;
        // Tabs that do not fit on one line (a narrow window, large text) go on to the next, so
        // the bar never pushes the page wider than the window.
        let line = HEIGHT + LINE_GAP + LINE.y;
        let room = Rect::from_min_size(
            start - vec2(PAD_X, 0.0),
            vec2(ui.available_width() + PAD_X, line * count.max(1) as f32),
        );
        let mut strip = ui.new_child(
            UiBuilder::new()
                .max_rect(room)
                .layout(Layout::left_to_right(egui::Align::Min).with_main_wrap(true)),
        );
        {
            let ui = &mut strip;
            ui.spacing_mut().item_spacing.x = SPACING;
            for (index, &(glyph, name)) in self.tabs.iter().enumerate() {
                let is_open = index == *self.open;
                let sense = if index == roving {
                    Sense::click()
                } else {
                    Sense::CLICK
                };
                let r = tab(ui, text, t, tab_id(index), sense, glyph, name, is_open);
                bar = bar.union(r.rect);
                if r.clicked() {
                    *self.open = index;
                }
            }
        }
        let used = strip.min_rect();
        ui.allocate_exact_size(
            vec2(
                (used.right() - start.x).clamp(0.0, ui.available_width()),
                used.height(),
            ),
            Sense::hover(),
        );
        let mut response = ui.interact(bar, id, Sense::hover());
        if *self.open != before {
            response.mark_changed();
        }
        response.widget_info(|| egui::WidgetInfo::new(egui::Role::TabList));
        response
    }
}

/// Where the arrow keys go from tab `at` of `count`: round the ends, as in Windows.
fn step(at: usize, count: usize, key: Key) -> usize {
    if count == 0 {
        return 0;
    }
    let at = at.min(count - 1);
    match key {
        Key::ArrowLeft => at.checked_sub(1).unwrap_or(count - 1),
        Key::ArrowRight => (at + 1) % count,
        Key::Home => 0,
        Key::End => count - 1,
        _ => at,
    }
}

/// One tab, sized for its name in bold so the bar does not shift when another tab opens.
#[allow(clippy::too_many_arguments)]
fn tab(
    ui: &mut Ui,
    text: &mut Text,
    t: &Theme,
    id: Id,
    sense: Sense,
    glyph: &str,
    name: &str,
    open: bool,
) -> Response {
    let ctx = ui.ctx().clone();
    let probe = Ink::new(t.text, t.window);
    let icon = text.measure(&ctx, glyph, Role::Icon, probe, None);
    let widest = text.measure(&ctx, name, Role::BodyStrong, probe, None);
    let face = vec2(PAD_X * 2.0 + icon.x + ICON_GAP + widest.x, HEIGHT);
    let (rect, _) =
        ui.allocate_exact_size(vec2(face.x, HEIGHT + LINE_GAP + LINE.y), Sense::hover());
    let button = Rect::from_min_size(rect.min, face);
    let response = ui.interact(button, id, sense);
    let fill = fill(t, State::of(&response, true));
    let border = if t.mode == Mode::HighContrast && response.hovered() {
        t.selected
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect(
        button,
        CornerRadius::same(4),
        fill,
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
    focus_ring(ui, &response, button, 4, t);
    let ground = if fill == Color32::TRANSPARENT {
        t.window
    } else {
        fill
    };
    let ink = Ink::new(t.text, ground);
    let role = if open { Role::BodyStrong } else { Role::Body };
    let label = text.measure(&ctx, name, role, ink, None);
    let x = button.left() + PAD_X;
    let y = button.center().y;
    text.paint(ui, pos2(x, y - icon.y / 2.0), glyph, Role::Icon, ink, None);
    let at = pos2(x + icon.x + ICON_GAP, y - label.y / 2.0);
    text.paint(ui, at, name, role, ink, None);
    if open {
        let line = Rect::from_center_size(
            pos2(button.center().x, button.bottom() + LINE_GAP + LINE.y / 2.0),
            LINE,
        );
        ui.painter()
            .rect_filled(line, CornerRadius::same(2), t.accent);
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Tab, true, name));
    // A tab is selected, not pressed: what Windows' screen readers announce for an open tab.
    ctx.accesskit_node_builder(id, |node| node.set_selected(open));
    response
}

/// The tab's fill: none at rest, as Windows' subtle buttons; a light shade under the pointer.
fn fill(t: &Theme, state: State) -> Color32 {
    if t.mode == Mode::HighContrast {
        return Color32::TRANSPARENT;
    }
    match state {
        State::Hover => mix(t.window, t.text, 0.05),
        State::Pressed => mix(t.window, t.text, 0.08),
        State::Rest | State::Disabled => Color32::TRANSPARENT,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::contrast;
    use eframe::egui::accesskit;

    #[test]
    fn the_arrows_go_round_the_ends() {
        assert_eq!(step(0, 3, Key::ArrowRight), 1);
        assert_eq!(step(2, 3, Key::ArrowRight), 0);
        assert_eq!(step(0, 3, Key::ArrowLeft), 2);
        assert_eq!(step(1, 3, Key::Home), 0);
        assert_eq!(step(1, 3, Key::End), 2);
        assert_eq!(step(7, 3, Key::ArrowLeft), 1, "a lost index comes back in");
        assert_eq!(step(0, 0, Key::ArrowRight), 0, "no tabs");
    }

    #[test]
    fn a_hovered_tab_shows_and_its_text_stays_readable() {
        let blue = Color32::from_rgb(0x00, 0x78, 0xD7);
        for t in [Theme::light(blue), Theme::dark(blue)] {
            for state in [State::Hover, State::Pressed] {
                let f = fill(&t, state);
                assert_ne!(f, t.window, "{:?} {state:?}", t.mode);
                assert!(contrast(t.text, f) >= 4.5, "{:?} {state:?}", t.mode);
            }
            assert!(contrast(t.accent, t.window) >= 3.0, "{:?} line", t.mode);
        }
    }

    /// One frame with AccessKit on: a tab list holding every tab by name, the open one selected,
    /// and only one of them a keyboard stop.
    #[test]
    fn screen_readers_hear_each_tab_and_which_is_open() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let t = Theme::light(Color32::from_rgb(0x00, 0x78, 0xD7));
        let mut text = Text::new();
        let mut open = 1;
        let tabs = [
            ("\u{E71D}", "Installed"),
            ("\u{E777}", "Updates"),
            ("\u{E719}", "Catalog"),
        ];
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0))),
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| {
            Tabs::new("apps", &mut open, &tabs).show(ui, &mut text, &t);
        });
        // No renderer here takes the text textures; dropping them unread is the point.
        out.textures_delta.clear();
        let update = out.platform_output.accesskit_update.expect("a tree");
        let found: Vec<(String, Option<bool>)> = update
            .nodes
            .iter()
            .filter(|(_, n)| n.role() == accesskit::Role::Tab)
            .map(|(_, n)| (n.label().unwrap_or_default().to_string(), n.is_selected()))
            .collect();
        assert_eq!(
            found,
            [
                ("Installed".to_string(), Some(false)),
                ("Updates".to_string(), Some(true)),
                ("Catalog".to_string(), Some(false)),
            ]
        );
        assert!(
            update
                .nodes
                .iter()
                .any(|(_, n)| n.role() == accesskit::Role::TabList)
        );
        let stops = update
            .nodes
            .iter()
            .filter(|(_, n)| {
                n.role() == accesskit::Role::Tab && n.supports_action(accesskit::Action::Focus)
            })
            .count();
        assert_eq!(stops, 1, "the bar is one keyboard stop");
    }
}

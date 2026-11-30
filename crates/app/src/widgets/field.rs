//! The drop-down list (pick one of a list that would not fit as radio buttons) and the text and
//! search fields, as Windows 11 draws them. Field text is egui's own (in Segoe UI from Windows);
//! everything else is DirectWrite.

use eframe::egui::{
    self, Color32, CornerRadius, Frame, Key, Margin, Popup, PopupCloseBehavior, Rect, Response,
    RichText, Sense, Stroke, StrokeKind, TextEdit, Ui, pos2, vec2,
};

use super::{State, focus_ring};
use crate::text::{Ink, Role, Text};
use crate::theme::{Mode, Theme, mix};

const HEIGHT: f32 = 32.0;
const PAD_X: f32 = 11.0;
const CHEVRON: &str = "\u{E70D}";
const SEARCH: &str = "\u{E721}";
const CLEAR: &str = "\u{E711}";

/// A drop-down list. `selected` is the index of the chosen option; one outside the list shows an
/// empty field rather than failing.
pub struct DropDown<'a> {
    id_salt: &'a str,
    selected: &'a mut usize,
    options: &'a [&'a str],
    name: &'a str,
    width: f32,
    enabled: bool,
}

impl<'a> DropDown<'a> {
    /// `id_salt` tells drop-downs on one page apart.
    pub fn new(id_salt: &'a str, selected: &'a mut usize, options: &'a [&'a str]) -> Self {
        Self {
            id_salt,
            selected,
            options,
            name: "",
            width: 200.0,
            enabled: true,
        }
    }

    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// What a screen reader calls it: what is being chosen, such as the row's title.
    pub fn name(mut self, name: &'a str) -> Self {
        self.name = name;
        self
    }

    /// Shows the field and, while open, the list under it. `changed()` on the response says a
    /// new option was picked, with the mouse or with the arrow keys on the closed field.
    pub fn show(self, ui: &mut Ui, text: &mut Text, t: &Theme) -> Response {
        let sense = if self.enabled {
            Sense::click()
        } else {
            Sense::hover()
        };
        let id = ui.make_persistent_id(self.id_salt);
        // As wide as asked, and wide enough for the longest option beside the chevron, as
        // Windows' own drop-downs: no option runs under the chevron.
        let ctx = ui.ctx().clone();
        let measure_ink = Ink::new(t.text, t.card);
        let widest = self
            .options
            .iter()
            .map(|option| text.measure(&ctx, option, Role::Body, measure_ink, None).x)
            .fold(0.0, f32::max);
        let chevron_room = text.measure(&ctx, CHEVRON, Role::Icon, measure_ink, None).x;
        let width = self.width.max(PAD_X + widest + 12.0 + chevron_room + PAD_X);
        let rect = ui.allocate_space(vec2(width, HEIGHT)).1;
        let mut response = ui.interact(rect, id, sense);
        let popup_id = id.with("list");
        let open = Popup::is_id_open(ui.ctx(), popup_id);

        // Up and down on the closed field move the choice, as in Windows.
        let before = *self.selected;
        if response.has_focus() && !open && !self.options.is_empty() {
            let (down, up) =
                ui.input(|i| (i.key_pressed(Key::ArrowDown), i.key_pressed(Key::ArrowUp)));
            if down {
                *self.selected = step(*self.selected, self.options.len(), true);
            } else if up {
                *self.selected = step(*self.selected, self.options.len(), false);
            }
        }

        let state = if open {
            State::Pressed
        } else {
            State::of(&response, self.enabled)
        };
        let c = field_colors(t, state);
        ui.painter().rect(
            rect,
            CornerRadius::same(4),
            c.fill,
            Stroke::new(1.0, c.border),
            StrokeKind::Inside,
        );
        focus_ring(ui, &response, rect, 4, t);
        let ink = Ink::new(c.text, c.fill);
        let chosen = self.options.get(*self.selected).copied().unwrap_or("");
        let size = text.measure(ui.ctx(), chosen, Role::Body, ink, None);
        text.paint(
            ui,
            pos2(rect.left() + PAD_X, rect.center().y - size.y / 2.0),
            chosen,
            Role::Body,
            ink,
            None,
        );
        let chevron_ink = Ink::new(if self.enabled { t.secondary } else { c.text }, c.fill);
        let chevron = text.measure(ui.ctx(), CHEVRON, Role::Icon, chevron_ink, None);
        text.paint(
            ui,
            pos2(
                rect.right() - PAD_X - chevron.x,
                rect.center().y - chevron.y / 2.0,
            ),
            CHEVRON,
            Role::Icon,
            chevron_ink,
            None,
        );

        let popup = Popup::menu(&response)
            .id(popup_id)
            .width(rect.width())
            .gap(4.0)
            .close_behavior(PopupCloseBehavior::CloseOnClick)
            .frame(
                Frame::new()
                    .fill(t.card)
                    .stroke(Stroke::new(1.0, t.border_strong()))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::same(4)),
            );
        popup.show(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            for (index, option) in self.options.iter().enumerate() {
                if option_row(ui, text, t, option, index == *self.selected).clicked() {
                    *self.selected = index;
                }
            }
        });

        if *self.selected != before {
            response.mark_changed();
        }
        let (enabled, value) = (self.enabled, chosen.to_string());
        let name = self.name;
        response.widget_info(|| {
            let mut info = egui::WidgetInfo::new(egui::Role::ComboBox);
            info.enabled = enabled;
            info.label = (!name.is_empty()).then(|| name.to_string());
            info.current_text_value = Some(value.clone());
            info
        });
        response
    }
}

/// One option in the open list: highlighted under the pointer, with the accent bar when chosen.
fn option_row(ui: &mut Ui, text: &mut Text, t: &Theme, label: &str, chosen: bool) -> Response {
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), HEIGHT), Sense::click());
    let lit = chosen || response.hovered() || response.has_focus();
    // The theme's selected colour is for the menu pane; on a card a shade of the text shows.
    let highlight = if t.mode == Mode::HighContrast {
        t.selected
    } else {
        mix(t.card, t.text, 0.07)
    };
    let ground = if lit { highlight } else { t.card };
    if lit {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(4), ground);
    }
    if chosen {
        let bar = Rect::from_center_size(pos2(rect.left() + 1.5, rect.center().y), vec2(3.0, 16.0));
        ui.painter()
            .rect_filled(bar, CornerRadius::same(2), t.accent);
    }
    let fg = if lit && t.mode == Mode::HighContrast {
        t.on_accent
    } else {
        t.text
    };
    let ink = Ink::new(fg, ground);
    let size = text.measure(ui.ctx(), label, Role::Body, ink, None);
    text.paint(
        ui,
        pos2(rect.left() + PAD_X, rect.center().y - size.y / 2.0),
        label,
        Role::Body,
        ink,
        None,
    );
    response
        .widget_info(|| egui::WidgetInfo::selected(egui::Role::ListBoxOption, true, chosen, label));
    response
}

/// The next choice down or up, staying inside `0..len`. A choice outside the list starts again at
/// the first; an empty list keeps 0.
fn step(selected: usize, len: usize, down: bool) -> usize {
    if len == 0 {
        return 0;
    }
    let last = len - 1;
    if selected > last {
        return 0;
    }
    if down {
        selected.saturating_add(1).min(last)
    } else {
        selected.saturating_sub(1)
    }
}

/// A one-line text field, or a search field with the search glyph and a clear button.
pub struct TextField<'a> {
    value: &'a mut String,
    hint: &'a str,
    search: bool,
    width: Option<f32>,
    enabled: bool,
}

impl<'a> TextField<'a> {
    /// `hint` shows while the field is empty; it also names the field for screen readers.
    pub fn new(value: &'a mut String, hint: &'a str) -> Self {
        Self {
            value,
            hint,
            search: false,
            width: None,
            enabled: true,
        }
    }

    /// The search look: the magnifier at the end, and a clear button once something is typed.
    pub fn search(mut self) -> Self {
        self.search = true;
        self
    }

    /// The field's width; the room left in the row unless said.
    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// The response is the text edit's: `changed()` when the text changed.
    pub fn show(self, ui: &mut Ui, text: &mut Text, t: &Theme) -> Response {
        let width = self.width.unwrap_or_else(|| ui.available_width());
        let rect = ui.allocate_space(vec2(width, HEIGHT)).1;
        let edit_id = ui.make_persistent_id((self.hint, "field"));
        let focused = ui.memory(|m| m.has_focus(edit_id));
        let hovered = ui.rect_contains_pointer(rect);
        let state = if !self.enabled {
            State::Disabled
        } else if hovered && !focused {
            State::Hover
        } else {
            State::Rest
        };
        let mut c = field_colors(t, state);
        if focused {
            // Windows lightens a focused field (darkens in dark mode) and underlines it in accent.
            c.fill = if t.mode == Mode::Light {
                Color32::WHITE
            } else {
                t.window
            };
        }
        ui.painter().rect(
            rect,
            CornerRadius::same(4),
            c.fill,
            Stroke::new(1.0, c.border),
            StrokeKind::Inside,
        );
        if focused {
            let line = Rect::from_min_max(
                pos2(rect.left() + 1.0, rect.bottom() - 2.0),
                pos2(rect.right() - 1.0, rect.bottom()),
            );
            ui.painter().rect_filled(
                line,
                CornerRadius {
                    nw: 0,
                    ne: 0,
                    sw: 4,
                    se: 4,
                },
                t.accent,
            );
        }

        // Room at the end for the glyphs: the clear button, then the magnifier.
        let glyph = 28.0;
        let can_clear = self.search && !self.value.is_empty() && self.enabled;
        let end = match (self.search, can_clear) {
            (false, _) => 0.0,
            (true, false) => glyph,
            (true, true) => glyph * 2.0,
        };
        let right = if end > 0.0 { end } else { PAD_X };
        let inner = Rect::from_min_max(
            pos2(rect.left() + PAD_X, rect.top() + 1.0),
            pos2(rect.right() - right, rect.bottom() - 1.0),
        );
        // The wrapper of egui's text field.
        #[allow(clippy::disallowed_types)]
        let edit = TextEdit::singleline(self.value)
            .id(edit_id)
            .frame(Frame::NONE)
            .hint_text(RichText::new(self.hint).color(t.secondary))
            .text_color(c.text)
            .align(egui::Align2::LEFT_CENTER)
            .desired_width(inner.width());
        let mut response = ui
            .add_enabled_ui(self.enabled, |ui| ui.put(inner, edit))
            .inner;
        // egui gives the hint to screen readers only as a placeholder, so Narrator said just
        // "edit": the hint is the field's name too.
        let hint = self.hint;
        ui.ctx()
            .accesskit_node_builder(response.id, |node| node.set_label(hint));

        if self.search {
            let ink = Ink::new(if self.enabled { t.secondary } else { c.text }, c.fill);
            let mut x = rect.right() - glyph;
            let magnifier = Rect::from_min_size(pos2(x, rect.top()), vec2(glyph, HEIGHT));
            paint_glyph(ui, text, SEARCH, magnifier, ink);
            if can_clear {
                x -= glyph;
                let spot =
                    Rect::from_min_size(pos2(x, rect.top() + 4.0), vec2(glyph - 4.0, HEIGHT - 8.0));
                let clear = ui.interact(spot, edit_id.with("clear"), Sense::click());
                let ground = if clear.hovered() {
                    let g = mix(c.fill, t.text, 0.08);
                    ui.painter().rect_filled(spot, CornerRadius::same(4), g);
                    g
                } else {
                    c.fill
                };
                paint_glyph(ui, text, CLEAR, spot, Ink::new(t.secondary, ground));
                clear.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Clear"));
                if clear.clicked() {
                    self.value.clear();
                    response.mark_changed();
                    ui.memory_mut(|m| m.request_focus(edit_id));
                }
            }
        }
        response
    }
}

fn paint_glyph(ui: &Ui, text: &mut Text, glyph: &str, within: Rect, ink: Ink) {
    let size = text.measure(ui.ctx(), glyph, Role::Icon, ink, None);
    text.paint(
        ui,
        within.center() - size / 2.0,
        glyph,
        Role::Icon,
        ink,
        None,
    );
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct FieldColors {
    fill: Color32,
    border: Color32,
    text: Color32,
}

/// The field's colours: a standard button's, its border a shade stronger so an empty field
/// still shows where it is.
fn field_colors(t: &Theme, state: State) -> FieldColors {
    if t.mode == Mode::HighContrast {
        return match state {
            State::Disabled => FieldColors {
                fill: t.control,
                border: t.track,
                text: t.track,
            },
            State::Hover | State::Pressed => FieldColors {
                fill: t.control,
                border: t.selected,
                text: t.text,
            },
            State::Rest => FieldColors {
                fill: t.control,
                border: t.text,
                text: t.text,
            },
        };
    }
    match state {
        State::Disabled => FieldColors {
            fill: mix(t.control, t.window, 0.5),
            border: mix(t.control_border, t.window, 0.5),
            text: mix(t.text, t.control, 0.6),
        },
        State::Hover => FieldColors {
            fill: mix(t.control, t.text, 0.04),
            border: t.border_strong(),
            text: t.text,
        },
        State::Pressed => FieldColors {
            fill: mix(t.control, t.text, 0.07),
            border: t.border_strong(),
            text: t.text,
        },
        State::Rest => FieldColors {
            fill: t.control,
            border: t.border_strong(),
            text: t.text,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::contrast;

    #[test]
    fn arrows_stay_inside_the_list() {
        assert_eq!(step(0, 3, true), 1);
        assert_eq!(step(2, 3, true), 2, "stops at the last");
        assert_eq!(step(0, 3, false), 0, "stops at the first");
        assert_eq!(step(2, 3, false), 1);
        assert_eq!(
            step(9, 3, true),
            0,
            "a choice outside the list starts again"
        );
        assert_eq!(step(0, 0, true), 0, "an empty list");
        assert_eq!(step(usize::MAX, 1, false), 0);
    }

    /// A field must show where it is (3:1 border against the card) and its text must read 4.5:1.
    #[test]
    fn fields_can_be_found_and_read() {
        let blue = crate::theme::WINDOWS_BLUE;
        for t in [
            Theme::light(blue),
            Theme::dark(blue),
            Theme::high_contrast(),
        ] {
            for state in [State::Rest, State::Hover, State::Pressed] {
                let c = field_colors(&t, state);
                let edge = contrast(c.border, t.card);
                assert!(edge >= 3.0, "{:?} {state:?}: border {edge:.2}", t.mode);
                let read = contrast(c.text, c.fill);
                assert!(read >= 4.5, "{:?} {state:?}: text {read:.2}", t.mode);
            }
        }
    }
}

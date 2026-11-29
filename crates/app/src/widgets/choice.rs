//! The on/off and pick-one controls, as Windows 11 draws them: the toggle switch (a setting that
//! takes effect at once), the check box (one of several to choose before acting) and the radio
//! button (one of a few). Clicking the label works too.

use eframe::egui::{self, Color32, CornerRadius, Rect, Response, Sense, Stroke, Ui, pos2, vec2};

use super::{State, accent_fill, focus_ring};
use crate::text::{Ink, Role, Text};
use crate::theme::{Mode, Theme, mix};

const ROW: f32 = 32.0;
const GAP: f32 = 8.0;
const BOX: f32 = 20.0;
const TRACK: egui::Vec2 = egui::Vec2::new(40.0, 20.0);

/// A toggle switch for a setting that takes effect at once.
pub struct Toggle<'a> {
    on: &'a mut bool,
    label: &'a str,
    name: &'a str,
    enabled: bool,
}

impl<'a> Toggle<'a> {
    pub fn new(on: &'a mut bool, label: &'a str) -> Self {
        Self {
            on,
            label,
            name: "",
            enabled: true,
        }
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// What a screen reader calls it when it has no label of its own, such as the switch at the
    /// end of a row (named after the row).
    pub fn name(mut self, name: &'a str) -> Self {
        self.name = name;
        self
    }

    /// Flips the value on a click; `changed()` on the response says it did.
    pub fn show(self, ui: &mut Ui, text: &mut Text, theme: &Theme) -> Response {
        let mut response = choice(
            ui,
            text,
            theme,
            Kind::Toggle,
            *self.on,
            self.label,
            self.name,
            self.enabled,
            None,
        );
        if response.clicked() {
            *self.on = !*self.on;
            response.mark_changed();
        }
        response
    }
}

/// A check box: one of several things to choose before acting.
pub struct CheckBox<'a> {
    checked: &'a mut bool,
    label: &'a str,
    name: &'a str,
    enabled: bool,
    ground: Option<Color32>,
}

impl<'a> CheckBox<'a> {
    pub fn new(checked: &'a mut bool, label: &'a str) -> Self {
        Self {
            checked,
            label,
            name: "",
            enabled: true,
            ground: None,
        }
    }

    /// The colour behind it, when that is not a card (the page itself, say), so its label is
    /// drawn on the right ground.
    pub fn ground(mut self, ground: Color32) -> Self {
        self.ground = Some(ground);
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// What a screen reader calls it when it has no label of its own, such as the switch at the
    /// end of a row (named after the row).
    pub fn name(mut self, name: &'a str) -> Self {
        self.name = name;
        self
    }

    /// Flips the value on a click; `changed()` on the response says it did.
    pub fn show(self, ui: &mut Ui, text: &mut Text, theme: &Theme) -> Response {
        let mut response = choice(
            ui,
            text,
            theme,
            Kind::Check,
            *self.checked,
            self.label,
            self.name,
            self.enabled,
            self.ground,
        );
        if response.clicked() {
            *self.checked = !*self.checked;
            response.mark_changed();
        }
        response
    }
}

/// A radio button: one of a few options. The caller keeps which one is picked and picks this one
/// when the response is clicked.
pub struct RadioButton<'a> {
    selected: bool,
    label: &'a str,
    enabled: bool,
}

impl<'a> RadioButton<'a> {
    pub fn new(selected: bool, label: &'a str) -> Self {
        Self {
            selected,
            label,
            enabled: true,
        }
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn show(self, ui: &mut Ui, text: &mut Text, theme: &Theme) -> Response {
        choice(
            ui,
            text,
            theme,
            Kind::Radio,
            self.selected,
            self.label,
            "",
            self.enabled,
            None,
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Toggle,
    Check,
    Radio,
}

/// Lays out and draws one control with its label; the click is the caller's to act on.
#[allow(clippy::too_many_arguments)]
fn choice(
    ui: &mut Ui,
    text: &mut Text,
    t: &Theme,
    kind: Kind,
    on: bool,
    label: &str,
    name: &str,
    enabled: bool,
    ground: Option<Color32>,
) -> Response {
    // A card unless the caller says otherwise.
    let ground = ground.unwrap_or(t.card);
    let control = if kind == Kind::Toggle {
        TRACK
    } else {
        vec2(BOX, BOX)
    };
    let label_color = if enabled {
        t.text
    } else {
        mix(t.text, ground, 0.6)
    };
    let ink = Ink::new(label_color, ground);
    // A label longer than the room left wraps, and the control stays by its first line.
    let room = (ui.available_width() - control.x - GAP).max(80.0);
    let label_size = if label.is_empty() {
        vec2(0.0, 0.0)
    } else {
        text.measure(ui.ctx(), label, Role::Body, ink, Some(room))
    };
    let gap = if label.is_empty() { 0.0 } else { GAP };
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let one_line = text.measure(ui.ctx(), "Ag", Role::Body, ink, None).y;
    let height = ROW.max(label_size.y + (ROW - one_line));
    let (rect, response) =
        ui.allocate_exact_size(vec2(control.x + gap + label_size.x, height), sense);
    // The middle of the first line, which the control lines up with.
    let first = rect.top() + ROW / 2.0;
    let state = State::of(&response, enabled);
    let p = parts(t, on, state);
    let shape = Rect::from_min_size(pos2(rect.left(), first - control.y / 2.0), control);
    let painter = ui.painter();
    match kind {
        Kind::Toggle => {
            let radius = CornerRadius::same(10);
            painter.rect(
                shape,
                radius,
                p.fill,
                Stroke::new(1.0, p.border),
                egui::StrokeKind::Inside,
            );
            // The knob grows under the pointer and squeezes when pressed, as in Windows.
            let knob = match state {
                State::Hover => 7.0,
                State::Pressed => 5.5,
                _ => 6.0,
            };
            let x = if on {
                shape.right() - 10.0
            } else {
                shape.left() + 10.0
            };
            painter.circle_filled(pos2(x, shape.center().y), knob, p.mark);
            focus_ring(ui, &response, shape, 10, t);
        }
        Kind::Check => {
            painter.rect(
                shape,
                CornerRadius::same(4),
                p.fill,
                Stroke::new(1.0, p.border),
                egui::StrokeKind::Inside,
            );
            if on {
                let at = |x: f32, y: f32| {
                    pos2(
                        shape.left() + x * shape.width(),
                        shape.top() + y * shape.height(),
                    )
                };
                let tick = vec![at(0.27, 0.52), at(0.43, 0.68), at(0.74, 0.35)];
                painter.add(egui::Shape::line(tick, Stroke::new(1.8, p.mark)));
            }
            focus_ring(ui, &response, shape, 4, t);
        }
        Kind::Radio => {
            let center = shape.center();
            painter.circle(center, BOX / 2.0, p.fill, Stroke::new(1.0, p.border));
            if on {
                let dot = match state {
                    State::Hover => 5.0,
                    State::Pressed => 3.5,
                    _ => 4.5,
                };
                painter.circle_filled(center, dot, p.mark);
            }
            focus_ring(ui, &response, shape, 10, t);
        }
    }
    if !label.is_empty() {
        let at = pos2(shape.right() + GAP, first - one_line / 2.0);
        text.paint(ui, at, label, Role::Body, ink, Some(room));
    }
    let role = match kind {
        Kind::Toggle => egui::Role::Switch,
        Kind::Check => egui::Role::CheckBox,
        Kind::Radio => egui::Role::RadioButton,
    };
    let spoken = if label.is_empty() { name } else { label };
    response.widget_info(|| egui::WidgetInfo::selected(role, enabled, on, spoken));
    response
}

/// What a control is drawn with: its fill and border, and the mark (knob, tick, dot) on it.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Parts {
    fill: Color32,
    border: Color32,
    mark: Color32,
}

fn parts(t: &Theme, on: bool, state: State) -> Parts {
    if t.mode == Mode::HighContrast {
        let border = match state {
            State::Disabled => t.track,
            State::Hover | State::Pressed => t.selected,
            State::Rest => t.text,
        };
        if on && state == State::Disabled {
            return Parts {
                fill: t.track,
                border,
                mark: t.control,
            };
        }
        return if on {
            Parts {
                fill: t.accent,
                border,
                mark: t.on_accent,
            }
        } else {
            Parts {
                fill: t.control,
                border,
                mark: if state == State::Disabled {
                    t.track
                } else {
                    t.text
                },
            }
        };
    }
    if on {
        let fill = accent_fill(t, state);
        let mark = if state == State::Disabled {
            t.control
        } else {
            t.on_accent
        };
        return Parts {
            fill,
            border: fill,
            mark,
        };
    }
    match state {
        State::Disabled => {
            let dim = mix(t.secondary, t.window, 0.5);
            Parts {
                fill: t.control,
                border: dim,
                mark: dim,
            }
        }
        _ => Parts {
            fill: match state {
                State::Hover => mix(t.control, t.text, 0.04),
                State::Pressed => mix(t.control, t.text, 0.07),
                _ => t.control,
            },
            border: t.secondary,
            mark: t.secondary,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::contrast;

    const ACCENTS: [Color32; 5] = [
        Color32::from_rgb(0x00, 0x78, 0xD7),
        Color32::from_rgb(0xFF, 0xB9, 0x00),
        Color32::from_rgb(0x10, 0x7C, 0x10),
        Color32::from_rgb(0x88, 0x17, 0x98),
        Color32::from_rgb(0x00, 0xCC, 0x6A),
    ];

    fn themes() -> Vec<Theme> {
        let mut all: Vec<Theme> = ACCENTS
            .iter()
            .flat_map(|&a| [Theme::light(a), Theme::dark(a)])
            .collect();
        all.push(Theme::high_contrast());
        all
    }

    /// Controls must stand out 3:1 (WCAG's rule for parts of controls): an empty one by its
    /// border against the card, a chosen one by its mark against the fill.
    #[test]
    fn every_live_state_can_be_seen() {
        for t in themes() {
            for state in [State::Rest, State::Hover, State::Pressed] {
                let off = parts(&t, false, state);
                let edge = contrast(off.border, t.card);
                assert!(
                    edge >= 3.0,
                    "{:?} {:?} off {state:?}: border {edge:.2}",
                    t.mode,
                    t.accent
                );
                let on = parts(&t, true, state);
                let mark = contrast(on.mark, on.fill);
                assert!(
                    mark >= 3.0,
                    "{:?} {:?} on {state:?}: mark {mark:.2}",
                    t.mode,
                    t.accent
                );
            }
        }
    }

    #[test]
    fn on_and_off_never_look_the_same() {
        for t in themes() {
            for state in [State::Rest, State::Hover, State::Pressed, State::Disabled] {
                assert_ne!(
                    parts(&t, true, state),
                    parts(&t, false, state),
                    "{:?} {state:?}",
                    t.mode
                );
            }
        }
    }
}

//! Buttons, as Windows 11 draws them: the standard button, the accent button for the one action
//! worth pressing, and the shield for an action that needs administrator rights.

use eframe::egui::{
    self, Color32, CornerRadius, Response, Sense, Stroke, StrokeKind, Ui, pos2, vec2,
};

use super::{State, accent_fill, focus_ring};
use crate::text::{Ink, Role, Text};
#[cfg(test)]
use crate::theme::contrast;
use crate::theme::{Mode, Theme, mix};

/// Windows' shield glyph in Segoe Fluent Icons, drawn when Windows will not give its coloured
/// shield.
pub const SHIELD: &str = "\u{EA18}";

/// Windows' own coloured administrator shield, loaded once; `None` when Windows gives none.
fn shield_picture(ctx: &egui::Context) -> Option<egui::TextureId> {
    let id = egui::Id::NULL.with("windows-shield-icon");
    if let Some(known) = ctx.data(|d| d.get_temp::<Option<egui::TextureHandle>>(id)) {
        return known.map(|t| t.id());
    }
    let loaded = fusionpc_win::icon::shield_icon().ok().and_then(|icon| {
        let size = [icon.width as usize, icon.height as usize];
        (icon.rgba.len() == size[0] * size[1] * 4).then(|| {
            let image = egui::ColorImage::from_rgba_unmultiplied(size, &icon.rgba);
            ctx.load_texture("windows-shield", image, egui::TextureOptions::LINEAR)
        })
    });
    let picture = loaded.as_ref().map(egui::TextureHandle::id);
    ctx.data_mut(|d| d.insert_temp(id, loaded));
    picture
}

/// Every button's height.
pub const HEIGHT: f32 = 32.0;
const PAD_X: f32 = 12.0;
/// The narrowest a button gets. Windows sizes a button to its label with 12 points each side;
/// this only keeps a very short label ("OK") from making a tiny target.
const MIN_WIDTH: f32 = 64.0;
const GAP: f32 = 8.0;

/// A button. Build it, then [`Button::show`] it; the response says whether it was clicked.
#[derive(Clone, Copy, Debug)]
pub struct Button<'a> {
    label: &'a str,
    accent: bool,
    shield: bool,
    enabled: bool,
    width: f32,
    /// Labels this button switches between ("Stop" and "Stopping…"): it is as wide as the
    /// widest, so it never changes size when its label does.
    fits: &'a [&'a str],
    /// A Segoe Fluent Icons glyph shown instead of the label, on a square button; the label is
    /// then its name for screen readers and its tooltip.
    glyph: Option<&'a str>,
    /// What a screen reader says instead of the label, such as "Use Balanced" for a row's "Use".
    spoken: Option<&'a str>,
}

impl<'a> Button<'a> {
    pub fn new(label: &'a str) -> Self {
        Self {
            label,
            accent: false,
            shield: false,
            enabled: true,
            width: 0.0,
            fits: &[],
            glyph: None,
            spoken: None,
        }
    }

    /// Says `spoken` to screen readers instead of the label: for a short label repeated on
    /// every row ("Use", "Open"), name what it acts on.
    pub fn spoken(mut self, spoken: &'a str) -> Self {
        self.spoken = Some(spoken);
        self
    }

    /// Only `glyph`, on a square button as tall as the others; the label is said on hover and
    /// to screen readers.
    pub fn glyph(mut self, glyph: &'a str) -> Self {
        self.glyph = Some(glyph);
        self
    }

    /// The accent colour: only for the one action on a screen worth pressing.
    pub fn accent(mut self) -> Self {
        self.accent = true;
        self
    }

    /// Shows the shield and says "Needs administrator rights" on hover. Pass whether the app is
    /// not elevated: an administrator copy shows the plain button. The caller decides what a click
    /// does (usually: ask to restart as administrator).
    pub fn shield(mut self, needs_admin: bool) -> Self {
        self.shield = needs_admin;
        self
    }

    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// As wide as the widest of `labels`, the labels this button switches between, so it keeps
    /// its size and nothing beside it moves.
    pub fn fits(mut self, labels: &'a [&'a str]) -> Self {
        self.fits = labels;
        self
    }

    /// At least this wide, as the buttons of a dialog, which share its width.
    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    pub fn show(self, ui: &mut Ui, text: &mut Text, theme: &Theme) -> Response {
        let ctx = ui.ctx().clone();
        // Measure with the resting colours; the size does not change with the state.
        let rest = colors(theme, self.accent, State::Rest);
        let ink = Ink::new(rest.text, rest.fill);
        let label = text.measure(&ctx, self.label, Role::Body, ink, None);
        let widest = self
            .fits
            .iter()
            .map(|other| text.measure(&ctx, other, Role::Body, ink, None).x)
            .fold(label.x, f32::max);
        let shield = if self.shield {
            text.measure(&ctx, SHIELD, Role::Icon, ink, None)
        } else {
            vec2(0.0, 0.0)
        };
        let gap = if self.shield { GAP } else { 0.0 };
        let width = if self.glyph.is_some() {
            HEIGHT
        } else {
            (PAD_X * 2.0 + shield.x + gap + widest)
                .max(MIN_WIDTH)
                .max(self.width)
        };
        let sense = if self.enabled {
            Sense::click()
        } else {
            Sense::hover()
        };
        let (rect, response) = ui.allocate_exact_size(vec2(width, HEIGHT), sense);

        let state = State::of(&response, self.enabled);
        let c = colors(theme, self.accent, state);
        let radius = CornerRadius::same(4);
        ui.painter().rect(
            rect,
            radius,
            c.fill,
            Stroke::new(1.0, c.border),
            StrokeKind::Inside,
        );
        focus_ring(ui, &response, rect, 4, theme);

        let ink = Ink::new(c.text, c.fill);
        if let Some(glyph) = self.glyph {
            let size = text.measure(&ctx, glyph, Role::Icon, ink, None);
            text.paint(ui, rect.center() - size / 2.0, glyph, Role::Icon, ink, None);
            let (label, enabled) = (self.label, self.enabled);
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
            super::Tooltip::new(self.label).show(ui, &response, text, theme);
            return response;
        }
        let content = shield.x + gap + label.x;
        let mut x = rect.center().x - content / 2.0;
        if self.shield {
            let side = shield.x.min(shield.y);
            match shield_picture(&ctx) {
                Some(picture) => {
                    let spot = egui::Rect::from_center_size(
                        pos2(x + shield.x / 2.0, rect.center().y),
                        vec2(side, side),
                    );
                    let uv = egui::Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                    // Faded with the label on a button that cannot be pressed.
                    let tint = if self.enabled {
                        Color32::WHITE
                    } else {
                        crate::theme::with_alpha(Color32::WHITE, 110)
                    };
                    ui.painter().image(picture, spot, uv, tint);
                }
                None => {
                    text.paint(
                        ui,
                        pos2(x, rect.center().y - shield.y / 2.0),
                        SHIELD,
                        Role::Icon,
                        ink,
                        None,
                    );
                }
            }
            x += shield.x + gap;
        }
        text.paint(
            ui,
            pos2(x, rect.center().y - label.y / 2.0),
            self.label,
            Role::Body,
            ink,
            None,
        );

        let (label, enabled) = (self.spoken.unwrap_or(self.label), self.enabled);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
        if self.shield {
            super::Tooltip::new("Needs administrator rights").show(ui, &response, text, theme);
        }
        response
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Colors {
    fill: Color32,
    border: Color32,
    text: Color32,
}

/// The button's colours in `state`. High contrast uses the system's pairs: pressable things in
/// the button colour, the highlight under the pointer.
fn colors(t: &Theme, accent: bool, state: State) -> Colors {
    if t.mode == Mode::HighContrast {
        return match state {
            State::Rest => Colors {
                fill: t.control,
                border: t.control_border,
                text: t.text,
            },
            State::Hover | State::Pressed => Colors {
                fill: t.selected,
                border: t.selected,
                text: t.on_accent,
            },
            State::Disabled => Colors {
                fill: t.control,
                border: t.track,
                text: t.track,
            },
        };
    }
    if accent {
        let fill = accent_fill(t, state);
        let text = if state == State::Disabled {
            t.control
        } else {
            t.on_accent
        };
        return Colors {
            fill,
            border: fill,
            text,
        };
    }
    match state {
        State::Rest => Colors {
            fill: t.control,
            border: t.control_border,
            text: t.text,
        },
        State::Hover => Colors {
            fill: mix(t.control, t.text, 0.04),
            border: t.control_border,
            text: t.text,
        },
        State::Pressed => Colors {
            fill: mix(t.control, t.text, 0.07),
            border: t.control_border,
            text: t.secondary,
        },
        State::Disabled => Colors {
            fill: mix(t.control, t.window, 0.5),
            border: mix(t.control_border, t.window, 0.5),
            text: mix(t.text, t.control, 0.6),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACCENTS: [Color32; 5] = crate::theme::SAMPLE_ACCENTS;

    fn themes() -> Vec<Theme> {
        let mut all: Vec<Theme> = ACCENTS
            .iter()
            .flat_map(|&a| [Theme::light(a), Theme::dark(a)])
            .collect();
        all.push(Theme::high_contrast());
        all
    }
    const STATES: [State; 4] = [State::Rest, State::Hover, State::Pressed, State::Disabled];

    /// The width each button gets, drawn once in a frame.
    fn widths(buttons: &[Button<'_>]) -> Vec<f32> {
        let ctx = egui::Context::default();
        let t = Theme::light(crate::theme::WINDOWS_BLUE);
        let mut text = Text::new();
        let mut found = Vec::new();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            for button in buttons {
                found.push(button.show(ui, &mut text, &t).rect.width());
            }
        });
        // No renderer here takes the text textures; dropping them unread is the point.
        out.textures_delta.clear();
        found
    }

    #[test]
    fn a_button_fits_its_label_and_keeps_its_size_when_the_label_changes() {
        let alternatives = ["Stop", "Stopping\u{2026}"];
        let found = widths(&[
            Button::new("OK"),
            Button::new("Details"),
            Button::new("Stop").fits(&alternatives),
            Button::new("Stopping\u{2026}").fits(&alternatives),
            Button::new("Stop"),
        ]);
        assert_eq!(
            found[0], MIN_WIDTH,
            "a very short label keeps a fair target"
        );
        assert!(
            found[1] < 96.0,
            "Details is its text and padding: {}",
            found[1]
        );
        assert_eq!(found[2], found[3], "Stop and Stopping keep one size");
        assert!(found[4] < found[2], "without fits, Stop is narrower");
    }

    #[test]
    fn labels_stay_readable_in_every_theme_and_state() {
        for theme in themes() {
            for accent in [false, true] {
                for state in STATES {
                    let c = colors(&theme, accent, state);
                    // Disabled text only has to be visible (Windows dims it on purpose).
                    let floor = if state == State::Disabled { 1.8 } else { 4.5 };
                    let ratio = contrast(c.text, c.fill);
                    assert!(
                        ratio >= floor,
                        "{:?} {:?} accent={accent} {state:?}: contrast {ratio:.2} below {floor}",
                        theme.mode,
                        theme.accent
                    );
                }
            }
        }
    }

    #[test]
    fn hover_and_press_show_on_screen() {
        for theme in themes() {
            for accent in [false, true] {
                let rest = colors(&theme, accent, State::Rest);
                assert_ne!(rest.fill, colors(&theme, accent, State::Hover).fill);
                assert_ne!(rest, colors(&theme, accent, State::Pressed));
                assert_ne!(rest, colors(&theme, accent, State::Disabled));
            }
        }
    }
}

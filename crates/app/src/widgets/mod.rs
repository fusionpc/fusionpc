//! The app's controls, drawn with the theme's colours and DirectWrite text.
//! Each one is checked on the gallery page (`FUSIONPC_GALLERY=1`).

mod arc;
mod body;
mod button;
mod card;
mod choice;
mod dialog;
mod field;
pub mod highlight;
pub mod nav;
mod pathbar;
pub mod picker;
mod progress;
pub mod row;
mod score;
pub mod section;
pub mod table;
mod tabs;
mod tooltip;

pub use body::{PageFrame, body, set_frame};
pub use button::{Button, HEIGHT as BUTTON_HEIGHT};
pub use card::card;
pub use choice::{CheckBox, RadioButton, Toggle};
pub use dialog::{Answer, Question, ask};
pub use field::{DropDown, TextField};
pub use nav::Nav;
pub use pathbar::PathBar;
pub use progress::{ProgressBar, ProgressRing};
pub use row::Row;
pub use score::{RingPiece, ScoreRing};
pub use section::section;
pub use table::Table;
pub use tabs::Tabs;
pub use tooltip::Tooltip;

use eframe::egui::{
    Color32, Context, CornerRadius, Event, Id, Key, Rect, Response, Stroke, StrokeKind, Ui,
};

use crate::theme::{Theme, mix};

/// Where the pointer and the person have put a control.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Rest,
    Hover,
    Pressed,
    Disabled,
}

impl State {
    fn of(response: &Response, enabled: bool) -> Self {
        if !enabled {
            State::Disabled
        } else if response.is_pointer_button_down_on() {
            State::Pressed
        } else if response.hovered() {
            State::Hover
        } else {
            State::Rest
        }
    }
}

/// The accent fill in `state`. Hover and press shade it away from the colour drawn on it, so
/// what sits on the accent only gains contrast (darker under white, lighter under black).
fn accent_fill(t: &Theme, state: State) -> Color32 {
    let away = if t.on_accent == Color32::WHITE {
        Color32::BLACK
    } else {
        Color32::WHITE
    };
    match state {
        State::Rest => t.accent,
        State::Hover => mix(t.accent, away, 0.1),
        State::Pressed => mix(t.accent, away, 0.2),
        State::Disabled => mix(t.control, t.text, 0.3),
    }
}

/// Whether focus rings show: as in Windows, once the keyboard moves focus (Tab, the arrows),
/// until the mouse is pressed again. Unknown (before [`note_input`] runs) counts as shown.
fn focus_visible_key() -> Id {
    Id::NULL.with("fusionpc-focus-visible")
}

/// Call once a frame, before the controls: watches whether the person is using the keyboard or
/// the mouse, which decides whether focus rings show. The first call starts with them hidden.
pub fn note_input(ctx: &Context) {
    let key = focus_visible_key();
    let before = ctx.data(|d| d.get_temp::<bool>(key)).unwrap_or(false);
    let now = ctx.input(|i| {
        i.events.iter().fold(before, |shown, event| match event {
            Event::Key {
                key: Key::Tab | Key::ArrowLeft | Key::ArrowRight | Key::ArrowUp | Key::ArrowDown,
                pressed: true,
                ..
            } => true,
            Event::PointerButton { pressed: true, .. } => false,
            _ => shown,
        })
    });
    ctx.data_mut(|d| d.insert_temp(key, now));
    // Tab settles the focus during a frame; the next frame scrolls it into view
    // (`body::follow_focus`).
    if ctx.input(|i| i.key_pressed(Key::Tab)) {
        ctx.request_repaint();
    }
}

/// Windows' keyboard focus: a 2 px ring just outside the control, drawn only when it has focus
/// and the keyboard is in use. A control that gains focus scrolls into view, so Tab never moves
/// the focus somewhere the person cannot see (the long tables run below the window).
pub(crate) fn focus_ring(ui: &Ui, response: &Response, rect: Rect, radius: u8, t: &Theme) {
    if response.gained_focus() {
        ui.scroll_to_rect(rect.expand(8.0), None);
    }
    let shown = ui
        .ctx()
        .data(|d| d.get_temp::<bool>(focus_visible_key()))
        .unwrap_or(true);
    if shown && response.has_focus() {
        ui.painter().rect_stroke(
            rect.expand(3.0),
            CornerRadius::same(radius.saturating_add(3)),
            Stroke::new(2.0, t.text),
            StrokeKind::Inside,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Modifiers, PointerButton, RawInput, pos2};

    fn after(ctx: &Context, events: Vec<Event>) -> bool {
        let input = RawInput {
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| note_input(ui.ctx()));
        // egui's own font texture comes with the first frame; no renderer takes it here.
        out.textures_delta.clear();
        ctx.data(|d| d.get_temp::<bool>(focus_visible_key()))
            .unwrap_or(true)
    }

    fn key(key: Key) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }

    fn press() -> Event {
        Event::PointerButton {
            pos: pos2(10.0, 10.0),
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        }
    }

    #[test]
    fn focus_rings_show_with_the_keyboard_and_hide_with_the_mouse() {
        let ctx = Context::default();
        assert!(!after(&ctx, vec![]), "hidden at the start");
        assert!(after(&ctx, vec![key(Key::Tab)]), "Tab shows them");
        assert!(after(&ctx, vec![key(Key::Enter)]), "other keys leave them");
        assert!(!after(&ctx, vec![press()]), "a click hides them");
        assert!(
            after(&ctx, vec![press(), key(Key::ArrowRight)]),
            "the last one counts"
        );
    }
}

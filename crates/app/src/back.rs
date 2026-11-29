//! Back to the page before, as in the WinUI app and a browser: the arrow at the top of the menu,
//! Backspace when no text is being typed, Alt+Left and the mouse's back button. The pages left
//! are kept, the last [`MOST`] of them; going back is not a visit, so it is not kept again.

/// How many pages are kept.
pub const MOST: usize = 50;

#[derive(Default)]
pub struct Back {
    /// The pages left, the latest last.
    left: Vec<&'static str>,
    /// The page open at the end of the last frame.
    shown: Option<&'static str>,
}

impl Back {
    /// Notes the page open now; a page left since the last frame is kept.
    pub fn saw(&mut self, page: &'static str) {
        match self.shown {
            Some(before) if before != page => {
                self.left.push(before);
                if self.left.len() > MOST {
                    self.left.remove(0);
                }
            }
            _ => {}
        }
        self.shown = Some(page);
    }

    /// Whether there is a page to go back to.
    pub fn can(&self) -> bool {
        !self.left.is_empty()
    }

    /// The page to go back to, taken off the list; the next [`Back::saw`] of it keeps nothing.
    pub fn take(&mut self) -> Option<&'static str> {
        let page = self.left.pop()?;
        self.shown = Some(page);
        Some(page)
    }

    /// Whether this frame's keys or mouse ask to go back: Backspace while nothing takes text,
    /// Alt+Left, or the mouse's back button.
    pub fn asked(ctx: &eframe::egui::Context) -> bool {
        use eframe::egui::{Key, Modifiers, PointerButton};
        let typing = ctx.egui_wants_keyboard_input();
        ctx.input_mut(|input| {
            let backspace = !typing && input.consume_key(Modifiers::NONE, Key::Backspace);
            let alt_left = input.consume_key(Modifiers::ALT, Key::ArrowLeft);
            let mouse = input.pointer.button_pressed(PointerButton::Extra1);
            backspace || alt_left || mouse
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn back_returns_through_the_pages_left_and_is_not_a_visit() {
        let mut back = Back::default();
        back.saw("home");
        assert!(!back.can(), "the first page has nothing before it");
        back.saw("home");
        assert!(!back.can(), "the same page again is no visit");
        back.saw("cleanup");
        back.saw("security");
        assert_eq!(back.take(), Some("cleanup"));
        back.saw("cleanup");
        assert_eq!(back.take(), Some("home"));
        back.saw("home");
        assert_eq!(back.take(), None);
    }

    #[test]
    fn only_the_last_pages_are_kept() {
        let mut back = Back::default();
        let pages: Vec<&'static str> = ["a", "b"].repeat(MOST);
        for page in pages {
            back.saw(page);
        }
        back.saw("c");
        let mut count = 0;
        while back.take().is_some() {
            count += 1;
        }
        assert_eq!(count, MOST);
    }
}

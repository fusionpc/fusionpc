//! The question dialog, as Windows 11's content dialog: a card over the dimmed window, a title,
//! a few lines, a warning in the caution colour, a check box that must be selected before going
//! ahead, and the buttons in a band at the bottom sharing its width. Nothing behind it can be
//! used until it is answered, and it cannot scroll out of sight. Every question in the app is one
//! of these, asked from one place in the shell.
//!
//! Keys: Enter presses the button with focus, which starts on the default one (Cancel when the
//! step is final, so Enter alone never does something that cannot be undone); Escape cancels.

use eframe::egui::{
    self, Color32, CornerRadius, Frame, Id, Key, Margin, Modal, Modifiers, ScrollArea, Shadow,
    Stroke, Vec2, vec2,
};

use super::{Button, CheckBox};
use crate::text::{Ink, Role, Text};
use crate::theme::{Mode, Theme};

/// The widest a dialog grows, and the padding around its text and its buttons.
const MAX_WIDTH: f32 = 548.0;
const MIN_WIDTH: f32 = 320.0;
const PAD: f32 = 24.0;
/// The lines scroll inside the dialog past this height.
const MAX_BODY: f32 = 420.0;
const BUTTON_GAP: f32 = 8.0;

/// Something to answer before anything happens.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Question {
    pub title: String,
    pub lines: Vec<String>,
    /// Said in the caution colour, under the lines.
    pub warning: Option<String>,
    /// The button that goes ahead; without one there is nothing to do but close.
    pub yes: Option<String>,
    /// A box that must be selected before going ahead, and whether it is.
    pub check: Option<(String, bool)>,
    /// Steps to choose from, each with a box and whether it is selected; going ahead needs one
    /// unless `choices_optional`.
    pub choices: Vec<(String, bool)>,
    /// The boxes are a list to set, not steps to pick: going ahead with none selected is fine.
    pub choices_optional: bool,
    /// Said last, in grey: how to put things back.
    pub notes: Vec<String>,
    /// What it does cannot be undone, or writes to the registry: Cancel is the default button.
    pub final_step: bool,
    /// A box to write in, first under the title: its hint and what is in it. Going ahead needs
    /// something written. The box and `check` then come before the lines.
    pub input: Option<(String, String)>,
    /// A second button that goes ahead another way, between the first and Cancel.
    pub also: Option<String>,
    /// Whether `also` can be pressed whatever is selected, as one that only opens a page.
    pub also_always: bool,
    /// A box that may be selected or not, such as "add the recent changes"; going ahead does
    /// not depend on it.
    pub option: Option<(String, bool)>,
}

impl Question {
    pub fn new(title: impl Into<String>, lines: Vec<String>, yes: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            lines,
            yes: Some(yes.into()),
            ..Self::default()
        }
    }

    /// Whether the button that goes ahead can be pressed: always, unless a box must be
    /// selected first.
    pub fn ready(&self) -> bool {
        self.check.as_ref().is_none_or(|(_, on)| *on)
            && (self.choices.is_empty()
                || self.choices_optional
                || self.choices.iter().any(|(_, on)| *on))
            && self
                .input
                .as_ref()
                .is_none_or(|(_, value)| !value.trim().is_empty())
    }

    /// Whether Cancel (or Close), rather than the button that goes ahead, is the default.
    fn cancel_is_default(&self) -> bool {
        self.final_step || self.yes.is_none() || !self.ready()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Yes,
    /// The second button that goes ahead (`Question::also`).
    Also,
    Cancel,
}

/// Shows `question` over the whole window, every frame until it returns an answer. Its box can
/// change while it is open.
/// The id egui keeps the dialog's card under: its own for each question, so egui measures a new
/// dialog before showing it instead of placing it for the size of the one before, which made it
/// open off centre and jump into place a frame later.
fn area_id(question: &Question) -> Id {
    Id::NULL.with((
        "fusionpc-question",
        &question.title,
        question.lines.len(),
        question.choices.len(),
    ))
}

pub fn ask(
    ctx: &egui::Context,
    text: &mut Text,
    t: &Theme,
    question: &mut Question,
) -> Option<Answer> {
    let id = Id::NULL.with("fusionpc-question");
    let width = (ctx.content_rect().width() - 2.0 * 16.0)
        .clamp(MIN_WIDTH.min(ctx.content_rect().width()), MAX_WIDTH);
    let inner = width - 2.0 * PAD;
    let look = look(t);
    let yes_id = id.with("yes");
    let cancel_id = id.with("cancel");
    // Focus starts on the default button the first frame this question is open.
    let opened_key = id.with(("opened", &question.title));
    let first = ctx.data(|d| d.get_temp::<bool>(opened_key)).is_none();
    // The card stays unseen until it has had the same size two frames running, so the first
    // frame anyone sees is where it stays: egui's first measure of new text can be a few points
    // off, and the card is centred on its size.
    let area = area_id(question);
    let settle_key = area.with("settled");
    let (last_size, settled) = ctx
        .data(|d| d.get_temp::<(Vec2, bool)>(settle_key))
        .unwrap_or((Vec2::ZERO, false));
    let mut answer = None;
    let modal = Modal::new(area)
        .backdrop_color(look.backdrop)
        .frame(
            Frame::new()
                .fill(look.body)
                .stroke(Stroke::new(1.0, look.border))
                .corner_radius(CornerRadius::same(8))
                .shadow(look.shadow),
        )
        .show(ctx, |ui| {
            if !settled {
                ui.set_invisible();
            }
            ui.set_width(width);
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            Frame::new()
                .inner_margin(Margin::same(PAD as i8))
                .show(ui, |ui| {
                    ui.set_width(inner);
                    let ink = Ink::new(t.text, look.body);
                    text.label(ui, &question.title, Role::Subtitle, ink, Some(inner));
                    ui.add_space(12.0);
                    ScrollArea::vertical()
                        .max_height(MAX_BODY)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 8.0;
                            if let Some((hint, value)) = &mut question.input {
                                // The wrapper of egui's text field, for a question's answer.
                                #[allow(clippy::disallowed_types)]
                                let field = ui.add(
                                    egui::TextEdit::multiline(value)
                                        .hint_text(hint.as_str())
                                        .desired_width(inner)
                                        .desired_rows(4),
                                );
                                // Typing goes into the box as soon as the dialog opens.
                                if first {
                                    field.request_focus();
                                }
                                if let Some((label, on)) = &mut question.check {
                                    CheckBox::new(on, label).ground(look.body).show(ui, text, t);
                                }
                                if let Some((label, on)) = &mut question.option {
                                    CheckBox::new(on, label).ground(look.body).show(ui, text, t);
                                }
                            }
                            for line in &question.lines {
                                text.label(ui, line, Role::Body, ink, Some(inner));
                            }
                            if let Some(warning) = &question.warning {
                                let caution = Ink::new(t.caution, look.body);
                                text.label(ui, warning, Role::Body, caution, Some(inner));
                            }
                            for (label, on) in &mut question.choices {
                                CheckBox::new(on, label).show(ui, text, t);
                            }
                            if question.input.is_none()
                                && let Some((label, on)) = &mut question.check
                            {
                                CheckBox::new(on, label).show(ui, text, t);
                            }
                            let quiet = Ink::new(t.secondary, look.body);
                            for note in &question.notes {
                                text.label(ui, note, Role::Caption, quiet, Some(inner));
                            }
                        });
                });
            // The band of buttons, in the window's colour, with the card's lower corners.
            Frame::new()
                .fill(look.band)
                .corner_radius(CornerRadius {
                    nw: 0,
                    ne: 0,
                    sw: 7,
                    se: 7,
                })
                .inner_margin(Margin::same(PAD as i8))
                .show(ui, |ui| {
                    ui.set_width(inner);
                    let count = if question.also.is_some() { 3.0 } else { 2.0 };
                    let half = (inner - BUTTON_GAP * (count - 1.0)) / count;
                    let cancel_default = question.cancel_is_default();
                    // A dialog with a box to write in keeps the focus in the box.
                    let first = first && question.input.is_none();
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = BUTTON_GAP;
                        match &question.yes {
                            Some(yes) => {
                                let mut go = Button::new(yes).width(half).enabled(question.ready());
                                if !cancel_default {
                                    go = go.accent();
                                }
                                let r = ui.push_id(yes_id, |ui| go.show(ui, text, t)).inner;
                                if r.clicked() {
                                    answer = Some(Answer::Yes);
                                }
                                if first && !cancel_default {
                                    r.request_focus();
                                }
                                if let Some(also) = &question.also {
                                    let other = Button::new(also)
                                        .width(half)
                                        .enabled(question.also_always || question.ready());
                                    let r = ui
                                        .push_id(id.with("also"), |ui| other.show(ui, text, t))
                                        .inner;
                                    if r.clicked() {
                                        answer = Some(Answer::Also);
                                    }
                                }
                                let mut no = Button::new("Cancel").width(half);
                                if cancel_default {
                                    no = no.accent();
                                }
                                let r = ui.push_id(cancel_id, |ui| no.show(ui, text, t)).inner;
                                if r.clicked() {
                                    answer = Some(Answer::Cancel);
                                }
                                if first && cancel_default {
                                    r.request_focus();
                                }
                            }
                            None => {
                                ui.add_space(half + BUTTON_GAP);
                                let close = Button::new("Close").width(half).accent();
                                let r = ui.push_id(cancel_id, |ui| close.show(ui, text, t)).inner;
                                if r.clicked() {
                                    answer = Some(Answer::Cancel);
                                }
                                if first {
                                    r.request_focus();
                                }
                            }
                        }
                    });
                });
        });
    let title = question.title.clone();
    modal
        .response
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Dialog, true, &title));
    // Escape cancels; a click on the dimmed window does nothing, as in Windows.
    if modal.is_top_modal && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
        answer = Some(Answer::Cancel);
    }
    if answer.is_some() {
        ctx.data_mut(|d| {
            d.remove::<bool>(opened_key);
            d.remove::<(Vec2, bool)>(settle_key);
        });
    } else if settled {
        // Focus goes to the default button on the first frame the card is seen.
        ctx.data_mut(|d| d.insert_temp(opened_key, true));
    } else {
        let size = modal.response.rect.size();
        ctx.data_mut(|d| d.insert_temp(settle_key, (size, size == last_size)));
        ctx.request_repaint();
    }
    answer
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Look {
    backdrop: Color32,
    body: Color32,
    band: Color32,
    border: Color32,
    shadow: Shadow,
}

fn look(t: &Theme) -> Look {
    if t.mode == Mode::HighContrast {
        return Look {
            backdrop: crate::theme::black(0x99),
            body: t.window,
            band: t.window,
            border: t.text,
            shadow: Shadow::NONE,
        };
    }
    let dark = t.mode == Mode::Dark;
    Look {
        backdrop: crate::theme::black(if dark { 0x80 } else { 0x4D }),
        body: t.card,
        band: t.window,
        border: t.border_strong(),
        shadow: Shadow {
            offset: [0, 8],
            blur: 32,
            spread: 0,
            color: crate::theme::black(if dark { 0x90 } else { 0x38 }),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::contrast;
    use eframe::egui::{Event, Rect, accesskit, pos2};

    fn themes() -> Vec<Theme> {
        let blue = crate::theme::WINDOWS_BLUE;
        vec![
            Theme::light(blue),
            Theme::dark(blue),
            Theme::high_contrast(),
        ]
    }

    #[test]
    fn its_words_can_be_read() {
        for t in themes() {
            let l = look(&t);
            for ground in [l.body, l.band] {
                assert!(contrast(t.text, ground) >= 4.5, "{:?} text", t.mode);
            }
            assert!(contrast(t.caution, l.body) >= 4.5, "{:?} warning", t.mode);
        }
    }

    #[test]
    fn a_final_step_or_an_unselected_box_makes_cancel_the_default() {
        let mut q = Question::new("Clean", vec![], "Clean");
        assert!(!q.cancel_is_default() && q.ready());
        q.final_step = true;
        assert!(q.cancel_is_default(), "final step");
        q.final_step = false;
        q.check = Some(("I have a backup".into(), false));
        assert!(!q.ready() && q.cancel_is_default(), "box not selected");
        q.check = Some(("I have a backup".into(), true));
        assert!(q.ready() && !q.cancel_is_default());
        q.check = None;
        q.choices = vec![("Clean".into(), false), ("Stop Sync".into(), false)];
        assert!(!q.ready(), "no step chosen");
        q.choices[1].1 = true;
        assert!(q.ready(), "one step is enough");
        q.choices[1].1 = false;
        q.choices_optional = true;
        assert!(q.ready(), "a list to set can be saved with every box clear");
        q.choices_optional = false;
        q.yes = None;
        assert!(q.cancel_is_default(), "only Close");
    }

    struct Run {
        ctx: egui::Context,
        text: Text,
        t: Theme,
        time: f64,
    }

    impl Run {
        fn new() -> Self {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            Self {
                ctx,
                text: Text::new(),
                t: themes().remove(0),
                time: 0.0,
            }
        }

        fn frame(
            &mut self,
            q: &mut Question,
            events: Vec<Event>,
        ) -> (Option<Answer>, accesskit::TreeUpdate) {
            self.time += 0.1;
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 700.0))),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let (text, t) = (&mut self.text, self.t);
            let mut answer = None;
            let mut out = self.ctx.run_ui(input, |ui| {
                answer = ask(ui.ctx(), text, &t, q);
            });
            // No renderer here takes the text textures; dropping them unread is the point.
            out.textures_delta.clear();
            (
                answer,
                out.platform_output.accesskit_update.expect("a tree"),
            )
        }
    }

    impl Run {
        /// Opens `q` and runs frames until its card is seen; returns that first seen frame's
        /// tree. Fails if the card never settles.
        fn open(&mut self, q: &mut Question) -> accesskit::TreeUpdate {
            let mut trees = Vec::new();
            for _ in 0..10 {
                let seen = self
                    .ctx
                    .data(|d| d.get_temp::<(Vec2, bool)>(area_id(q).with("settled")))
                    .is_some_and(|(_, settled)| settled);
                let (_, tree) = self.frame(q, vec![]);
                trees.push(tree);
                if seen {
                    return trees.pop().expect("a tree");
                }
            }
            panic!("the dialog never settled");
        }
    }

    fn key(key: Key) -> Vec<Event> {
        vec![Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }]
    }

    fn focused_button(tree: &accesskit::TreeUpdate) -> Option<String> {
        tree.nodes
            .iter()
            .find(|(id, _)| *id == tree.focus)
            .filter(|(_, n)| n.role() == accesskit::Role::Button)
            .map(|(_, n)| n.label().unwrap_or_default().to_string())
    }

    /// Where the open dialog's card is, as egui keeps it after the last frame.
    fn card(run: &Run, q: &Question) -> Option<Rect> {
        egui::AreaState::load(&run.ctx, area_id(q)).map(|s| s.rect())
    }

    /// A dialog that follows another of a different size is placed for its own size from its
    /// first visible frame, so it never jumps when it opens.
    #[test]
    fn a_dialog_opens_where_it_stays() {
        let mut run = Run::new();
        let mut short = Question::new("Clean?", vec!["One line.".into()], "Clean");
        for _ in 0..3 {
            run.frame(&mut short, vec![]);
        }
        let lines: Vec<String> = (0..12)
            .map(|i| format!("Line {i} of a long dialog."))
            .collect();
        let mut long = Question {
            title: "What is in Quieter Windows".into(),
            lines,
            ..Question::default()
        };
        run.open(&mut long);
        let first = card(&run, &long);
        run.frame(&mut long, vec![]);
        run.frame(&mut long, vec![]);
        let settled = card(&run, &long);
        assert!(settled.is_some());
        assert_eq!(first, settled, "the card moved after it opened");
    }

    #[test]
    fn enter_goes_ahead_only_when_that_is_safe() {
        let mut run = Run::new();
        let mut q = Question::new("Clean 1.2 GB?", vec!["Temporary files".into()], "Clean");
        let tree2 = run.open(&mut q);
        let dialog = tree2.nodes.iter().any(|(_, n)| {
            n.role() == accesskit::Role::Dialog && n.label() == Some("Clean 1.2 GB?")
        });
        assert!(dialog, "a screen reader hears a dialog named by its title");
        assert_eq!(focused_button(&tree2).as_deref(), Some("Clean"));
        assert_eq!(run.frame(&mut q, key(Key::Enter)).0, Some(Answer::Yes));

        let mut run = Run::new();
        let mut q = Question {
            final_step: true,
            ..Question::new("Remove for good?", vec![], "Remove")
        };
        let tree = run.open(&mut q);
        assert_eq!(
            focused_button(&tree).as_deref(),
            Some("Cancel"),
            "final step"
        );
        assert_eq!(run.frame(&mut q, key(Key::Enter)).0, Some(Answer::Cancel));
    }

    #[test]
    fn escape_cancels_and_an_unselected_box_holds_the_button() {
        let mut run = Run::new();
        let mut q = Question {
            check: Some(("I have a backup".into(), false)),
            ..Question::new("Restore the registry?", vec![], "Restore")
        };
        let tree = run.open(&mut q);
        let held = tree.nodes.iter().any(|(_, n)| {
            n.role() == accesskit::Role::Button && n.label() == Some("Restore") && n.is_disabled()
        });
        assert!(held, "Restore waits for the box");
        assert_eq!(run.frame(&mut q, key(Key::Escape)).0, Some(Answer::Cancel));
    }
}

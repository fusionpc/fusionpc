//! Tooltips as Windows 11 draws them: a small card with a thin border and a soft shadow, the text
//! in DirectWrite, an optional bold first line, wrapped at [`WRAP`] points. A tip waits as long
//! as Windows' own tooltips do before it shows (`fusionpc_win::tooltip_delay`), then stays where
//! it opened rather than following the pointer, kept inside the window. A control with keyboard
//! focus shows its tip too, under the control. Clicking hides the tip until the pointer leaves.
//! Its text is also the control's description for screen readers, unless told otherwise.

use eframe::egui::{
    self, Area, Color32, CornerRadius, Frame, Id, Margin, Order, Pos2, Rect, Response, Shadow,
    Stroke, Ui, Vec2, pos2, vec2,
};

use crate::text::{Ink, Role, Text};
use crate::theme::{Mode, Theme};

/// The widest a tip's text runs before it wraps, in points.
pub const WRAP: f32 = 320.0;
/// How far below a focused control the tip opens.
const BELOW_CONTROL: f32 = 6.0;
/// The pointer's size at 100 % when Windows does not say otherwise.
const CURSOR: u32 = 32;

/// How far below the pointer the tip opens: the pointer's whole height, as Windows' own tips do,
/// so the arrow never covers the words. Follows a pointer made bigger in Settings > Accessibility
/// (`CursorBaseSize`, 32 to 256).
fn below_pointer() -> f32 {
    use fusionpc_core::registry::{Hive, Registry, SystemRegistry, View};
    let size = SystemRegistry
        .get(
            Hive::CurrentUser,
            View::Native,
            r"Control Panel\Cursors",
            "CursorBaseSize",
        )
        .ok()
        .flatten()
        .and_then(|v| v.as_dword())
        .unwrap_or(CURSOR);
    pointer_gap(size)
}

/// The gap for a pointer `size` logical pixels tall, kept to the sizes Windows offers.
fn pointer_gap(size: u32) -> f32 {
    size.clamp(CURSOR, 256) as f32
}
/// How far above the pointer or control it ends when there is no room below.
const ABOVE: f32 = 6.0;

pub struct Tooltip<'a> {
    title: &'a str,
    body: &'a str,
    describe: bool,
}

impl<'a> Tooltip<'a> {
    pub fn new(body: &'a str) -> Self {
        Self {
            title: "",
            body,
            describe: true,
        }
    }

    /// A bold first line, such as a row's title.
    pub fn title(mut self, title: &'a str) -> Self {
        self.title = title;
        self
    }

    /// Leaves the screen-reader description alone, for a control whose name already says it.
    pub fn silent(mut self) -> Self {
        self.describe = false;
        self
    }

    /// Shows the tip for `response` when its time has come. Call it after the control's
    /// `widget_info`, every frame.
    pub fn show(self, ui: &Ui, response: &Response, text: &mut Text, t: &Theme) {
        let ctx = ui.ctx().clone();
        let words = spoken(self.title, self.body);
        if words.is_empty() {
            return;
        }
        if self.describe {
            ctx.accesskit_node_builder(response.id, |node| node.set_description(words.clone()));
        }
        let key = response.id.with("tooltip");
        let by_pointer = response.hovered();
        let by_focus = response.has_focus();
        if !by_pointer && !by_focus {
            ctx.data_mut(|d| d.remove::<Shown>(key));
            return;
        }
        let now = ctx.input(|i| i.time);
        let mut shown = ctx
            .data(|d| d.get_temp::<Shown>(key))
            .unwrap_or_else(|| Shown {
                since: now,
                at: None,
                what: words.clone(),
                hidden: false,
            });
        if by_pointer && ctx.input(|i| i.pointer.any_pressed()) {
            shown.hidden = true;
        }
        let pointer = ctx.input(|i| i.pointer.hover_pos());
        // New words under the same control (another piece of a ring): move to the pointer.
        if shown.what != words {
            shown.what = words;
            shown.at = None;
        }
        let wait = fusionpc_win::tooltip_delay().as_secs_f64();
        let waited = now - shown.since;
        let due = !shown.hidden && waited >= wait;
        if due && shown.at.is_none() {
            // Under the pointer, or under the focused control; above either when there is no room.
            shown.at = Some(match pointer.filter(|_| by_pointer) {
                Some(p) => Anchor {
                    below: p + vec2(0.0, below_pointer()),
                    above: p.y - ABOVE,
                },
                None => Anchor {
                    below: response.rect.left_bottom() + vec2(0.0, BELOW_CONTROL),
                    above: response.rect.top() - ABOVE,
                },
            });
        }
        let (at, hidden) = (shown.at, shown.hidden);
        ctx.data_mut(|d| d.insert_temp(key, shown));
        if hidden {
            return;
        }
        let Some(at) = at.filter(|_| due) else {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64((wait - waited).max(0.0)));
            return;
        };
        card(&ctx, key, at, self.title, self.body, text, t);
    }
}

/// Where a tip opens: its top-left corner below the pointer or control, and the line its bottom
/// edge keeps to when it opens above instead.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Anchor {
    below: Pos2,
    above: f32,
}

/// The tip's top-left corner: below when it fits in `screen`, else above, and never past the
/// right edge or above the top.
fn place(anchor: Anchor, size: Vec2, screen: Rect) -> Pos2 {
    let y = if anchor.below.y + size.y <= screen.bottom() {
        anchor.below.y
    } else {
        (anchor.above - size.y).max(screen.top())
    };
    let x = anchor
        .below
        .x
        .min(screen.right() - size.x)
        .max(screen.left());
    pos2(x, y)
}

/// Where a tip stands: since when the pointer or focus has been on the control, where it opened,
/// which words it shows, and whether a click put it away.
#[derive(Clone, Debug)]
struct Shown {
    since: f64,
    at: Option<Anchor>,
    what: String,
    hidden: bool,
}

fn card(
    ctx: &egui::Context,
    id: Id,
    anchor: Anchor,
    title: &str,
    body: &str,
    text: &mut Text,
    t: &Theme,
) {
    let look = look(t);
    let ink = Ink::new(t.text, look.fill);
    let measure = |text: &mut Text, s: &str, role| {
        if s.is_empty() {
            Vec2::ZERO
        } else {
            text.measure(ctx, s, role, ink, Some(WRAP))
        }
    };
    let (head, rest) = (
        measure(text, title, Role::BodyStrong),
        measure(text, body, Role::Caption),
    );
    let gap = if head.y > 0.0 && rest.y > 0.0 {
        2.0
    } else {
        0.0
    };
    // The words, the frame's margins (9 and 9 across, 6 and 8 down) and its 1-point border.
    let size = vec2(head.x.max(rest.x) + 20.0, head.y + gap + rest.y + 16.0);
    let at = place(anchor, size, ctx.content_rect());
    Area::new(id)
        .order(Order::Tooltip)
        .fixed_pos(at)
        .constrain(true)
        .interactable(false)
        .show(ctx, |ui| {
            Frame::new()
                .fill(look.fill)
                .stroke(Stroke::new(1.0, look.border))
                .corner_radius(CornerRadius::same(4))
                .inner_margin(Margin {
                    left: 9,
                    right: 9,
                    top: 6,
                    bottom: 8,
                })
                .shadow(look.shadow)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    if !title.is_empty() {
                        text.label(ui, title, Role::BodyStrong, ink, Some(WRAP));
                    }
                    if !body.is_empty() {
                        text.label(ui, body, Role::Caption, ink, Some(WRAP));
                    }
                });
        });
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Look {
    fill: Color32,
    border: Color32,
    shadow: Shadow,
}

fn look(t: &Theme) -> Look {
    if t.mode == Mode::HighContrast {
        return Look {
            fill: t.window,
            border: t.text,
            shadow: Shadow::NONE,
        };
    }
    let alpha = if t.mode == Mode::Dark { 0x60 } else { 0x24 };
    Look {
        fill: t.card,
        border: t.border_strong(),
        shadow: Shadow {
            offset: [0, 2],
            blur: 8,
            spread: 0,
            color: Color32::from_black_alpha(alpha),
        },
    }
}

/// The tip's words in one line for a screen reader: the title, then the body.
fn spoken(title: &str, body: &str) -> String {
    match (title.is_empty(), body.is_empty()) {
        (true, _) => body.to_string(),
        (false, true) => title.to_string(),
        (false, false) => format!("{title}. {body}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::contrast;
    use crate::widgets::Button;
    use eframe::egui::accesskit;

    #[test]
    fn the_tip_can_be_read_and_stands_off_the_page() {
        let blue = Color32::from_rgb(0x00, 0x78, 0xD7);
        for t in [
            Theme::light(blue),
            Theme::dark(blue),
            Theme::high_contrast(),
        ] {
            let l = look(&t);
            assert!(contrast(t.text, l.fill) >= 4.5, "{:?} text", t.mode);
            assert!(contrast(l.border, t.window) >= 1.3, "{:?} edge", t.mode);
        }
    }

    #[test]
    fn a_tip_with_no_room_below_opens_above_and_stays_in_the_window() {
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0));
        let size = vec2(300.0, 80.0);
        let anchor = |x: f32, y: f32| Anchor {
            below: pos2(x, y + 20.0),
            above: y - 6.0,
        };
        assert_eq!(
            place(anchor(100.0, 200.0), size, screen),
            pos2(100.0, 220.0),
            "room below"
        );
        let low = place(anchor(100.0, 560.0), size, screen);
        assert_eq!(low.y, 560.0 - 6.0 - 80.0, "above, clear of the pointer");
        assert_eq!(
            place(anchor(700.0, 200.0), size, screen).x,
            500.0,
            "off the right edge"
        );
        let tall = vec2(300.0, 700.0);
        assert_eq!(
            place(anchor(100.0, 300.0), tall, screen).y,
            0.0,
            "never above the top"
        );
    }

    #[test]
    fn the_tip_opens_below_the_whole_pointer() {
        assert_eq!(pointer_gap(32), 32.0);
        assert_eq!(pointer_gap(96), 96.0);
        // A value Windows never writes is kept to the sizes it offers.
        assert_eq!(pointer_gap(0), 32.0);
        assert_eq!(pointer_gap(10_000), 256.0);
    }

    #[test]
    fn a_title_comes_first() {
        assert_eq!(
            spoken("", "Needs administrator rights"),
            "Needs administrator rights"
        );
        assert_eq!(spoken("Power plan", ""), "Power plan");
        assert_eq!(spoken("Power plan", "Balanced"), "Power plan. Balanced");
        assert_eq!(spoken("", ""), "");
    }

    fn frame(
        ctx: &egui::Context,
        text: &mut Text,
        t: &Theme,
        input: egui::RawInput,
    ) -> egui::FullOutput {
        let mut out = ctx.run_ui(input, |ui| {
            let r = Button::new("Repair").show(ui, text, t);
            Tooltip::new("Needs administrator rights").show(ui, &r, text, t);
        });
        // No renderer here takes the text textures; dropping them unread is the point.
        out.textures_delta.clear();
        out
    }

    fn input(time: f64, pointer: Pos2) -> egui::RawInput {
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0))),
            time: Some(time),
            events: vec![egui::Event::PointerMoved(pointer)],
            ..Default::default()
        }
    }

    /// The tip waits for Windows' delay under the pointer, and its words describe the button.
    #[test]
    fn the_tip_waits_then_shows_and_describes_its_control() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let t = Theme::light(Color32::from_rgb(0x00, 0x78, 0xD7));
        let mut text = Text::new();
        let on_button = pos2(20.0, 15.0);
        let tip_layer = |ctx: &egui::Context| {
            ctx.memory(|m| {
                m.areas()
                    .visible_layer_ids()
                    .iter()
                    .any(|l| l.order == Order::Tooltip)
            })
        };
        let out = frame(&ctx, &mut text, &t, input(0.0, on_button));
        let described = out
            .platform_output
            .accesskit_update
            .expect("a tree")
            .nodes
            .iter()
            .any(|(_, n)| {
                n.role() == accesskit::Role::Button
                    && n.description() == Some("Needs administrator rights")
            });
        assert!(described, "the tip's words describe the button");
        frame(&ctx, &mut text, &t, input(0.05, on_button));
        assert!(!tip_layer(&ctx), "not straight away");
        let wait = fusionpc_win::tooltip_delay().as_secs_f64();
        frame(&ctx, &mut text, &t, input(wait + 0.1, on_button));
        frame(&ctx, &mut text, &t, input(wait + 0.2, on_button));
        assert!(tip_layer(&ctx), "after Windows' delay");
        frame(&ctx, &mut text, &t, input(wait + 0.3, pos2(700.0, 500.0)));
        frame(&ctx, &mut text, &t, input(wait + 0.4, pos2(700.0, 500.0)));
        assert!(!tip_layer(&ctx), "gone once the pointer leaves");
    }
}

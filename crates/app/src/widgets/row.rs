//! The row every list in the app is made of, as in Windows Settings: an icon, a title with one
//! line under it, and the row's control on the right (a switch, a button, a drop-down), all
//! centred on one height so lists line up. The row lightens under the pointer. Text that does
//! not fit ends in an ellipsis, and the row's tooltip then says all of it.

use eframe::egui::{
    self, Align, Color32, CornerRadius, Layout, Rect, Response, Sense, Stroke, StrokeKind, Ui,
    UiBuilder, pos2, vec2,
};

use crate::text::{Ink, Role, Text};
use crate::theme::{Mode, Theme, mix};

/// Every row is this tall, so lists line up like the lists in Windows Settings.
pub const HEIGHT: f32 = 68.0;
/// The space between rows in a list.
pub const SPACING: f32 = 4.0;
/// The room inside a row, left and right.
pub const PAD: f32 = 16.0;
/// The icon's column, and the space after it and before the control.
const ICON: f32 = 20.0;
const GAP: f32 = 16.0;
/// The least room the title keeps beside the control; with less, the control goes on a second
/// line under the text and the row grows by [`SECOND_LINE`].
const MIN_TEXT: f32 = 160.0;
const SECOND_LINE: f32 = 44.0;

/// One row. Build it, then [`Row::show`] it with the control drawn by the closure.
pub struct Row<'a> {
    glyph: &'a str,
    picture: Option<egui::TextureId>,
    title: &'a str,
    detail: &'a str,
    status: &'a str,
    status_color: Option<Color32>,
}

impl<'a> Row<'a> {
    /// `glyph` is a Segoe Fluent Icons character, or "" for none (the column stays, so titles
    /// line up). `detail` may be "".
    pub fn new(glyph: &'a str, title: &'a str, detail: &'a str) -> Self {
        Self {
            glyph,
            picture: None,
            title,
            detail,
            status: "",
            status_color: None,
        }
    }

    /// The status in this colour instead of grey, such as a protection's On or Off.
    pub fn status_color(mut self, color: Color32) -> Self {
        self.status_color = Some(color);
        self
    }

    /// A word or two in grey, such as "Installed", drawn on the row's own fill: at the right
    /// edge, or just left of the control when there is one.
    pub fn status(mut self, status: &'a str) -> Self {
        self.status = status;
        self
    }

    /// A picture in the icon's place, such as a program's own icon; drawn 24 points square.
    pub fn picture(mut self, picture: Option<egui::TextureId>) -> Self {
        self.picture = picture;
        self
    }

    /// Draws the row across the whole width, with `control` laid out from the right edge
    /// inwards. Name the control after the row (`.name(title)`) when it has no label of its
    /// own. Returns the row's response (for hover) and what `control` returned.
    pub fn show<R>(
        self,
        ui: &mut Ui,
        text: &mut Text,
        t: &Theme,
        control: impl FnOnce(&mut Ui, &mut Text) -> R,
    ) -> (Response, R) {
        let width = ui.available_width();
        // How wide the control was last time decides whether it fits beside the text. A row whose
        // control would squeeze the title (a narrow window, large text) puts it on a line below.
        let memo = ui.scope_id().with(("row-control", self.title));
        let last = ui.ctx().data(|d| d.get_temp::<f32>(memo)).unwrap_or(0.0);
        let stacked = stacks(width, last);
        let height = if stacked {
            HEIGHT + SECOND_LINE
        } else {
            HEIGHT
        };
        let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        // The band the icon and text are centred in: the whole row, or its first line.
        let band = Rect::from_min_size(rect.min, vec2(width, HEIGHT));
        let hovered = ui.rect_contains_pointer(rect);
        let look = look(t, hovered);
        ui.painter().rect(
            rect,
            CornerRadius::same(4),
            look.fill,
            Stroke::new(1.0, look.border),
            StrokeKind::Inside,
        );
        // The row a search chose scrolls into view and wears the accent frame for a moment.
        super::highlight::row(ui, rect, self.title, t);

        // The control first: its width decides how much room the text has.
        let inside = rect.shrink2(vec2(PAD, 0.0));
        let control_band = if stacked {
            Rect::from_min_max(
                pos2(inside.left(), rect.bottom() - SECOND_LINE - 8.0),
                pos2(inside.right(), rect.bottom() - 8.0),
            )
        } else {
            inside
        };
        let mut right = ui.new_child(
            UiBuilder::new()
                .max_rect(control_band)
                .layout(Layout::right_to_left(Align::Center)),
        );
        let out = control(&mut right, text);
        // Laid out from the right, so the status sits just left of the control.
        if !self.status.is_empty() {
            let ink = Ink::new(self.status_color.unwrap_or(t.secondary), look.fill);
            text.label(&mut right, self.status, Role::Body, ink, None);
        }
        let used = right.min_rect();
        ui.ctx().data_mut(|d| d.insert_temp(memo, used.width()));
        let control_left = if used.width() > 0.0 && !stacked {
            used.left() - GAP
        } else {
            inside.right()
        };

        let ctx = ui.ctx().clone();
        let mut x = inside.left();
        if let Some(picture) = self.picture {
            let side = 24.0;
            let at =
                Rect::from_center_size(pos2(x + ICON / 2.0, band.center().y), vec2(side, side));
            let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            ui.painter().image(picture, at, uv, Color32::WHITE);
        } else if !self.glyph.is_empty() {
            let ink = Ink::new(t.text, look.fill);
            let size = text.measure(&ctx, self.glyph, Role::IconLarge, ink, None);
            let at = pos2(x + (ICON - size.x) / 2.0, band.center().y - size.y / 2.0);
            text.paint(ui, at, self.glyph, Role::IconLarge, ink, None);
        }
        x += ICON + GAP;
        let room = (control_left - x).max(0.0);
        let title_ink = Ink::new(t.text, look.fill);
        let detail_ink = Ink::new(t.secondary, look.fill);
        let (title, cut_title) = text.fit(&ctx, self.title, Role::Body, title_ink, room);
        let (detail, cut_detail) = if self.detail.is_empty() {
            (String::new(), false)
        } else {
            text.fit(&ctx, self.detail, Role::Caption, detail_ink, room)
        };
        let title_size = text.measure(&ctx, &title, Role::Body, title_ink, None);
        let detail_size = if detail.is_empty() {
            vec2(0.0, 0.0)
        } else {
            text.measure(&ctx, &detail, Role::Caption, detail_ink, None)
        };
        let top = band.center().y - (title_size.y + detail_size.y) / 2.0;
        let clip = Rect::from_min_max(pos2(x, band.top()), pos2(control_left, band.bottom()));
        let mut words = ui.new_child(UiBuilder::new().max_rect(clip));
        words.set_clip_rect(clip.intersect(ui.clip_rect()));
        text.paint(&words, pos2(x, top), &title, Role::Body, title_ink, None);
        if !detail.is_empty() {
            let at = pos2(x, top + title_size.y);
            text.paint(&words, at, &detail, Role::Caption, detail_ink, None);
        }

        let spoken = spoken(self.title, self.detail);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &spoken));
        // The row's name already says all of it, so the tip adds nothing for a screen reader.
        if cut_title || cut_detail {
            super::Tooltip::new(self.detail)
                .title(self.title)
                .silent()
                .show(ui, &response, text, t);
        }
        (response, out)
    }
}

/// Whether a row `width` wide puts a control `control` wide on a second line: when beside it the
/// title would keep less than [`MIN_TEXT`]. A row without a control never does.
fn stacks(width: f32, control: f32) -> bool {
    control > 0.0 && width - 2.0 * PAD - ICON - GAP - (control + GAP) < MIN_TEXT
}

/// The row's fill and border, at rest or under the pointer.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Look {
    fill: Color32,
    border: Color32,
}

fn look(t: &Theme, hovered: bool) -> Look {
    match (t.mode, hovered) {
        // High contrast keeps its colours; the border takes the highlight instead.
        (Mode::HighContrast, true) => Look {
            fill: t.card,
            border: t.selected,
        },
        (_, true) => Look {
            fill: mix(t.card, t.text, 0.035),
            border: t.border,
        },
        (_, false) => Look {
            fill: t.card,
            border: t.border,
        },
    }
}

/// What a screen reader says for the row, and its tooltip when text was cut: the title, then the
/// line under it.
fn spoken(title: &str, detail: &str) -> String {
    if detail.is_empty() {
        title.to_string()
    } else {
        format!("{title}. {detail}")
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_control_that_would_squeeze_the_title_goes_under_it() {
        use super::stacks;
        // A switch beside a title in a usual window.
        assert!(!stacks(600.0, 40.0));
        // Apply and Undo with a count in a narrow column: the title would keep almost nothing.
        assert!(stacks(450.0, 300.0));
        // No control, no second line, however narrow.
        assert!(!stacks(100.0, 0.0));
    }

    use super::*;
    use crate::theme::contrast;
    use crate::widgets::{Button, CheckBox, DropDown, Toggle};
    use eframe::egui::accesskit;

    fn themes() -> Vec<Theme> {
        let blue = Color32::from_rgb(0x00, 0x78, 0xD7);
        vec![
            Theme::light(blue),
            Theme::dark(blue),
            Theme::high_contrast(),
        ]
    }

    #[test]
    fn hover_shows_and_text_stays_readable() {
        for t in themes() {
            let rest = look(&t, false);
            let over = look(&t, true);
            assert_ne!(rest, over, "{:?}: hover must show", t.mode);
            for fill in [rest.fill, over.fill] {
                assert!(contrast(t.text, fill) >= 4.5, "{:?} title", t.mode);
                assert!(contrast(t.secondary, fill) >= 4.5, "{:?} detail", t.mode);
            }
        }
    }

    #[test]
    fn the_row_says_its_title_then_its_detail() {
        assert_eq!(spoken("Recycle Bin", ""), "Recycle Bin");
        assert_eq!(
            spoken("Recycle Bin", "2 GB"),
            "Recycle Bin. 2 GB",
            "a pause between the two"
        );
    }

    /// Every row and every control in it reaches a screen reader with a name, as AccessKit
    /// builds the tree from one frame.
    #[test]
    fn every_row_and_its_control_have_a_name() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let t = themes().remove(0);
        let mut text = Text::new();
        let (mut on, mut checked, mut pick) = (true, false, 0);
        let options = ["Balanced", "Best performance"];
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0))),
            ..Default::default()
        };
        let out = ctx.run_ui(input, |ui| {
            Row::new("\u{E7E8}", "Start with Windows", "In the notification area").show(
                ui,
                &mut text,
                &t,
                |ui, text| {
                    Toggle::new(&mut on, "")
                        .name("Start with Windows")
                        .show(ui, text, &t)
                },
            );
            Row::new("", "Recycle Bin", "").show(ui, &mut text, &t, |ui, text| {
                CheckBox::new(&mut checked, "")
                    .name("Recycle Bin")
                    .show(ui, text, &t)
            });
            Row::new("\u{E945}", "Power plan", "").show(ui, &mut text, &t, |ui, text| {
                DropDown::new("plan", &mut pick, &options)
                    .name("Power plan")
                    .show(ui, text, &t)
            });
            Row::new("\u{E74D}", "Temporary files", "1.2 GB").show(
                ui,
                &mut text,
                &t,
                |ui, text| Button::new("Clean").show(ui, text, &t),
            );
        });
        let mut out = out;
        // No renderer here takes the text textures; dropping them unread is the point.
        out.textures_delta.clear();
        let update = out
            .platform_output
            .accesskit_update
            .expect("AccessKit is on, so the frame carries a tree");
        let named = |role: accesskit::Role| -> Vec<String> {
            update
                .nodes
                .iter()
                .filter(|(_, node)| node.role() == role)
                // AccessKit names a label by its value, everything else by its label.
                .map(|(_, node)| {
                    let name = if role == accesskit::Role::Label {
                        node.value()
                    } else {
                        node.label()
                    };
                    name.unwrap_or_default().to_string()
                })
                .collect()
        };
        assert_eq!(named(accesskit::Role::Switch), ["Start with Windows"]);
        assert_eq!(named(accesskit::Role::CheckBox), ["Recycle Bin"]);
        assert_eq!(named(accesskit::Role::ComboBox), ["Power plan"]);
        assert_eq!(named(accesskit::Role::Button), ["Clean"]);
        let labels = named(accesskit::Role::Label);
        for row in [
            "Start with Windows. In the notification area",
            "Recycle Bin",
            "Power plan",
            "Temporary files. 1.2 GB",
        ] {
            assert!(labels.iter().any(|l| l == row), "{row} in {labels:?}");
        }
    }
}

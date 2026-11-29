//! The app's colours, following Windows: light or dark from the personalisation setting, the
//! accent colour the person chose, and high contrast when it is on.
//!
//! `FUSIONPC_THEME=light|dark|contrast` overrides the reading, for screenshots and checks.

use eframe::egui::{Color32, CornerRadius, Style, style::ScrollStyle};
use fusionpc_win::registry::{Hive, View, values};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Light,
    Dark,
    HighContrast,
}

/// The colours every control and page takes. Charts keep their own (health and data colours).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Theme {
    pub mode: Mode,
    /// Behind everything.
    pub window: Color32,
    pub pane: Color32,
    pub card: Color32,
    pub border: Color32,
    pub text: Color32,
    pub secondary: Color32,
    pub accent: Color32,
    pub on_accent: Color32,
    pub control: Color32,
    pub control_border: Color32,
    /// Hovered or selected rows and menu items.
    pub selected: Color32,
    /// The empty part of rings and bars.
    pub track: Color32,
    /// Text that warns, such as a question's "cannot be undone" (Windows' caution colour).
    pub caution: Color32,
}

/// How an area of the score stands (the WinUI app's colours): nothing takes points off, a few
/// points, worth a look, needs action now.
pub const AREA_FINE: Color32 = Color32::from_rgb(0x26, 0xA6, 0x46);
pub const AREA_MINOR: Color32 = Color32::from_rgb(0xD4, 0xAC, 0x0D);
pub const AREA_LOOK: Color32 = Color32::from_rgb(0xF0, 0x8C, 0x00);
pub const AREA_NEEDS_ACTION: Color32 = Color32::from_rgb(0xD1, 0x34, 0x38);

/// Windows 11's default blue, when the accent colour cannot be read.
const DEFAULT_ACCENT: Color32 = Color32::from_rgb(0x00, 0x5F, 0xB8);

/// What data is drawn in (bars of a drive, of start times, folders on a map): Windows' blue.
pub const DATA: Color32 = Color32::from_rgb(0x00, 0x78, 0xD4);

impl Theme {
    pub fn light(accent: Color32) -> Self {
        let accent = darker(accent);
        Self {
            mode: Mode::Light,
            window: Color32::from_rgb(0xF3, 0xF3, 0xF3),
            pane: Color32::from_rgb(0xEE, 0xEE, 0xEE),
            card: Color32::from_rgb(0xFB, 0xFB, 0xFB),
            border: Color32::from_rgb(0xE5, 0xE5, 0xE5),
            text: Color32::from_rgb(0x1A, 0x1A, 0x1A),
            secondary: Color32::from_rgb(0x5C, 0x5C, 0x5C),
            accent,
            on_accent: readable_on(accent),
            control: Color32::from_rgb(0xFE, 0xFE, 0xFE),
            control_border: Color32::from_rgb(0xD1, 0xD1, 0xD1),
            selected: Color32::from_rgb(0xE6, 0xE6, 0xE6),
            track: Color32::from_rgb(0xE3, 0xE3, 0xE3),
            caution: Color32::from_rgb(0x9D, 0x5D, 0x00),
        }
    }

    pub fn dark(accent: Color32) -> Self {
        let accent = lighter(accent);
        Self {
            mode: Mode::Dark,
            window: Color32::from_rgb(0x20, 0x20, 0x20),
            pane: Color32::from_rgb(0x1C, 0x1C, 0x1C),
            card: Color32::from_rgb(0x2B, 0x2B, 0x2B),
            border: Color32::from_rgb(0x1D, 0x1D, 0x1D),
            text: Color32::WHITE,
            secondary: Color32::from_rgb(0xC5, 0xC5, 0xC5),
            accent,
            on_accent: readable_on(accent),
            control: Color32::from_rgb(0x37, 0x37, 0x37),
            control_border: Color32::from_rgb(0x45, 0x45, 0x45),
            selected: Color32::from_rgb(0x2D, 0x2D, 0x2D),
            track: Color32::from_rgb(0x3A, 0x3A, 0x3A),
            caution: Color32::from_rgb(0xFC, 0xE1, 0x00),
        }
    }

    /// Windows' default high-contrast theme (Night sky's colours): black ground, white text,
    /// yellow for what can be pressed, cyan for selection.
    pub fn high_contrast() -> Self {
        let yellow = Color32::from_rgb(0xFF, 0xFF, 0x00);
        Self {
            mode: Mode::HighContrast,
            window: Color32::BLACK,
            pane: Color32::BLACK,
            card: Color32::BLACK,
            border: Color32::WHITE,
            text: Color32::WHITE,
            secondary: Color32::WHITE,
            accent: Color32::from_rgb(0x00, 0xFF, 0xFF),
            on_accent: Color32::BLACK,
            control: Color32::BLACK,
            control_border: yellow,
            selected: Color32::from_rgb(0x1A, 0xEB, 0xFF),
            track: Color32::from_rgb(0x80, 0x80, 0x80),
            caution: yellow,
        }
    }

    /// The theme Windows asks for now.
    pub fn from_windows() -> Self {
        let forced = std::env::var("FUSIONPC_THEME")
            .ok()
            .map(|t| t.to_ascii_lowercase());
        let accent = accent();
        match forced.as_deref() {
            Some("light") => return Self::light(accent),
            Some("dark") => return Self::dark(accent),
            Some("contrast") => return Self::high_contrast(),
            _ => {}
        }
        if fusionpc_win::high_contrast() {
            Self::high_contrast()
        } else if apps_dark() {
            Self::dark(accent)
        } else {
            Self::light(accent)
        }
    }

    pub fn dark_mode(&self) -> bool {
        self.mode != Mode::Light
    }

    /// A border that shows where an empty control is (3:1 against a card, as WCAG asks of the
    /// parts of controls); the plain border is only for cards.
    pub fn border_strong(&self) -> Color32 {
        mix(self.secondary, self.card, 0.3)
    }
}

fn dword(path: &str, name: &str) -> Option<u32> {
    values(Hive::CurrentUser, View::Native, path)
        .ok()?
        .into_iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .and_then(|(_, value)| value.as_dword())
}

/// Whether apps should be dark (`AppsUseLightTheme` is 0). Light when it cannot be read.
fn apps_dark() -> bool {
    dword(
        r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
        "AppsUseLightTheme",
    ) == Some(0)
}

/// The accent colour the person chose in Windows, or Windows' default blue.
pub fn accent() -> Color32 {
    accent_color().unwrap_or(DEFAULT_ACCENT)
}

/// The accent colour the person chose, as the window manager keeps it (0xAABBGGRR).
fn accent_color() -> Option<Color32> {
    dword(r"Software\Microsoft\Windows\DWM", "AccentColor").map(from_abgr)
}

fn from_abgr(value: u32) -> Color32 {
    let [r, g, b, _] = value.to_le_bytes();
    Color32::from_rgb(r, g, b)
}

/// Windows shows a darker shade of the accent on light backgrounds and a lighter one on dark, so
/// text on it stays readable. Simple mixes stand in for Windows' own shade table.
fn darker(c: Color32) -> Color32 {
    mix(c, Color32::BLACK, 0.2)
}

fn lighter(c: Color32) -> Color32 {
    mix(c, Color32::WHITE, 0.35)
}

/// Black or white, whichever reads better on `ground` (a pale accent such as yellow takes black).
pub fn readable_on(ground: Color32) -> Color32 {
    if contrast(Color32::BLACK, ground) >= contrast(Color32::WHITE, ground) {
        Color32::BLACK
    } else {
        Color32::WHITE
    }
}

/// The WCAG contrast ratio of two colours, from 1 (the same) to 21 (black on white).
pub fn contrast(a: Color32, b: Color32) -> f32 {
    let channel = |v: u8| {
        let s = f32::from(v) / 255.0;
        if s <= 0.039_28 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    let luminance =
        |c: Color32| 0.2126 * channel(c.r()) + 0.7152 * channel(c.g()) + 0.0722 * channel(c.b());
    let (x, y) = (luminance(a), luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// `a` moved `t` of the way (0 to 1) towards `b`.
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let channel = |x: u8, y: u8| {
        (f32::from(x) + (f32::from(y) - f32::from(x)) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Color32::from_rgb(
        channel(a.r(), b.r()),
        channel(a.g(), b.g()),
        channel(a.b(), b.b()),
    )
}

impl Theme {
    /// A nearly full drive's bar: the red that marks what needs action everywhere (File
    /// Explorer's bar turns red too); in high contrast, the theme's caution yellow.
    pub fn nearly_full(&self) -> Color32 {
        match self.mode {
            Mode::HighContrast => self.caution,
            Mode::Light | Mode::Dark => AREA_NEEDS_ACTION,
        }
    }

    /// The scroll bar's handle: grey, never black, standing out 3:1 from every ground it
    /// crosses (window, pane, card).
    pub fn scroll_handle(&self) -> Color32 {
        match self.mode {
            Mode::HighContrast => self.text,
            Mode::Light => Color32::from_rgb(0x85, 0x85, 0x85),
            Mode::Dark => Color32::from_rgb(0x9A, 0x9A, 0x9A),
        }
    }

    /// egui's own look where the app still uses it, here the scroll bars: as Windows 11 draws
    /// them, a thin grey line while the pointer is over the list, widening into a rounded handle
    /// on a faint track under the pointer, gone while the pointer is elsewhere.
    pub fn apply_to(&self, style: &mut Style) {
        style.spacing.scroll = ScrollStyle {
            bar_width: 6.0,
            floating_width: 2.0,
            floating_allocated_width: 0.0,
            bar_inner_margin: 3.0,
            bar_outer_margin: 2.0,
            handle_min_length: 24.0,
            foreground_color: false,
            dormant_background_opacity: 0.0,
            active_background_opacity: 0.0,
            interact_background_opacity: 1.0,
            dormant_handle_opacity: 0.0,
            active_handle_opacity: 1.0,
            interact_handle_opacity: 1.0,
            ..ScrollStyle::floating()
        };
        let handle = self.scroll_handle();
        let v = &mut style.visuals;
        // Text fields' hints use egui's weak text colour; the theme's secondary text is readable.
        v.weak_text_color = Some(self.secondary);
        // The handle takes the widgets' fill; the track takes the "extreme" background.
        for w in [
            &mut v.widgets.inactive,
            &mut v.widgets.hovered,
            &mut v.widgets.active,
        ] {
            w.bg_fill = handle;
            w.corner_radius = CornerRadius::same(3);
        }
        v.extreme_bg_color = mix(self.window, self.text, 0.06);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scroll_handle_is_grey_and_stands_out_everywhere() {
        let blue = Color32::from_rgb(0x00, 0x78, 0xD7);
        for t in [
            Theme::light(blue),
            Theme::dark(blue),
            Theme::high_contrast(),
        ] {
            let h = t.scroll_handle();
            if t.mode != Mode::HighContrast {
                assert!(
                    h.r() == h.g() && h.g() == h.b() && h.r() > 0x40,
                    "{:?} grey",
                    t.mode
                );
            }
            for ground in [t.window, t.pane, t.card] {
                assert!(contrast(h, ground) >= 3.0, "{:?} {ground:?}", t.mode);
            }
        }
    }

    #[test]
    fn accent_is_read_as_abgr() {
        // 0xFFD77800: alpha FF, blue D7, green 78, red 00 (Windows' default blue).
        assert_eq!(from_abgr(0xFFD7_7800), Color32::from_rgb(0x00, 0x78, 0xD7));
    }

    #[test]
    fn accent_shades_keep_text_readable() {
        let blue = Color32::from_rgb(0x00, 0x78, 0xD7);
        let light = Theme::light(blue).accent;
        let dark = Theme::dark(blue).accent;
        assert!(light.b() < blue.b(), "darker on light");
        assert!(
            dark.r() > blue.r() && dark.g() > blue.g(),
            "lighter on dark"
        );
    }

    #[test]
    fn high_contrast_is_black_and_white() {
        let t = Theme::high_contrast();
        assert_eq!((t.window, t.text), (Color32::BLACK, Color32::WHITE));
        assert!(t.dark_mode());
    }
}

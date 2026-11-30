//! Every label in the app, drawn by DirectWrite (`fusionpc_win::typeset`) and shown by egui pixel
//! for pixel.
//!
//! Each run of text is drawn at the screen's real pixel size, so at 125% Windows hints it for that
//! size, then kept as a texture egui tints and places on whole pixels: nothing is resampled. Runs
//! are cached by text, role, wrap width and scale; a run unused for a while is dropped once the
//! cache is large.
//!
//! The fonts are Windows 11's (Segoe UI Variable, Segoe Fluent Icons), read from Windows, never
//! shipped; Windows 10 lacks them and gets Segoe UI and Segoe MDL2 Assets.

use std::collections::HashMap;

use eframe::egui::{
    self, Color32, ColorImage, Context, Pos2, Rect, Response, Sense, TextureHandle, TextureOptions,
    Ui, Vec2,
};
use fusionpc_win::typeset::{self, Font, TextDrawer};

/// A place in the type ramp (Windows 11's: caption, body, subtitle, title, display) or an icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Role {
    Caption,
    Body,
    BodyStrong,
    Subtitle,
    Title,
    Display,
    /// A Segoe Fluent Icons glyph at 16 points.
    Icon,
    /// A glyph at 20 points: a row's icon.
    IconLarge,
    /// A glyph at 12 points: a chevron.
    IconSmall,
    /// An instrument's readout: a monospaced face (Cascadia Mono, else Consolas) at 11 points.
    Readout,
}

impl Role {
    pub const ALL: [Role; 10] = [
        Role::Caption,
        Role::Body,
        Role::BodyStrong,
        Role::Subtitle,
        Role::Title,
        Role::Display,
        Role::Icon,
        Role::IconLarge,
        Role::IconSmall,
        Role::Readout,
    ];

    /// Drawn in the icon font.
    pub fn is_icon(self) -> bool {
        matches!(self, Role::Icon | Role::IconLarge | Role::IconSmall)
    }

    /// Size in points and weight.
    fn size_weight(self) -> (f32, u16) {
        match self {
            Role::Caption => (12.0, 400),
            Role::Body => (14.0, 400),
            Role::BodyStrong => (14.0, 600),
            Role::Subtitle => (20.0, 600),
            Role::Title => (28.0, 600),
            Role::Display => (40.0, 600),
            Role::Icon => (16.0, 400),
            Role::IconLarge => (20.0, 400),
            Role::IconSmall => (12.0, 400),
            Role::Readout => (11.0, 600),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Role::Caption => "Caption",
            Role::Body => "Body",
            Role::BodyStrong => "Body strong",
            Role::Subtitle => "Subtitle",
            Role::Title => "Title",
            Role::Display => "Display",
            Role::Icon => "Icon",
            Role::IconLarge => "Large icon",
            Role::IconSmall => "Small icon",
            Role::Readout => "Readout",
        }
    }
}

/// The families each role uses on this PC.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Families {
    /// Body text (Segoe UI Variable's optical size for 14 points).
    pub text: String,
    /// Captions (its small optical size).
    pub small: String,
    /// Subtitles and titles (its display optical size).
    pub display: String,
    pub icons: String,
    /// Readouts (a monospaced face).
    pub mono: String,
}

impl Families {
    /// Windows 11's families where installed, else Windows 10's.
    pub fn pick(has: impl Fn(&str) -> bool) -> Self {
        let variable = has("Segoe UI Variable Text");
        let family = |name: &str| {
            if variable {
                name.to_string()
            } else {
                "Segoe UI".to_string()
            }
        };
        Self {
            text: family("Segoe UI Variable Text"),
            small: family("Segoe UI Variable Small"),
            display: family("Segoe UI Variable Display"),
            icons: if has("Segoe Fluent Icons") {
                "Segoe Fluent Icons"
            } else {
                "Segoe MDL2 Assets"
            }
            .to_string(),
            mono: if has("Cascadia Mono") {
                "Cascadia Mono"
            } else {
                "Consolas"
            }
            .to_string(),
        }
    }

    fn of(&self, role: Role) -> &str {
        match role {
            Role::Caption => &self.small,
            Role::Body | Role::BodyStrong => &self.text,
            Role::Subtitle | Role::Title | Role::Display => &self.display,
            Role::Icon | Role::IconLarge | Role::IconSmall => &self.icons,
            Role::Readout => &self.mono,
        }
    }
}

/// Above this many runs, runs unused for [`STALE_FRAMES`] are dropped.
const MAX_RUNS: usize = 2048;
const STALE_FRAMES: u64 = 120;

#[derive(Clone, PartialEq, Eq, Hash)]
struct Key {
    text: String,
    role: Role,
    /// Pixels per point and wrap width, as bits: the same run at another scale is another run.
    ppp: u32,
    wrap_px: u32,
    look: Look,
}

/// How a run is smoothed: grayscale coverage that egui tints, or ClearType drawn in its colour
/// onto its ground.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Look {
    Gray,
    ClearType { text: [u8; 3], ground: [u8; 3] },
}

/// The colour of a piece of text and the solid colour behind it (ClearType needs the latter).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ink {
    pub color: Color32,
    pub ground: Color32,
}

impl Ink {
    pub fn new(color: Color32, ground: Color32) -> Self {
        Self { color, ground }
    }
}

struct Run {
    texture: Option<TextureHandle>,
    width_px: u32,
    height_px: u32,
    used: u64,
}

pub struct Text {
    drawer: Option<TextDrawer>,
    families: Families,
    runs: HashMap<Key, Run>,
    frame: u64,
    /// ClearType where the ground is opaque, else grayscale.
    pub cleartype: bool,
}

impl Text {
    /// DirectWrite's factories; `None` drawer (never seen on Windows) leaves every label empty
    /// rather than crashing.
    pub fn new() -> Self {
        let drawer = TextDrawer::new().ok();
        let families = match &drawer {
            Some(d) => Families::pick(|name| typeset::has_family(d, name)),
            None => Families::pick(|_| false),
        };
        Self {
            drawer,
            families,
            runs: HashMap::new(),
            frame: 0,
            cleartype: follows_windows(),
        }
    }

    pub fn families(&self) -> &Families {
        &self.families
    }

    pub fn cached_runs(&self) -> usize {
        self.runs.len()
    }

    /// Call once at the start of each frame: ages the cache.
    pub fn begin_frame(&mut self) {
        self.frame = self.frame.wrapping_add(1);
        if self.runs.len() > MAX_RUNS {
            let now = self.frame;
            self.runs
                .retain(|_, run| now.saturating_sub(run.used) < STALE_FRAMES);
        }
    }

    fn look(&self, ink: Ink) -> Look {
        let rgb = |c: Color32| [c.r(), c.g(), c.b()];
        if self.cleartype && ink.ground.a() == 255 && ink.color.a() == 255 {
            Look::ClearType {
                text: rgb(ink.color),
                ground: rgb(ink.ground),
            }
        } else {
            Look::Gray
        }
    }

    fn run(&mut self, ctx: &Context, text: &str, role: Role, ink: Ink, wrap: Option<f32>) -> &Run {
        let look = self.look(ink);
        let ppp = ctx.pixels_per_point();
        let wrap_px = wrap
            .filter(|w| w.is_finite() && *w > 0.0)
            .map(|w| (w * ppp).floor());
        let key = Key {
            text: text.to_string(),
            role,
            ppp: ppp.to_bits(),
            wrap_px: wrap_px.map_or(0, |w| w as u32),
            look,
        };
        let frame = self.frame;
        let (size, weight) = role.size_weight();
        let font = Font {
            family: self.families.of(role),
            size_px: size * ppp,
            weight,
        };
        let drawer = self.drawer.as_ref();
        let id = self.runs.len();
        let run = self.runs.entry(key).or_insert_with(|| {
            let (width, height, pixels): (u32, u32, Vec<Color32>) = match look {
                Look::Gray => {
                    let mask = drawer
                        .and_then(|d| d.draw(text, &font, wrap_px).ok())
                        .unwrap_or_default();
                    // A coverage mask turned into pixels, not a colour of the design.
                    #[allow(clippy::disallowed_methods)]
                    let pixels = mask
                        .alpha
                        .iter()
                        .map(|&a| Color32::from_rgba_premultiplied(a, a, a, a))
                        .collect();
                    (mask.width, mask.height, pixels)
                }
                Look::ClearType {
                    text: color,
                    ground,
                } => {
                    let picture = drawer
                        .and_then(|d| d.draw_cleartype(text, &font, wrap_px, color, ground).ok())
                        .unwrap_or_default();
                    // DirectWrite's ClearType pixels, not a colour of the design.
                    #[allow(clippy::disallowed_methods)]
                    let pixels = picture
                        .rgb
                        .as_chunks::<3>()
                        .0
                        .iter()
                        .map(|p| Color32::from_rgb(p[0], p[1], p[2]))
                        .collect();
                    (picture.width, picture.height, pixels)
                }
            };
            let texture = (width > 0 && height > 0).then(|| {
                let image = ColorImage::new([width as usize, height as usize], pixels);
                ctx.load_texture(format!("text-{id}"), image, TextureOptions::NEAREST)
            });
            Run {
                texture,
                width_px: width,
                height_px: height,
                used: frame,
            }
        });
        run.used = frame;
        run
    }

    /// The size `text` takes, in points.
    pub fn measure(
        &mut self,
        ctx: &Context,
        text: &str,
        role: Role,
        ink: Ink,
        wrap: Option<f32>,
    ) -> Vec2 {
        let ppp = ctx.pixels_per_point();
        let run = self.run(ctx, text, role, ink, wrap);
        Vec2::new(run.width_px as f32 / ppp, run.height_px as f32 / ppp)
    }

    /// Paints `text` with its top-left corner at `at`, moved onto whole pixels. Returns its size.
    pub fn paint(
        &mut self,
        ui: &Ui,
        at: Pos2,
        text: &str,
        role: Role,
        ink: Ink,
        wrap: Option<f32>,
    ) -> Vec2 {
        let ctx = ui.ctx().clone();
        let ppp = ctx.pixels_per_point();
        // ClearType runs carry their own colour.
        let tint = if self.look(ink) == Look::Gray {
            ink.color
        } else {
            Color32::WHITE
        };
        let run = self.run(&ctx, text, role, ink, wrap);
        let size = Vec2::new(run.width_px as f32 / ppp, run.height_px as f32 / ppp);
        if let Some(texture) = &run.texture {
            let snapped = Pos2::new((at.x * ppp).round() / ppp, (at.y * ppp).round() / ppp);
            let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
            ui.painter()
                .image(texture.id(), Rect::from_min_size(snapped, size), uv, tint);
        }
        size
    }

    /// `text` as it fits in `width` points on one line: whole, or cut at a character with an
    /// ellipsis after it (the ellipsis alone when not even one character fits). The flag says
    /// it was cut.
    pub fn fit(
        &mut self,
        ctx: &Context,
        text: &str,
        role: Role,
        ink: Ink,
        width: f32,
    ) -> (String, bool) {
        if self.measure(ctx, text, role, ink, None).x <= width {
            return (text.to_string(), false);
        }
        // Where each cut can fall: after the first character, the second, ...
        let ends: Vec<usize> = text.char_indices().map(|(i, _)| i).skip(1).collect();
        let cut = |end: usize| format!("{}\u{2026}", text.get(..end).unwrap_or("").trim_end());
        let kept = longest(ends.len(), |n| {
            let end = n
                .checked_sub(1)
                .and_then(|i| ends.get(i))
                .copied()
                .unwrap_or(0);
            self.measure(ctx, &cut(end), role, ink, None).x <= width
        });
        let end = kept
            .checked_sub(1)
            .and_then(|i| ends.get(i))
            .copied()
            .unwrap_or(0);
        (cut(end), true)
    }

    /// A label: takes its place in the layout and gives screen readers its text.
    pub fn label(
        &mut self,
        ui: &mut Ui,
        text: &str,
        role: Role,
        ink: Ink,
        wrap: Option<f32>,
    ) -> Response {
        let size = self.measure(ui.ctx(), text, role, ink, wrap);
        let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
        self.paint(ui, rect.min, text, role, ink, wrap);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, text));
        response
    }
}

/// The largest `n` in `0..=most` for which `fits(n)` holds, given that it holds for every
/// smaller `n` once it holds for one; 0 when it holds for none (`fits(0)` is never asked).
fn longest(most: usize, mut fits: impl FnMut(usize) -> bool) -> usize {
    let (mut lo, mut hi) = (0, most);
    while lo < hi {
        let mid = lo + (hi - lo).div_ceil(2);
        if fits(mid) {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    lo
}

/// ClearType when Windows uses it for its own text; `FUSIONPC_TEXT=grayscale|cleartype`
/// overrides it for checks.
fn follows_windows() -> bool {
    match std::env::var("FUSIONPC_TEXT")
        .map(|v| v.to_ascii_lowercase())
        .as_deref()
    {
        Ok("grayscale") => false,
        Ok("cleartype") => true,
        _ => typeset::windows_smoothing() == typeset::Smoothing::ClearType,
    }
}

/// egui's own text (text fields) in fonts read from Windows' font folder, never bundled:
/// Segoe UI Variable (or Segoe UI), then Segoe UI Symbol for what it lacks; Consolas for
/// monospace. A font that cannot be read is skipped.
pub fn install_egui_fonts(ctx: &Context) {
    let windows = std::env::var_os("WINDIR").unwrap_or_else(|| r"C:\Windows".into());
    let folder = std::path::Path::new(&windows).join("Fonts");
    let read = |names: &[&str]| {
        names
            .iter()
            .find_map(|name| std::fs::read(folder.join(name)).ok())
    };
    let mut fonts = egui::FontDefinitions::empty();
    let mut add = |key: &str, bytes: Option<Vec<u8>>, families: &[egui::FontFamily]| {
        let Some(bytes) = bytes else { return };
        fonts.font_data.insert(
            key.into(),
            std::sync::Arc::new(egui::FontData::from_owned(bytes)),
        );
        for family in families {
            fonts
                .families
                .entry(family.clone())
                .or_default()
                .push(key.into());
        }
    };
    let both = [egui::FontFamily::Proportional, egui::FontFamily::Monospace];
    add(
        "consolas",
        read(&["consola.ttf"]),
        &[egui::FontFamily::Monospace],
    );
    add(
        "segoe",
        read(&["SegUIVar.ttf", "segoeui.ttf", "arial.ttf"]),
        &both,
    );
    add("symbols", read(&["seguisym.ttf"]), &both);
    // Only a complete set replaces egui's; every Windows has Segoe UI or Arial, so the text fields
    // always get one.
    if both
        .iter()
        .all(|f| fonts.families.get(f).is_some_and(|list| !list.is_empty()))
    {
        ctx.set_fonts(fonts);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_longest_fit_is_found_and_never_overshoots() {
        for most in 0..40 {
            for limit in 0..45 {
                let mut asked = Vec::new();
                let got = longest(most, |n| {
                    asked.push(n);
                    n <= limit
                });
                assert_eq!(got, limit.min(most), "most {most}, limit {limit}");
                assert!(asked.iter().all(|&n| (1..=most).contains(&n)));
            }
        }
    }

    // The light theme's text on a card.
    #[allow(clippy::disallowed_methods)]
    const INK: Ink = Ink {
        color: Color32::from_rgb(0x1A, 0x1A, 0x1A),
        ground: Color32::from_rgb(0xFB, 0xFB, 0xFB),
    };

    #[test]
    fn cleartype_only_on_an_opaque_ground() {
        let ctx = Context::default();
        let mut text = Text::new();
        text.cleartype = true;
        assert!(matches!(text.look(INK), Look::ClearType { .. }));
        assert!(text.look(Ink::new(INK.color, Color32::TRANSPARENT)) == Look::Gray);
        text.cleartype = false;
        assert!(text.look(INK) == Look::Gray);
        // Both looks measure the same.
        let gray = text.measure(&ctx, "Clean up", Role::Body, INK, None);
        text.cleartype = true;
        assert_eq!(text.measure(&ctx, "Clean up", Role::Body, INK, None), gray);
    }

    #[test]
    fn windows_11_families_when_installed() {
        let f = Families::pick(|_| true);
        assert_eq!(f.of(Role::Body), "Segoe UI Variable Text");
        assert_eq!(f.of(Role::Caption), "Segoe UI Variable Small");
        assert_eq!(f.of(Role::Title), "Segoe UI Variable Display");
        assert_eq!(f.of(Role::Icon), "Segoe Fluent Icons");
    }

    #[test]
    fn windows_10_falls_back() {
        let f = Families::pick(|name| name == "Segoe UI" || name == "Segoe MDL2 Assets");
        for role in [
            Role::Caption,
            Role::Body,
            Role::BodyStrong,
            Role::Subtitle,
            Role::Title,
            Role::Display,
        ] {
            assert_eq!(f.of(role), "Segoe UI");
        }
        assert_eq!(f.of(Role::Icon), "Segoe MDL2 Assets");
    }

    #[test]
    fn measures_and_caches_once() {
        let ctx = Context::default();
        let mut text = Text::new();
        let a = text.measure(&ctx, "Clean up", Role::Body, INK, None);
        let b = text.measure(&ctx, "Clean up", Role::Body, INK, None);
        assert_eq!(a, b);
        assert!(a.x > 20.0 && a.y > 10.0, "{a:?}");
        assert_eq!(text.cached_runs(), 1);
        // Another role is another run, and bigger.
        let title = text.measure(&ctx, "Clean up", Role::Title, INK, None);
        assert!(title.y > a.y);
        assert_eq!(text.cached_runs(), 2);
    }

    #[test]
    fn stale_runs_are_dropped_only_when_the_cache_is_large() {
        let ctx = Context::default();
        let mut text = Text::new();
        text.measure(&ctx, "kept", Role::Body, INK, None);
        for _ in 0..STALE_FRAMES + 5 {
            text.begin_frame();
        }
        assert_eq!(text.cached_runs(), 1, "small caches keep everything");
        for i in 0..=MAX_RUNS {
            text.measure(&ctx, &i.to_string(), Role::Caption, INK, None);
        }
        text.begin_frame();
        assert!(text.cached_runs() > MAX_RUNS, "fresh runs stay");
        for _ in 0..STALE_FRAMES {
            text.begin_frame();
        }
        assert_eq!(text.cached_runs(), 0);
    }

    #[test]
    fn empty_text_takes_no_room() {
        let ctx = Context::default();
        let mut text = Text::new();
        assert_eq!(text.measure(&ctx, "", Role::Body, INK, None), Vec2::ZERO);
    }
}

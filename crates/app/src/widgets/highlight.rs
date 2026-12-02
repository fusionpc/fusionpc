//! The setting a search chose: its page opens, its row scrolls into view and wears the accent
//! frame for a few seconds, as in the WinUI app. Rows find out by their title ([`row`]).
//!
//! Every row says its title here as it is drawn, so search also knows the rows of the page that
//! is open ([`on_page`]): a service, a program, a registry entry, whatever the page found.

use eframe::egui::{self, Align, CornerRadius, Id, Rect, Stroke, StrokeKind, Ui};

use crate::theme::Theme;

/// How long the frame stays once the row is in view, and how long a row is waited for (a page
/// that reads in the background may draw it late, or never).
const SHOWN: f64 = 6.0;
const WAITED: f64 = 20.0;

#[derive(Clone, Debug)]
struct Chosen {
    title: String,
    asked: f64,
    /// When the row was first drawn and scrolled to.
    seen: Option<f64>,
}

fn key() -> Id {
    Id::NULL.with("fusionpc-search-highlight")
}

/// The titles of the rows drawn in one frame: those of the frame being drawn, and of the
/// frame before, which is complete; each with the frame it was drawn in, so a page that draws
/// no rows (the Overview) does not inherit those of the page before it.
#[derive(Clone, Debug, Default)]
struct Drawn {
    pass: u64,
    titles: Vec<String>,
    before_pass: u64,
    before: Vec<String>,
}

fn drawn_key() -> Id {
    Id::NULL.with("fusionpc-rows-drawn")
}

/// Notes a row's title as drawn this frame.
fn note(ctx: &egui::Context, title: &str) {
    if title.is_empty() {
        return;
    }
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| {
        let drawn = d.get_temp_mut_or_default::<Drawn>(drawn_key());
        if drawn.pass != pass {
            drawn.before = std::mem::take(&mut drawn.titles);
            drawn.before_pass = drawn.pass;
            drawn.pass = pass;
        }
        drawn.titles.push(title.to_string());
    });
}

/// The rows of the open page, as drawn in full in the frame before this one, each once, in the
/// order they show; none when that frame drew no rows.
pub fn on_page(ctx: &egui::Context) -> Vec<String> {
    let pass = ctx.cumulative_pass_nr();
    let drawn = ctx
        .data(|d| d.get_temp::<Drawn>(drawn_key()))
        .unwrap_or_default();
    let last = pass.checked_sub(1);
    let list = if drawn.pass == pass && Some(drawn.before_pass) == last {
        drawn.before
    } else if Some(drawn.pass) == last {
        drawn.titles
    } else {
        Vec::new()
    };
    let mut seen = std::collections::HashSet::new();
    list.into_iter()
        .filter(|t| seen.insert(t.clone()))
        .collect()
}

/// Frames the row titled `title` on the page about to open, and scrolls to it.
pub fn choose(ctx: &egui::Context, title: &str) {
    let asked = ctx.input(|i| i.time);
    let chosen = Chosen {
        title: title.to_string(),
        asked,
        seen: None,
    };
    ctx.data_mut(|d| d.insert_temp(key(), chosen));
    ctx.request_repaint();
}

/// Forgets the chosen row, as when another page is opened.
pub fn clear(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<Chosen>(key()));
}

/// The title of the row a search chose that has not been drawn yet, so a page that narrows its
/// list can make sure that row is in it.
pub fn awaited(ctx: &egui::Context) -> Option<String> {
    ctx.data(|d| d.get_temp::<Chosen>(key()))
        .filter(|chosen| chosen.seen.is_none())
        .map(|chosen| chosen.title)
}

/// The title of the row a search hit `label` (`Name · Page`) points at; a page has none.
pub fn title_of(label: &str) -> Option<&str> {
    label.rsplit_once(" \u{b7} ").map(|(name, _)| name)
}

/// Whether the frame is over, from when it was asked for, first seen, and now.
fn over(asked: f64, seen: Option<f64>, now: f64) -> bool {
    match seen {
        Some(seen) => now - seen > SHOWN,
        None => now - asked > WAITED,
    }
}

/// For a row titled `title` drawn at `rect`: when it is the chosen one, scrolls it to the
/// middle the first time and draws the accent frame until the time is up.
pub fn row(ui: &Ui, rect: Rect, title: &str, t: &Theme) {
    let ctx = ui.ctx();
    note(ctx, title);
    let Some(mut chosen) = ctx.data(|d| d.get_temp::<Chosen>(key())) else {
        return;
    };
    let now = ctx.input(|i| i.time);
    if over(chosen.asked, chosen.seen, now) {
        clear(ctx);
        return;
    }
    if chosen.title != title {
        return;
    }
    if chosen.seen.is_none() {
        ui.scroll_to_rect(rect, Some(Align::Center));
        chosen.seen = Some(now);
        ctx.data_mut(|d| d.insert_temp(key(), chosen.clone()));
    }
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(4),
        Stroke::new(2.0, t.accent),
        StrokeKind::Inside,
    );
    let left = SHOWN - (now - chosen.seen.unwrap_or(now));
    ctx.request_repaint_after(std::time::Duration::from_secs_f64(left.max(0.0) + 0.05));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chosen_row_is_awaited_until_it_is_drawn() {
        let ctx = egui::Context::default();
        assert_eq!(awaited(&ctx), None);
        choose(&ctx, "Clock in UTC");
        assert_eq!(awaited(&ctx).as_deref(), Some("Clock in UTC"));
        // Once its page has drawn it, it is no longer awaited.
        let drawn = Chosen {
            title: "Clock in UTC".into(),
            asked: 0.0,
            seen: Some(1.0),
        };
        ctx.data_mut(|d| d.insert_temp(key(), drawn));
        assert_eq!(awaited(&ctx), None);
        choose(&ctx, "Faster menus");
        clear(&ctx);
        assert_eq!(awaited(&ctx), None);
    }

    #[test]
    fn a_setting_hit_names_its_row_and_a_page_hit_names_none() {
        assert_eq!(
            title_of("Do not track the apps you open \u{b7} Optimizations"),
            Some("Do not track the apps you open")
        );
        assert_eq!(title_of("Optimizations"), None);
    }

    #[test]
    fn rows_count_only_while_their_page_is_drawn() {
        let ctx = egui::Context::default();
        let frame = |draw: &mut dyn FnMut(&egui::Context)| {
            let mut out = ctx.run_pass(egui::RawInput::default(), |ctx| draw(ctx));
            // No renderer here takes the font textures.
            out.textures_delta.clear();
        };
        let mut found = Vec::new();
        // Startup draws its rows; the next frame's search finds them, before and after the
        // page draws them again.
        frame(&mut |ctx| note(ctx, "Downloaded Maps Manager"));
        frame(&mut |ctx| {
            found.push(on_page(ctx));
            note(ctx, "Downloaded Maps Manager");
            found.push(on_page(ctx));
        });
        // Then the Overview, which draws no rows: they are no longer on this page.
        frame(&mut |_| {});
        frame(&mut |ctx| found.push(on_page(ctx)));
        let maps = vec!["Downloaded Maps Manager".to_string()];
        assert_eq!(found, [maps.clone(), maps, Vec::new()]);
    }

    #[test]
    fn the_frame_stays_a_few_seconds_once_seen_and_is_not_waited_for_forever() {
        assert!(!over(0.0, None, 19.0));
        assert!(over(0.0, None, 21.0));
        assert!(!over(0.0, Some(10.0), 15.0));
        assert!(over(0.0, Some(10.0), 16.5));
    }
}

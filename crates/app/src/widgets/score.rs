//! The score ring: the health score in the middle of its parts, one piece per area, clockwise
//! from the top. A piece is coloured by how its area stands (the caller's colours) and is only
//! the faint track while nothing in it is measured. Pieces fill in as their readings arrive,
//! one after another, unless Windows' animation effects are off. The piece under the pointer
//! stands out a little and says what it is. Flat ends, no glow (decided with the person).

use eframe::egui::{self, Color32, Mesh, Pos2, Response, Sense, Shape, Ui, pos2, vec2};

use super::arc::{Piece, turns_of};
use crate::text::{Ink, Role, Text};
use crate::theme::Theme;

/// One area of the score.
#[derive(Clone, Copy, Debug)]
pub struct RingPiece<'a> {
    pub name: &'a str,
    /// `None` while nothing in the area is measured.
    pub color: Option<Color32>,
    /// A few words on how the area stands, shown under the pointer.
    pub note: &'a str,
    /// The points the area scored, out of `of`; `of` 0 leaves the points unsaid. Said in the
    /// tooltip and to screen readers; the piece stays whole, its colour says how the area stands.
    pub points: u32,
    pub of: u32,
}

pub struct ScoreRing<'a> {
    id_salt: &'a str,
    pieces: &'a [RingPiece<'a>],
    score: Option<u32>,
    size: f32,
}

/// The gap between two pieces, in points.
const GAP: f32 = 4.0;
/// How far the piece under the pointer stands out, in points.
const POP: f32 = 3.0;
/// How long one piece takes to fill, and how long after the one before it starts, in seconds.
const FILL: f64 = 0.55;
const STAGGER: f64 = 0.09;

impl<'a> ScoreRing<'a> {
    /// `id_salt` tells rings on one page apart. `score` is out of 100; `None` while checking.
    pub fn new(id_salt: &'a str, pieces: &'a [RingPiece<'a>], score: Option<u32>) -> Self {
        Self {
            id_salt,
            pieces,
            score,
            size: 160.0,
        }
    }

    pub fn size(mut self, size: f32) -> Self {
        self.size = size.clamp(48.0, 512.0);
        self
    }

    pub fn show(self, ui: &mut Ui, text: &mut Text, t: &Theme) -> Response {
        let id = ui.make_persistent_id(self.id_salt);
        let (rect, response) = ui.allocate_exact_size(vec2(self.size, self.size), Sense::hover());
        let ctx = ui.ctx().clone();
        let feather = 1.0 / ctx.pixels_per_point();
        let centre = rect.center();
        let outer = self.size / 2.0 - POP - feather;
        let inner = outer * 0.8;
        let count = self.pieces.len();
        let hovered = response
            .hover_pos()
            .and_then(|p| piece_at(centre, p, inner, outer + POP, count));
        let now = ctx.input(|i| i.time);
        let animate = ctx.global_style().animation_time > 0.0;

        let mut mesh = Mesh::default();
        let mut moving = false;
        for (index, piece) in self.pieces.iter().enumerate() {
            let slot = 1.0 / count as f32;
            let t0 = slot * index as f32;
            let t1 = t0 + slot;
            let (inner, outer) = if hovered == Some(index) {
                (inner + POP / 2.0, outer + POP)
            } else {
                (inner, outer)
            };
            let base = Piece {
                centre,
                inner,
                outer,
                t0,
                t1,
                gap: GAP,
                color: t.track,
                feather,
            };
            base.add_to(&mut mesh);
            // When this piece first had a colour: it fills from then on.
            let key = id.with(("filled-since", index));
            let Some(color) = piece.color else {
                ctx.data_mut(|d| d.remove::<f64>(key));
                continue;
            };
            let since = ctx.data_mut(|d| *d.get_temp_mut_or_insert_with(key, || now));
            let share = if animate {
                let delay = STAGGER * index as f64;
                fill_share(now - since - delay)
            } else {
                1.0
            };
            if share < 1.0 {
                moving = true;
            }
            if share > 0.0 {
                // The fill keeps the piece's start; its end follows the share.
                let end = t0 + (t1 - t0) * share;
                let cut_end = if share < 1.0 {
                    end + gap_turns(outer) / 2.0
                } else {
                    t1
                };
                Piece {
                    t1: cut_end.min(t1),
                    color,
                    ..base
                }
                .add_to(&mut mesh);
            }
        }
        ui.painter().add(Shape::mesh(mesh));
        if moving {
            ctx.request_repaint();
        }

        // The score in the middle, with "of 100" under it; "Checking" until there is one.
        let ground = t.card;
        // A small ring has room for the number only.
        let roomy = self.size >= 120.0;
        let (big, small) = match self.score {
            Some(s) => (s.min(100).to_string(), if roomy { "of 100" } else { "" }),
            None => (String::new(), if roomy { "Checking" } else { "" }),
        };
        let small_ink = Ink::new(t.secondary, ground);
        let small_size = text.measure(&ctx, small, Role::Caption, small_ink, None);
        if big.is_empty() {
            text.paint(
                ui,
                centre - small_size / 2.0,
                small,
                Role::Caption,
                small_ink,
                None,
            );
        } else {
            let role = if roomy { Role::Display } else { Role::Subtitle };
            let big_ink = Ink::new(t.text, ground);
            let big_size = text.measure(&ctx, &big, role, big_ink, None);
            // The caption tucks 4 points under the number's line, when there is one.
            let tuck = if small.is_empty() { 0.0 } else { 4.0 };
            let total = big_size.y + small_size.y - tuck;
            let top = centre.y - total / 2.0;
            text.paint(
                ui,
                pos2(centre.x - big_size.x / 2.0, top),
                &big,
                role,
                big_ink,
                None,
            );
            text.paint(
                ui,
                pos2(centre.x - small_size.x / 2.0, top + big_size.y - tuck),
                small,
                Role::Caption,
                small_ink,
                None,
            );
        }

        let summary = summary(self.score, self.pieces);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, &summary));
        // The summary already names every area, so the tip stays out of the description.
        if let Some(piece) = hovered.and_then(|i| self.pieces.get(i)) {
            let words = if piece.color.is_some() && piece.of > 0 {
                format!("{}: {}", points(piece), piece.note)
            } else if piece.color.is_some() {
                piece.note.to_string()
            } else {
                "Not measured yet".to_string()
            };
            super::Tooltip::new(&words)
                .title(piece.name)
                .silent()
                .show(ui, &response, text, t);
        }
        response
    }
}

/// How much of a piece is filled `elapsed` seconds after it started: fast start, gentle stop.
fn fill_share(elapsed: f64) -> f32 {
    if !elapsed.is_finite() || elapsed <= 0.0 {
        return 0.0;
    }
    let k = (elapsed / FILL).min(1.0) as f32;
    1.0 - (1.0 - k).powi(3)
}

/// The gap as turns at `radius`.
fn gap_turns(radius: f32) -> f32 {
    if radius > 0.0 {
        GAP / (radius * std::f32::consts::TAU)
    } else {
        0.0
    }
}

/// Which of `count` pieces is at `point`, or `None` off the ring (the middle, the corners).
fn piece_at(centre: Pos2, point: Pos2, inner: f32, outer: f32, count: usize) -> Option<usize> {
    if count == 0 {
        return None;
    }
    let distance = (point - centre).length();
    if distance < inner - 2.0 || distance > outer + 2.0 {
        return None;
    }
    let turns = turns_of(centre, point);
    Some(((turns * count as f32) as usize).min(count - 1))
}

/// "17 of 20 points".
fn points(piece: &RingPiece<'_>) -> String {
    format!("{} of {} points", piece.points.min(piece.of), piece.of)
}

/// What a screen reader says for the ring: the score, then each area.
fn summary(score: Option<u32>, pieces: &[RingPiece<'_>]) -> String {
    let mut words = match score {
        Some(s) => format!("Health {} of 100.", s.min(100)),
        None => "Health: still checking.".to_string(),
    };
    for piece in pieces {
        if piece.color.is_some() && piece.of > 0 {
            words.push_str(&format!(
                " {}, {}: {}.",
                piece.name,
                points(piece),
                piece.note
            ));
        } else if piece.color.is_some() {
            words.push_str(&format!(" {}: {}.", piece.name, piece.note));
        } else {
            words.push_str(&format!(" {}: not measured yet.", piece.name));
        }
    }
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pointer_finds_the_piece_under_it() {
        let c = pos2(100.0, 100.0);
        // Five pieces of 72 degrees from the top, ring from 60 to 80 points out.
        assert_eq!(piece_at(c, pos2(110.0, 30.0), 60.0, 80.0, 5), Some(0));
        assert_eq!(piece_at(c, pos2(170.0, 100.0), 60.0, 80.0, 5), Some(1));
        assert_eq!(piece_at(c, pos2(100.0, 170.0), 60.0, 80.0, 5), Some(2));
        assert_eq!(piece_at(c, pos2(30.0, 100.0), 60.0, 80.0, 5), Some(3));
        assert_eq!(
            piece_at(c, pos2(100.0, 100.0), 60.0, 80.0, 5),
            None,
            "the middle"
        );
        assert_eq!(piece_at(c, pos2(0.0, 0.0), 60.0, 80.0, 5), None, "a corner");
        assert_eq!(
            piece_at(c, pos2(170.0, 100.0), 60.0, 80.0, 0),
            None,
            "no pieces"
        );
    }

    #[test]
    fn a_piece_fills_quickly_then_settles() {
        assert_eq!(fill_share(-1.0), 0.0, "not started");
        assert_eq!(fill_share(f64::NAN), 0.0);
        assert!(
            fill_share(FILL / 3.0) > 0.6,
            "most of the way in the first third"
        );
        assert_eq!(fill_share(FILL), 1.0);
        assert_eq!(fill_share(100.0), 1.0);
    }

    #[test]
    fn a_screen_reader_hears_the_score_and_each_area() {
        let pieces = [
            RingPiece {
                name: "Speed",
                color: Some(Color32::GREEN),
                note: "nothing to do",
                points: 20,
                of: 20,
            },
            RingPiece {
                name: "Space",
                color: None,
                note: "",
                points: 0,
                of: 20,
            },
        ];
        assert_eq!(
            summary(Some(140), &pieces),
            "Health 100 of 100. Speed, 20 of 20 points: nothing to do. Space: not measured yet."
        );
        assert!(summary(None, &[]).contains("still checking"));
    }
}

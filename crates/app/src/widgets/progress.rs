//! Progress, as Windows 11 shows it: a bar for work along a page, a ring where a bar has no room.
//! Each has a known amount (0 to 1) or none (still working, amount unknown), which keeps moving:
//! that movement is the message, so it runs even when Windows' animation effects are off. The
//! bar burns like the reactor's plasma: a soft halo round it and a bright core along it.

use eframe::egui::{self, CornerRadius, Mesh, Rect, Response, Sense, Shape, Ui, pos2, vec2};

use super::arc::Piece;
use crate::theme::Theme;

/// How long the moving part takes to cross once, in seconds.
const LOOP: f64 = 1.8;

/// A progress bar. `None` is the moving bar for work whose amount is not known.
pub struct ProgressBar {
    value: Option<f32>,
    width: Option<f32>,
}

impl ProgressBar {
    pub fn new(value: Option<f32>) -> Self {
        Self { value, width: None }
    }

    /// The bar's width; the room left in the row unless said.
    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    pub fn show(self, ui: &mut Ui, t: &Theme) -> Response {
        let width = self.width.unwrap_or_else(|| ui.available_width());
        let (rect, response) = ui.allocate_exact_size(vec2(width, 16.0), Sense::hover());
        let bar = Rect::from_center_size(rect.center(), vec2(rect.width(), 3.0));
        // Windows draws the track as a hairline under the bar.
        let track = Rect::from_center_size(rect.center(), vec2(rect.width(), 1.0));
        let painter = ui.painter();
        painter.rect_filled(track, CornerRadius::ZERO, t.track);
        match self.value {
            Some(v) => {
                let done = clamp01(v);
                if done > 0.0 {
                    let filled =
                        Rect::from_min_size(bar.min, vec2(bar.width() * done, bar.height()));
                    plasma(painter, filled, t);
                }
            }
            None => {
                let phase = phase(ui);
                let (a, b) = sliding(phase);
                let span = Rect::from_min_max(
                    pos2(bar.left() + bar.width() * a, bar.top()),
                    pos2(bar.left() + bar.width() * b, bar.bottom()),
                );
                if span.width() > 0.0 {
                    plasma(painter, span, t);
                }
                ui.ctx().request_repaint();
            }
        }
        let value = self.value.map(clamp01);
        response.widget_info(|| {
            let mut info = egui::WidgetInfo::new(egui::Role::ProgressIndicator);
            info.value = value.map(|v| f64::from(v) * 100.0);
            info
        });
        response
    }
}

/// A stretch of the bar, drawn as plasma: a halo of the accent, the accent, and a bright core.
/// High contrast keeps the plain bar, which is what that theme asks for.
fn plasma(painter: &egui::Painter, bar: Rect, t: &Theme) {
    let radius = CornerRadius::same(2);
    if t.mode == crate::theme::Mode::HighContrast {
        painter.rect_filled(bar, radius, t.accent);
        return;
    }
    let (halo, core) = if t.dark_mode() {
        (
            t.accent.gamma_multiply(0.25),
            crate::theme::mix(t.accent, egui::Color32::WHITE, 0.75),
        )
    } else {
        (
            t.accent.gamma_multiply(0.18),
            crate::theme::mix(t.accent, egui::Color32::WHITE, 0.55),
        )
    };
    painter.rect_filled(bar.expand2(vec2(2.0, 3.0)), CornerRadius::same(4), halo);
    painter.rect_filled(bar, radius, t.accent);
    let line = Rect::from_center_size(bar.center(), vec2((bar.width() - 4.0).max(0.0), 1.0));
    painter.rect_filled(line, CornerRadius::ZERO, core);
}

/// A progress ring. `None` is the spinning ring for work whose amount is not known.
pub struct ProgressRing {
    value: Option<f32>,
    size: f32,
}

impl ProgressRing {
    pub fn new(value: Option<f32>) -> Self {
        Self { value, size: 32.0 }
    }

    /// The ring's width and height (Windows uses 16, 32 and 64).
    pub fn size(mut self, size: f32) -> Self {
        self.size = size.clamp(8.0, 256.0);
        self
    }

    pub fn show(self, ui: &mut Ui, t: &Theme) -> Response {
        let (rect, response) = ui.allocate_exact_size(vec2(self.size, self.size), Sense::hover());
        let feather = 1.0 / ui.ctx().pixels_per_point();
        let thickness = (self.size / 8.0).max(2.0);
        let outer = self.size / 2.0 - feather;
        let inner = outer - thickness;
        let centre = rect.center();
        let mut mesh = Mesh::default();
        Piece::full(centre, inner, outer, t.track, feather).add_to(&mut mesh);
        let (t0, t1) = match self.value {
            Some(v) => (0.0, clamp01(v)),
            None => {
                let phase = phase(ui) as f32;
                ui.ctx().request_repaint();
                // Turning, while the arc grows and shrinks.
                let length = 0.1 + 0.25 * (1.0 - (phase * std::f32::consts::TAU).cos()) / 2.0;
                let start = phase * 1.5;
                (start, start + length)
            }
        };
        if t1 > t0 {
            Piece {
                centre,
                inner,
                outer,
                t0,
                t1,
                gap: 0.0,
                color: t.accent,
                feather,
            }
            .add_to(&mut mesh);
        }
        ui.painter().add(Shape::mesh(mesh));
        let value = self.value.map(clamp01);
        response.widget_info(|| {
            let mut info = egui::WidgetInfo::new(egui::Role::ProgressIndicator);
            info.value = value.map(|v| f64::from(v) * 100.0);
            info
        });
        response
    }
}

fn clamp01(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Where the moving part is in its loop, 0 to 1.
fn phase(ui: &Ui) -> f64 {
    (ui.input(|i| i.time) / LOOP).rem_euclid(1.0)
}

/// The moving bar's ends, as shares of the track, at `phase` (0 to 1): it comes in from the left
/// edge and leaves past the right, 40% of the track long, so the loop never jumps.
fn sliding(phase: f64) -> (f32, f32) {
    let length = 0.4;
    let head = -length + (1.0 + length) * phase.clamp(0.0, 1.0);
    ((head as f32).max(0.0), ((head + length) as f32).min(1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amounts_outside_the_scale_are_kept_on_it() {
        assert_eq!(clamp01(-1.0), 0.0);
        assert_eq!(clamp01(2.0), 1.0);
        assert_eq!(clamp01(f32::NAN), 0.0);
        assert_eq!(clamp01(0.4), 0.4);
    }

    #[test]
    fn the_moving_bar_enters_and_leaves_without_a_jump() {
        assert_eq!(sliding(0.0), (0.0, 0.0), "starts hidden at the left");
        let (a, b) = sliding(1.0);
        assert!(
            (a - 1.0).abs() < 1e-6 && (b - 1.0).abs() < 1e-6,
            "ends hidden at the right"
        );
        for i in 0..=100 {
            let (a, b) = sliding(f64::from(i) / 100.0);
            assert!((0.0..=1.0).contains(&a) && (0.0..=1.0).contains(&b) && a <= b);
        }
    }
}

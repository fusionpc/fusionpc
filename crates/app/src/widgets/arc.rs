//! Ring pieces drawn as one mesh each, with edges faded over a single screen pixel so they stay
//! smooth at any size and scale. Ends are flat, never rounded. A gap between two pieces is cut
//! the same width from the inside of the ring to the outside (parallel edges, not a wedge).

use std::f32::consts::TAU;

use eframe::egui::{Color32, Mesh, Pos2, Vec2, pos2, vec2};

/// The point at `radius` from `centre`, `turns` clockwise from 12 o'clock.
pub fn at(centre: Pos2, radius: f32, turns: f32) -> Pos2 {
    let angle = turns * TAU;
    pos2(
        centre.x + radius * angle.sin(),
        centre.y - radius * angle.cos(),
    )
}

/// Turns clockwise from 12 o'clock to `point`, from 0 to 1.
pub fn turns_of(centre: Pos2, point: Pos2) -> f32 {
    let d = point - centre;
    d.x.atan2(-d.y).rem_euclid(TAU) / TAU
}

/// A piece of ring between `inner` and `outer` radius, from `t0` to `t1` turns, with `gap`
/// points cut off each end (half a gap: the neighbour cuts the other half). `feather` is one
/// screen pixel in points. A piece with no room left after the gap draws nothing.
pub struct Piece {
    pub centre: Pos2,
    pub inner: f32,
    pub outer: f32,
    pub t0: f32,
    pub t1: f32,
    pub gap: f32,
    pub color: Color32,
    pub feather: f32,
}

/// Never more segments than this for one piece, whatever the size asked for.
const MAX_STEPS: usize = 720;

impl Piece {
    /// A whole ring, with no ends to draw.
    pub fn full(centre: Pos2, inner: f32, outer: f32, color: Color32, feather: f32) -> Self {
        Self {
            centre,
            inner,
            outer,
            t0: 0.0,
            t1: 1.0,
            gap: 0.0,
            color,
            feather,
        }
    }

    /// Adds the piece to `mesh`.
    pub fn add_to(&self, mesh: &mut Mesh) {
        let Self {
            centre,
            inner,
            outer,
            t0,
            t1,
            gap,
            color,
            feather,
        } = *self;
        let span = t1 - t0;
        if !(span.is_finite() && inner.is_finite() && outer.is_finite())
            || span <= 0.0
            || inner < 0.0
            || outer <= inner
            || color == Color32::TRANSPARENT
        {
            return;
        }
        let closed = span >= 1.0 && gap <= 0.0;
        // Half a gap at each end, as an angle at each radius: the same width in points
        // everywhere, so the cut edges are parallel.
        let cut = |radius: f32| {
            if closed || radius <= 0.0 {
                0.0
            } else {
                (gap / 2.0) / (radius * TAU)
            }
        };
        let (cut_in, cut_out) = (cut(inner.max(feather)), cut(outer));
        if span - 2.0 * cut_in <= 0.0 || span - 2.0 * cut_out <= 0.0 {
            return;
        }
        let f = feather.max(0.01) / 2.0;
        let clear = Color32::TRANSPARENT;
        // About one segment per two points along the outer edge.
        let length = span * TAU * outer;
        let steps = ((length / 2.0).ceil() as usize).clamp(4, MAX_STEPS);
        let first = mesh.vertices.len() as u32;
        for i in 0..=steps {
            let k = i as f32 / steps as f32;
            let t_in = t0 + cut_in + (span - 2.0 * cut_in) * k;
            let t_out = t0 + cut_out + (span - 2.0 * cut_out) * k;
            mesh.colored_vertex(at(centre, (inner - f).max(0.0), t_in), clear);
            mesh.colored_vertex(at(centre, inner + f, t_in), color);
            mesh.colored_vertex(at(centre, outer - f, t_out), color);
            mesh.colored_vertex(at(centre, outer + f, t_out), clear);
        }
        for i in 0..steps as u32 {
            let a = first + i * 4;
            let b = a + 4;
            for band in 0..3 {
                mesh.add_triangle(a + band, a + band + 1, b + band + 1);
                mesh.add_triangle(a + band, b + band + 1, b + band);
            }
        }
        if closed {
            return;
        }
        // The flat ends, faded outward along their own normal.
        let ends = [(first, -1.0_f32), (first + steps as u32 * 4, 1.0)];
        for (base, forward) in ends {
            let get = |k: u32| mesh.vertices.get((base + k) as usize).map(|v| v.pos);
            let (Some(p0), Some(p1), Some(p2), Some(p3)) = (get(0), get(1), get(2), get(3)) else {
                continue;
            };
            let along = p2 - p1;
            let mut normal = Vec2::new(-along.y, along.x).normalized();
            let tangent = at(centre, outer, if forward > 0.0 { t1 } else { t0 }) - centre;
            let tangent = vec2(tangent.y, -tangent.x) * -1.0;
            // Point the fade away from the piece: forward past its end, backward before its start.
            if normal.dot(tangent) * forward < 0.0 {
                normal = -normal;
            }
            let step = normal * (2.0 * f);
            let c = mesh.vertices.len() as u32;
            for p in [p0, p1, p2, p3] {
                mesh.colored_vertex(p + step, clear);
            }
            for band in 0..3 {
                mesh.add_triangle(base + band, base + band + 1, c + band + 1);
                mesh.add_triangle(base + band, c + band + 1, c + band);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn piece(t0: f32, t1: f32, gap: f32) -> Piece {
        Piece {
            centre: pos2(50.0, 50.0),
            inner: 30.0,
            outer: 40.0,
            t0,
            t1,
            gap,
            color: Color32::RED,
            feather: 1.0,
        }
    }

    #[test]
    fn turns_run_clockwise_from_the_top() {
        let c = pos2(0.0, 0.0);
        assert!(turns_of(c, pos2(0.0, -1.0)).abs() < 1e-5);
        assert!((turns_of(c, pos2(1.0, 0.0)) - 0.25).abs() < 1e-5);
        assert!((turns_of(c, pos2(0.0, 1.0)) - 0.5).abs() < 1e-5);
        assert!((turns_of(c, pos2(-1.0, 0.0)) - 0.75).abs() < 1e-5);
        let p = at(c, 2.0, 0.25);
        assert!((p.x - 2.0).abs() < 1e-5 && p.y.abs() < 1e-5);
    }

    #[test]
    fn the_gap_is_the_same_width_inside_and_out() {
        let mut mesh = Mesh::default();
        piece(0.0, 0.2, 6.0).add_to(&mut mesh);
        // The solid corners at the start: inner (vertex 1) and outer (vertex 2).
        let (inner, outer) = (mesh.vertices[1].pos, mesh.vertices[2].pos);
        let c = pos2(50.0, 50.0);
        // Distance from each corner to the line through the centre at 12 o'clock (x = 50).
        let half_gap_in = inner.x - c.x;
        let half_gap_out = outer.x - c.x;
        assert!((half_gap_in - 3.0).abs() < 0.1, "inner {half_gap_in}");
        assert!((half_gap_out - 3.0).abs() < 0.1, "outer {half_gap_out}");
    }

    #[test]
    fn nonsense_draws_nothing_and_never_panics() {
        for p in [
            piece(0.3, 0.3, 0.0),
            piece(0.5, 0.2, 0.0),
            piece(0.0, 0.001, 50.0),
            piece(f32::NAN, 0.5, 0.0),
            Piece {
                inner: 50.0,
                ..piece(0.0, 0.5, 0.0)
            },
        ] {
            let mut mesh = Mesh::default();
            p.add_to(&mut mesh);
            assert!(mesh.vertices.is_empty());
        }
        let mut huge = Mesh::default();
        Piece {
            outer: 1.0e9,
            inner: 1.0,
            ..piece(0.0, 1.0, 0.0)
        }
        .add_to(&mut huge);
        assert!(huge.vertices.len() <= (MAX_STEPS + 1) * 4);
    }
}

//! The health score drawn as a fusion reactor (a tokamak), on the Overview. Each of the five
//! score areas is a stretch of the plasma ring, bright and steady when its score is high, dim and
//! flickering when low; the central column's rings light with the total. While readings arrive a
//! bright pulse sweeps round the ring, lighting the coils it passes; while Ignite runs the coils
//! flash and the plasma flares. Seen from a fixed angle, so the shapes are sorted back to front
//! once. The chamber is dark in either theme and the glow is drawn with additive colours, which add
//! light the way a flame does.

use eframe::egui::{self, Color32, Pos2, Response, Sense, Shape, Stroke, Ui, pos2, vec2};

const TAU: f32 = std::f32::consts::TAU;
/// The ring's radius is 1; the vessel's and the plasma's tubes round it.
const VESSEL: f32 = 0.34;
const PLASMA: f32 = 0.17;
/// How far above the ring's plane the eye is, in radians.
const LIFT: f32 = 0.58;
/// How long the sweep takes to go once round, in seconds.
const SWEEP: f64 = 3.2;
/// How long the ignition burst lasts, when Ignite starts and when it finishes, in seconds.
const IGNITION: f64 = 2.2;
/// The reactor's colours, the first mockup's: a near-black chamber, a steel vessel, copper coils and
/// column, and a pink-magenta plasma (the colour hydrogen plasma really glows). The chamber is dark in either
/// theme, so the plasma can glow.
struct Look {
    chamber: Color32,
    /// The light in the middle of the chamber, round the reactor.
    halo: Color32,
    vessel: [f32; 3],
    vessel_dark: [f32; 3],
    inside: [f32; 3],
    column_cold: [f32; 3],
    column: [f32; 3],
    column_hot: [f32; 3],
    coil_dark: [f32; 3],
    coil: [f32; 3],
    coil_flash: [f32; 3],
    coil_glow: [f32; 3],
    ring: Color32,
    /// The plasma's layers, widest first: width, colour, strength.
    plasma: [(f32, [f32; 3], f32); 4],
    fields: [[f32; 3]; 3],
    spark: [f32; 3],
    total: Color32,
    caption: Color32,
    /// The readout's lines: the plasma's state, and its measure.
    readout: Color32,
    readout_measure: Color32,
    /// The empty part of a bar, and a row pointed at.
    track: Color32,
    hover: Color32,
}

const LOOK: Look = Look {
    chamber: Color32::from_rgb(0x10, 0x0D, 0x1C),
    halo: Color32::from_rgb(0x22, 0x1A, 0x3A),
    vessel: [138.0, 156.0, 180.0],
    vessel_dark: [40.0, 46.0, 62.0],
    inside: [190.0, 70.0, 170.0],
    column_cold: [70.0, 40.0, 40.0],
    column: [214.0, 118.0, 98.0],
    column_hot: [255.0, 150.0, 120.0],
    coil_dark: [110.0, 52.0, 44.0],
    coil: [214.0, 118.0, 98.0],
    coil_flash: [255.0, 200.0, 170.0],
    coil_glow: [255.0, 120.0, 90.0],
    ring: Color32::from_rgba_premultiplied(82, 45, 38, 140),
    plasma: [
        (2.4, [120.0, 30.0, 220.0], 0.045),
        (1.6, [200.0, 50.0, 220.0], 0.09),
        (1.0, [255.0, 70.0, 190.0], 0.17),
        (0.4, [255.0, 205.0, 242.0], 0.3),
    ],
    fields: [
        [80.0, 190.0, 255.0],
        [255.0, 210.0, 70.0],
        [110.0, 230.0, 140.0],
    ],
    spark: [255.0, 220.0, 250.0],
    total: Color32::WHITE,
    readout: Color32::from_rgb(0xD3, 0x9E, 0xCB),
    readout_measure: Color32::from_rgb(0x7C, 0xBA, 0xDB),
    caption: Color32::from_rgb(0xC5, 0xC5, 0xCC),
    track: Color32::from_rgb(0x30, 0x2E, 0x3A),
    hover: Color32::from_rgb(0x26, 0x24, 0x30),
};

/// The chamber's colours, for what is drawn on it beside the reactor.
#[derive(Clone, Copy)]
pub struct Chamber {
    pub ground: Color32,
    pub text: Color32,
    pub quiet: Color32,
    pub track: Color32,
    pub hover: Color32,
    /// The readout's lines: the plasma's state, and its measure.
    pub readout: Color32,
    pub readout_measure: Color32,
    /// The panel's name and the message labels: a muted readout.
    pub tag: Color32,
}

/// The chamber, the same in either theme.
pub fn chamber() -> Chamber {
    Chamber {
        ground: LOOK.chamber,
        text: LOOK.total,
        quiet: LOOK.caption,
        track: LOOK.track,
        hover: LOOK.hover,
        readout: LOOK.readout,
        readout_measure: LOOK.readout_measure,
        tag: Color32::from_rgb(0x9C, 0x93, 0xB8),
    }
}

type V3 = [f32; 3];

/// One part of the score.
#[derive(Clone, Copy, Debug)]
pub struct Part {
    pub score: f32,
    pub of: f32,
    /// Its health colour; `None` while it is still being measured.
    pub color: Option<Color32>,
}

enum Kind {
    Vessel {
        pts: [V3; 4],
        u: f32,
        lit: f32,
        inside: bool,
    },
    Coil {
        a: V3,
        b: V3,
        coil: usize,
        u: f32,
        lit: f32,
    },
    Ring {
        a: V3,
        b: V3,
    },
    Solenoid {
        pts: Vec<V3>,
        ring: usize,
        lit: f32,
        /// The block's top, drawn lighter so the blocks show apart.
        cap: bool,
    },
    Plasma {
        u0: f32,
        u1: f32,
    },
}

struct Prim {
    key: f32,
    kind: Kind,
}

struct Spark {
    u: f32,
    v: f32,
    r: f32,
    speed: f32,
}

pub struct Reactor {
    prims: Vec<Prim>,
    sparks: Vec<Spark>,
    pub parts: Vec<Part>,
    /// What the ring shows, easing towards each part's score.
    shown: Vec<f32>,
    hover: Option<usize>,
    /// The part the pointer is on, on the ring itself, and in the list beside it.
    ring_hover: Option<usize>,
    list_hover: Option<usize>,
    last: Option<f64>,
    clock: f64,
    /// Checking without end (while readings arrive), and burning hot (while Ignite runs).
    working: bool,
    burning: bool,
    /// When the last ignition burst began, on the reactor's clock.
    ignited: Option<f64>,
    /// The score written in the chamber's corner.
    total: Option<u32>,
}

impl Default for Reactor {
    fn default() -> Self {
        let mut seed = 0x2545_F491;
        let sparks = (0..70)
            .map(|_| Spark {
                u: next(&mut seed) * TAU,
                v: next(&mut seed) * TAU,
                r: next(&mut seed) * PLASMA * 0.9,
                speed: 0.15 + next(&mut seed) * 0.35,
            })
            .collect();
        Self {
            prims: build(),
            sparks,
            parts: Vec::new(),
            shown: Vec::new(),
            hover: None,
            ring_hover: None,
            list_hover: None,
            last: None,
            clock: 0.0,
            working: false,
            burning: false,
            ignited: None,
            total: None,
        }
    }
}

/// A number from 0 to 1, from a small generator (no randomness is needed beyond the look).
fn next(seed: &mut u32) -> f32 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 17;
    *seed ^= *seed << 5;
    (*seed % 10_000) as f32 / 10_000.0
}

fn norm(v: V3) -> V3 {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-6);
    [v[0] / l, v[1] / l, v[2] / l]
}

fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn view() -> V3 {
    [0.0, LIFT.cos(), LIFT.sin()]
}

fn light() -> V3 {
    norm([-0.45, 0.55, 0.75])
}

fn torus(u: f32, v: f32, r: f32) -> V3 {
    let ring = 1.0 + r * v.cos();
    [u.cos() * ring, u.sin() * ring, r * v.sin()]
}

fn depth(p: V3) -> f32 {
    p[1] * LIFT.cos() + p[2] * LIFT.sin()
}

/// The angle each part starts at: part 0 sits at the back.
fn start(parts: usize) -> f32 {
    let step = TAU / parts.max(1) as f32;
    -TAU / 4.0 - step / 2.0
}

/// The part at ring angle `u`.
fn part_at(u: f32, parts: usize) -> usize {
    let step = TAU / parts.max(1) as f32;
    let from = (u - start(parts)).rem_euclid(TAU);
    ((from / step) as usize).min(parts.saturating_sub(1))
}

/// Every shape, back to front.
fn build() -> Vec<Prim> {
    let mut prims = Vec::new();
    let (view, light) = (view(), light());
    // The vacuum vessel, cut open along its top so the plasma shows.
    let (nu, nv) = (84, 22);
    for i in 0..nu {
        for j in 0..nv {
            let u0 = i as f32 / nu as f32 * TAU;
            let u1 = (i + 1) as f32 / nu as f32 * TAU;
            let v0 = j as f32 / nv as f32 * TAU;
            let v1 = (j + 1) as f32 / nv as f32 * TAU;
            let (um, vm) = ((u0 + u1) / 2.0, (v0 + v1) / 2.0);
            if vm.sin() > 0.25 {
                continue;
            }
            let n = [um.cos() * vm.cos(), um.sin() * vm.cos(), vm.sin()];
            let pts = [
                torus(u0, v0, VESSEL),
                torus(u1, v0, VESSEL),
                torus(u1, v1, VESSEL),
                torus(u0, v1, VESSEL),
            ];
            prims.push(Prim {
                key: depth(torus(um, vm, VESSEL)),
                kind: Kind::Vessel {
                    pts,
                    u: um,
                    lit: dot(n, light).max(0.0),
                    inside: dot(n, view) < 0.0,
                },
            });
        }
    }
    // Toroidal field coils: D-shaped loops round the vessel.
    let coils = 12;
    for coil in 0..coils {
        let u = (coil as f32 + 0.5) / coils as f32 * TAU;
        let loop_at = |s: usize| {
            let w = s as f32 / 40.0 * TAU;
            let c = w.cos();
            let rho = 1.0 + 0.46 * c * if c < 0.0 { 0.72 } else { 1.0 };
            [u.cos() * rho, u.sin() * rho, 0.56 * w.sin()]
        };
        for s in 0..40 {
            let (a, b) = (loop_at(s), loop_at(s + 1));
            let m = [
                (a[0] + b[0]) / 2.0,
                (a[1] + b[1]) / 2.0,
                (a[2] + b[2]) / 2.0,
            ];
            let out = norm([m[0] - u.cos(), m[1] - u.sin(), m[2]]);
            prims.push(Prim {
                key: depth(m) + 0.001,
                kind: Kind::Coil {
                    a,
                    b,
                    coil,
                    u,
                    lit: dot(out, light).max(0.0),
                },
            });
        }
    }
    // Outer poloidal rings above and below.
    for z in [0.66, -0.6] {
        for s in 0..120 {
            let (u0, u1) = (s as f32 / 120.0 * TAU, (s + 1) as f32 / 120.0 * TAU);
            let a = [u0.cos() * 1.5, u0.sin() * 1.5, z];
            let b = [u1.cos() * 1.5, u1.sin() * 1.5, z];
            prims.push(Prim {
                key: depth(a),
                kind: Kind::Ring { a, b },
            });
        }
    }
    // The central solenoid: five stacked rings that charge with the score.
    for ring in 0..5 {
        let z0 = -0.5 + ring as f32 * 0.21;
        let z1 = z0 + 0.18;
        let r = 0.2;
        for s in 0..36 {
            let (u0, u1) = (s as f32 / 36.0 * TAU, (s + 1) as f32 / 36.0 * TAU);
            let um = (u0 + u1) / 2.0;
            let n = [um.cos(), um.sin(), 0.0];
            if dot(n, view) < -0.05 {
                continue;
            }
            let pts = vec![
                [u0.cos() * r, u0.sin() * r, z0],
                [u1.cos() * r, u1.sin() * r, z0],
                [u1.cos() * r, u1.sin() * r, z1],
                [u0.cos() * r, u0.sin() * r, z1],
            ];
            prims.push(Prim {
                key: depth([n[0] * r, n[1] * r, (z0 + z1) / 2.0]) - 0.6,
                kind: Kind::Solenoid {
                    pts,
                    ring,
                    lit: dot(n, light).max(0.0),
                    cap: false,
                },
            });
        }
        let cap = (0..36)
            .map(|s| {
                let u = s as f32 / 36.0 * TAU;
                [u.cos() * r, u.sin() * r, z1]
            })
            .collect();
        prims.push(Prim {
            key: depth([0.0, 0.0, z1]) - 0.6,
            kind: Kind::Solenoid {
                pts: cap,
                ring,
                lit: 0.6,
                cap: true,
            },
        });
    }
    // The plasma, with its field lines, drawn by the stretch of ring it fills.
    let steps = 144;
    for s in 0..steps {
        let (u0, u1) = (
            s as f32 / steps as f32 * TAU,
            (s + 1) as f32 / steps as f32 * TAU,
        );
        prims.push(Prim {
            key: depth(torus((u0 + u1) / 2.0, 0.0, 0.0)) + 0.0005,
            kind: Kind::Plasma { u0, u1 },
        });
    }
    prims.sort_by(|a, b| a.key.total_cmp(&b.key));
    prims
}

/// How tall the reactor is when drawn `width` wide.
pub fn height_for(width: f32) -> f32 {
    (width * 0.78).round()
}

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

fn solid(c: [f32; 3]) -> Color32 {
    Color32::from_rgb(c[0] as u8, c[1] as u8, c[2] as u8)
}

/// The ignition burst at `p` of its length (0 to 1): a fast rise over the first 15%, then a
/// slow fall; nothing outside it.
fn ignition_at(p: f32) -> f32 {
    match p {
        p if !(0.0..1.0).contains(&p) => 0.0,
        p if p < 0.15 => p / 0.15,
        p => 1.0 - (p - 0.15) / 0.85,
    }
}

/// The central column's outline on screen: the box round its five blocks.
fn column_outline(at: &dyn Fn(V3) -> Pos2) -> egui::Rect {
    let (r, bottom, top) = (0.2, -0.5, -0.5 + 4.0 * 0.21 + 0.18);
    let mut outline = egui::Rect::NOTHING;
    for z in [bottom, top] {
        for (x, y) in [(r, 0.0), (-r, 0.0), (0.0, r), (0.0, -r)] {
            outline.extend_with(at([x, y, z]));
        }
    }
    outline
}

/// A soft oval of light round the reactor: brighter at its middle, the chamber's own colour at
/// its rim, so it fades into the chamber with no edge.
fn halo(centre: Pos2, radius: egui::Vec2, look: &Look) -> Shape {
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(centre, look.halo);
    let steps = 64u32;
    for k in 0..=steps {
        let a = k as f32 / steps as f32 * TAU;
        mesh.colored_vertex(
            pos2(centre.x + a.cos() * radius.x, centre.y + a.sin() * radius.y),
            look.chamber,
        );
    }
    for k in 1..=steps {
        mesh.add_triangle(0, k, k + 1);
    }
    Shape::mesh(mesh)
}

/// Light added to what is behind, as a glow is.
fn glow(c: [f32; 3], alpha: f32) -> Color32 {
    let a = (alpha.clamp(0.0, 1.0) * 255.0) as u8;
    Color32::from_rgba_unmultiplied(c[0] as u8, c[1] as u8, c[2] as u8, a).additive()
}

/// The shortest angle from `b` to `a`.
fn apart(a: f32, b: f32) -> f32 {
    (a - b).sin().atan2((a - b).cos())
}

impl Reactor {
    /// The total the ring shows now, easing to the score.
    pub fn total(&self) -> f32 {
        self.shown.iter().sum()
    }

    /// What each part shows now.
    pub fn shown(&self, part: usize) -> f32 {
        self.shown.get(part).copied().unwrap_or_default()
    }

    /// Shows the live score: its parts (a part keeps its place by index), whether readings are
    /// still arriving, whether Ignite is running, and the total.
    pub fn feed(&mut self, parts: Vec<Part>, working: bool, burning: bool, total: Option<u32>) {
        if parts.len() != self.shown.len() {
            self.shown = parts.iter().map(|p| p.score).collect();
        }
        self.parts = parts;
        self.working = working;
        // Ignite starting, and Ignite finishing, each set off an ignition burst.
        if burning != self.burning {
            self.ignited = Some(self.clock);
        }
        self.burning = burning;
        self.total = total;
    }

    /// The part the pointer is on, on the ring itself.
    pub fn ring_hover(&self) -> Option<usize> {
        self.ring_hover
    }

    /// The part pointed at in the list beside the reactor, lit from the next frame.
    pub fn set_hover(&mut self, part: Option<usize>) {
        self.list_hover = part;
    }

    /// Draws the reactor `width` wide; pointing at the ring lights that part.
    pub fn show(&mut self, ui: &mut Ui, width: f32) -> Response {
        let now = ui.input(|i| i.time);
        let dt = self.last.map_or(0.0, |last| (now - last).min(0.05));
        self.last = Some(now);
        self.clock += dt;
        self.advance(dt as f32);

        let height = height_for(width);
        let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        let scale = width / 3.9;
        let centre = pos2(rect.center().x, rect.top() + height * 0.54);
        let on_ring = response.hover_pos().and_then(|at| {
            let x = (at.x - centre.x) / scale;
            let y = (at.y - centre.y) / scale / LIFT.sin();
            (0.55..1.5)
                .contains(&x.hypot(y))
                .then(|| part_at(y.atan2(x), self.parts.len()))
        });
        self.ring_hover = on_ring;
        self.hover = on_ring.or(self.list_hover);
        let look = &LOOK;
        let painter = ui.painter_at(rect);
        let at = |p: V3| {
            pos2(
                centre.x + p[0] * scale,
                centre.y + (p[1] * LIFT.sin() - p[2] * LIFT.cos()) * scale,
            )
        };
        let time = self.clock as f32;
        let total = self.total();
        let lit_rings = (total / 100.0 * 5.0).min(5.0);
        let (steel, steel_dark) = (look.vessel, look.vessel_dark);
        // Sparks racing round inside the plasma, seen all the way round as glowing light: drawn
        // over everything, except those on the far side that the central column hides.
        let column = column_outline(&at);
        let mut sparks = Vec::with_capacity(self.sparks.len());
        for spark in &self.sparks {
            let fire = self.intensity(spark.u, time);
            let size = 1.0 + 1.8 * fire.min(1.5);
            let c = glow(look.spark, 0.55 * fire.min(1.0));
            let p = torus(spark.u, spark.v, spark.r);
            let spot = at(p);
            if p[1] < 0.0 && column.contains(spot) {
                continue;
            }
            sparks.push(Shape::circle_filled(spot, size, c));
        }
        let mut shapes = Vec::with_capacity(self.prims.len() * 2);
        // The chamber is lit softly round the reactor and falls to its own colour at the edge.
        shapes.push(halo(rect.center(), vec2(width * 0.5, height * 0.5), look));
        for prim in &self.prims {
            match &prim.kind {
                Kind::Vessel {
                    pts,
                    u,
                    lit,
                    inside,
                } => {
                    let fire = self.intensity(*u, time).min(1.4);
                    let c = if *inside {
                        mix(steel_dark, look.inside, 0.32 * fire)
                    } else {
                        mix(steel_dark, steel, 0.25 + 0.75 * lit)
                    };
                    let points = pts.iter().map(|p| at(*p)).collect();
                    shapes.push(Shape::convex_polygon(
                        points,
                        solid(c),
                        Stroke::new(0.6, solid(c)),
                    ));
                }
                Kind::Coil { a, b, coil, u, lit } => {
                    let g = self.coil_glow(*coil, *u, time);
                    let c = mix(
                        mix(look.coil_dark, look.coil, 0.35 + 0.65 * lit),
                        look.coil_flash,
                        g * 0.8,
                    );
                    let line = [at(*a), at(*b)];
                    shapes.push(Shape::line_segment(
                        line,
                        Stroke::new(scale * 0.038, solid(c)),
                    ));
                    if g > 0.05 {
                        shapes.push(Shape::line_segment(
                            line,
                            Stroke::new(scale * 0.14, glow(look.coil_glow, 0.35 * g)),
                        ));
                    }
                }
                Kind::Ring { a, b } => {
                    let c = look.ring;
                    shapes.push(Shape::line_segment(
                        [at(*a), at(*b)],
                        Stroke::new(scale * 0.028, c),
                    ));
                }
                Kind::Solenoid {
                    pts,
                    ring,
                    lit,
                    cap,
                } => {
                    let charge = (lit_rings - *ring as f32).clamp(0.0, 1.0);
                    let pulse = if self.working {
                        0.25 * (time * 10.0 - *ring as f32).sin().max(0.0)
                    } else {
                        0.0
                    };
                    let flash = self.flash() * 0.4;
                    let c = mix(
                        look.column_cold,
                        mix(look.column, look.column_hot, charge),
                        0.25 + 0.75 * charge,
                    );
                    let c = mix(
                        c,
                        [255.0, 255.0, 255.0],
                        (lit * 0.15 + pulse + flash).min(1.0),
                    );
                    // Each block's top is lighter, and a charged one has a thin glowing rim,
                    // so the five blocks read apart.
                    let c = if *cap {
                        mix(c, [255.0, 220.0, 200.0], 0.15)
                    } else {
                        c
                    };
                    let points: Vec<Pos2> = pts.iter().map(|p| at(*p)).collect();
                    if *cap && charge > 0.5 {
                        let rim = glow([255.0, 110.0, 140.0], 0.25 + pulse);
                        shapes.push(Shape::convex_polygon(
                            points.clone(),
                            solid(c),
                            Stroke::new(0.6, solid(c)),
                        ));
                        shapes.push(Shape::closed_line(points, Stroke::new(2.0, rim)));
                    } else {
                        shapes.push(Shape::convex_polygon(
                            points,
                            solid(c),
                            Stroke::new(0.6, solid(c)),
                        ));
                    }
                }
                Kind::Plasma { u0, u1 } => {
                    let fire = self.intensity((u0 + u1) / 2.0, time);
                    let line = [at(torus(*u0, 0.0, 0.0)), at(torus(*u1, 0.0, 0.0))];
                    let w = PLASMA * 2.0 * scale;
                    for (k, c, a) in look.plasma {
                        shapes.push(Shape::line_segment(
                            line,
                            Stroke::new(w * k, glow(c, a * fire)),
                        ));
                    }
                    // Helical field lines winding round the plasma, flowing.
                    let flow = time * 1.5;
                    for (c, phase) in look
                        .fields
                        .into_iter()
                        .zip([0.0, TAU / 3.0, 2.0 * TAU / 3.0])
                    {
                        let v0 = u0 * 5.0 + phase - flow;
                        let v1 = u1 * 5.0 + phase - flow;
                        let line = [
                            at(torus(*u0, v0, PLASMA * 1.45)),
                            at(torus(*u1, v1, PLASMA * 1.45)),
                        ];
                        let front = if v0.sin() * LIFT.sin() > -0.2 {
                            1.0
                        } else {
                            0.35
                        };
                        let a = 0.55 * front * (0.5 + fire * 0.6).min(1.2);
                        shapes.push(Shape::line_segment(line, Stroke::new(1.6, glow(c, a))));
                    }
                }
            }
        }
        shapes.append(&mut sparks);
        painter.extend(shapes);
        // Every frame while it is on screen, as smooth as the display allows.
        ui.ctx().request_repaint();
        response
    }

    fn advance(&mut self, dt: f32) {
        let surge = if self.burning || self.ignition() > 0.0 {
            3.0
        } else {
            1.0
        };
        for spark in &mut self.sparks {
            spark.u = (spark.u + spark.speed * dt * surge) % TAU;
            spark.v += dt * 2.0;
        }
        for (shown, part) in self.shown.iter_mut().zip(&self.parts) {
            *shown += (part.score - *shown) * (dt * 3.0).min(1.0);
        }
    }

    /// How bright the flare is now, 0 to 1: it pulses while Ignite runs.
    fn flash(&self) -> f32 {
        let burn = if self.burning {
            0.55 + 0.25 * (self.clock as f32 * 6.0).sin()
        } else {
            0.0
        };
        burn.max(self.ignition())
    }

    /// The ignition burst now, 0 to 1: up fast to full, then dying away over the rest of it.
    fn ignition(&self) -> f32 {
        let Some(begun) = self.ignited else {
            return 0.0;
        };
        ignition_at(((self.clock - begun) / IGNITION) as f32)
    }
    /// Where the sweep is, as a ring angle, while readings arrive.
    fn sweep(&self) -> Option<f32> {
        self.working.then(|| {
            let p = (self.clock / SWEEP).fract() as f32;
            start(self.parts.len()) + p * TAU
        })
    }

    /// How brightly the plasma burns at ring angle `u`.
    fn intensity(&self, u: f32, time: f32) -> f32 {
        let k = part_at(u, self.parts.len());
        let known = self.parts.get(k).is_none_or(|p| p.color.is_some());
        // A part still being measured keeps a low, steady glow.
        let q = if known {
            self.parts.get(k).map_or(1.0, |p| self.shown(k) / p.of)
        } else {
            1.0
        };
        let mut fire = if known { 0.35 + 0.65 * q } else { 0.3 };
        // A weak part flickers: unstable plasma.
        let wobble =
            0.5 + 0.5 * (time * 9.0 + k as f32 * 7.0 + (time * 23.0 + u * 5.0).sin()).sin();
        fire *= 1.0 - 0.35 * (1.0 - q) * wobble;
        if let Some(hover) = self.hover {
            fire *= if hover == k { 1.35 } else { 0.6 };
        }
        if let Some(at) = self.sweep() {
            let d = apart(u, at);
            fire += 1.3 * (-(d * d) / 0.06).exp();
        }
        fire * (1.0 + 1.4 * self.flash())
    }

    fn coil_glow(&self, coil: usize, u: f32, time: f32) -> f32 {
        let mut g = 0.0;
        if let Some(at) = self.sweep() {
            let d = apart(u, at);
            g += (-(d * d) / 0.05).exp();
        }
        g += self.flash() * (0.6 + 0.4 * (time * 30.0 + coil as f32).sin());
        g.min(1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_angle_falls_in_one_part_and_part_zero_is_at_the_back() {
        for i in 0..360 {
            let u = i as f32 / 360.0 * TAU * 3.0 - TAU;
            assert!(part_at(u, 5) < 5);
        }
        assert_eq!(part_at(-TAU / 4.0, 5), 0);
        assert_eq!(part_at(0.0, 0), 0);
    }

    #[test]
    fn the_shapes_are_drawn_back_to_front() {
        let prims = build();
        assert!(prims.windows(2).all(|w| w[0].key <= w[1].key));
    }

    #[test]
    fn a_new_set_of_parts_starts_where_its_scores_are() {
        let mut reactor = Reactor::default();
        let part = |score| Part {
            score,
            of: 20.0,
            color: Some(crate::theme::AREA_FINE),
        };
        reactor.feed(vec![part(12.0), part(20.0)], false, false, Some(32));
        assert_eq!(reactor.total(), 32.0);
        // Later scores for the same parts ease in rather than jump.
        reactor.feed(vec![part(4.0), part(20.0)], false, false, Some(24));
        assert_eq!(reactor.shown(0), 12.0);
    }

    #[test]
    fn the_ignition_burst_rises_fast_and_dies_away() {
        assert_eq!(ignition_at(-0.1), 0.0);
        assert_eq!(ignition_at(0.15), 1.0);
        assert!(ignition_at(0.05) < ignition_at(0.1));
        assert!(ignition_at(0.5) > ignition_at(0.9));
        assert_eq!(ignition_at(1.0), 0.0);
    }

    #[test]
    fn ignite_starting_and_finishing_each_flare() {
        let mut reactor = Reactor::default();
        reactor.feed(Vec::new(), false, false, Some(70));
        assert!(reactor.ignited.is_none());
        reactor.feed(Vec::new(), false, true, Some(70));
        assert!(reactor.ignited.is_some());
        reactor.ignited = None;
        reactor.feed(Vec::new(), false, false, Some(80));
        assert!(reactor.ignited.is_some());
    }
}

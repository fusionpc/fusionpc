//! The Overview's "System drive" card, as in the WinUI app: the free space in large type, a bar of
//! what fills the drive by kind (`fusionpc_core::storage`), and its key, each part saying what it
//! is when pointed at. Windows and the apps are measured once in the background; until then they
//! count as files and the key says so.

use eframe::egui::{Color32, CornerRadius, Pos2, Rect, Sense, Ui, Vec2};
use fusionpc_core::describe::human;
use fusionpc_core::storage::{Measured, Slices};

use crate::text::{Ink, Role, Text};
use crate::theme::{AREA_LOOK, DATA, Theme};
use crate::widgets::Tooltip;

/// The data colour, at full strength and fainter for the other kinds.
fn data(share: f32) -> Color32 {
    let [r, g, b, _] = DATA.to_array();
    Color32::from_rgba_unmultiplied(r, g, b, (share.clamp(0.0, 1.0) * 255.0).round() as u8)
}
const DATA_MID: f32 = 0.6;
const DATA_FAINT: f32 = 0.35;
/// What is empty: free space.
const TRACK: Color32 = Color32::from_rgba_unmultiplied_const(128, 128, 128, 60);

/// One kind: its name, its size in words, what it is, its colour and its bytes.
struct Kind {
    label: &'static str,
    size: String,
    words: &'static str,
    color: Color32,
    bytes: u64,
}

fn kinds(slices: &Slices, measured: bool, junk: Option<u64>) -> [Kind; 4] {
    let size_or_wait = |bytes: u64| {
        if measured {
            human(bytes)
        } else {
            "measuring\u{2026}".to_string()
        }
    };
    [
        Kind {
            label: "Windows",
            size: size_or_wait(slices.windows),
            words: "Windows itself: its own folder and the files it keeps for memory and sleep.",
            color: data(1.0),
            bytes: slices.windows,
        },
        Kind {
            label: "Apps",
            size: size_or_wait(slices.apps),
            words: "Programs installed on this drive.",
            color: data(DATA_MID),
            bytes: slices.apps,
        },
        Kind {
            label: "Files",
            size: human(slices.files),
            words: if measured {
                "Everything else: your documents, pictures, downloads and other files."
            } else {
                "Everything not measured yet; Windows and apps count here until they are."
            },
            color: data(DATA_FAINT),
            bytes: slices.files,
        },
        Kind {
            label: "Junk",
            size: junk.map_or_else(|| "measuring\u{2026}".to_string(), human),
            words: "What FusionPC found it can remove; Junk files lists it.",
            color: AREA_LOOK,
            bytes: slices.junk,
        },
    ]
}

/// The card's rows. Returns whether "Space" in the heading was pressed.
pub fn show(
    ui: &mut Ui,
    text: &mut Text,
    t: &Theme,
    disk: Option<(u64, u64)>,
    measured: Option<Measured>,
    junk: Option<u64>,
) -> bool {
    crate::widgets::section(ui, text, t, "System drive", Some("Space"), |ui, text| {
        crate::widgets::section::row(ui, t, |ui| {
            let Some((total, free)) = disk else {
                let quiet = Ink::new(t.secondary, t.card);
                text.label(ui, "Reading the drive\u{2026}", Role::Body, quiet, None);
                return;
            };
            let slices = fusionpc_core::storage::slices(total, free, measured, junk);
            let kinds = kinds(&slices, measured.is_some(), junk);
            let gb = |bytes: u64| bytes as f64 / (1u64 << 30) as f64;
            let ink = Ink::new(t.text, t.card);
            let quiet = Ink::new(t.secondary, t.card);
            let used = if total > 0 {
                100.0 - free as f64 * 100.0 / total as f64
            } else {
                0.0
            };

            ui.spacing_mut().item_spacing.y = 10.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let big = format!("{:.0} GB", gb(free));
                let r = text.label(ui, &big, Role::Title, ink, None);
                let rest = format!("free of {:.0} GB \u{b7} {used:.0}% used", gb(total));
                let size = text.measure(ui.ctx(), &rest, Role::Body, quiet, None);
                let (rect, _) =
                    ui.allocate_exact_size(Vec2::new(size.x, r.rect.height()), Sense::hover());
                text.paint(
                    ui,
                    Pos2::new(rect.min.x, rect.max.y - size.y - 4.0),
                    &rest,
                    Role::Body,
                    quiet,
                    None,
                );
            });

            // The bar: one part per kind in proportion, then free space, 2 points apart.
            let width = ui.available_width();
            let (bar, _) = ui.allocate_exact_size(Vec2::new(width, 24.0), Sense::hover());
            let mut parts: Vec<(u64, Color32, String)> = kinds
                .iter()
                .map(|k| {
                    (
                        k.bytes,
                        k.color,
                        format!("{} \u{b7} {}\n{}", k.label, k.size, k.words),
                    )
                })
                .collect();
            parts.push((
                slices.free,
                TRACK,
                format!("Free \u{b7} {:.0} GB", gb(free)),
            ));
            let shown: Vec<&(u64, Color32, String)> = parts.iter().filter(|p| p.0 > 0).collect();
            let gaps = 2.0 * shown.len().saturating_sub(1) as f32;
            let sum: u64 = shown.iter().map(|p| p.0).sum::<u64>().max(1);
            let mut x = bar.min.x;
            let last = shown.len().saturating_sub(1);
            for (i, (bytes, color, words)) in shown.iter().enumerate() {
                let w = (width - gaps) * (*bytes as f32 / sum as f32);
                let piece =
                    Rect::from_min_size(Pos2::new(x, bar.min.y), Vec2::new(w, bar.height()));
                let left = if i == 0 { 4 } else { 0 };
                let right = if i == last { 4 } else { 0 };
                ui.painter().rect_filled(
                    piece,
                    CornerRadius {
                        nw: left,
                        sw: left,
                        ne: right,
                        se: right,
                    },
                    *color,
                );
                let response =
                    ui.interact(piece, ui.scope_id().with(("drive-part", i)), Sense::hover());
                Tooltip::new(words).show(ui, &response, text, t);
                x += w + 2.0;
            }

            // The key, two to a line.
            let half = (width - 16.0) / 2.0;
            for pair in kinds.chunks(2) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 16.0;
                    for kind in pair {
                        let label = format!("{} \u{b7} {}", kind.label, kind.size);
                        let (cell, response) =
                            ui.allocate_exact_size(Vec2::new(half, 18.0), Sense::hover());
                        let square = Rect::from_center_size(
                            Pos2::new(cell.min.x + 4.0, cell.center().y),
                            Vec2::splat(8.0),
                        );
                        ui.painter().rect_filled(square, 2.0, kind.color);
                        let size = text.measure(ui.ctx(), &label, Role::Caption, quiet, None);
                        text.paint(
                            ui,
                            Pos2::new(cell.min.x + 14.0, cell.center().y - size.y / 2.0),
                            &label,
                            Role::Caption,
                            quiet,
                            None,
                        );
                        Tooltip::new(kind.words).show(ui, &response, text, t);
                    }
                });
            }
            let hint = "Point at a part of the bar for what is in it.";
            text.label(ui, hint, Role::Caption, quiet, Some(width));
        });
    })
}

//! A page's scrolling part. The shell lays the page out in a centred column that does not
//! scroll; a page draws its top panel and the message under it there, then hands the rest to
//! [`body`], so the panel stays in place while the list beneath it scrolls (the WinUI app's
//! `fixed_header_page`). The scroll bar sits at the window's edge, not the column's.

use eframe::egui::{self, Id, Rect, ScrollArea, Ui, UiBuilder, pos2};

/// Space under the end of a page's content, so the last row does not touch the window's edge.
const BOTTOM: f32 = 32.0;

/// Where the page's column sits this frame, set by the shell before it draws the page.
#[derive(Clone, Copy, Debug)]
pub struct PageFrame {
    /// The page area's left and right edges and bottom: the scrolling part spans them.
    pub left: f32,
    pub right: f32,
    pub bottom: f32,
    /// The space beside the column and the column's width, as the title lines up to.
    pub side: f32,
    pub column: f32,
    /// The page's tag, so each page keeps its own scroll position.
    pub page: &'static str,
}

fn key() -> Id {
    Id::NULL.with("fusionpc-page-frame")
}

/// Records where this frame's page sits; [`body`] reads it.
pub fn set_frame(ctx: &egui::Context, frame: PageFrame) {
    ctx.data_mut(|d| d.insert_temp(key(), frame));
}

/// Draws `add` in a scrolling area from where the page has got to down to the window's
/// bottom, its content kept to the page's column. Call it once, last, on a page.
pub fn body<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let Some(frame) = ui.ctx().data(|d| d.get_temp::<PageFrame>(key())) else {
        // Not under the shell (a test or the gallery drawing a page alone): just draw it.
        return add(ui);
    };
    // A section drawn inside a page's body draws in place: a second scrolling part would start
    // below the first and could never be scrolled to.
    let inside = Id::NULL.with("fusionpc-in-body");
    if ui
        .ctx()
        .data(|d| d.get_temp::<bool>(inside))
        .unwrap_or(false)
    {
        return add(ui);
    }
    let top = ui.cursor().top();
    let rect = Rect::from_min_max(
        pos2(frame.left, top),
        pos2(frame.right, frame.bottom.max(top)),
    );
    ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
        ScrollArea::vertical()
            .id_salt(("page-body", frame.page))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let inner = ui
                    .horizontal(|ui| {
                        ui.add_space(frame.side);
                        ui.vertical(|ui| {
                            ui.set_width(frame.column);
                            ui.ctx().data_mut(|d| d.insert_temp(inside, true));
                            let inner = add(ui);
                            ui.ctx().data_mut(|d| d.insert_temp(inside, false));
                            inner
                        })
                        .inner
                    })
                    .inner;
                ui.add_space(BOTTOM);
                follow_focus(ui);
                inner
            })
            .inner
    })
    .inner
}

/// Keeps what the keyboard focused in sight: when the focus has moved to a control on the page
/// (any kind), the page scrolls just enough to show it, once. Asked from inside the scrolling
/// area, since egui only follows a scroll asked for there.
fn follow_focus(ui: &Ui) {
    let ctx = ui.ctx();
    let key = Id::NULL.with("fusionpc-followed-focus");
    let focused = ctx.memory(|m| m.focused());
    let followed = ctx.data(|d| d.get_temp::<Option<Id>>(key)).flatten();
    if focused == followed {
        return;
    }
    ctx.data_mut(|d| d.insert_temp(key, focused));
    if let Some(response) = focused.and_then(|id| ctx.read_response(id))
        && ui.min_rect().contains_rect(response.rect)
    {
        ui.scroll_to_rect(response.rect.expand(8.0), None);
    }
}

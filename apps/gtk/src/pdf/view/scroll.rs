//! Track PDF reading position as a page and point, preserving it across resize and zoom.
//! Navigate to pages or page rectangles.

use adw::prelude::*;
use gtk::gdk;
use gtk::subclass::prelude::*;

use super::PdfView;
use crate::pdf::geometry::{
    Anchor, GAP, Layout, PdfZoom, anchor_at, clamp_layout, fit_scale, layout, offset_of, page_at,
    resume_at, slotted,
};

impl PdfView {
    pub(super) fn zoom_around(&self, zoom: PdfZoom, at: Option<(f64, f64)>) {
        let Some((x, y)) = at else {
            return self.set_zoom(zoom);
        };
        crate::widgets::stop_coasting(self);
        let (ox, oy) = self.scroll_offset();
        let (old_w, old_h) = {
            let layout = self.imp().layout.borrow();
            (layout.width, layout.height)
        };
        self.imp().zoom.set(zoom);
        self.relayout();
        let layout = self.imp().layout.borrow().clone();
        // The same fraction of the content stays under the pointer, which is what makes zooming
        // feel like moving the page rather than moving the window.
        let (hadj, vadj) = (self.hadjustment(), self.vadjustment());
        if let Some(hadj) = hadj {
            hadj.set_value(crate::zoom::zoomed_scroll(
                x,
                ox,
                old_w.into(),
                layout.width.into(),
            ));
        }
        if let Some(vadj) = vadj {
            vadj.set_value(crate::zoom::zoomed_scroll(
                y,
                oy,
                old_h.into(),
                layout.height.into(),
            ));
        }
        self.zoomed();
    }

    /// Where the reader is now.
    pub fn anchor(&self) -> Anchor {
        let (x, y) = self.scroll_offset();
        anchor_at(&self.imp().layout.borrow(), x, y)
    }

    /// Put the reader back where `anchor` says, or at the top of its page under
    /// [`PdfZoom::FitPage`]. See [`resume_at`].
    pub fn scroll_to(&self, anchor: Anchor) {
        if self.after_layout(move |view| view.scroll_to(anchor)) {
            return;
        }
        let anchor = resume_at(self.imp().zoom.get(), anchor);
        let at = offset_of(&self.imp().layout.borrow(), anchor);
        let Some((x, y)) = at else {
            return;
        };
        if let Some(hadj) = self.hadjustment() {
            hadj.set_value(x);
        }
        if let Some(vadj) = self.vadjustment() {
            vadj.set_value(y);
        }
    }

    /// Scroll so `page` starts at the top of the viewport, `top` points down it if given, or show
    /// it whole while it is presented alone.
    pub fn goto_page(&self, page: usize, top: Option<f32>) {
        if self.after_layout(move |view| view.goto_page(page, top)) {
            return;
        }
        let scale = self.imp().layout.borrow().scale;
        let v = top.map_or(0.0, |top| top * scale);
        let layout = self.imp().layout.borrow().clone();
        let Some(rect) = layout.pages.get(page) else {
            return;
        };
        let y = match layout.slot {
            Some(slot) => slot * page as f32,
            None => rect.y + v,
        };
        if let Some(vadj) = self.vadjustment() {
            vadj.set_value(f64::from(y));
        }
    }

    /// Hold `jump` for the first layout while there has been none, and say whether it was held:
    /// the render thread's replies can land before the view has its size, and a jump made then
    /// went nowhere, leaving the reader on page one. The last one asked for is the one made.
    fn after_layout(&self, jump: impl FnOnce(&PdfView) + 'static) -> bool {
        if !self.imp().layout.borrow().pages.is_empty() {
            return false;
        }
        self.imp().jump.replace(Some(Box::new(jump)));
        true
    }

    /// Scroll one adjustment step for bare arrow keys, which `GtkScrolledWindow` leaves unbound,
    /// or turn a page presented alone. The adjustment clamps at document boundaries.
    pub fn scroll_step(&self, down: bool) {
        let Some(vadj) = self.vadjustment() else {
            return;
        };
        let slot = self.imp().layout.borrow().slot.map(f64::from);
        let step = slot.unwrap_or(vadj.step_increment());
        vadj.set_value(vadj.value() + if down { step } else { -step });
    }

    /// Whether pages are presented one at a time, each alone and centred: a slide deck, which the
    /// wheel turns a page a notch.
    pub fn presents_alone(&self) -> bool {
        self.imp().layout.borrow().slot.is_some()
    }

    /// Keep a view presenting pages one at a time on a whole page: a pan, a scrollbar or a page
    /// key that leaves it between two lands it on the nearer one.
    pub(super) fn keep_to_slot(&self) {
        let slot = self.imp().layout.borrow().slot.map(f64::from);
        let (Some(slot), Some(vadj)) = (slot, self.vadjustment()) else {
            return;
        };
        let on = (vadj.value() / slot).round() * slot;
        if (vadj.value() - on).abs() > 0.5 {
            vadj.set_value(on);
        }
    }

    /// Bring a rectangle of a page into view, for a search match.
    pub fn reveal(&self, page: usize, rect: accent_core::pdf::Rect) {
        if self.after_layout(move |view| view.reveal(page, rect)) {
            return;
        }
        let layout = self.imp().layout.borrow().clone();
        let Some(page_rect) = layout.pages.get(page) else {
            return;
        };
        // A page presented alone is all on screen once it is the one shown.
        if layout.slot.is_some() {
            return self.goto_page(page, None);
        }
        let Some(vadj) = self.vadjustment() else {
            return;
        };
        let top = f64::from(page_rect.y + rect.top * layout.scale);
        let bottom = f64::from(page_rect.y + rect.bottom * layout.scale);
        let (value, size) = (vadj.value(), vadj.page_size());
        // Only if it is not already comfortably on screen, so stepping through matches on one
        // page does not jerk the view for each of them.
        if top < value || bottom > value + size {
            vadj.set_value(top - size / 3.0);
        }
    }

    /// The page being read, what "page 4 of 12" names: the one under the middle of the viewport,
    /// or while presenting the one a turn goes on from ([`Self::turning_page`]). Reading keeps the
    /// middle, where the turning page would name each page whose top scrolls by for a moment.
    pub fn current_page(&self) -> usize {
        if self.imp().presenting.get() {
            return self.turning_page();
        }
        let (_, y) = self.scroll_offset();
        let middle = y + self.vadjustment().map_or(0.0, |a| a.page_size()) / 2.0;
        page_at(&self.imp().layout.borrow(), middle)
    }

    /// The page a turn goes on from: the one under the middle of the viewport, unless the first
    /// page on screen is whole and starts at its top, at most a gap below it, which is where a
    /// turn or `Home` leaves a page shorter than half the viewport (a wide slide fitted to a tall
    /// window, or among pages fitted to a taller one) with the middle on the next page.
    pub fn turning_page(&self) -> usize {
        let (_, y) = self.scroll_offset();
        let height = self.vadjustment().map_or(0.0, |a| a.page_size());
        let layout = self.imp().layout.borrow();
        let first = first_on_screen(&layout, y);
        let whole = layout.pages.get(first).is_some_and(|rect| {
            let below = f64::from(rect.y) - y;
            (-1.0..=f64::from(GAP) + 1.0).contains(&below)
                && f64::from(rect.y + rect.h) <= y + height + 1.0
        });
        match whole {
            true => first,
            false => page_at(&layout, y + height / 2.0),
        }
    }

    /// The first page on screen, for a drill: the one a turn puts at the top.
    #[cfg(feature = "bench")]
    pub fn first_page_on_screen(&self) -> usize {
        let (_, y) = self.scroll_offset();
        first_on_screen(&self.imp().layout.borrow(), y)
    }

    /// How far the view scrolls, and the pages' own height, for a drill: more than that is room
    /// below the last page.
    #[cfg(feature = "bench")]
    pub fn scroll_range(&self) -> (f64, f64) {
        let upper = self.vadjustment().map_or(0.0, |a| a.upper());
        (upper, f64::from(self.imp().layout.borrow().height))
    }

    /// The pages at least partly on screen, first to last.
    pub fn visible_pages(&self) -> std::ops::RangeInclusive<usize> {
        let (_, y) = self.scroll_offset();
        let height = self.vadjustment().map_or(0.0, |a| a.page_size());
        let layout = self.imp().layout.borrow();
        page_at(&layout, y)..=page_at(&layout, y + height)
    }

    /// The part of page `page` on screen, in its own points, or `None` when none of it is: where
    /// a picture pasted from outside lands.
    pub fn visible_part(&self, page: usize) -> Option<accent_core::pdf::Rect> {
        let size = |a: Option<gtk::Adjustment>| a.map_or(0.0, |a| a.page_size());
        let (w, h) = (size(self.hadjustment()), size(self.vadjustment()));
        let ((x0, y0), (x1, y1)) = (self.content_at(0.0, 0.0), self.content_at(w, h));
        let (pw, ph) = self.page_size(page)?;
        let layout = self.imp().layout.borrow();
        let on = |x: f32, y: f32| {
            let (x, y) = layout.to_page(page, x, y)?;
            Some((x.clamp(0.0, pw), y.clamp(0.0, ph)))
        };
        let part = accent_core::pdf::Rect::from_corners(on(x0, y0)?, on(x1, y1)?);
        (part.width() > 0.0 && part.height() > 0.0).then_some(part)
    }

    /// Turn a widget coordinate into a page and a point on it.
    pub fn page_point(&self, x: f64, y: f64) -> Option<(usize, f32, f32)> {
        let (cx, cy) = self.content_at(x, y);
        let layout = self.imp().layout.borrow();
        let (page, _) = layout
            .pages
            .iter()
            .enumerate()
            .find(|(_, r)| cy >= r.y && cy <= r.y + r.h && cx >= r.x && cx <= r.x + r.w)?;
        let (x, y) = layout.to_page(page, cx, cy)?;
        Some((page, x, y))
    }

    /// A rectangle of a page, in its own points, in widget coordinates: the inverse of
    /// [`Self::page_point`].
    pub fn widget_rect(&self, page: usize, r: &accent_core::pdf::Rect) -> Option<gdk::Rectangle> {
        let layout = self.imp().layout.borrow();
        let rect = layout.rect_of(layout.pages.get(page)?, r);
        let (ox, oy) = self.scroll_offset();
        Some(gdk::Rectangle::new(
            (f64::from(rect.x()) - ox).floor() as i32,
            (f64::from(rect.y()) - oy).floor() as i32,
            rect.width().ceil() as i32,
            rect.height().ceil() as i32,
        ))
    }

    pub(super) fn content_at(&self, x: f64, y: f64) -> (f32, f32) {
        let (ox, oy) = self.scroll_offset();
        ((x + ox) as f32, (y + oy) as f32)
    }

    pub(super) fn scroll_offset(&self) -> (f64, f64) {
        self.imp().scroll.scroll()
    }

    fn hadjustment(&self) -> Option<gtk::Adjustment> {
        self.imp().scroll.h()
    }

    fn vadjustment(&self) -> Option<gtk::Adjustment> {
        self.imp().scroll.v()
    }

    /// Recompute layout and scrollbars while retaining the page-relative reading position. Raw
    /// pixel offsets would move the reader after resize or zoom.
    pub(super) fn relayout(&self) {
        let (w, h) = (self.width(), self.height());
        if w <= 1 || h <= 1 {
            return;
        }
        let sizes = self.imp().sizes.borrow().clone();
        if sizes.is_empty() {
            return;
        }
        // Nothing to keep before the first layout, only a jump asked for before it to make.
        let anchor = (!self.imp().layout.borrow().pages.is_empty()).then(|| self.anchor());
        let scale = clamp_layout(fit_scale(&sizes, self.imp().zoom.get(), w as f32, h as f32));
        // Tiles waiting for a re-render at the scale being left go with their keys: nothing asks
        // for them at another scale, and kept they would be painted as current on a zoom back.
        if self.imp().layout.borrow().scale != scale {
            let stale = std::mem::take(&mut *self.imp().stale_tiles.borrow_mut());
            self.cache().borrow_mut().forget(stale);
        }
        let mut layout = layout(&sizes, scale, w as f32);
        // Presented at Fit Height, each page is shown alone and centred, the pages beside it out
        // of the view, as Evince and Okular present (user decision 2026-11-22). Zoomed while
        // presenting, the pages read on in one column as they do outside it.
        if self.imp().presenting.get() && self.imp().zoom.get() == PdfZoom::FitPage {
            layout = slotted(layout, h as f32);
        }
        let (width, height) = (f64::from(layout.width), f64::from(layout.height));
        *self.imp().layout.borrow_mut() = layout;
        let viewport = (f64::from(w), f64::from(h));
        self.imp().scroll.configure((width, height), viewport);
        if let Some(anchor) = anchor {
            self.scroll_to(anchor);
        } else if let Some(jump) = self.imp().jump.take() {
            jump(self);
        }
        self.queue_draw();
    }
}

/// The first page not wholly above content offset `y`.
fn first_on_screen(layout: &Layout, y: f64) -> usize {
    let first = layout
        .pages
        .partition_point(|rect| f64::from(rect.y + rect.h) <= y);
    first.min(layout.pages.len().saturating_sub(1))
}

//! Pure page layout and reading-position calculations across zoom changes.
//!
//! These calculations are testable without a display.

use crate::zoom::{MAX_SCALE, MIN_SCALE, clamp_scale};
use gtk::graphene;

/// Between pages, and around the column. The 12 of DESIGN.md's spacing scale.
pub(crate) const GAP: f32 = 12.0;

/// Points to CSS pixels at zoom 1.0. A PDF point is 1/72 inch and a CSS pixel 1/96.
pub(super) const PT_TO_PX: f32 = 96.0 / 72.0;

/// How the page is sized to the window. Defined in core, because the session remembers it.
pub use accent_core::config::PdfZoom;

/// The status bar's readout for a zoom. A PDF always has one, so there is always something to
/// click to get back to Fit Height.
pub fn zoom_label(zoom: PdfZoom) -> Option<String> {
    match zoom {
        PdfZoom::FitWidth => Some("Fit Width".to_string()),
        PdfZoom::FitPage => Some("Fit Height".to_string()),
        PdfZoom::Scale(z) => Some(format!("{} %", (z * 100.0).round() as i32)),
    }
}

/// Where a page sits in the scrolled content, in CSS pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// Every page's place at one scale, plus the size of the content they add up to.
#[derive(Debug, Clone, Default)]
pub struct Layout {
    /// CSS pixels per PDF point.
    pub scale: f32,
    pub pages: Vec<PageRect>,
    pub width: f32,
    pub height: f32,
    /// While a page is presented at Fit Height, the view's height: each page alone in a slot
    /// that tall, centred in it, so a view scrolled to a slot's top shows that page and nothing
    /// of the pages beside it ([`slotted`]).
    pub slot: Option<f32>,
}

impl Layout {
    /// A point in the scrolled content as a point on `page`, in that page's own points. The one
    /// definition of the transform; [`Layout::rect_of`] is its inverse.
    pub fn to_page(&self, page: usize, cx: f32, cy: f32) -> Option<(f32, f32)> {
        let rect = self.pages.get(page)?;
        Some(((cx - rect.x) / self.scale, (cy - rect.y) / self.scale))
    }

    /// A rectangle of `page`, in that page's own points, as one in the scrolled content — what
    /// every overlay is painted into.
    pub fn rect_of(&self, page: &PageRect, r: &accent_core::pdf::Rect) -> graphene::Rect {
        graphene::Rect::new(
            page.x + r.left * self.scale,
            page.y + r.top * self.scale,
            r.width() * self.scale,
            r.height() * self.scale,
        )
    }
}

/// A reading position that survives a zoom, a resize and a reload: which page, and the fraction
/// of it at the top-left of the viewport.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Anchor {
    pub page: usize,
    pub u: f32,
    pub v: f32,
}

impl Default for Anchor {
    fn default() -> Self {
        Anchor {
            page: 0,
            u: 0.0,
            v: 0.0,
        }
    }
}

impl Anchor {
    /// The same place in a document that has since gained or lost pages.
    pub fn clamped(self, pages: usize) -> Anchor {
        Anchor {
            page: self.page.min(pages.saturating_sub(1)),
            ..self
        }
    }
}

/// The two ends of a drag, each a page and a point on it in that page's own points.
///
/// The two need not be the same page, and `to` may be earlier in the document than `from`: a
/// drag runs in whichever direction the reader pulls it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Span {
    pub from: (usize, (f32, f32)),
    pub to: (usize, (f32, f32)),
    pub unit: Unit,
}

/// What each end of a selection takes in, as GTK's text view selects: the character under it, or
/// after a double click the word and after a triple click the line, a drag on from either then
/// growing by words or lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Unit {
    #[default]
    Char,
    Word,
    Line,
}

/// Lay the pages out in one column at `scale`, centred in `viewport_w`.
///
/// Pure, so the arithmetic that decides what is on screen is testable without a display.
pub fn layout(sizes: &[(f32, f32)], scale: f32, viewport_w: f32) -> Layout {
    let widest = sizes.iter().map(|(w, _)| w * scale).fold(0.0, f32::max);
    let width = (widest + GAP * 2.0).max(viewport_w);
    let mut pages = Vec::with_capacity(sizes.len());
    let mut y = GAP;
    for (w, h) in sizes {
        let (w, h) = (w * scale, h * scale);
        pages.push(PageRect {
            x: ((width - w) / 2.0).max(GAP),
            y,
            w,
            h,
        });
        y += h + GAP;
    }
    Layout {
        scale,
        pages,
        width,
        height: y.max(1.0),
        slot: None,
    }
}

/// `layout` with each page alone in a slot `slot` tall, one after another, and centred in it:
/// how pages fitted to the view's height `slot` are presented, one at a time with nothing round
/// them, as Evince and Okular present them.
pub fn slotted(mut layout: Layout, slot: f32) -> Layout {
    for (n, page) in layout.pages.iter_mut().enumerate() {
        page.y = n as f32 * slot + ((slot - page.h) / 2.0).max(0.0);
    }
    layout.height = (layout.pages.len() as f32 * slot).max(1.0);
    layout.slot = Some(slot);
    layout
}

/// The scale a zoom mode asks for, given the viewport it has to fit into.
pub fn fit_scale(sizes: &[(f32, f32)], zoom: PdfZoom, vw: f32, vh: f32) -> f32 {
    let widest = sizes.iter().map(|(w, _)| *w).fold(1.0, f32::max);
    let tallest = sizes.iter().map(|(_, h)| *h).fold(1.0, f32::max);
    let width = ((vw - GAP * 2.0).max(1.0)) / widest;
    match zoom {
        PdfZoom::FitWidth => width,
        // The smaller of the two, so the whole page really is on screen. No gap above or below:
        // the page lands at the viewport's top (see `resume_at`), so a margin kept here all ends
        // up below it, with the top of the next page in it.
        PdfZoom::FitPage => width.min(vh.max(1.0) / tallest),
        PdfZoom::Scale(z) => z as f32 * PT_TO_PX,
    }
}

/// Step zoom in tenths from `from`, including when starting from a fit mode. Use the requested
/// zoom rather than [`Layout::scale`] to avoid float conversion drifting off the tenth.
pub fn stepped(from: f64, out: bool) -> PdfZoom {
    PdfZoom::Scale(clamp_scale(crate::zoom::stepped_zoom(from, out)))
}

/// Restore a reading position at the current zoom. [`PdfZoom::FitPage`] starts at the page top
/// so the screen shows one whole page rather than retaining a fractional scroll offset.
pub fn resume_at(zoom: PdfZoom, anchor: Anchor) -> Anchor {
    match zoom {
        PdfZoom::FitPage => Anchor {
            u: 0.0,
            v: 0.0,
            ..anchor
        },
        _ => anchor,
    }
}

/// A layout scale, in pixels per point, held to the zoom range ([`MIN_SCALE`]..=[`MAX_SCALE`]).
pub fn clamp_layout(scale: f32) -> f32 {
    scale.clamp((MIN_SCALE as f32) * PT_TO_PX, (MAX_SCALE as f32) * PT_TO_PX)
}

/// The content offset `(x, y)` as a reading position: which page the top-left of the viewport is
/// in, and how far into it.
pub fn anchor_at(layout: &Layout, x: f64, y: f64) -> Anchor {
    // A pixel down, so an offset resting exactly on a page's top edge is that page rather than
    // the gap above it.
    let page = page_at(layout, y + 1.0);
    match layout.pages.get(page) {
        Some(rect) => Anchor {
            page,
            u: ((x - f64::from(rect.x)) / f64::from(rect.w.max(1.0))) as f32,
            // A page presented alone is shown whole, from its slot's top.
            v: match layout.slot {
                Some(_) => 0.0,
                None => ((y - f64::from(rect.y)) / f64::from(rect.h.max(1.0))) as f32,
            },
        },
        None => Anchor::default(),
    }
}

/// Where a reading position sits in the content, or `None` for a page this layout has not got:
/// a page presented alone at its slot's top, where the view shows all of it.
pub fn offset_of(layout: &Layout, anchor: Anchor) -> Option<(f64, f64)> {
    let rect = layout.pages.get(anchor.page)?;
    let y = match layout.slot {
        Some(slot) => f64::from(slot) * anchor.page as f64,
        None => f64::from(rect.y + anchor.v * rect.h),
    };
    Some((f64::from(rect.x + anchor.u * rect.w), y))
}

/// Where content coordinate `at` lands in a view scrolled to `offset`, on the nearest whole
/// device pixel at `sf` device pixels to one. In f64 until the result is small: a long
/// document's last pages are millions of pixels down, where f32s are a quarter pixel apart.
pub fn on_grid(at: f32, offset: f64, sf: i32) -> f32 {
    let sf = f64::from(sf);
    (((f64::from(at) - offset) * sf).round() / sf) as f32
}

/// Find the page containing a content coordinate, or the nearest page above it, or for pages
/// presented alone the page whose slot holds it. Binary search keeps per-scroll, per-drag and
/// per-frame lookups cheap in long documents.
pub(crate) fn page_at(layout: &Layout, y: f64) -> usize {
    if let Some(slot) = layout.slot {
        let last = layout.pages.len().saturating_sub(1);
        return ((y / f64::from(slot)).floor().max(0.0) as usize).min(last);
    }
    layout
        .pages
        .partition_point(|rect| f64::from(rect.y) <= y)
        .saturating_sub(1)
}

/// Which gap between pages a content y is nearest: gap `g` is the one above page `g`, so a column
/// of `n` pages has `n + 1`, the last one below the last page. The top half of a page is nearer
/// the gap above it; the gap below a page counts as below it.
pub(crate) fn gap_at(layout: &Layout, y: f64) -> usize {
    let page = page_at(layout, y);
    match layout.pages.get(page) {
        Some(rect) if y < f64::from(rect.y + rect.h / 2.0) => page,
        Some(_) => page + 1,
        None => 0,
    }
}

/// The content y through the middle of gap `g` (see [`gap_at`]).
pub(crate) fn gap_middle(layout: &Layout, gap: usize) -> f32 {
    match gap.checked_sub(1).and_then(|above| layout.pages.get(above)) {
        Some(above) => above.y + above.h + GAP / 2.0,
        None => GAP / 2.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Three pages 100 px tall, one gap of 12 above each and one below the last.
    #[test]
    fn a_drop_lands_in_the_nearest_gap() {
        let out = layout(&[(100.0, 100.0); 3], 1.0, 200.0);
        // The top half of the second page, its bottom half, and the gap below it.
        assert_eq!(gap_at(&out, f64::from(GAP + 112.0 + 10.0)), 1);
        assert_eq!(gap_at(&out, f64::from(GAP + 112.0 + 60.0)), 2);
        assert_eq!(gap_at(&out, f64::from(GAP + 112.0 + 105.0)), 2);
        // Above the first page and below the last.
        assert_eq!(gap_at(&out, 0.0), 0);
        assert_eq!(gap_at(&out, f64::from(out.height)), 3);
        assert_eq!(gap_middle(&out, 0), GAP / 2.0);
        assert_eq!(gap_middle(&out, 1), GAP + 100.0 + GAP / 2.0);
    }

    fn letter(n: usize) -> Vec<(f32, f32)> {
        vec![(612.0, 792.0); n]
    }

    #[test]
    fn pages_stack_with_a_gap_and_centre_in_the_viewport() {
        let out = layout(&letter(3), 1.0, 1000.0);
        assert_eq!(out.pages.len(), 3);
        assert_eq!(out.pages[0].y, GAP);
        assert_eq!(out.pages[1].y, GAP + 792.0 + GAP);
        // Centred: the same margin either side.
        assert_eq!(out.pages[0].x, (1000.0 - 612.0) / 2.0);
        assert_eq!(out.width, 1000.0);
        assert_eq!(out.height, GAP + (792.0 + GAP) * 3.0);
    }

    #[test]
    fn a_page_wider_than_the_viewport_sets_the_content_width() {
        let out = layout(&letter(1), 2.0, 500.0);
        assert_eq!(out.width, 612.0 * 2.0 + GAP * 2.0);
        assert_eq!(out.pages[0].x, GAP);
    }

    #[test]
    fn fit_page_takes_the_smaller_axis() {
        let sizes = letter(2);
        // Wide and short: height is what binds.
        let scale = fit_scale(&sizes, PdfZoom::FitPage, 2000.0, 400.0);
        assert!((scale - 400.0 / 792.0).abs() < 1e-6);
        let width = fit_scale(&sizes, PdfZoom::FitWidth, 2000.0, 400.0);
        assert!(width > scale);
    }

    #[test]
    fn fit_page_puts_a_whole_page_on_screen() {
        let sizes = letter(3);
        let (vw, vh) = (900.0, 700.0);
        let fitted = layout(&sizes, fit_scale(&sizes, PdfZoom::FitPage, vw, vh), vw);
        // The reader was halfway down page two when Fit Page was asked for.
        let was = Anchor {
            page: 1,
            u: 0.0,
            v: 0.5,
        };
        let page = fitted.pages[1];
        let whole = |top: f64| {
            top <= f64::from(page.y) && f64::from(page.y + page.h) <= top + f64::from(vh)
        };
        let (_, top) = offset_of(&fitted, resume_at(PdfZoom::FitPage, was)).expect("page two");
        assert!(whole(top), "page two is not wholly on screen from {top}");
        // And it is the whole screen: its top at the viewport's top, its bottom at the bottom,
        // and none of the gap or of page three below it.
        assert_eq!(top, f64::from(page.y));
        assert!(
            (page.h - vh).abs() < 1e-3,
            "page two is {} tall in {vh}",
            page.h
        );
        assert!(f64::from(fitted.pages[2].y) >= top + f64::from(vh) + f64::from(GAP) - 1e-3);
        // Resuming where the reader was, which is what every other zoom does, leaves half of it
        // above the viewport and half of page three below: that is what Fit Page looked like.
        let (_, kept) = offset_of(&fitted, was).expect("page two");
        assert!(
            !whole(kept),
            "nothing to fix: page two already fits from {kept}"
        );
        assert_eq!(resume_at(PdfZoom::FitWidth, was), was);
    }

    fn scale(zoom: PdfZoom) -> f64 {
        let PdfZoom::Scale(zoom) = zoom else {
            panic!("a step is always a fixed scale")
        };
        zoom
    }

    #[test]
    fn a_scale_is_clamped_to_what_is_worth_rendering() {
        // The tenths themselves are `zoom::stepped_zoom`'s, and tested there.
        assert_eq!(clamp_layout(1000.0), 8.0 * PT_TO_PX);
        assert_eq!(clamp_layout(0.0), 0.1 * PT_TO_PX);
    }

    #[test]
    fn a_step_reaches_both_ends_of_the_range_without_sticking() {
        // Stepping used to be read back out of the laid-out `f32` scale, where past 230 % the
        // rounding made every step land on the zoom the page was already at.
        assert_eq!(scale(stepped(2.3, false)), 2.4);
        let mut zoom = MIN_SCALE;
        for _ in 0..200 {
            let next = scale(stepped(zoom, false));
            assert!(next > zoom || next == MAX_SCALE, "stuck at {zoom}");
            zoom = next;
        }
        assert_eq!(zoom, MAX_SCALE);
        for _ in 0..200 {
            let next = scale(stepped(zoom, true));
            assert!(next < zoom || next == MIN_SCALE, "stuck at {zoom}");
            zoom = next;
        }
        assert_eq!(zoom, MIN_SCALE);
    }

    #[test]
    fn an_anchor_is_the_same_place_after_a_resize() {
        let sizes = letter(5);
        let fit = |width: f32| {
            layout(
                &sizes,
                fit_scale(&sizes, PdfZoom::FitWidth, width, 700.0),
                width,
            )
        };
        let (wide, narrow) = (fit(1000.0), fit(500.0));
        let anchor = Anchor {
            page: 2,
            u: 0.0,
            v: 1.0 / 3.0,
        };
        let (_, was) = offset_of(&wide, anchor).unwrap();
        let (_, now) = offset_of(&narrow, anchor).unwrap();
        // Half the column is half the height, so the raw offset means something else entirely:
        // it lands two pages further down. The anchor is what survives the resize.
        assert!(now < was);
        assert_eq!(anchor_at(&narrow, 0.0, now).page, anchor.page);
        assert!((anchor_at(&narrow, 0.0, now).v - anchor.v).abs() < 1e-4);
        assert_ne!(anchor_at(&narrow, 0.0, was).page, anchor.page);
    }

    #[test]
    fn an_anchor_survives_a_document_that_lost_pages() {
        let anchor = Anchor {
            page: 9,
            u: 0.5,
            v: 0.25,
        };
        assert_eq!(anchor.clamped(4).page, 3);
        assert_eq!(anchor.clamped(4).v, 0.25);
    }

    /// A page centred half a pixel off the grid, at 2x, and millions of pixels down.
    #[test]
    fn a_page_corner_lands_on_a_whole_device_pixel() {
        assert_eq!(on_grid(219.5, 0.0, 1), 220.0);
        assert_eq!(on_grid(143.45, 0.0, 2), 143.5);
        assert_eq!(on_grid(2e6 + 0.25, 1_999_500.0, 2), 500.5);
    }

    /// Wide slides fitted into a tall view and presented: each alone in a slot the view's height,
    /// centred across and down, the view at a slot's top showing its page and nothing beside it,
    /// and every way to a page landing on its slot.
    #[test]
    fn a_presented_page_is_alone_and_centred() {
        let sizes = vec![(842.0, 260.0); 3];
        let (vw, vh) = (900.0, 700.0);
        let scale = fit_scale(&sizes, PdfZoom::FitPage, vw, vh);
        let out = slotted(layout(&sizes, scale, vw), vh);
        assert_eq!(out.height, 3.0 * vh);
        for (n, page) in out.pages.iter().enumerate() {
            let top = n as f32 * vh;
            assert!(((page.y - top) - (top + vh - (page.y + page.h))).abs() < 1e-3);
            assert!((page.x - (vw - page.x - page.w)).abs() < 1e-3);
        }
        // Scrolled to the second slot, the pages either side lie wholly outside the view.
        let (above, below) = (out.pages[0], out.pages[2]);
        assert!(above.y + above.h <= vh && below.y >= 2.0 * vh);
        assert_eq!(page_at(&out, f64::from(vh) + 1.0), 1);
        assert_eq!(page_at(&out, f64::from(3.0 * vh) + 50.0), 2);
        let anchor = anchor_at(&out, 0.0, f64::from(vh));
        assert_eq!((anchor.page, anchor.v), (1, 0.0));
        assert_eq!(offset_of(&out, anchor).map(|(_, y)| y), Some(f64::from(vh)));
    }
}

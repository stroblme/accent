//! PDF-side SyncTeX (`crate::synctex`): Go to Source points and temporary Show in PDF marks.

use std::rc::Rc;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use accent_core::pdf;
use adw::prelude::*;
use gtk::glib;

use super::protocol::Request;
use super::tab::PdfTab;

/// How long Show in PDF's mark stays on the line of text it went to.
const MARK: Duration = Duration::from_millis(1500);

impl PdfTab {
    /// Where Go to Source looks: the page and point the page's menu was opened on or Ctrl was
    /// clicked at, else the middle of the view, which is what the palette's Go to Source means.
    pub fn source_point(&self) -> Option<(usize, f32, f32)> {
        self.pointed.take().or_else(|| {
            let (w, h) = (self.view.width(), self.view.height());
            self.view.page_point(f64::from(w) / 2.0, f64::from(h) / 2.0)
        })
    }

    /// Where page `page` as it is shown has SyncTeX's points, asked of the render thread: the
    /// receiver hears it once the document is open, or finds its sender gone for a page it has
    /// not.
    pub fn tex_page(&self, page: usize) -> Receiver<pdf::TexPage> {
        let (done, answer) = channel();
        self.ask(Request::TexPage { page, done });
        answer
    }

    /// Mark SyncTeX's box `line` of `page`, in its points, as `show_spot` does, where the page as
    /// it is shown has it, and for a document still opening once its pages are known
    /// ([`PdfTab::show_pending_spot`]), its render thread perhaps not started yet.
    pub fn show_tex(self: &Rc<Self>, page: usize, line: pdf::Rect) {
        if self.opening() {
            return self.spot.set(Some((page, line)));
        }
        let answer = self.tex_page(page);
        let tab = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let tex = crate::work::off_thread("SyncTeX", move || answer.recv().ok()).await;
            if let (Some(tex), Some(tab)) = (tex.flatten(), tab.upgrade()) {
                let a = tex.shown((line.left, line.top));
                let b = tex.shown((line.right, line.bottom));
                tab.show_spot(page, pdf::Rect::from_corners(a, b));
            }
        });
    }

    /// Whether the window found this a LaTeX build with no SyncTeX file, which the page's menu
    /// then says rather than leaving Go to Source out.
    pub fn set_without_synctex(&self, missing: bool) {
        self.without_synctex.set(missing);
    }

    /// Bring `rect` of `page` into view and mark it as the find bar's current match is drawn,
    /// until [`MARK`] has passed. A jump, so Back returns to where the reader was; pages not laid
    /// out yet, the view never having had a size (it was behind the spinner), do it on the first
    /// frame after it has one.
    fn show_spot(self: &Rc<Self>, page: usize, rect: pdf::Rect) {
        if self.view.width() <= 1 {
            self.view.add_tick_callback(glib::clone!(
                #[weak(rename_to = tab)]
                self,
                #[upgrade_or]
                glib::ControlFlow::Break,
                move |view, _| match view.width() <= 1 {
                    true => glib::ControlFlow::Continue,
                    false => {
                        tab.show_spot(page, rect);
                        glib::ControlFlow::Break
                    }
                }
            ));
            return;
        }
        self.jumping();
        self.view.set_spot(Some((page, rect)));
        self.view.reveal(page, rect);
        glib::timeout_add_local_once(
            MARK,
            glib::clone!(
                #[weak(rename_to = tab)]
                self,
                move || {
                    // Unless a Show in PDF since has marked another line.
                    if tab.view.spot() == Some((page, rect)) {
                        tab.view.set_spot(None);
                    }
                }
            ),
        );
    }

    /// Point Go to Source at `(x, y)` on `page`, as a secondary click there does. Only drills ask.
    #[cfg(feature = "bench")]
    pub fn point_at(&self, page: usize, x: f32, y: f32) {
        self.pointed.set(Some((page, x, y)));
    }

    /// A stroke of the pen through `points` of `page`, as a drag with it draws one. Only drills
    /// ask.
    #[cfg(feature = "bench")]
    pub fn draw(&self, page: usize, points: Vec<(f32, f32)>) {
        let style = self.view.ink_style(super::Mode::Pen);
        self.ask(super::protocol::Request::Ink {
            page,
            points,
            style,
            scale: self.view.placement().0.scale,
        });
    }

    /// The line of text Show in PDF marks, while it is marked. Only drills ask.
    #[cfg(feature = "bench")]
    pub fn marked(&self) -> Option<(usize, pdf::Rect)> {
        self.view.spot()
    }

    /// What Show in PDF asked for while the document was opening, now its pages are there.
    pub fn show_pending_spot(self: &Rc<Self>) {
        if self.page_count() > 0
            && let Some((page, line)) = self.spot.take()
        {
            self.show_tex(page, line);
        }
    }
}

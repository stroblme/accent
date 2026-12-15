//! Handle render-thread replies for links, glyphs, bookmarks, search, history, saves
//! and page edits. Views keep tile textures separately.

use std::rc::Rc;

use accent_core::pdf;
use adw::prelude::*;
use gtk::glib;

use super::Anchor;
use super::protocol::{Reply, Request};
use super::selection::pages_of;
use super::tab::PdfTab;
use crate::loading;

impl PdfTab {
    /// Clear strokes, links, glyphs and selections after document changes so stale indices
    /// cannot paint the wrong content. Fetch them again as needed. Keep comments until refreshed
    /// to avoid emptying the Outline list during reload.
    pub(super) fn forget_pages(&self) {
        self.view.clear_inks();
        self.links.borrow_mut().clear();
        self.fields.borrow_mut().clear();
        self.tint_fields();
        self.unfocus_field();
        self.glyphs.borrow_mut().clear();
        self.clear_selection();
    }

    /// Everything from the render thread that is not a texture.
    pub(super) fn on_reply(self: &Rc<Self>, reply: Reply) {
        match reply {
            Reply::Links(page, links) => {
                self.links.borrow_mut().insert(page, links);
            }
            Reply::Fields(page, fields) => self.fields_landed(page, fields),
            Reply::Form(form) => {
                *self.form.borrow_mut() = form;
                self.on_form.emit(self);
            }
            Reply::Comments(page, comments) => {
                let was = self.comments.borrow_mut().insert(page, comments.clone());
                // The Outline pane lists them: refilled only when a page's comments change, not
                // for each of a long document's pages read.
                // ponytail: each such page refills the whole outline, every bookmark and comment
                // row compared again; comments on thousands of pages pay that once a page as the
                // walk reads them. One refill a frame is the upgrade if that ever shows.
                if was.unwrap_or_default() != comments {
                    self.on_outline.emit(self);
                }
            }
            Reply::Text(page, glyphs) => self.text_landed(page, glyphs),
            Reply::Destination(dest, found) => match found {
                Some((page, top)) => self.view.goto_page(page, top),
                None => {
                    if let Some(f) = self.on_nowhere.get() {
                        f(self, &dest);
                    }
                }
            },
            Reply::Outline(outline, info) => {
                *self.outline.borrow_mut() = outline;
                *self.info.borrow_mut() = info;
                self.on_outline.emit(self);
            }
            Reply::Found { query, page, hits } => self.found(query, page, hits),
            Reply::Searched(query) => {
                if query == self.query.get() {
                    self.walking.set(false);
                    self.on_matches.emit(self);
                }
            }
            Reply::Highlights(map) => self.view.set_highlights(map),
            Reply::Exported(result) => {
                if let Some(f) = self.on_export.get() {
                    f(self, result);
                }
            }
            Reply::PageChanged(page, area, drawn) => {
                self.page_heard(page);
                // Both views keep painting what they have until the new render arrives, the strip
                // the page's stand-in, which `refresh_page` marks out of date, so it asks for
                // another.
                self.view.refresh_page(page, area);
                self.thumbs.queue_draw();
                match drawn {
                    Some(ink) => self.view.add_ink(page, ink),
                    // An export writes each highlight's quote in, which is a comment from now on,
                    // on this page whether it is on screen or not: the Outline pane lists them
                    // all. An erase, a move or an Undo may take or put back another editor's
                    // stroke and its note.
                    None => self.reread(page),
                }
                self.save_soon();
            }
            Reply::Inks {
                page,
                inks,
                texts,
                pictures,
                erases,
            } => self.view.set_inks(page, inks, texts, pictures, erases),
            Reply::Clipped {
                page,
                clips,
                json,
                how,
            } => self.clipped(page, clips, json, how),
            Reply::Redrawn { page, pieces } => self.view.redrawn(page, &pieces),
            Reply::History { undo, redo } => {
                self.history.set((undo, redo));
                self.on_history.emit(self);
            }
            Reply::Saved {
                etag,
                paged,
                base_len,
            } => {
                #[cfg(feature = "bench")]
                self.saves.set(self.saves.get() + 1);
                self.saved.set(Some(etag));
                self.saved_paged.set(paged);
                self.saved_base_len.set(base_len);
                self.on_saved.emit(self);
            }
            Reply::SaveFailed(why) => {
                if let Some(f) = self.on_save_failed.get() {
                    f(self, why);
                }
            }
            Reply::Repaged { sizes, edit, step } => self.repaged(sizes, edit, step),
            Reply::Imported { name, pages } => {
                if let Some(f) = self.on_imported.get() {
                    f(self, &name, pages);
                }
            }
            Reply::Reloaded(sizes) => self.reloaded(sizes),
            Reply::Failed(message) => {
                #[cfg(feature = "bench")]
                self.opens.set(self.opens.get() + 1);
                self.fail(&message);
            }
            // What the watcher says too, for a file it watches; this is the render thread
            // finding out first, or for a file nothing watches.
            Reply::Changed => self.refresh(),
            Reply::Band { page, rect, image } => self.band_landed(page, rect, image),
            // Textures never reach here; `PdfView::deliver` keeps those.
            Reply::Tile(..) | Reply::Lowres { .. } => {}
        }
    }

    /// A page's glyphs landed: what a drag waiting on them and a link followed into the page need.
    fn text_landed(self: &Rc<Self>, page: usize, glyphs: Vec<pdf::Glyph>) {
        self.glyphs.borrow_mut().insert(page, glyphs);
        // The drag that asked for them is usually still going, so answer it now rather
        // than making the user drag again. A drag across a page break waits for the last
        // page it covers: `select` needs all of them to know where the middle ones end.
        let waiting = self
            .pending_select
            .get()
            .filter(|span| pages_of(*span).contains(&page));
        if let Some(span) = waiting {
            let have = self.glyphs.borrow();
            if pages_of(span).all(|at| have.contains_key(&at)) {
                drop(have);
                self.pending_select.set(None);
                self.select(span);
            }
        }
        // Or a link is waiting for this page, which is Follow Link into the document.
        if self.pending_show.get().is_some_and(|(at, _)| at == page) {
            self.apply_show();
        }
    }

    /// One page's matches for search `query`.
    fn found(self: &Rc<Self>, query: u64, page: usize, hits: Vec<Vec<pdf::Rect>>) {
        // A result for a query the user has already moved past.
        if query != self.query.get() {
            return;
        }
        let found: Vec<pdf::Rect> = hits
            .iter()
            .filter_map(|hit| hit.iter().copied().reduce(pdf::Rect::union))
            .collect();
        if found.is_empty() {
            return;
        }
        // Page order is the order a reader steps through them, and the thread walks from
        // the page being read to the end and round from the first — so this page's
        // matches go among the ones already found where a binary search places them,
        // without sorting the list again per reply.
        let mut matches = self.matches.borrow_mut();
        let at = matches.partition_point(|(seen, _)| *seen <= page);
        matches.splice(at..at, found.iter().map(|rect| (page, *rect)));
        drop(matches);
        let count = found.len();
        self.view.add_marks(page, found);
        match self.current.get() {
            // The first page with a hit, the walk having started on the page being read.
            None if self.jump.take() => self.show_match(at),
            // A page before the current match, the walk having wrapped round.
            Some(current) if at <= current => self.current.set(Some(current + count)),
            _ => {}
        }
        self.on_matches.emit(self);
    }

    /// The pages were put in, taken out or moved: everything kept of a page follows it.
    fn repaged(self: &Rc<Self>, sizes: Vec<(f32, f32)>, edit: pdf::PageEdit, step: u32) {
        // Its editor is over a page the edit may move.
        self.finish_field();
        let anchor = self.view.anchor();
        let map = |page| edit.map(page);
        // One cache for both views, so it moves once; each view moves what it is still
        // waiting on for a page.
        self.view.cache().borrow_mut().repage(map);
        self.view.repage(map);
        self.thumbs.repage(map);
        self.organize.repage(map);
        self.forget_pages();
        let moved = std::mem::take(&mut *self.comments.borrow_mut());
        *self.comments.borrow_mut() = moved
            .into_iter()
            .filter_map(|(page, comments)| Some((map(page)?, comments)))
            .collect();
        self.view.set_sizes(sizes.clone());
        self.thumbs.set_sizes(sizes);
        match edit {
            // Land on the new page: putting one in is asking for somewhere to draw, and
            // a jump, so the reader can come back with Back.
            pdf::PageEdit::Insert { at, .. } => self.goto_page(at),
            // The page the reader was on, wherever it went — or, deleted, the one that
            // took its place.
            _ => {
                let page = edit.map(anchor.page).unwrap_or(anchor.page);
                let anchor = Anchor { page, ..anchor }.clamped(self.page_count());
                self.view.scroll_to(anchor);
            }
        }
        // The highlights go with their pages at once. The notes holding them are
        // rewritten behind this (`connect_repaged`), and the index's answer after that
        // replaces these.
        for link in self.notes.borrow_mut().iter_mut() {
            link.page = edit.map(link.page).unwrap_or(link.page);
        }
        // Asked again under the new numbers: the bookmarks' pages, every page's comments, where
        // the notes' highlights land, the strokes a tool in hand needs, the links and comments on
        // screen, and the search's matches.
        self.ask(Request::Outline);
        self.ask(Request::Comments(0));
        self.ask(Request::Highlights(self.notes.borrow().clone()));
        if self.wants_inks() {
            self.ask_inks();
        }
        self.ask_links();
        let (searched, options) = self.searched.borrow().clone();
        if !searched.is_empty() {
            self.find(&searched, options, false);
        }
        // The page count changed, or the page the reader is on did, with no scroll.
        self.on_page.emit(self);
        // The strip's buttons are over whichever page is under the pointer now.
        self.organize.hover();
        if let Some(f) = self.on_repaged.get() {
            f(self, edit, step);
        }
        self.save_soon();
    }

    /// Ask for `page`'s links, comments and, for a tool in hand, strokes again, once this turn of
    /// the main loop is over: an Undo of a partial eraser drag across 24 strokes changes one page
    /// 72 times, each change otherwise reading the whole page again on the render thread that
    /// tiles wait behind. An eraser drag goes on with the strokes the view holds, so the pages it
    /// changes wait for it to end (`PdfView::connect_erased`), read once rather than once a report.
    /// Its links go at once, so a click meanwhile follows none that moved.
    pub(super) fn reread(self: &Rc<Self>, page: usize) {
        self.links.borrow_mut().remove(&page);
        let first = {
            let mut stale = self.stale.borrow_mut();
            stale.insert(page) && stale.len() == 1
        };
        if first && !self.view.erasing() {
            self.reread_stale();
        }
    }

    /// Ask for the pages [`PdfTab::reread`] holds, once this turn of the main loop is over.
    pub(super) fn reread_stale(self: &Rc<Self>) {
        let tab = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            let Some(tab) = tab.upgrade() else {
                return;
            };
            let pages = std::mem::take(&mut *tab.stale.borrow_mut());
            let shown = tab.view.visible_pages();
            for page in pages {
                tab.ask(Request::Links(page));
                if tab.wants_inks() && shown.contains(&page) {
                    tab.ask(Request::Inks(page));
                }
            }
        });
    }

    /// The file was read, on opening or again: its pages are these.
    fn reloaded(self: &Rc<Self>, sizes: Vec<(f32, f32)>) {
        #[cfg(feature = "bench")]
        self.opens.set(self.opens.get() + 1);
        // Whatever the far end had that we did not is in hand now, so a refusal after
        // this is a new conflict and worth saying again.
        self.clear_conflict();
        if self.failed.replace(false) {
            self.stack.set_visible_child_name("view");
        }
        // The anchor is taken now rather than when the reload was asked for: the reader
        // may have moved while the file was being re-read. Or where they were when the
        // file stopped opening, the pages having gone since.
        let anchor = self.resume.take().unwrap_or_else(|| self.view.anchor());
        let anchor = anchor.clamped(sizes.len());
        self.drop_field();
        // The same pages, as another tab's ink or a LaTeX build leaves them: what is painted
        // stays until its new render lands, so only what changed changes. Pages added, taken
        // out or of another size are drawn afresh, every one of them.
        if self.view.has_sizes(&sizes) {
            self.view.reread();
        } else {
            self.view.forget_textures();
            self.thumbs.forget_textures();
        }
        self.organize.unpick();
        self.forget_pages();
        self.comments
            .borrow_mut()
            .retain(|page, _| *page < sizes.len());
        self.view.set_sizes(sizes.clone());
        self.thumbs.set_sizes(sizes);
        match self.pending.take() {
            // The document just opened: go where the session left the reader, the pages
            // fading in, or crossfading from the spinner that was up in their place. A
            // reload, which a LaTeX build makes every few seconds, just shows them.
            Some(place) => {
                self.view.goto_page(place.page, None);
                match self.stack.visible_child_name().as_deref() {
                    Some(loading::LOADING) => self.stack.set_visible_child_name("view"),
                    _ => crate::widgets::fade_in(&self.view),
                }
            }
            None => self.view.scroll_to(anchor),
        }
        self.ask(Request::Outline);
        // ponytail: every open and every reload reads every page's annotations for the Outline
        // pane, shown or not: 552 pages in 0.3 s, off the main loop and between tiles. Asking
        // only while the pane shows the document is the upgrade if a LaTeX build's reloads ever
        // make it count.
        self.ask(Request::Comments(0));
        self.ask_links();
        // The strokes went with the old document, and a tool in hand needs this one's.
        if self.wants_inks() {
            self.ask_inks();
        }
        // A link followed into a document that was still opening waits here.
        if let Some((page, sel)) = self.pending_show.get() {
            self.show_link(page, sel);
        }
        // Or a search hit on one of its pages.
        if let Some((page, text)) = self.pending_hit.take() {
            self.show_hit(page, &text);
        }
        // Or a link from another PDF, which opened it.
        if let Some(dest) = self.pending_dest.take() {
            self.ask(Request::Destination(dest));
        }
        self.on_open.emit(self);
    }
}

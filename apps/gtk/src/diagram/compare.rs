//! A diagram's two revisions on one canvas: the new one, flipped to the old one by Show Old
//! Version or `o`, each marked with its own changes, what was added and changed in the new one and
//! what was removed and changed in the old ([`accent_drawio::diff`]). The comparison tab's drawing
//! (`DiffTab`), read-only.
//!
//! Flipping keeps the zoom and the place, as draw.io's Compare keeps its `scaleAndTranslate`
//! (Dialogs.js 8038), so what changed stays under the eye.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use accent_drawio::diff::{self, Diff, Kind, PageDiff};
use accent_drawio::{File, Rect, geom};
use gtk::prelude::*;
use gtk::{gdk, glib};

use super::files::{At, Files};
use super::geometry::{Sheet, TOLERANCE, Zoom};
use super::paint::Tint;
use super::view::{DiagramView, Mark};

/// The old version, first in every pair here as in [`PageDiff`].
const OLD: usize = 0;
const NEW: usize = 1;

/// Both versions read, and what changed between them.
struct Read {
    files: [File; 2],
    diff: Diff,
    /// Each version's pages as the reader is shown them ([`File::page_names`]).
    names: [Vec<String>; 2],
}

/// The changes of a pair of pages, marked where each version draws them.
#[derive(Default)]
struct Marked {
    marks: [Vec<Mark>; 2],
    /// Each of the page's changes' mark in each version.
    of: Vec<[Option<usize>; 2]>,
    /// The changes marked, in reading order, by their index among the page's.
    order: Vec<usize>,
    /// Changes on a layer or under a cell that is hidden, counted but not marked.
    hidden: usize,
}

pub struct Compare {
    root: gtk::Box,
    /// The title row, which the tab ends with its own toggles.
    header: gtk::Box,
    title: gtk::Label,
    view: DiagramView,
    scroller: gtk::ScrolledWindow,
    /// The canvas, or `missing` for a page the version shown does not have.
    stack: gtk::Stack,
    missing: gtk::Label,
    pages: gtk::DropDown,
    labels: gtk::StringList,
    /// How many shapes and arrows on the page were added, removed and changed.
    counts: [gtk::Label; 3],
    /// What else changed about the page, under the title row.
    note: gtk::Label,
    /// Show Old Version: down while the old version is shown.
    flip: gtk::ToggleButton,
    /// Each version's title, the old one's first.
    titles: [String; 2],
    read: RefCell<Option<Arc<Read>>>,
    /// The pair of pages shown, an index into the diff's pages.
    pair: Cell<usize>,
    sheets: RefCell<[Option<Rc<Sheet>>; 2]>,
    marked: RefCell<Marked>,
    /// Where Next or Previous Change is in the reading order.
    current: Cell<Option<usize>>,
    /// Show Changes let go: the new version alone, unmarked.
    alone: Cell<bool>,
    /// Counted up by each read, so the answer for texts read again since is dropped.
    reads: Cell<u64>,
    /// Counted up by each page drawn and each read that lands, so a page outrun by another, or
    /// drawn from texts read again since, is dropped.
    draws: Cell<u64>,
    /// Set while the comparison moves the page list itself, which is no reader's pick.
    quiet: Cell<bool>,
    /// Where the pictures the diagram names by a path are read today, `None` where it has no
    /// folder.
    files: RefCell<Option<Files>>,
    /// Each version's revision, which its pictures are read at, the old one first; `None` for
    /// today's files, a working tree's.
    revisions: RefCell<[Option<At>; 2]>,
}

impl Compare {
    /// An empty comparison of the versions titled `old` and `new`, drawn once
    /// [`Compare::set_texts`] has read them.
    pub fn new(old: &str, new: &str) -> Rc<Compare> {
        let view = DiagramView::new();
        view.set_read_only(true);
        view.set_has_tooltip(true);
        let scroller = gtk::ScrolledWindow::builder()
            .hexpand(true)
            .vexpand(true)
            .child(&view)
            .build();
        crate::widgets::smooth_wheel(&scroller);
        let missing = gtk::Label::builder().wrap(true).build();
        missing.add_css_class("dimmed");
        let stack = gtk::Stack::new();
        stack.add_child(&scroller);
        stack.add_child(&missing);
        let header = crate::diff::header(new, None);
        let title = header.first_child().and_downcast::<gtk::Label>();
        let labels = gtk::StringList::new(&[]);
        let pages = gtk::DropDown::new(Some(labels.clone()), None::<gtk::Expression>);
        pages.set_tooltip_text(Some("Page"));
        pages.add_css_class("flat");
        let counts = ["success", "error", "warning"].map(|class| {
            let label = gtk::Label::new(None);
            label.add_css_class(class);
            label
        });
        let flip = gtk::ToggleButton::builder()
            .icon_name("document-open-recent-symbolic")
            .tooltip_text("Show Old Version (O)")
            .css_classes(["flat", "chrome-fade"])
            .focus_on_click(false)
            .build();
        header.append(&pages);
        for label in &counts {
            header.append(label);
        }
        header.append(&flip);
        let note = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .margin_start(12)
            .margin_end(12)
            .margin_bottom(4)
            .visible(false)
            .build();
        note.add_css_class("dimmed");
        note.add_css_class("caption");
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.append(&header);
        root.append(&note);
        root.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        root.append(&stack);
        let compare = Rc::new(Compare {
            root,
            header,
            title: title.unwrap_or_default(),
            view,
            scroller,
            stack,
            missing,
            pages,
            labels,
            counts,
            note,
            flip,
            titles: [old.to_string(), new.to_string()],
            read: RefCell::new(None),
            pair: Cell::new(0),
            sheets: RefCell::new([None, None]),
            marked: RefCell::new(Marked::default()),
            current: Cell::new(None),
            alone: Cell::new(false),
            reads: Cell::new(0),
            draws: Cell::new(0),
            quiet: Cell::new(false),
            files: RefCell::new(None),
            revisions: RefCell::new([None, None]),
        });
        compare.wire();
        compare
    }

    fn wire(self: &Rc<Self>) {
        let weak = Rc::downgrade(self);
        self.flip.connect_toggled(move |_| {
            if let Some(compare) = weak.upgrade() {
                compare.show_version();
            }
        });
        let weak = Rc::downgrade(self);
        self.pages.connect_selected_notify(move |pages| {
            if let Some(compare) = weak.upgrade().filter(|c| !c.quiet.get()) {
                compare.show_pair(pages.selected() as usize, None);
            }
        });
        let keys = gtk::EventControllerKey::new();
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, state| {
            let Some(compare) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let chord = gdk::ModifierType::CONTROL_MASK
                | gdk::ModifierType::ALT_MASK
                | gdk::ModifierType::META_MASK
                | gdk::ModifierType::SUPER_MASK;
            if state.intersects(chord) {
                return glib::Propagation::Proceed;
            }
            match key {
                gdk::Key::n => compare.step(true),
                gdk::Key::p => compare.step(false),
                gdk::Key::o => compare.toggle_old(),
                gdk::Key::Page_Down => compare.turn(true),
                gdk::Key::Page_Up => compare.turn(false),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        self.root.add_controller(keys);
        let weak = Rc::downgrade(self);
        self.view.connect_query_tooltip(move |view, x, y, _, tip| {
            let Some(compare) = weak.upgrade() else {
                return false;
            };
            let at = view.page_at(f64::from(x), f64::from(y));
            let reach = TOLERANCE / view.scale();
            let marked = compare.marked.borrow();
            let marks = match compare.alone.get() {
                true => &[][..],
                false => &marked.marks[compare.side()][..],
            };
            let hit = marks.iter().rev().find(|m| match &m.route {
                Some(route) => {
                    (route.windows(2)).any(|w| geom::distance_to_segment(at, w[0], w[1]) <= reach)
                }
                None => m
                    .rect
                    .contains(geom::rotate(at, m.rect.centre(), -m.rotation)),
            });
            match hit {
                Some(mark) => {
                    tip.set_text(Some(&describe(mark.kind)));
                    true
                }
                None => false,
            }
        });
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    /// The title row, which the tab puts Show Drawing and Show Changes at the end of.
    pub fn header(&self) -> &gtk::Box {
        &self.header
    }

    /// What takes the keyboard when the tab does: the canvas.
    pub fn key_target(&self) -> gtk::Widget {
        self.view.clone().upcast()
    }

    /// The buttons that fade with the chrome: the title row's, the tab's toggles among them.
    pub fn controls(&self) -> Vec<gtk::Widget> {
        let row = std::iter::successors(self.header.first_child(), |w| w.next_sibling());
        row.filter(|w| w.has_css_class("chrome-fade")).collect()
    }

    /// Read `old` and `new` on a worker and draw them, an empty one being a version without the
    /// file. `done` hears whether they could be read, or why not. Read again, the page and the
    /// version shown stay, and so do the zoom and the place.
    pub fn set_texts(
        self: &Rc<Self>,
        old: &str,
        new: &str,
        done: impl FnOnce(Result<(), String>) + 'static,
    ) {
        let asked = count(&self.reads);
        let kept = self.read.borrow().as_ref().and_then(|read| {
            let p = read.diff.pages.get(self.pair.get())?;
            Some((p.old, p.new))
        });
        let (old, new) = (old.to_string(), new.to_string());
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let got = crate::work::off_thread("diagram comparison", move || {
                let read = read(&old, &new)?;
                let pair = first_pair(&read.diff, kept);
                let drawn = draw(&read, pair);
                Ok((read, pair, drawn))
            })
            .await;
            let Some(compare) = weak.upgrade().filter(|c| c.reads.get() == asked) else {
                return;
            };
            match got {
                Some(Ok((read, pair, drawn))) => {
                    count(&compare.draws);
                    *compare.read.borrow_mut() = Some(Arc::new(read));
                    compare.fill_pages();
                    compare.pair.set(pair);
                    compare.drawn(drawn, kept.is_none());
                    done(Ok(()))
                }
                Some(Err(why)) => done(Err(why)),
                None => done(Err("its reader stopped".to_string())),
            }
        });
    }

    /// Draw pair `pair` on a worker, then go to its first change (`Some(true)`), its last
    /// (`Some(false)`) or nowhere.
    fn show_pair(self: &Rc<Self>, pair: usize, then: Option<bool>) {
        let Some(read) = self.read.borrow().clone() else {
            return;
        };
        let asked = count(&self.draws);
        self.pair.set(pair);
        self.select_quietly(pair);
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let drawn =
                crate::work::off_thread("diagram comparison", move || draw(&read, pair)).await;
            let Some(compare) = weak.upgrade().filter(|c| c.draws.get() == asked) else {
                return;
            };
            if let Some(drawn) = drawn {
                compare.drawn(drawn, true);
                let n = compare.marked.borrow().order.len();
                if let Some(forward) = then.filter(|_| n > 0) {
                    compare.go_to(if forward { 0 } else { n - 1 });
                }
            }
        });
    }

    /// A pair of pages drawn: shown in the version the flip says, or in the one version that has
    /// a page added or removed, fitted where it is `fit`.
    fn drawn(&self, (old, new, marked): (Option<Sheet>, Option<Sheet>, Marked), fit: bool) {
        let only = match (&old, &new) {
            (Some(_), None) => Some(true),
            (None, Some(_)) => Some(false),
            _ => None,
        };
        *self.sheets.borrow_mut() = [old.map(Rc::new), new.map(Rc::new)];
        *self.marked.borrow_mut() = marked;
        self.current.set(None);
        self.retell();
        match only.filter(|&old| old != self.flip.is_active()) {
            Some(old) => self.flip.set_active(old),
            None => self.show_version(),
        }
        if fit {
            self.view.set_zoom(Zoom::Fit);
        }
    }

    /// The page list from the diff just read.
    fn fill_pages(&self) {
        let Some(read) = self.read.borrow().clone() else {
            return;
        };
        let labels: Vec<String> = read
            .diff
            .pages
            .iter()
            .map(|p| page_label(&read, p))
            .collect();
        let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
        self.quiet.set(true);
        self.labels
            .splice(0, self.labels.n_items(), labels.as_slice());
        self.quiet.set(false);
        self.pages.set_visible(labels.len() > 1);
    }

    fn select_quietly(&self, pair: usize) {
        self.quiet.set(true);
        self.pages.set_selected(pair as u32);
        self.quiet.set(false);
    }

    /// The counts and the note of the pair shown.
    fn retell(&self) {
        let Some(read) = self.read.borrow().clone() else {
            return;
        };
        let Some(p) = read.diff.pages.get(self.pair.get()) else {
            return;
        };
        self.select_quietly(self.pair.get());
        let (added, removed, changed) = p.counts();
        let alone = self.alone.get();
        for (label, (n, sign, what)) in self.counts.iter().zip([
            (added, "+", "added"),
            (removed, "−", "removed"),
            (changed, "~", "changed"),
        ]) {
            label.set_label(&format!("{sign}{n}"));
            label.set_tooltip_text(Some(&format!("{n} {what}")));
            label.set_visible(n > 0 && !alone);
        }
        let mut notes: Vec<String> = Vec::new();
        if p.renamed {
            notes.push("Page renamed".into());
        }
        if p.settings {
            notes.push("Page settings changed".into());
        }
        if p.layers {
            notes.push("Layers changed".into());
        }
        let hidden = self.marked.borrow().hidden;
        if hidden > 0 {
            notes.push(match hidden {
                1 => "1 change is on a hidden layer".into(),
                n => format!("{n} changes are on hidden layers"),
            });
        }
        if read.diff.pages.iter().all(unchanged) {
            notes.push("Only the file's metadata or encoding changed".into());
        }
        self.note.set_label(&notes.join(" · "));
        self.note.set_visible(!notes.is_empty() && !alone);
    }

    /// The old version while the flip is down, else the new one.
    fn side(&self) -> usize {
        match self.flip.is_active() && !self.alone.get() {
            true => OLD,
            false => NEW,
        }
    }

    /// Show the page in the version the flip says, with that version's marks. The zoom and the
    /// place stay: a fitted page fits to its version's size, so where the two differ the zoom is
    /// held at the scale shown first.
    fn show_version(&self) {
        let side = self.side();
        self.title.set_label(&self.titles[side]);
        let sheets = self.sheets.borrow();
        let Some(sheet) = sheets[side].clone() else {
            self.missing.set_label(match side {
                OLD => "This page is not in the old version",
                _ => "This page is not in the new version",
            });
            return self.stack.set_visible_child(&self.missing);
        };
        let size = |s: &Option<Rc<Sheet>>| s.as_ref().map(|s| (s.shown().w, s.shown().h));
        if size(&sheets[OLD]) != size(&sheets[NEW])
            && !matches!(self.view.zoom(), Zoom::Scale(_))
            && self.view.sheet().is_some()
        {
            self.view.set_zoom(Zoom::Scale(self.view.scale()));
        }
        self.view.set_files(self.pictures(side));
        self.view.show(sheet);
        self.view.set_marks(match self.alone.get() {
            true => Vec::new(),
            false => self.marked.borrow().marks[side].clone(),
        });
        self.stack.set_visible_child(&self.scroller);
    }

    /// Show Old Version from the key or the palette: the toggle pressed, or let go.
    pub fn toggle_old(&self) {
        if self.flip.is_sensitive() {
            self.flip.set_active(!self.flip.is_active());
        }
    }

    /// Next or Previous Change: the next change in reading order, on to the next page with any
    /// and round at the end, flipping to the version that holds it where the one shown does not.
    pub fn step(self: &Rc<Self>, forward: bool) {
        let Some(read) = self.read.borrow().clone().filter(|_| !self.alone.get()) else {
            return;
        };
        let n = self.marked.borrow().order.len();
        let next = match (self.current.get(), forward) {
            (Some(i), true) => (i + 1 < n).then_some(i + 1),
            (Some(i), false) => i.checked_sub(1),
            (None, true) => (n > 0).then_some(0),
            (None, false) => n.checked_sub(1),
        };
        if let Some(i) = next {
            return self.go_to(i);
        }
        let (count, at) = (read.diff.pages.len(), self.pair.get());
        let pair = (1..=count)
            .map(|k| match forward {
                true => (at + k) % count,
                false => (at + count - k) % count,
            })
            .find(|&p| !read.diff.pages[p].cells.is_empty());
        match pair {
            Some(pair) if pair == at && n > 0 => self.go_to(if forward { 0 } else { n - 1 }),
            Some(pair) => self.show_pair(pair, Some(forward)),
            None => {}
        }
    }

    /// Page Up or Page Down: the pair of pages before or after the one shown.
    fn turn(self: &Rc<Self>, forward: bool) {
        let count = self.labels.n_items() as usize;
        let at = self.pair.get();
        let to = match forward {
            true => (at + 1 < count).then_some(at + 1),
            false => at.checked_sub(1),
        };
        if let Some(to) = to {
            self.show_pair(to, None);
        }
    }

    /// Make the `i`th change in reading order the current one, in the version that marks it, in
    /// the middle of the view.
    fn go_to(&self, i: usize) {
        let spot = {
            let mut marked = self.marked.borrow_mut();
            let Marked {
                marks, of, order, ..
            } = &mut *marked;
            let spot = of[order[i]];
            for side in [OLD, NEW] {
                for mark in marks[side].iter_mut() {
                    mark.current = false;
                }
                if let Some(m) = spot[side] {
                    marks[side][m].current = true;
                }
            }
            spot
        };
        self.current.set(Some(i));
        match spot[self.side()] {
            Some(_) => self.show_version(),
            None => self.flip.set_active(!self.flip.is_active()),
        }
        let marked = self.marked.borrow();
        let side = self.side();
        if let Some(mark) = spot[side].map(|m| &marked.marks[side][m]) {
            self.view
                .centre(&geom::bounding_box(&mark.rect, mark.rotation));
        }
    }

    /// Show Changes let go, or pressed again: the new version alone and unmarked, as the commit
    /// left it, or the comparison as it was.
    pub fn set_alone(&self, on: bool) {
        self.alone.set(on);
        self.flip.set_sensitive(!on);
        self.retell();
        self.show_version();
    }

    /// The canvas in the theme's colours, as a diagram's tab paints it (`DiagramTab::restyle`).
    pub fn restyle(&self) {
        let page = crate::theme::onto(crate::theme::recolour().diagrams, false);
        self.view.set_tint(Tint::onto(page));
    }

    /// Draw the pictures linked from the web as downloaded, and read those named by a path
    /// through `files`, at each version's revision once [`Compare::set_revisions`] has said it.
    pub fn set_pictures(&self, web: bool, files: Option<Files>) {
        self.view.set_web(web);
        self.files.replace(files);
        self.view.set_files(self.pictures(self.side()));
    }

    /// Read each version's pictures at its revision, the old one first, or from today's files
    /// where it has none.
    pub fn set_revisions(&self, revisions: [Option<At>; 2]) {
        self.revisions.replace(revisions);
        self.view.set_files(self.pictures(self.side()));
    }

    /// Draw again the pictures read from today's files that the file `rel` may be now that it
    /// changed, came (`added`) or went (`Files::naming`), each found again on a worker first, as a
    /// diagram's tab does (`DiagramTab::pictures_changed`). A revision's stay as they are.
    pub fn pictures_changed(self: &Rc<Self>, rel: &str, added: bool) {
        let files = self.files.borrow().clone();
        let today = self.revisions.borrow().iter().any(Option::is_none);
        let (Some(files), Some(read), true) = (files, self.read.borrow().clone(), today) else {
            return;
        };
        let srcs = files.naming(rel, added);
        if srcs.is_empty() {
            return;
        }
        files.forget(&srcs);
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            files.fetch(&read.files[NEW]).await;
            if let Some(compare) = weak.upgrade() {
                compare.view.reread(&files, &srcs);
            }
        });
    }

    /// Draw again the pictures of the versions read from the index, which may have been staged
    /// anew since: the Git pane read the comparison again.
    pub fn index_changed(&self) {
        let Some(read) = self.read.borrow().clone() else {
            return;
        };
        for side in [OLD, NEW] {
            let index = self.revisions.borrow()[side]
                .as_ref()
                .is_some_and(|at| at.rev.is_empty());
            if let Some(files) = self.pictures(side).filter(|_| index) {
                self.view
                    .reread(&files, &super::files::named(&read.files[side]));
            }
        }
    }

    /// Where the version `side`'s pictures are read.
    fn pictures(&self, side: usize) -> Option<Files> {
        let files = self.files.borrow().clone()?;
        match &self.revisions.borrow()[side] {
            Some(at) => Some(files.at(at)),
            None => Some(files),
        }
    }

    pub fn zoom_step(&self, out: bool) {
        self.view.zoom_step(out, None);
    }

    pub fn fit(&self) {
        self.view.set_zoom(Zoom::Fit);
    }

    pub fn zoom_label(&self) -> String {
        self.view.zoom_label()
    }

    /// Tell `f` each time the canvas's zoom changes, for the status bar's readout.
    pub fn connect_zoom(&self, f: impl Fn() + 'static) {
        self.view.connect_zoom(f);
    }

    /// What the comparison shows, for a drill: the page list, the pair shown and its counts, the
    /// version, how many marks it has, the current change's cell and the page point in the middle
    /// of the view; `None` until both versions are read and drawn.
    #[cfg(feature = "bench")]
    pub fn facts(&self) -> Option<Facts> {
        let read = self.read.borrow().clone()?;
        let p = read.diff.pages.get(self.pair.get())?;
        let marked = self.marked.borrow();
        let current = self
            .current
            .get()
            .map(|i| p.cells[marked.order[i]].id.clone());
        let (w, h) = (f64::from(self.view.width()), f64::from(self.view.height()));
        Some(Facts {
            pages: (0..self.labels.n_items())
                .filter_map(|i| self.labels.string(i).map(String::from))
                .collect(),
            pair: self.pair.get(),
            counts: p.counts(),
            old: self.side() == OLD,
            marks: match self.alone.get() {
                true => 0,
                false => marked.marks[self.side()].len(),
            },
            current,
            note: self
                .note
                .is_visible()
                .then(|| self.note.label().to_string()),
            middle: self.view.page_at(w / 2.0, h / 2.0),
            scale: self.view.scale(),
            flip: self.flip.is_sensitive(),
        })
    }
}

/// What [`Compare::facts`] reads off the comparison.
#[cfg(feature = "bench")]
#[derive(Debug)]
pub struct Facts {
    pub pages: Vec<String>,
    pub pair: usize,
    pub counts: (usize, usize, usize),
    pub old: bool,
    pub marks: usize,
    pub current: Option<String>,
    pub note: Option<String>,
    pub middle: accent_drawio::Point,
    pub scale: f64,
    pub flip: bool,
}

/// `asked` counted up, and its count now.
fn count(asked: &Cell<u64>) -> u64 {
    asked.set(asked.get() + 1);
    asked.get()
}

/// Both versions parsed, held to the reader's budget, and what changed between them. An empty
/// text is a version without the file.
fn read(old: &str, new: &str) -> Result<Read, String> {
    let parse = |text: &str, which: &str| match text.trim().is_empty() {
        true => Ok(File::default()),
        false => File::from_bytes(text.as_bytes()).map_err(|e| match e {
            accent_drawio::Error::TooLarge(why) => {
                format!("the {which} version is past the reader's limit, as {why}")
            }
            e => format!("the {which} version cannot be read: {e}"),
        }),
    };
    let files = [parse(old, "old")?, parse(new, "new")?];
    let diff = diff::diff(&files[OLD], &files[NEW]);
    let names = [files[OLD].page_names(), files[NEW].page_names()];
    Ok(Read { files, diff, names })
}

/// The pair of pages to show: the one holding the pages `kept` showed before, else the first with
/// changes, else the first.
fn first_pair(diff: &Diff, kept: Option<(Option<usize>, Option<usize>)>) -> usize {
    let pages = &diff.pages;
    let kept = kept.and_then(|(old, new)| {
        let same = |p: &PageDiff| match new {
            Some(_) => p.new == new,
            None => p.old == old,
        };
        pages.iter().position(same)
    });
    kept.or_else(|| pages.iter().position(|p| !unchanged(p)))
        .unwrap_or(0)
}

/// A pair of pages the same in both versions.
fn unchanged(p: &PageDiff) -> bool {
    p.old.is_some()
        && p.new.is_some()
        && p.cells.is_empty()
        && !(p.renamed || p.settings || p.layers)
}

/// Both versions of pair `pair` drawn, and its changes marked where each draws them.
fn draw(read: &Read, pair: usize) -> (Option<Sheet>, Option<Sheet>, Marked) {
    let mut marked = Marked::default();
    let Some(p) = read.diff.pages.get(pair) else {
        return (None, None, marked);
    };
    let sheet = |side: usize, index: Option<usize>| {
        let pages = &read.files[side].pages;
        let i = index?;
        Some(Sheet::of(&pages[i], &super::shown(i, pages.len())))
    };
    let mut sheets = [sheet(OLD, p.old), sheet(NEW, p.new)];
    // Both laid out over what either covers, so that a flip leaves every point where it was.
    if let [Some(a), Some(b)] = &mut sheets {
        let both = a.extent.union(&b.extent);
        (a.extent, b.extent) = (both, both);
    }
    // Where each change is read: its mark in the new version, else in the old.
    let mut at: Vec<(f64, f64)> = Vec::new();
    for change in &p.cells {
        let sides = match change.kind {
            Kind::Added => [false, true],
            Kind::Removed => [true, false],
            Kind::Changed(_) => [true, true],
        };
        let on = |side: usize| {
            let sheet = sheets[side].as_ref().filter(|_| sides[side])?;
            match sheet.page.is_shown(&change.id) {
                true => mark(sheet, &change.id, change.kind),
                false => None,
            }
        };
        let found = [on(OLD), on(NEW)];
        let first = found[NEW].as_ref().or(found[OLD].as_ref());
        at.push(first.map_or((0.0, 0.0), |m| (m.rect.y, m.rect.x)));
        match first {
            Some(_) => marked.order.push(marked.of.len()),
            None => marked.hidden += 1,
        }
        let mut of = [None, None];
        for (side, mark) in found.into_iter().enumerate() {
            if let Some(mark) = mark {
                marked.marks[side].push(mark);
                of[side] = Some(marked.marks[side].len() - 1);
            }
        }
        marked.of.push(of);
    }
    marked.order.sort_by(|&a, &b| reading(at[a], at[b]));
    let [old, new] = sheets;
    (old, new, marked)
}

/// Reading order: top to bottom, and left to right along a row.
fn reading(a: (f64, f64), b: (f64, f64)) -> std::cmp::Ordering {
    a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1))
}

/// Cell `id`'s mark on `sheet`: an arrow traced along its route, a shape framed just outside its
/// ink and turned as it is, as its selection frame is.
fn mark(sheet: &Sheet, id: &str, kind: Kind) -> Option<Mark> {
    let mark = |rect, rotation, route| Mark {
        rect,
        rotation,
        route,
        kind,
        current: false,
    };
    if let Some(route) = sheet.scene.route(id) {
        let dots = route.iter().map(|p| Rect::new(p.x, p.y, 0.0, 0.0));
        return Some(mark(
            dots.reduce(|a, b| a.union(&b))?,
            0.0,
            Some(route.to_vec()),
        ));
    }
    let rect = sheet.rect(id).or_else(|| sheet.frame_of(id))?;
    Some(mark(rect.grow(sheet.padding(id)), sheet.rotation(id), None))
}

/// A pair of pages in the page list: its name, or both where it was renamed, said to be added or
/// removed where it is in one version only, and its counts.
fn page_label(read: &Read, p: &PageDiff) -> String {
    let name = |side: usize, i: usize| read.names[side][i].as_str();
    let mut label = match (p.old, p.new) {
        (Some(o), Some(n)) if p.renamed => format!("{} → {}", name(OLD, o), name(NEW, n)),
        (_, Some(n)) if p.old.is_none() => format!("{} (added)", name(NEW, n)),
        (_, Some(n)) => name(NEW, n).to_string(),
        (Some(o), None) => format!("{} (removed)", name(OLD, o)),
        (None, None) => String::new(),
    };
    let (added, removed, changed) = p.counts();
    for (n, sign) in [(added, "+"), (removed, "−"), (changed, "~")] {
        if n > 0 && p.old.is_some() && p.new.is_some() {
            label.push_str(&format!(" {sign}{n}"));
        }
    }
    label
}

/// What a mark's tooltip says changed.
fn describe(kind: Kind) -> String {
    let a = match kind {
        Kind::Added => return "Added".to_string(),
        Kind::Removed => return "Removed".to_string(),
        Kind::Changed(a) => a,
    };
    let what = [
        (a.geometry, "moved or resized"),
        (a.style, "restyled"),
        (a.label, "relabelled"),
        (a.data, "data edited"),
        (a.parent, "regrouped"),
        (a.ends, "reconnected"),
        (a.order, "restacked"),
        (a.other, "edited otherwise"),
    ];
    let what: Vec<&str> = what.iter().filter(|(on, _)| *on).map(|(_, w)| *w).collect();
    format!("Changed: {}", what.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use accent_drawio::diff::Aspects;

    fn file(pages: &[(&str, &str)]) -> String {
        let pages: String = pages
            .iter()
            .map(|(id, cells)| {
                format!(
                    r#"<diagram id="{id}" name="{id}"><mxGraphModel><root><mxCell id="0"/>
                    <mxCell id="1" parent="0"/>{cells}</root></mxGraphModel></diagram>"#
                )
            })
            .collect();
        format!("<mxfile>{pages}</mxfile>")
    }

    fn shape(id: &str, x: u32, y: u32) -> String {
        format!(
            r#"<mxCell id="{id}" parent="1" vertex="1">
            <mxGeometry x="{x}" y="{y}" width="40" height="30" as="geometry"/></mxCell>"#
        )
    }

    #[test]
    fn pages_are_listed_with_what_happened_to_them() {
        let old = file(&[("a", &shape("x", 0, 0)), ("b", ""), ("c", "")]);
        let new = file(&[("a", &shape("y", 50, 0)), ("b", ""), ("d", ""), ("e", "")]);
        let mut read = read(&old, &new).unwrap();
        read.names[NEW][0] = "A2".into();
        read.diff.pages[0].renamed = true;
        let labels: Vec<String> = (read.diff.pages.iter())
            .map(|p| page_label(&read, p))
            .collect();
        let listed = ["a → A2 +1 −1", "b", "d (added)", "e (added)", "c (removed)"];
        assert_eq!(labels, listed);
        assert_eq!(first_pair(&read.diff, None), 0);
        assert_eq!(first_pair(&read.diff, Some((Some(1), Some(1)))), 1);
        assert_eq!(first_pair(&read.diff, Some((Some(2), None))), 4);
    }

    #[test]
    fn changes_are_stepped_through_top_to_bottom_and_left_to_right() {
        let old = file(&[("p", &[shape("a", 300, 0), shape("gone", 0, 200)].concat())]);
        let new = file(&[("p", &[shape("a", 300, 10), shape("b", 0, 10)].concat())]);
        let read = read(&old, &new).unwrap();
        let (old, new, marked) = draw(&read, 0);
        assert!(old.is_some() && new.is_some());
        // `a` moved (both versions), `b` added (the new one only) and `gone` removed (the old one
        // only), read `b`, `a`, `gone`.
        assert_eq!(
            marked.of,
            [[Some(0), Some(0)], [None, Some(1)], [Some(1), None]]
        );
        assert_eq!(marked.order, [1, 0, 2]);
        assert_eq!(marked.hidden, 0);
    }

    #[test]
    fn a_change_is_told_by_what_changed() {
        let a = Aspects {
            geometry: true,
            label: true,
            ..Aspects::default()
        };
        assert_eq!(
            describe(Kind::Changed(a)),
            "Changed: moved or resized, relabelled"
        );
        assert_eq!(describe(Kind::Removed), "Removed");
    }
}

//! Diagram tabs: model, displayed page, selection and window hooks.
//!
//! `accent-drawio` owns the format; the canvas emits [`Edit`]s. [`DiagramTab::edit`]
//! applies each change with undo, dirty tracking and autosave. `label` handles label
//! editing, `props` the Properties pane, `input` menus, keys and scrolling, and `strip` the page
//! thumbnails the Outline pane shows.

mod colours;
pub(crate) mod compare;
pub mod embed;
pub mod export;
mod face;
pub(crate) mod files;
mod find;
pub(crate) mod geometry;
mod input;
pub mod label;
mod layers;
mod link;
pub(crate) mod paint;
mod props;
pub(crate) mod render;
mod sharp;
mod strip;
mod style;
mod tools;
mod view;
mod web;
mod window;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use accent_core::config::{DiagramConfig, DiagramPlace};
use accent_core::fs::{Digest, Etag};
use accent_core::page_edit::PageEdit;
use accent_drawio::{CellId, Editor, File, Page, Point};
use adw::prelude::*;
use gtk::{gio, glib};

use crate::editor::{SaveState, Saves};
use crate::widgets::{Debounce, Hook};
use geometry::{Sheet, Zoom};
pub(crate) use style::LANGUAGE as STYLE_LANGUAGE;
pub use tools::Tool;
use tools::{Pick, Picks};
use view::{DiagramView, Edit};

type TabHook = Hook<dyn Fn(&Rc<DiagramTab>)>;
type TextHook = Hook<dyn Fn(&str)>;
/// The page list changed: where each page that was there is now.
type RepageHook = Hook<dyn Fn(&Rc<DiagramTab>, &dyn Fn(usize) -> usize)>;

pub struct DiagramTab {
    key: RefCell<String>,
    path: RefCell<PathBuf>,
    pub page: adw::TabPage,
    /// "This diagram changed outside Accent", while the tab holds edits the file does not.
    banner: adw::Banner,
    /// "This diagram contains web images", while it does and the reader has not said Load.
    web_banner: adw::Banner,
    /// Permission to download web images, granted here or restored from the window's
    /// `web_images` session state.
    web: Cell<bool>,
    /// Where the pictures the diagram names by a path are read, once the window says.
    files: RefCell<Option<files::Files>>,
    /// The canvas's overlay: the ring and the label editor float over the page in it.
    overlay: gtk::Overlay,
    view: DiagramView,
    ring: Rc<tools::DiagramRing>,
    /// Properties content shown while this diagram is the active tab.
    props: Rc<props::Props>,
    /// The page thumbnails, and the buttons and the drag that edit the pages on them: what the
    /// Outline pane shows under the page names. Built once, so it keeps its scroll.
    strip: strip::PageStrip,
    organize: Rc<crate::organize::Organize>,
    /// The label being edited, while one is.
    label: RefCell<Option<Rc<label::LabelEditor>>>,
    spellcheck: Cell<bool>,
    /// The editor font preference, which the label editor writes in.
    font: RefCell<Option<String>>,
    /// Whether the tool ring is visible. Starts visible because a diagram opens for
    /// drawing, unlike a PDF.
    ring_shown: Cell<bool>,
    /// Where the diagram was left while presentation shows it, `None` otherwise.
    presenting: Cell<Option<DiagramPlace>>,
    /// Tab-local colour inversion relative to theme and Preferences; not persisted.
    inverted: Cell<bool>,
    editor: RefCell<Editor>,
    page_index: Cell<usize>,
    selection: RefCell<Vec<CellId>>,
    /// The find bar's query over the labels, and its hits.
    finding: RefCell<find::Find>,
    /// What was selected on each page the reader left, by its page id, selected again when they
    /// come back. It lasts as long as the tab and is never written; a page without an id keeps
    /// nothing.
    kept: RefCell<HashMap<String, Vec<CellId>>>,
    tool: Cell<Tool>,
    /// How the tools draw: the config's `[diagram]`, which the ring's outer orbit changes.
    options: Cell<DiagramConfig>,
    /// The ring's colour swatches, and the colour picked on them, for as long as the tab is open.
    swatches: RefCell<colours::Swatches>,
    /// Last clipboard text and repeat-paste count, used to offset each repeat by a
    /// grid step (`Graph.lastPasteXml`, `pasteCounter`).
    pasted: RefCell<(Option<String>, u32)>,
    /// What a note's tab keeps about its file, so the save path is the same one (`save.rs`).
    pub save: SaveState,
    /// The write an edit schedules, which a burst of edits shares.
    autosave: Debounce,
    /// Monitor for files outside the vault, which the vault watcher cannot cover.
    /// `None` for files already watched by the worker.
    monitor: RefCell<Option<gio::FileMonitor>>,
    /// The folders of the pictures such a file names by a path (`watch_pictures`).
    pictures_watch: RefCell<Option<files::Watch>>,
    on_zoom: TabHook,
    on_page: TabHook,
    /// Emitted before explicit page jumps so the pane records the previous position for Back.
    on_jump: TabHook,
    on_pages: TabHook,
    on_repaged: RepageHook,
    on_selection: TabHook,
    on_history: TabHook,
    on_autosave: TabHook,
    on_image: TabHook,
    on_banner: TabHook,
    on_options: TabHook,
    /// The web banner's Load.
    on_web: TabHook,
    /// Something to tell the reader in a toast: what was copied, or that there was nothing to
    /// paste.
    on_toast: TextHook,
    /// The find bar's hits changed, or the one shown.
    on_matches: TabHook,
    /// A link to an address was followed: the window follows it, to a file or the web.
    on_uri: TextHook,
    /// The style editors open on this diagram's cells (`style`).
    styles: RefCell<Vec<style::Link>>,
    /// Edit Style on the Properties pane: the window opens the style editor.
    on_style: TabHook,
}

/// The tab `held` up for `key`, showing `file` as it was read, at its etag and digest, where the
/// session last left it.
pub fn open(
    key: &str,
    path: &Path,
    title: &str,
    tooltip: &str,
    held: &crate::loading::Held,
    (file, etag, digest): (File, Etag, Digest),
    place: DiagramPlace,
) -> Rc<DiagramTab> {
    let view = DiagramView::new();
    let scroller = gtk::ScrolledWindow::builder()
        .hexpand(true)
        .vexpand(true)
        .child(&view)
        .build();
    crate::widgets::smooth_wheel(&scroller);
    let overlay = gtk::Overlay::builder().child(&scroller).build();
    let ring = tools::DiagramRing::new();
    // Select is in hand from the start, and its button says so.
    ring.set_tool(Tool::Select);
    ring.attach(&overlay);
    let banner = adw::Banner::builder()
        .title("This diagram changed outside Accent")
        .button_label("Resolve…")
        .build();
    let web_banner = adw::Banner::builder()
        .title("This diagram contains web images")
        .button_label("Load")
        .build();
    let host = gtk::Box::new(gtk::Orientation::Vertical, 0);
    host.append(&banner);
    host.append(&web_banner);
    host.append(&overlay);

    let page = held.fill(&host);
    page.set_title(title);
    page.set_tooltip(tooltip);
    crate::doc::set_file_icon(&page, key);

    let (strip, thumbs) = strip::PageStrip::new(view.pictures());
    let organize =
        crate::organize::Organize::new(&thumbs, &strip, crate::doc::Kind::Diagram, &view);
    let pages = file.pages.len();
    let tab = Rc::new(DiagramTab {
        key: RefCell::new(key.to_string()),
        path: RefCell::new(path.to_path_buf()),
        page,
        banner,
        web_banner,
        web: Cell::new(false),
        files: RefCell::default(),
        overlay,
        view,
        ring,
        props: props::Props::new(),
        strip,
        organize,
        label: RefCell::new(None),
        spellcheck: Cell::new(false),
        font: RefCell::new(None),
        ring_shown: Cell::new(true),
        presenting: Cell::new(None),
        inverted: Cell::new(false),
        editor: RefCell::new(Editor::new(file)),
        page_index: Cell::new(place.page.min(pages.saturating_sub(1))),
        selection: RefCell::new(Vec::new()),
        finding: RefCell::default(),
        kept: RefCell::default(),
        tool: Cell::new(Tool::Select),
        options: Cell::new(DiagramConfig::default()),
        swatches: RefCell::default(),
        pasted: RefCell::new((None, 0)),
        save: SaveState::at(etag, digest),
        autosave: Debounce::new(crate::editor::AUTOSAVE),
        monitor: RefCell::new(None),
        pictures_watch: RefCell::new(None),
        on_zoom: Hook::default(),
        on_page: Hook::default(),
        on_jump: Hook::default(),
        on_pages: Hook::default(),
        on_repaged: Hook::default(),
        on_selection: Hook::default(),
        on_history: Hook::default(),
        on_autosave: Hook::default(),
        on_image: Hook::default(),
        on_banner: Hook::default(),
        on_options: Hook::default(),
        on_web: Hook::default(),
        on_toast: Hook::default(),
        on_matches: Hook::default(),
        on_uri: Hook::default(),
        styles: RefCell::default(),
        on_style: Hook::default(),
    });
    tab.strip.set_pages(tab.editor.borrow().file());
    tab.organize.connect_goto(glib::clone!(
        #[weak]
        tab,
        move |page| tab.goto_page(page)
    ));
    tab.organize.connect_edit(glib::clone!(
        #[weak]
        tab,
        move |edits| tab.edit_pages(&edits)
    ));
    tab.organize.connect_copy(glib::clone!(
        #[weak]
        tab,
        move |pages| tab.copy_pages(&pages)
    ));
    tab.organize.connect_paste(glib::clone!(
        #[weak]
        tab,
        move |at, copied| {
            if let crate::organize::Copied::Diagram(pages) = copied {
                tab.paste_pages(at, pages);
            }
        }
    ));
    let zoom = place.zoom.map_or(Zoom::Fit, Zoom::Scale);
    tab.view.restore(zoom, (place.x, place.y));
    tab.restyle();
    tab.refresh();
    tab.fill_props();
    tab.view.connect_edit(glib::clone!(
        #[weak]
        tab,
        move |edit| tab.apply(edit)
    ));
    tab.view.connect_drag_preview(glib::clone!(
        #[weak]
        tab,
        move |edit| tab.drag_preview(edit)
    ));
    tab.view.connect_new_cell(glib::clone!(
        #[weak]
        tab,
        #[upgrade_or]
        None,
        move |edit| tab.new_cell(edit)
    ));
    tab.view.connect_zoom(glib::clone!(
        #[weak]
        tab,
        move || {
            tab.place_label();
            tab.on_zoom.emit(&tab)
        }
    ));
    // The label editor sits at a place on screen: the page moving under it takes it along, and
    // the overlay clips it where the label leaves the canvas, so neither a scroll nor a zoom
    // finishes the edit or leaves the editor over another cell.
    for adjustment in [scroller.hadjustment(), scroller.vadjustment()] {
        adjustment.connect_value_changed(glib::clone!(
            #[weak]
            tab,
            move |_| tab.place_label()
        ));
    }
    tab.props.connect_change(glib::clone!(
        #[weak]
        tab,
        move |change| tab.apply_property(change)
    ));
    tab.ring.connect_pick(glib::clone!(
        #[weak]
        tab,
        move |pick| tab.ring_pick(pick)
    ));
    tab.ring.connect_colour(glib::clone!(
        #[weak]
        tab,
        move |colour| tab.ring_colour(colour)
    ));
    tab.ring.connect_width(glib::clone!(
        #[weak]
        tab,
        move |width| tab.ring_width(width)
    ));
    tab.banner.connect_button_clicked(glib::clone!(
        #[weak]
        tab,
        move |_| tab.on_banner.emit(&tab)
    ));
    tab.web_banner.connect_button_clicked(glib::clone!(
        #[weak]
        tab,
        move |_| tab.on_web.emit(&tab)
    ));
    tab.wire_keys();
    tab.wire_wheel();
    tab.wire_menu();
    tab.wire_link_preview();
    tab
}

impl DiagramTab {
    pub fn key(&self) -> String {
        self.key.borrow().clone()
    }

    pub fn path(&self) -> PathBuf {
        self.path.borrow().clone()
    }

    /// The widget the keys go to, and what a window hands the keyboard to when this tab moves.
    pub fn key_target(&self) -> gtk::Widget {
        self.view.clone().upcast()
    }

    pub fn place(&self) -> DiagramPlace {
        let (x, y) = self.view.scroll();
        DiagramPlace {
            page: self.page_index.get(),
            zoom: match self.view.zoom() {
                Zoom::Fit => None,
                _ => Some(self.view.scale()),
            },
            x,
            y,
        }
    }

    /// A rename landed: follow the file.
    pub fn retarget(&self, root: &Path, key: &str) {
        *self.key.borrow_mut() = key.to_string();
        let files = self.files.borrow().as_ref().map(|f| f.moved(key));
        self.set_files(files);
        *self.path.borrow_mut() = root.join(key);
        self.set_title();
        self.page
            .set_tooltip(&crate::fileops::display_path(root, key));
    }

    fn set_title(&self) {
        let name = crate::doc::file_name(&self.key()).to_string();
        // The dot a dirty note's tab wears (editor/mod.rs), so one symbol means one thing.
        match self.save.modified.get() {
            true => self.page.set_title(&format!("• {name}")),
            false => self.page.set_title(&name),
        }
    }

    pub fn page_count(&self) -> usize {
        self.editor.borrow().file().pages.len()
    }

    pub fn page_index(&self) -> usize {
        self.page_index.get()
    }

    pub fn page_names(&self) -> Vec<String> {
        self.editor.borrow().file().page_names()
    }

    /// Show page `i`, as a jump the pane's history records.
    pub fn goto_page(self: &Rc<Self>, i: usize) {
        if i >= self.page_count() || i == self.page_index.get() {
            return;
        }
        self.on_jump.emit(self);
        self.show_page(i);
    }

    /// Show cell `id` of page `page`: the page as a jump, the cell selected and scrolled into
    /// view. Where a search hit on a label lands.
    pub fn reveal_cell(self: &Rc<Self>, page: usize, id: &str) {
        self.goto_page(page);
        self.select(vec![id.to_string()]);
        if let Some(frame) = self.view.sheet().and_then(|sheet| sheet.frame_of(id)) {
            self.view.reveal(&frame);
        }
    }

    /// The next or previous page, as reading rather than a jump.
    pub fn step_page(self: &Rc<Self>, forward: bool) {
        if let Some(next) = self.next_page(forward) {
            self.show_page(next);
        }
    }

    fn next_page(&self, forward: bool) -> Option<usize> {
        let i = self.page_index.get();
        match forward {
            true => (i + 1 < self.page_count()).then_some(i + 1),
            false => i.checked_sub(1),
        }
    }

    /// Scroll into the next page's top or previous page's bottom, preserving zoom.
    /// During presentation, fit each page instead.
    fn turn_page(self: &Rc<Self>, forward: bool) {
        if let Some(next) = self.next_page(forward) {
            let land = self.presenting.get().is_none().then_some(forward);
            self.show_page_landing(next, land);
        }
    }

    /// Go to page `i` without a history entry: Back itself, and the paging keys.
    pub fn show_page(self: &Rc<Self>, i: usize) {
        self.show_page_landing(i, None);
    }

    /// [`show_page`](Self::show_page), fitted, or with `land` at the zoom it is at, on the top of
    /// the page (`Some(true)`) or its bottom.
    fn show_page_landing(self: &Rc<Self>, i: usize, land: Option<bool>) {
        if i >= self.page_count() {
            return;
        }
        // A change the Properties pane holds is this page's.
        self.props.flush();
        self.finish_label();
        // What was selected on page `i` comes back, as far as it is still there (`refresh`).
        // A presentation selects nothing, and what each page had waits for its end.
        let selected = match self.presenting.get() {
            Some(_) => Vec::new(),
            None => {
                let left = self.selection.take();
                let (from, to) = (self.page_id(self.page_index.get()), self.page_id(i));
                swap_kept(&mut self.kept.borrow_mut(), from, to, left)
            }
        };
        *self.selection.borrow_mut() = selected;
        self.page_index.set(i);
        // A layer picked on one page is not one of another's.
        self.editor.borrow_mut().set_current_layer(None);
        self.refresh();
        self.fill_props();
        match land {
            Some(top) => self.view.land(top),
            None => self.view.set_zoom(Zoom::Fit),
        }
        self.on_page.emit(self);
        self.on_selection.emit(self);
    }

    pub fn tool(&self) -> Tool {
        self.tool.get()
    }

    /// Whether the page shown has a layer new cells can go into: one neither locked nor hidden.
    pub fn can_insert(&self) -> bool {
        let editor = self.editor.borrow();
        let page = editor.page(self.page_index.get());
        page.is_ok_and(|p| p.default_parent().is_some())
    }

    pub fn set_tool(&self, tool: Tool) {
        self.tool.set(tool);
        self.view.set_tool(tool);
        self.ring.set_tool(tool);
    }

    pub fn options(&self) -> DiagramConfig {
        self.options.get()
    }

    /// Draw with `options`: the config's, on opening and whenever a diagram's ring changed them.
    pub fn set_options(&self, options: DiagramConfig) {
        self.options.set(options);
        self.show_picks();
        self.view.set_show_grid(options.grid);
    }

    /// A click on the ring: into the diagram's Default Style for the tool it is for where there is
    /// one, as one undo step, else into the config's `[diagram]` for every diagram.
    fn ring_pick(self: &Rc<Self>, pick: Pick) {
        let default = pick.default_attr().and_then(|key| {
            let editor = self.editor.borrow();
            let style = accent_drawio::model::attr(&editor.file().attrs, key)?;
            Some((key, style.to_string()))
        });
        match default {
            Some((key, before)) => {
                let after = pick.restyle(&before);
                if after != before {
                    self.editor.borrow_mut().set_file_attr(key, &after);
                    self.changed();
                }
            }
            None => {
                self.options.set(pick.apply(self.options.get()));
                self.on_options.emit(self);
            }
        }
        self.show_picks();
    }

    /// Show on the ring what the next cell of each tool will be, and the colours it offers.
    fn show_picks(&self) {
        let picks = Picks::of(self.editor.borrow().file(), &self.options.get());
        self.ring.set_picks(picks);
        self.show_swatches();
    }

    pub fn ring_shown(&self) -> bool {
        self.ring_shown.get()
    }

    /// Toggle the ring at the window's last position; hiding it clears the active tool.
    /// Presentation hides it temporarily and restores the requested visibility afterwards.
    pub fn show_ring(&self, shown: bool, at: Option<(f64, f64)>) {
        self.ring_shown.set(shown);
        if !shown || self.presenting.get().is_some() {
            self.ring.set_visible(false, at);
            return self.set_tool(Tool::Select);
        }
        self.ring.set_visible(true, at);
    }

    /// Call `f` with where a drag puts the ring, for the next tab's to open at.
    pub fn connect_ring_moved(&self, f: impl Fn((f64, f64)) + 'static) {
        self.ring.connect_moved(f);
    }

    /// Enter presentation fitted and read-only, finishing label edits and clearing
    /// selection and tools. On exit restore zoom, the original page's scroll and ring
    /// visibility/position; keep the tool inactive.
    pub fn set_presenting(self: &Rc<Self>, on: bool, at: Option<(f64, f64)>) {
        match (on, self.presenting.get()) {
            (true, None) => {
                self.presenting.set(Some(self.place()));
                self.finish_label();
                self.select(Vec::new());
                self.show_ring(self.ring_shown.get(), at);
                self.view.set_read_only(true);
                self.view.set_zoom(Zoom::Fit);
            }
            (false, Some(before)) => {
                self.presenting.set(None);
                self.view.set_read_only(false);
                self.view
                    .set_zoom(before.zoom.map_or(Zoom::Fit, Zoom::Scale));
                if before.page == self.page_index.get() {
                    self.view.set_scroll((before.x, before.y));
                }
                self.show_ring(self.ring_shown.get(), at);
            }
            _ => {}
        }
    }

    /// Apply theme, Preferences and inversion to the canvas (`theme::onto`). Keep the
    /// model and Properties colours unchanged so recolouring does not dirty the file.
    pub fn restyle(&self) {
        let page = crate::theme::onto(crate::theme::recolour().diagrams, self.inverted.get());
        self.view.set_tint(paint::Tint::onto(page));
        self.strip.set_tint(paint::Tint::onto(page));
        self.ring.set_tint(paint::Tint::onto(page));
    }

    pub fn toggle_invert(&self) {
        self.inverted.set(!self.inverted.get());
        self.restyle();
    }

    pub fn selection(&self) -> Vec<CellId> {
        self.selection.borrow().clone()
    }

    pub fn has_selection(&self) -> bool {
        !self.selection.borrow().is_empty()
    }

    pub fn select(self: &Rc<Self>, ids: Vec<CellId>) {
        // A change the Properties pane holds is the old selection's.
        self.props.flush();
        self.view.set_selection(&ids);
        self.ring.set_held(!ids.is_empty());
        // The layer drawn into follows a selection on one layer, as draw.io's does with
        // `selectParentLayer` set (EditorUi.js 980).
        if let Some(layer) = self.view.sheet().and_then(|s| s.layer_for(&ids)) {
            self.editor.borrow_mut().set_current_layer(Some(layer));
        }
        *self.selection.borrow_mut() = ids;
        self.fill_props();
        self.on_selection.emit(self);
    }

    pub fn select_all(self: &Rc<Self>) {
        let ids = self.view.sheet().map(|s| s.all()).unwrap_or_default();
        self.select(ids);
    }

    pub fn history(&self) -> (bool, bool) {
        let editor = self.editor.borrow();
        (editor.can_undo(), editor.can_redo())
    }

    pub fn undo(self: &Rc<Self>) {
        self.walk(true);
    }

    pub fn redo(self: &Rc<Self>) {
        self.walk(false);
    }

    fn walk(self: &Rc<Self>, back: bool) {
        // A change the Properties pane holds is a step to walk too.
        self.props.flush();
        let before = self.page_ids();
        let walked = {
            let mut editor = self.editor.borrow_mut();
            match back {
                true => editor.undo(),
                false => editor.redo(),
            }
        };
        if walked {
            // An undo may have taken a page away, brought one back or moved one.
            self.repaged(&before);
            self.changed();
            self.on_pages.emit(self);
        }
    }

    /// Apply an edit through the shared undo, dirty-tracking and autosave path.
    /// Rejected edits only log the error.
    pub fn edit(
        self: &Rc<Self>,
        what: impl FnOnce(&mut Editor, usize) -> Result<(), accent_drawio::Error>,
    ) {
        let done = what(&mut self.editor.borrow_mut(), self.page_index.get());
        match done {
            Ok(()) => self.changed(),
            Err(e) => tracing::info!("diagram edit refused: {e}"),
        }
    }

    /// Whether the pictures the diagram links from the web are drawn.
    pub fn web_allowed(&self) -> bool {
        self.web.get()
    }

    /// Where the pictures the diagram names by a path are read, for an output.
    pub fn files(&self) -> Option<files::Files> {
        self.files.borrow().clone()
    }

    /// Read the pictures the diagram names by a path through `files`: the window gives its
    /// vault's on opening, and a rename moves them along. They are found on a worker first, so
    /// a thumbnail taken as a picture, which decodes at once, does not wait on a remote host.
    pub fn set_files(&self, files: Option<files::Files>) {
        if let Some(found) = files.clone() {
            let file = self.file();
            glib::spawn_future_local(async move { found.fetch(&file).await });
        }
        self.view.set_files(files.clone());
        self.strip.set_files(files.clone());
        self.files.replace(files);
        self.follow_pictures();
    }

    /// Watch the folders of the pictures a file outside the vault names by a path, which no
    /// vault's watcher sees, and call `f` with each picture's path as it changes, comes (`true`)
    /// or goes (`false`); the monitors go with the tab.
    pub fn watch_pictures(&self, f: impl Fn(&str, bool) + 'static) {
        self.pictures_watch.replace(Some(files::Watch::new(f)));
        self.follow_pictures();
    }

    /// Watch the folders of the pictures the diagram names now, where `watch_pictures` asked.
    fn follow_pictures(&self) {
        let files = self.files();
        if let (Some(watch), Some(files)) = (self.pictures_watch.borrow_mut().as_mut(), files) {
            watch.follow(&files, &self.file());
        }
    }

    /// Draw again the pictures the diagram names by a path that the file `rel` may be now that it
    /// changed, came (`added`) or went (`Files::naming`), each found again on a worker first as
    /// `set_files` finds them, a remote vault's fetched from its host.
    pub fn pictures_changed(self: &Rc<Self>, rel: &str, added: bool) {
        let Some(files) = self.files() else {
            return;
        };
        let srcs = files.naming(rel, added);
        if srcs.is_empty() {
            return;
        }
        files.forget(&srcs);
        let (file, tab) = (self.file(), Rc::downgrade(self));
        glib::spawn_future_local(async move {
            files.fetch(&file).await;
            if let Some(tab) = tab.upgrade() {
                tab.view.reread(&files, &srcs);
                tab.strip.forget();
            }
        });
    }

    /// Draw the pictures the diagram links from the web, or not: the window says so on opening,
    /// from what the reader said before, and when they say Load.
    pub fn allow_web(self: &Rc<Self>, on: bool) {
        self.web.set(on);
        self.view.set_web(on);
        self.strip.set_web(on);
        self.sync_web();
    }

    /// Show the web-image banner until Load is granted; then fetch missing images and
    /// redraw as they arrive. Called on open, Load and model changes.
    fn sync_web(self: &Rc<Self>) {
        let urls = web::urls(self.editor.borrow().file());
        self.web_banner
            .set_revealed(!urls.is_empty() && !self.web.get());
        let missing: Vec<String> = urls
            .into_iter()
            .filter(|url| !web::path(url).is_file())
            .collect();
        if !self.web.get() || missing.is_empty() {
            return;
        }
        let tab = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let (fetched, failed) = web::fetch(&missing).await;
            let Some(tab) = tab.upgrade() else { return };
            if fetched > 0 {
                tab.refresh();
                tab.strip.forget();
            }
            if failed > 0 {
                let what = if failed == 1 { "image" } else { "images" };
                tab.toast(&format!("Cannot load {failed} {what} from the web"));
            }
        });
    }

    /// After any change to the model, an undo included.
    fn changed(self: &Rc<Self>) {
        self.save.edits.set(self.save.edits.get() + 1);
        self.save.modified.set(true);
        self.set_title();
        self.refresh();
        self.show_picks();
        self.strip.set_pages(self.editor.borrow().file());
        self.sync_web();
        self.follow_pictures();
        self.fill_props();
        self.on_history.emit(self);
        self.on_selection.emit(self);
        self.save_soon();
    }

    /// Put the page back on the canvas, and let go of anything selected that no longer exists.
    fn refresh(&self) {
        let sheet = {
            let editor = self.editor.borrow();
            let index = self.page_index.get();
            match editor.page(index) {
                Ok(page) => Sheet::of(page, &shown(index, editor.file().pages().len())),
                Err(_) => Sheet::default(),
            }
        };
        // Let go of the selection before the canvas hears of it: showing a page can scroll it,
        // a scroll finishes an open label, and that is an edit that comes back here. What is
        // hidden or locked now goes too, a layer hidden or locked under it, as nothing hidden or
        // locked is picked.
        let selection = {
            let locked: std::collections::HashSet<&str> = sheet
                .scene
                .prims
                .iter()
                .filter(|p| p.locked())
                .map(|p| p.cell())
                .collect();
            let mut selection = self.selection.borrow_mut();
            selection.retain(|id| {
                let there = sheet.frame_of(id).is_some() && sheet.page.is_shown(id);
                there && !locked.contains(id.as_str())
            });
            selection.clone()
        };
        self.view.set_selection(&selection);
        self.paint_hits();
        self.ring.set_held(!selection.is_empty());
        self.ring.show_inserts(self.can_insert());
        self.view.show(sheet);
        self.strip.set_framed(self.page_index.get());
    }

    /// The style of the cell an `Add` or a `Connect` makes: its tool's, a connector's ends
    /// pinned where they were dropped on connection points.
    fn new_style(&self, edit: &Edit) -> String {
        let editor = self.editor.borrow();
        let style = |tool: Tool| {
            let style = tool.style_in(editor.file(), &self.options.get());
            self.ring_style(style, tool == Tool::Connector)
        };
        match edit {
            Edit::Add { tool, .. } => style(*tool),
            Edit::Connect { source, target } => accent_drawio::presets::constrained(
                &style(Tool::Connector),
                source.2.as_ref(),
                target.2.as_ref(),
            ),
            _ => String::new(),
        }
    }

    /// The layer and the style of the cell an `Add` or a `Connect` makes, for a drawing drag to
    /// show it as its release will leave it.
    fn new_cell(&self, edit: &Edit) -> Option<view::NewCell> {
        let layer = self.editor.borrow().insert_layer(self.page_index.get());
        Some(view::NewCell {
            layer: layer.ok()?,
            style: self.new_style(edit),
        })
    }

    /// What a gesture on the canvas asked for.
    fn apply(self: &Rc<Self>, edit: Edit) {
        match edit {
            Edit::Select(ids) => self.select(ids),
            Edit::Follow(link) => self.follow(&link),
            Edit::Move { ids, delta } => self.move_cells(&ids, delta.x, delta.y),
            Edit::Copy { ids, delta } => self.copy_to(&ids, delta),
            Edit::Resize { id, rect, alone } => {
                self.edit(|e, page| e.resize(page, &id, rect, alone))
            }
            Edit::Drop { tool, at } => {
                let (w, h) = tool.size(&self.options.get());
                let rect = accent_drawio::Rect::new(at.x - w / 2.0, at.y - h / 2.0, w, h);
                self.apply(Edit::Add { tool, rect });
            }
            Edit::Add { tool, rect } => {
                let style = self.new_style(&edit);
                let mut added = None;
                self.edit(|e, page| {
                    added = Some(e.add_vertex(page, None, rect, &style, tools::label(&style))?);
                    Ok(())
                });
                self.set_tool(Tool::Select);
                self.on_zoom.emit(self);
                if let Some(id) = added {
                    self.select(vec![id]);
                    // A text box is made to be written in.
                    if tool == Tool::Text {
                        self.edit_label();
                    }
                }
            }
            Edit::Connect {
                ref source,
                ref target,
            } => {
                let style = self.new_style(&edit);
                let mut added = None;
                self.edit(|e, page| {
                    let (s, t) = (
                        (source.0.as_deref(), source.1),
                        (target.0.as_deref(), target.1),
                    );
                    added = Some(e.add_edge(page, s, t, &style)?);
                    Ok(())
                });
                if let Some(id) = added {
                    self.select(vec![id]);
                }
            }
            Edit::Label(id) => {
                self.select(vec![id]);
                self.edit_label();
            }
            Edit::Points { id, points } => self.edit(|e, page| e.set_points(page, &id, &points)),
            Edit::FlipElbow(id) => self.edit(|e, page| e.flip_edge(page, &id)),
            Edit::LabelAt { id, at } => {
                let shown = self.view.sheet().unwrap_or_default();
                let route = shown.scene.route(&id).unwrap_or_default();
                self.edit(|e, page| e.move_label(page, &id, route, at));
            }
            Edit::End { id, source, end } => self.edit(|e, page| {
                let on = (end.0.as_deref(), end.1);
                e.set_end(page, &id, source, on, end.2.as_ref())
            }),
            Edit::Rotate { id, degrees } => {
                let value = props::rotation(degrees);
                self.edit(|e, page| e.set_style(page, &[id], "rotation", value.as_deref()));
            }
            Edit::Turn {
                id,
                centre,
                degrees,
            } => self.edit(|e, page| e.turn_edge(page, &id, centre, degrees)),
        }
    }

    /// Copies of `ids` dropped `delta` away, selected, as one step: what a Ctrl+drag asks for,
    /// copied as Copy copies them and pasted there, the clipboard left alone.
    fn copy_to(self: &Rc<Self>, ids: &[CellId], delta: accent_drawio::Point) {
        use accent_drawio::clipboard;
        let shown = self.view.sheet().unwrap_or_default();
        let pages = {
            let editor = self.editor.borrow();
            let Ok(page) = editor.page(self.page_index.get()) else {
                return;
            };
            clipboard::pages_in(&clipboard::copy(page, ids, &shown.scene))
        };
        let (group, mut copies) = (self.open_group(), Vec::new());
        self.edit(|e, page| {
            copies = e.paste(page, group.as_deref(), &pages, delta.x, delta.y)?;
            Ok(())
        });
        self.select(copies);
    }

    /// Delete selected cells, disconnecting retained edges at their drawn endpoints.
    pub fn delete(self: &Rc<Self>) {
        let ids = self.selection();
        if !ids.is_empty() {
            let shown = self.view.sheet().unwrap_or_default();
            self.edit(|e, page| e.remove(page, &ids, &shown.scene));
        }
    }

    /// Take the waypoints off the selection's arrows and the arrows on it, as draw.io's Clear
    /// Waypoints does (`edit::clear_points`).
    pub fn clear_waypoints(self: &Rc<Self>) {
        let ids = self.selection();
        if !ids.is_empty() {
            self.edit(|e, page| e.clear_points(page, &ids));
        }
    }

    /// Turn the selected arrows round, so each head points back along the same route, as
    /// draw.io's Reverse does (`edit::reverse`).
    pub fn reverse(self: &Rc<Self>) {
        let ids = self.selection();
        if !ids.is_empty() {
            let shown = self.view.sheet().unwrap_or_default();
            self.edit(|e, page| e.reverse(page, &ids, &shown.scene));
        }
    }

    /// Delete the selection with every edge on it, as draw.io's Delete All (`Ctrl+Delete`).
    pub fn delete_all(self: &Rc<Self>) {
        let ids = self.selection();
        if !ids.is_empty() {
            self.edit(|e, page| e.delete(page, &ids));
        }
    }

    pub fn duplicate(self: &Rc<Self>) {
        let ids = self.selection();
        if ids.is_empty() {
            return;
        }
        let (offset, mut copies) = (self.options.get().paste_offset, Vec::new());
        self.edit(|e, page| {
            copies = e.duplicate(page, &ids, offset)?;
            Ok(())
        });
        self.select(copies);
    }

    /// Group the selection, and select the group (draw.io's Group, `Ctrl+G`).
    pub fn group(self: &Rc<Self>) {
        let ids = self.selection();
        let mut group = None;
        self.edit(|e, page| {
            group = e.group(page, &ids)?;
            Ok(())
        });
        if let Some(group) = group {
            self.select(vec![group]);
        }
    }

    /// Ungroup the selection, and select what it let go of.
    pub fn ungroup(self: &Rc<Self>) {
        let ids = self.selection();
        let mut chosen = Vec::new();
        self.edit(|e, page| {
            chosen = e.ungroup(page, &ids)?;
            Ok(())
        });
        if !chosen.is_empty() {
            self.select(chosen);
        }
    }

    /// Copy selection XML (`clipboard::copy`); the next paste offsets it one grid
    /// step down and right, matching draw.io.
    pub fn copy(self: &Rc<Self>) {
        let ids = self.selection();
        if ids.is_empty() {
            return;
        }
        let shown = self.view.sheet().unwrap_or_default();
        let xml = {
            let editor = self.editor.borrow();
            let Ok(page) = editor.page(self.page_index.get()) else {
                return;
            };
            accent_drawio::clipboard::copy(page, &ids, &shown.scene)
        };
        self.view.clipboard().set_text(&xml);
        self.pasted.replace((Some(xml), 0));
    }

    /// Copy and remove selected cells, disconnecting retained edges. The next paste
    /// uses the original position, matching draw.io.
    pub fn cut(self: &Rc<Self>) {
        let ids = self.selection();
        if ids.is_empty() {
            return;
        }
        self.copy();
        self.pasted.replace((None, 0));
        let shown = self.view.sheet().unwrap_or_default();
        self.edit(|e, page| e.remove(page, &ids, &shown.scene));
    }

    /// Paste diagram XML as cells or other text as a cell at the viewport's top-left
    /// (`EditorUi.pasteXml`), labelled `label` where a formatted paste or Paste as Plain Text
    /// gives one, which is never cells. Offset repeated pastes by a grid step unless Preferences
    /// say otherwise (`paste_offset`); select pasted cells.
    /// They go into the group the selection is inside, where draw.io's go onto the layer unless
    /// the group was entered (`Graph.enterGroup`, user decision 2026-11-15).
    pub fn paste_text(self: &Rc<Self>, text: &str, label: Option<String>) {
        let grid = {
            let editor = self.editor.borrow();
            let page = editor.page(self.page_index.get());
            page.map_or(10.0, |p| p.grid_size())
        };
        let steps = {
            let mut pasted = self.pasted.borrow_mut();
            match pasted.0.as_deref() == Some(text) {
                true => pasted.1 += 1,
                false => *pasted = (Some(text.to_string()), 0),
            }
            pasted.1
        };
        let d = match self.options.get().paste_offset {
            true => f64::from(steps) * grid,
            false => 0.0,
        };
        let (group, mut chosen) = (self.open_group(), Vec::new());
        let pages = match label {
            Some(_) => Vec::new(),
            None => accent_drawio::clipboard::pages_in(text),
        };
        let count = self.page_count();
        match pages.is_empty() {
            false => self.edit(|e, page| {
                chosen = e.paste(page, group.as_deref(), &pages, d, d)?;
                Ok(())
            }),
            true => {
                let at = self.view.insert_point(grid);
                let (w, h) = text_size(&self.view, text);
                let rect = accent_drawio::Rect::new(at.x + d, at.y + d, w + grid, h + grid);
                let label = label.unwrap_or_else(|| accent_drawio::clipboard::text_label(text));
                self.edit(|e, page| {
                    let style = "text;whiteSpace=wrap;html=1;";
                    chosen = vec![e.add_vertex(page, group.as_deref(), rect, style, &label)?];
                    Ok(())
                });
            }
        }
        if self.page_count() != count {
            self.on_pages.emit(self);
        }
        if !chosen.is_empty() {
            self.select(chosen);
        }
    }

    /// The group the selection is inside (`Sheet::open_group`), which a paste goes into.
    pub fn open_group(&self) -> Option<CellId> {
        self.view.sheet()?.open_group(&self.selection())
    }

    /// Move the selection by `dx`, `dy` page units: the arrow keys.
    pub fn nudge(self: &Rc<Self>, dx: f64, dy: f64) {
        let ids = self.selection();
        if !ids.is_empty() {
            self.move_cells(&ids, dx, dy);
        }
    }

    /// Move `ids` by `dx`, `dy`, an edge letting go of a shape where the canvas draws its end.
    fn move_cells(self: &Rc<Self>, ids: &[CellId], dx: f64, dy: f64) {
        let shown = self.view.sheet().unwrap_or_default();
        self.edit(|e, page| e.move_cells(page, ids, dx, dy, &shown.scene));
    }

    /// Move the selection's editable cells among their siblings, as draw.io's `orderCells` moves
    /// its `getEditableCells` (`edit::editable`).
    pub fn reorder(self: &Rc<Self>, z: accent_drawio::ZOrder) {
        let ids = {
            let editor = self.editor.borrow();
            let page = editor.page(self.page_index.get());
            let ids = self.selection();
            page.map_or(Vec::new(), |p| accent_drawio::edit::editable(p, &ids))
        };
        if !ids.is_empty() {
            self.edit(|e, page| e.reorder(page, &ids, z));
        }
    }

    /// A page rectangle in the canvas's own coordinates.
    #[cfg(feature = "bench")]
    pub fn to_widget(&self, r: &accent_drawio::Rect) -> accent_drawio::Rect {
        self.view.to_widget(r)
    }

    #[cfg(feature = "bench")]
    pub fn scale(&self) -> f64 {
        self.view.scale()
    }

    /// Whether the page is laid out at the canvas's size, fitted or at its zoom.
    #[cfg(feature = "bench")]
    pub fn laid_out(&self) -> bool {
        self.view.laid_out()
    }

    /// How far the page is pulled off its edge, for a drill.
    #[cfg(feature = "bench")]
    pub fn pull(&self) -> f64 {
        self.view.pull()
    }

    /// Whether the web banner is out, for a drill.
    #[cfg(feature = "bench")]
    pub fn web_banner_shown(&self) -> bool {
        self.web_banner.is_revealed()
    }

    /// The web banner's Load, pressed by a drill.
    #[cfg(feature = "bench")]
    pub fn press_load(&self) {
        self.web_banner.emit_by_name::<()>("button-clicked", &[]);
    }

    /// The Layers group's rows as a drill reads them, the topmost first.
    #[cfg(feature = "bench")]
    pub fn layer_rows(&self) -> Vec<String> {
        self.props.layers().describe()
    }

    /// The Layers group's row of layer `id`.
    #[cfg(feature = "bench")]
    pub fn layer_row(&self, id: &str) -> Option<adw::EntryRow> {
        self.props.layers().row_of(id)
    }

    /// What a click on the middle of cell `id` picks.
    #[cfg(feature = "bench")]
    pub fn pick(&self, id: &str) -> Option<CellId> {
        let r = self.view.to_widget(&self.frame_of(id)?);
        self.view.cell_at(r.x + r.w / 2.0, r.y + r.h / 2.0)
    }

    /// What the Properties pane's Fill row says, for a drill.
    #[cfg(feature = "bench")]
    pub fn props_fill(&self) -> String {
        self.props.fill_value()
    }

    /// Whether the ring is on screen, which presentation keeps it from being.
    #[cfg(feature = "bench")]
    pub fn ring_visible(&self) -> bool {
        self.ring.widget().is_visible()
    }

    /// One frame of a move of `ids` by `delta` on the canvas, timed (`DiagramView::bench_move`).
    #[cfg(feature = "bench")]
    pub fn bench_move(&self, ids: &[CellId], delta: Option<Point>) -> (f64, f64) {
        self.view.bench_move(ids, delta)
    }

    /// A cell's frame on the page: what the selection box is drawn around.
    #[cfg(feature = "bench")]
    pub fn frame_of(&self, id: &str) -> Option<accent_drawio::Rect> {
        self.view.sheet()?.frame_of(id)
    }

    pub fn set_spellcheck(&self, on: bool) {
        self.spellcheck.set(on);
    }

    pub fn set_font(&self, font: Option<&str>) {
        *self.font.borrow_mut() = font.map(str::to_string);
    }

    /// A blank page after the last, which the reader is taken to.
    pub fn add_page(self: &Rc<Self>) {
        self.edit_pages(&[PageEdit::insert(self.page_count())]);
    }

    /// Put a blank page in before the page being read, or after it.
    pub fn insert_page(self: &Rc<Self>, after: bool) {
        let at = self.page_index.get() + usize::from(after);
        self.edit_pages(&[PageEdit::insert(at)]);
    }

    pub fn rename_page(self: &Rc<Self>, name: &str) {
        let name = name.to_string();
        self.edit(|e, page| e.rename_page(page, &name));
        self.on_pages.emit(self);
    }

    /// Take out the page being read, unless it is the only one.
    pub fn delete_page(self: &Rc<Self>) {
        self.edit_pages(&[PageEdit::delete(self.page_index.get())]);
    }

    /// Move the page being read one place up or down, the reader with it.
    pub fn move_page(self: &Rc<Self>, down: bool) {
        let from = self.page_index.get();
        let to = match down {
            true => Some(from + 1),
            false => from.checked_sub(1),
        };
        if let Some(to) = to.filter(|to| *to < self.page_count()) {
            self.edit_pages(&[PageEdit::Move { from, to }]);
        }
    }

    /// Put blank pages in, take pages out or move them, one edit after another, as one undo
    /// step: the strip's buttons and drag and the page commands. The reader lands on a page put
    /// in, and otherwise stays on the page they were reading, or the one that took its place.
    pub fn edit_pages(self: &Rc<Self>, edits: &[PageEdit]) {
        let land = match edits.first() {
            Some(PageEdit::Insert { at, .. }) => Some(*at),
            _ => None,
        };
        self.change_pages(land, |editor| {
            editor.at_once(|editor| {
                edits.iter().try_for_each(|edit| match *edit {
                    PageEdit::Insert { at, .. } => editor.insert_page(at).map(drop),
                    PageEdit::Delete { at, count } => {
                        (0..count).try_for_each(|_| editor.delete_page(at))
                    }
                    PageEdit::Move { from, to } => editor.move_page(from, to),
                })
            })
        });
    }

    /// Hold the pages `pages` as they now are for Paste Page Here, in this diagram's strip or
    /// another's.
    fn copy_pages(self: &Rc<Self>, pages: &[usize]) {
        self.props.flush();
        self.finish_label();
        let editor = self.editor.borrow();
        let copied: Result<Vec<Page>, _> = (pages.iter())
            .map(|&page| editor.page(page).cloned())
            .collect();
        if let Ok(copied) = copied {
            crate::organize::hold(Some(crate::organize::Copied::Diagram(copied)));
        }
    }

    /// Copies of `pages`, of this diagram or another, put in at `at` in their order as one undo
    /// step: Paste Page Here. The reader lands on the first, as on a page put in.
    fn paste_pages(self: &Rc<Self>, at: usize, pages: &[Page]) {
        self.change_pages(Some(at), |editor| {
            editor.at_once(|editor| {
                (pages.iter().enumerate())
                    .try_for_each(|(i, page)| editor.paste_page(at + i, page).map(drop))
            })
        });
    }

    /// Make a page edit through `change`, then follow the pages through it, landing on page
    /// `land` if it is given.
    fn change_pages(
        self: &Rc<Self>,
        land: Option<usize>,
        change: impl FnOnce(&mut Editor) -> Result<(), accent_drawio::Error>,
    ) {
        // What the Properties pane or the label editor holds is the page's as it was.
        self.props.flush();
        self.finish_label();
        let before = self.page_ids();
        let done = change(&mut self.editor.borrow_mut());
        if let Err(e) = done {
            return tracing::info!("diagram page edit refused: {e}");
        }
        self.repaged(&before);
        self.changed();
        self.on_pages.emit(self);
        match land {
            Some(at) => self.goto_page(at),
            None => self.on_page.emit(self),
        }
    }

    /// Each page's id, to follow the pages through a change of the page list.
    fn page_ids(&self) -> Vec<Option<String>> {
        let editor = self.editor.borrow();
        let ids = editor.file().pages.iter();
        ids.map(|p| accent_drawio::model::attr(&p.attrs, "id").map(str::to_string))
            .collect()
    }

    /// Page `i`'s id, which what was selected on it is kept by.
    fn page_id(&self, i: usize) -> Option<String> {
        let editor = self.editor.borrow();
        let page = editor.file().pages.get(i)?;
        accent_drawio::model::attr(&page.attrs, "id").map(str::to_string)
    }

    /// The pages were `before` and may have changed, by an edit or a walk of the history: the
    /// reader stays on the page they were reading wherever it went, or is on the one that took its
    /// place, and the window hears where every page went.
    fn repaged(self: &Rc<Self>, before: &[Option<String>]) {
        let now = self.page_ids();
        let went = |page| moved(before, &now, page);
        if before.len() == now.len() && (0..now.len()).all(|p| went(p) == Some(p)) {
            return;
        }
        let (reading, last) = (self.page_index.get(), now.len().saturating_sub(1));
        match went(reading) {
            Some(at) => self.page_index.set(at),
            None => {
                let at = reading.min(last);
                self.page_index.set(at);
                // The page in its place has what was selected on it back.
                let kept = self
                    .page_id(at)
                    .and_then(|id| self.kept.borrow_mut().remove(&id));
                *self.selection.borrow_mut() = kept.unwrap_or_default();
                self.editor.borrow_mut().set_current_layer(None);
            }
        }
        if let Some(f) = self.on_repaged.get() {
            f(self, &|page| went(page).unwrap_or(page).min(last));
        }
        self.organize.repage(went);
        self.organize.hover();
    }

    /// Zoom a step in or out around the middle of the view.
    pub fn zoom_step(&self, out: bool) {
        self.view.zoom_step(out, None);
    }

    /// Zoom to `scale` around the middle of the view, for a drill.
    #[cfg(feature = "bench")]
    pub fn zoom_to(&self, scale: f64) {
        self.view.set_zoom(Zoom::Scale(scale));
    }

    /// A pinch reaching `zoom` with the fingers at `at` on the canvas, for a drill.
    #[cfg(feature = "bench")]
    pub fn pinched(&self, zoom: f64, at: (f64, f64)) {
        self.view.pinched(zoom, at);
    }

    /// Scroll the canvas by `(dx, dy)` pixels, for a drill.
    #[cfg(feature = "bench")]
    pub fn scroll_by(&self, dx: f64, dy: f64) {
        let (x, y) = self.view.scroll();
        self.view.set_scroll((x + dx, y + dy));
    }

    /// The copies of the SVG pictures on the page, for a drill (`sharp`).
    #[cfg(feature = "bench")]
    pub fn svg_copies(&self) -> Vec<sharp::Want> {
        self.view.svg_copies()
    }

    /// How many pictures of the page are drawn, for a drill.
    #[cfg(feature = "bench")]
    pub fn pictures_drawn(&self) -> usize {
        self.view.pictures_drawn()
    }

    /// How many of the Outline's thumbnails are painted, for a drill.
    #[cfg(feature = "bench")]
    pub fn thumbs_painted(&self) -> usize {
        self.strip.painted()
    }

    pub fn fit_page(&self) {
        self.view.set_zoom(Zoom::Fit);
    }

    /// Fit the page's width or its height to the window (Fit Width, Fit Height).
    pub fn fit(&self, zoom: Zoom) {
        self.view.set_zoom(zoom);
    }

    pub fn zoom_label(&self) -> String {
        self.view.zoom_label()
    }

    /// The status bar's count slot: where the reader is, and the tool in hand.
    pub fn facts(&self) -> Option<String> {
        let page = crate::statusbar::page_label(self.page_index.get(), self.page_count())?;
        match self.tool.get() {
            Tool::Select => Some(page),
            tool => Some(format!(
                "{page} · {}",
                crate::actions::label_of(tool.action())
            )),
        }
    }

    /// What the file should hold now.
    pub fn text(&self) -> String {
        self.editor.borrow().file().to_xml()
    }

    /// Clone the model for worker-side serialization; cheaper than [`text`](Self::text)
    /// and avoids serialization on the main thread.
    pub fn file(&self) -> File {
        self.editor.borrow().file().clone()
    }

    /// A write of the model landed: the tab is clean at `etag`.
    pub fn mark_clean(&self, etag: Etag) {
        self.save.etag.set(Some(etag));
        self.save.modified.set(false);
        self.editor.borrow_mut().mark_saved();
        self.set_title();
    }

    /// The edits are given up on (a tab closing without saving them).
    pub fn discard(&self) {
        self.save.modified.set(false);
        self.set_title();
    }

    /// Reload a clean tab, preserving its page and surviving selection.
    pub fn reload(self: &Rc<Self>, file: File, etag: Etag, digest: Digest) {
        let last = file.pages.len().saturating_sub(1);
        *self.editor.borrow_mut() = Editor::new(file);
        self.organize.unpick();
        self.page_index.set(self.page_index.get().min(last));
        self.save.etag.set(Some(etag));
        self.save.digest.set(Some(digest));
        self.save.modified.set(false);
        self.save.disk_changed.set(false);
        self.banner.set_revealed(false);
        self.set_title();
        self.refresh();
        self.show_picks();
        self.strip.set_pages(self.editor.borrow().file());
        self.sync_web();
        self.follow_pictures();
        self.fill_props();
        self.on_pages.emit(self);
        self.on_history.emit(self);
        self.on_selection.emit(self);
    }

    /// The file moved under edits nobody has saved: the banner holds the question.
    pub fn show_changed(&self) {
        self.save.disk_changed.set(true);
        self.banner.set_revealed(true);
    }

    pub fn clear_changed(&self) {
        self.save.disk_changed.set(false);
        self.banner.set_revealed(false);
    }

    /// Watch the file behind this tab and call `f` when someone else writes it
    /// (`editor::watch_file`).
    pub fn watch_file(self: &Rc<Self>, f: impl Fn(&Rc<DiagramTab>) + 'static) {
        *self.monitor.borrow_mut() = crate::editor::watch_file(
            &self.path(),
            glib::clone!(
                #[weak(rename_to = tab)]
                self,
                move || f(&tab)
            ),
        );
    }

    /// Write the file a second after an edit, once for a burst of them.
    fn save_soon(self: &Rc<Self>) {
        self.autosave.call_once(glib::clone!(
            #[weak(rename_to = tab)]
            self,
            move || tab.on_autosave.emit(&tab)
        ));
    }

    pub fn connect_zoom(&self, f: impl Fn(&Rc<DiagramTab>) + 'static) {
        self.on_zoom.set(Rc::new(f));
    }

    pub fn connect_page(&self, f: impl Fn(&Rc<DiagramTab>) + 'static) {
        self.on_page.set(Rc::new(f));
    }

    pub fn connect_jump(&self, f: impl Fn(&Rc<DiagramTab>) + 'static) {
        self.on_jump.set(Rc::new(f));
    }

    pub fn connect_pages(&self, f: impl Fn(&Rc<DiagramTab>) + 'static) {
        self.on_pages.set(Rc::new(f));
    }

    /// The page list changed: `f` is told where each page that was there went.
    pub fn connect_repaged(&self, f: impl Fn(&Rc<DiagramTab>, &dyn Fn(usize) -> usize) + 'static) {
        self.on_repaged.set(Rc::new(f));
    }

    /// The page thumbnails, for the Outline pane to show under the page names. Built once and
    /// handed out again on every refresh; whoever shows it takes it out of where it was.
    pub fn thumbnails(&self) -> gtk::Widget {
        self.organize.pane.clone().upcast()
    }

    /// Where the strip's buttons are in `window`: what `ACCENT_BENCH_DIAGRAM=strip:` prints.
    #[cfg(feature = "bench")]
    pub fn strip_buttons(&self, window: &gtk::Widget) -> String {
        self.organize.buttons(window)
    }

    pub fn connect_selection(&self, f: impl Fn(&Rc<DiagramTab>) + 'static) {
        self.on_selection.set(Rc::new(f));
    }

    pub fn connect_history(&self, f: impl Fn(&Rc<DiagramTab>) + 'static) {
        self.on_history.set(Rc::new(f));
    }

    pub fn connect_autosave(&self, f: impl Fn(&Rc<DiagramTab>) + 'static) {
        self.on_autosave.set(Rc::new(f));
    }

    /// The Image tool was picked: the window asks for a file.
    pub fn connect_image(&self, f: impl Fn(&Rc<DiagramTab>) + 'static) {
        self.on_image.set(Rc::new(f));
    }

    /// The ring's outer orbit changed how the tools draw.
    pub fn connect_options(&self, f: impl Fn(&Rc<DiagramTab>) + 'static) {
        self.on_options.set(Rc::new(f));
    }

    /// Edit Style on the Properties pane's Style row.
    pub fn connect_edit_style(&self, f: impl Fn(&Rc<DiagramTab>) + 'static) {
        self.on_style.set(Rc::new(f));
    }

    /// What to tell the reader in a toast.
    pub fn connect_toast(&self, f: impl Fn(&str) + 'static) {
        self.on_toast.set(Rc::new(f));
    }

    fn toast(&self, text: &str) {
        if let Some(f) = self.on_toast.get() {
            f(text);
        }
    }

    /// The web banner's Load.
    pub fn connect_web(&self, f: impl Fn(&Rc<DiagramTab>) + 'static) {
        self.on_web.set(Rc::new(f));
    }

    /// The changed-on-disk banner's button.
    pub fn connect_banner(&self, f: impl Fn(&Rc<DiagramTab>) + 'static) {
        self.on_banner.set(Rc::new(f));
    }

    /// Embed a picture the window read, at the middle of what is on screen, no wider than 400,
    /// into `group` where there is one: a picture pasted while a group is open.
    pub fn add_image(
        self: &Rc<Self>,
        mime: &str,
        bytes: &[u8],
        size: (f64, f64),
        group: Option<CellId>,
    ) {
        let (w, h) = size;
        let s = (400.0 / w.max(1.0)).min(1.0);
        let (w, h) = (w * s, h * s);
        let (vw, vh) = (f64::from(self.view.width()), f64::from(self.view.height()));
        let (sx, sy) = self.view.scroll();
        let scale = self.view.scale();
        let centre = Point::new((sx + vw / 2.0) / scale, (sy + vh / 2.0) / scale);
        let centre = self
            .view
            .sheet()
            .map(|_| self.view_page_point(sx + vw / 2.0, sy + vh / 2.0))
            .unwrap_or(centre);
        let rect = accent_drawio::Rect::new(centre.x - w / 2.0, centre.y - h / 2.0, w, h);
        let style = accent_drawio::presets::image(mime, bytes);
        let mut added = None;
        self.edit(|e, page| {
            added = Some(e.add_vertex(page, group.as_deref(), rect, &style, "")?);
            Ok(())
        });
        self.set_tool(Tool::Select);
        if let Some(id) = added {
            self.select(vec![id]);
        }
    }

    fn view_page_point(&self, cx: f64, cy: f64) -> Point {
        let r = self
            .view
            .to_widget(&accent_drawio::Rect::new(0.0, 0.0, 1.0, 1.0));
        let (sx, sy) = self.view.scroll();
        let scale = self.view.scale();
        Point::new((cx - sx - r.x) / scale, (cy - sy - r.y) / scale)
    }

    /// The Image tool: nothing to drag, the window's file dialog does the rest.
    pub fn ask_image(self: &Rc<Self>) {
        self.on_image.emit(self);
    }
}

/// Pasted-text bounds in draw.io's default font, wrapped at `EditorUi.maxTextWidth`
/// and padded as `Graph.updateCellSize` does.
fn text_size(widget: &impl IsA<gtk::Widget>, text: &str) -> (f64, f64) {
    /// Pasted text wider than this wraps (`EditorUi.maxTextWidth`).
    const WIDEST: i32 = 520;
    /// draw.io's `spacing` on each side of a label.
    const SPACING: f64 = 2.0;
    let layout = widget.create_pango_layout(Some(text));
    let mut font = gtk::pango::FontDescription::from_string("Helvetica");
    font.set_absolute_size(12.0 * f64::from(gtk::pango::SCALE));
    layout.set_font_description(Some(&font));
    if layout.pixel_size().0 > WIDEST {
        layout.set_width(WIDEST * gtk::pango::SCALE);
        layout.set_wrap(crate::wrap::label_wrap(
            text,
            gtk::pango::WrapMode::WordChar,
        ));
    }
    let (w, h) = layout.pixel_size();
    (f64::from(w) + 2.0 * SPACING, f64::from(h) + 2.0 * SPACING)
}

impl Saves for DiagramTab {
    fn save_state(&self) -> &SaveState {
        &self.save
    }

    fn key(&self) -> String {
        DiagramTab::key(self)
    }

    fn path(&self) -> PathBuf {
        DiagramTab::path(self)
    }

    fn for_disk(&self) -> String {
        self.text()
    }
}

/// Page `index` of `pages` shown now: what labels with placeholders fill `%pagenumber%` and
/// `%date%` in from.
fn shown(index: usize, pages: usize) -> accent_drawio::Context {
    let now = chrono::Local::now();
    accent_drawio::Context {
        page: index,
        pages,
        now: Some(accent_drawio::Now {
            unix_ms: now.timestamp_millis(),
            offset_minutes: now.offset().local_minus_utc() / 60,
        }),
    }
}

/// Whether the picture at `url` on the web has been downloaded, for a drill.
#[cfg(feature = "bench")]
pub fn web_downloaded(url: &str) -> bool {
    web::path(url).is_file()
}

/// Where page `page` of pages that had the ids `before` is among pages with the ids `now`: found
/// by its id where that names one page alone, else at its place while the count is the same.
/// `None` for a page that went.
fn moved(before: &[Option<String>], now: &[Option<String>], page: usize) -> Option<usize> {
    let alone = |ids: &[Option<String>], id: &str| {
        ids.iter().filter(|i| i.as_deref() == Some(id)).count() == 1
    };
    match before.get(page)?.as_deref() {
        Some(id) if alone(before, id) => now
            .iter()
            .position(|i| i.as_deref() == Some(id))
            .filter(|_| alone(now, id)),
        _ => (before.len() == now.len()).then_some(page),
    }
}

/// Leave the page with the id `from` for the one with the id `to`: `selected` is kept as the
/// first's, and what the second had when it was left is taken back out, to be selected again.
fn swap_kept(
    kept: &mut HashMap<String, Vec<CellId>>,
    from: Option<String>,
    to: Option<String>,
    selected: Vec<CellId>,
) -> Vec<CellId> {
    if let Some(from) = from {
        kept.insert(from, selected);
    }
    to.and_then(|to| kept.remove(&to)).unwrap_or_default()
}

/// The page of `file` called `name`, as `![[x.drawio#name]]` and `[[x.drawio#name]]` name one.
pub fn page_named(file: &File, name: &str) -> Option<usize> {
    file.page_names().iter().position(|n| n == name.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_is_found_by_its_name_or_its_place() {
        let file = File::from_bytes(
            br#"<mxfile><diagram name="Page-1"><mxGraphModel><root/></mxGraphModel></diagram>
            <diagram><mxGraphModel><root/></mxGraphModel></diagram></mxfile>"#,
        )
        .unwrap();
        assert_eq!(page_named(&file, "Page-1"), Some(0));
        assert_eq!(page_named(&file, "Page 2"), Some(1));
        assert_eq!(page_named(&file, "Page-2"), None);
    }

    #[test]
    fn a_page_is_followed_by_its_id_through_a_page_edit() {
        let ids = |ids: &[&str]| -> Vec<Option<String>> {
            ids.iter()
                .map(|i| (!i.is_empty()).then(|| i.to_string()))
                .collect()
        };
        let before = ids(&["a", "b", "c"]);
        // Moved, deleted, and put in in front of.
        assert_eq!(moved(&before, &ids(&["c", "a", "b"]), 0), Some(1));
        assert_eq!(moved(&before, &ids(&["a", "c"]), 1), None);
        assert_eq!(moved(&before, &ids(&["n", "a", "b", "c"]), 2), Some(3));
        // Without an id of its own a page keeps its place while the count does.
        let bare = ids(&["", "b", "b"]);
        assert_eq!(moved(&bare, &ids(&["", "b", "b"]), 2), Some(2));
        assert_eq!(moved(&bare, &ids(&["", "b"]), 0), None);
    }

    #[test]
    fn a_page_left_has_its_selection_back_on_coming_back() {
        let ids = |ids: &[&str]| -> Vec<CellId> { ids.iter().map(|i| i.to_string()).collect() };
        let page = |id: &str| Some(id.to_string());
        let mut kept = HashMap::new();
        // A on page one, to page two, which had nothing, B picked there, and back.
        let two = swap_kept(&mut kept, page("one"), page("two"), ids(&["a"]));
        assert!(two.is_empty());
        let one = swap_kept(&mut kept, page("two"), page("one"), ids(&["b"]));
        assert_eq!(one, ids(&["a"]));
        assert_eq!(
            swap_kept(&mut kept, page("one"), page("two"), one),
            ids(&["b"])
        );
        // Shown again where it is, a page keeps what it has.
        let again = swap_kept(&mut kept, page("two"), page("two"), ids(&["b"]));
        assert_eq!(again, ids(&["b"]));
    }
}

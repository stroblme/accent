//! A markdown or org note's rendered preview: its page in one read-only text view on the editor's
//! page, its font, gutters, zoom and column.
//!
//! The page is cut into top-level blocks on a worker (`Syntax::page`). Another note goes in by
//! batches of at most [`BATCH`] each; the same note again replaces only the blocks between the
//! first and the last that changed, so what is above and below keeps its place, its pictures and
//! the selection. A block remembers where it starts (a mark), where each of its source lines
//! starts, its anchors, its links and what Copy writes for its pictures, formulas and tables.

mod code;
mod figure;
mod find;
mod formula;
mod notebook;
mod saved;
mod sheet;
mod table;
mod text;
mod view;
mod window;

pub(crate) use figure::Drawing;
#[cfg(feature = "bench")]
pub use figure::Probe;
pub use saved::Search as SavedSearch;
pub(crate) use sheet::{Draw, Kind, Para, Target};
pub(crate) use table::{SheetCell, SheetTable, widths};
pub(crate) use text::callout_icon;
pub(crate) use view::{Boxed, Decor, Line, Room, boxes};

use crate::editor::{self, Flavour};
use accent_core::config::Config;
use accent_core::markdown::{self, Block, Click, Node};
use accent_core::note::Syntax;
use accent_core::notebook::Notebook;
use accent_core::search::Options;
use find::Find;
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use pulldown_cmark::{Event, Tag as Cm};
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::time::{Duration, Instant};
use text::{Facts, Href, Ink, Tags};
use view::PreviewView;

/// How long a preview out of sight is kept: short toggles and successive formulas stay warm.
pub fn idle_for() -> Duration {
    Duration::from_secs(5 * 60)
}

/// The window's image keys a preview reads: the images inverted, the diagrams whose pictures on
/// the web are drawn.
pub(crate) type Keys = Rc<RefCell<HashSet<String>>>;

/// What a page reaches in the window: assets through `resolve`, the inverted and web images'
/// keys, links through `on_open`, tags through `on_tag`, a link to a search's results through
/// `on_search`, Invert Image Colours through `on_invert`, and `search` for its saved searches.
/// One for every page of a window, a notebook's rendered cells sharing it.
#[derive(Clone)]
pub struct Wiring {
    pub resolve: std::sync::Arc<crate::assets::Resolve>,
    pub inverted: Keys,
    pub web: Keys,
    pub on_open: Rc<dyn Fn(&str)>,
    pub on_tag: Rc<dyn Fn(&str)>,
    pub on_search: Rc<dyn Fn(&str)>,
    pub on_invert: Rc<dyn Fn(&str)>,
    pub search: SavedSearch,
}

/// What a page's task boxes reach: whether a click flips one now, what flips it, and what steps
/// the note's history back (`true`) or forward for Undo and Redo over the page.
pub struct Tasks {
    pub live: Box<dyn Fn() -> bool>,
    pub flip: Flip,
    pub history: Box<dyn Fn(bool)>,
}

/// Flips a task's box, told the text the page shows and the line of the task's item.
pub type Flip = Box<dyn Fn(&str, u32)>;

/// How long one batch of a first render may hold the main loop.
const BATCH: Duration = Duration::from_millis(8);

/// The prose's size in pixels at `zoom`, in `font`.
fn font_px(font: &str, zoom: f64) -> f64 {
    let font = gtk::pango::FontDescription::from_string(font);
    let pt = match f64::from(font.size()) / f64::from(gtk::pango::SCALE) {
        pt if pt > 0.0 => pt,
        _ => 11.0,
    };
    pt * 96.0 / 72.0 * zoom
}

/// A block of the page with the footnote numbers it shows, in order: equal ones show the same.
struct Laid {
    pub block: Block<'static>,
    pub notes: Vec<usize>,
}

impl PartialEq for Laid {
    fn eq(&self, other: &Laid) -> bool {
        self.notes == other.notes && self.block.nodes == other.block.nodes
    }
}

/// Whether the render's worker panics, for a drill to see the failure page.
#[cfg(feature = "bench")]
pub static PANIC: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// `text`'s page, in the syntax `rel` is written in, its formulas read after `declared`. Footnotes
/// are numbered as pulldown-cmark's HTML writer numbers them: in the order a reference or a
/// definition first names each.
fn lay(rel: &str, text: &str, declared: &str) -> Vec<Laid> {
    #[cfg(feature = "bench")]
    if PANIC.load(std::sync::atomic::Ordering::Relaxed) {
        panic!("a panic the drill asked for");
    }
    let mut blocks = Syntax::of(rel).page(text);
    markdown::declare(&mut blocks, declared);
    numbered(blocks)
}

/// `blocks` with the footnote numbers each shows.
fn numbered(blocks: Vec<Block<'_>>) -> Vec<Laid> {
    let mut numbers: HashMap<String, usize> = HashMap::new();
    blocks
        .into_iter()
        .map(|block| {
            let mut notes = Vec::new();
            for node in &block.nodes {
                if let Node::Event(
                    Event::FootnoteReference(label) | Event::Start(Cm::FootnoteDefinition(label)),
                ) = node
                {
                    let next = numbers.len() + 1;
                    notes.push(*numbers.entry(label.to_string()).or_insert(next));
                }
            }
            Laid {
                block: block.into_static(),
                notes,
            }
        })
        .collect()
}

/// A block on show.
struct Shown {
    laid: Laid,
    /// Right gravity: text put in at its start goes before it, as a block inserted above does.
    mark: gtk::TextMark,
    facts: Facts,
}

/// The preview's state, which the view's controllers and the render's worker reach weakly.
struct Page {
    pub view: PreviewView,
    pub buffer: gtk::TextBuffer,
    pub tags: Tags,
    pub ink: Rc<Ink>,
    /// The prose's size in pixels at the zoom.
    pub px: Cell<f64>,
    pub figures: figure::Figures,
    on_open: Rc<dyn Fn(&str)>,
    on_tag: Rc<dyn Fn(&str)>,
    on_search: Rc<dyn Fn(&str)>,
    /// What answers the page's saved searches, and their blocks on show (`saved`).
    search: SavedSearch,
    saved: RefCell<Vec<Rc<saved::Block>>>,
    /// The vault changed while the page was out of sight, so its saved searches ask once shown.
    saved_dirty: Cell<bool>,
    saved_soon: crate::widgets::Debounce,
    /// The scroller a page of its own stands in; `None` for an inline page ([`Preview::inline`]).
    frame: Option<Frame>,
    /// An inline page's owner, told when a render settles and asked for an anchor in another
    /// cell; its room left and right of the text, which the owner sets as it sets its font.
    settled_hook: crate::widgets::Hook<dyn Fn()>,
    anchor_hook: crate::widgets::Hook<dyn Fn(&str)>,
    /// What its task boxes reach; a page without, a presented note's or a notebook's, leaves its
    /// boxes as they are.
    task_hook: crate::widgets::Hook<Tasks>,
    margins: Cell<(i32, i32)>,
    /// An inline page's last line break is taken out while the render is settled, so it ends with
    /// its text rather than an empty line ([`Page::trim`]).
    trimmed: Cell<bool>,
    pub zoom: Cell<f64>,
    /// The share of the view in percent, `None` under Full-Width Preview.
    column: Cell<Option<u32>>,
    /// Preferences' Preview Font, `None` the system's document font.
    prose_font: RefCell<Option<String>>,
    font: RefCell<Option<gtk::CssProvider>>,
    rises: RefCell<HashMap<i32, gtk::TextTag>>,
    shown: RefCell<Vec<Shown>>,
    /// The note and the text last asked for, which an unchanged render skips (refresh T6).
    pub note: RefCell<(String, Rc<str>)>,
    /// The operators its formulas were last read after ([`Preview::render_after`]).
    declared: RefCell<Rc<str>>,
    /// The latest render's number: an older one's worker answer, or batch, is dropped.
    generation: Cell<u64>,
    /// Whether the latest render is all in; a scroll asked before waits in `pending`.
    settled: Cell<bool>,
    /// Whether the blocks on show are a whole page, which a render can patch.
    whole: Cell<bool>,
    pending: Cell<Option<u32>>,
    /// Whether a table written now waits for the render's text ([`Page::attach`]).
    defer: Cell<bool>,
    /// The tables waiting, in the page's order.
    waiting: RefCell<VecDeque<(gtk::TextChildAnchor, gtk::Widget)>>,
    /// What a sheet ([`Preview::sheet`]) keeps; `None` for a page on screen.
    sheet: Option<sheet::Sheet>,
    /// The tags of a notebook's outputs, on a sheet the notebook is written on.
    outputs: OnceCell<notebook::Tags>,
    #[cfg(feature = "bench")]
    patched: Cell<(usize, usize)>,
}

/// The scroller a page of its own stands in, in the editor's frame (`editor/open.rs`).
struct Frame {
    clamp: adw::ClampScrollable,
    scroller: gtk::ScrolledWindow,
    /// The page, or the failure page in its place once a render's worker panicked.
    stack: gtk::Stack,
}

pub struct Preview {
    /// [`Frame::stack`], over an overlay over the scroller, with a zero-size area laid over it
    /// that reports the width the column is a share of; an inline page's view itself.
    root: gtk::Widget,
    page: Rc<Page>,
    find: Find,
}

impl Preview {
    /// A page of its own in its scroller, wired to the window by `wiring`.
    pub fn new(wiring: &Wiring) -> Preview {
        let view = PreviewView::new();
        view.set_widget_name(&editor::next_view_name());
        let clamp = adw::ClampScrollable::builder()
            .child(&view)
            .unit(adw::LengthUnit::Px)
            .build();
        let scroller = gtk::ScrolledWindow::builder()
            .hexpand(true)
            .vexpand(true)
            .child(&clamp)
            .build();
        crate::widgets::smooth_wheel(&scroller);
        let width = gtk::DrawingArea::builder()
            .can_target(false)
            .accessible_role(gtk::AccessibleRole::Presentation)
            .build();
        let overlay = gtk::Overlay::builder().child(&scroller).build();
        overlay.add_overlay(&width);
        let frame = gtk::Stack::builder()
            .transition_type(gtk::StackTransitionType::Crossfade)
            .transition_duration(crate::widgets::FADE_MS)
            .build();
        crate::loading::put(&frame, &overlay);
        let page = Page::new(
            view,
            wiring,
            Some(Frame {
                clamp,
                scroller,
                stack: frame,
            }),
            None,
        );
        width.connect_resize(glib::clone!(
            #[weak]
            page,
            move |_, _, _| page.set_clamp()
        ));
        // A reader scrolling into a render under way finds its tables in place.
        if let Some(frame) = &page.frame {
            frame
                .scroller
                .vadjustment()
                .connect_value_changed(glib::clone!(
                    #[weak]
                    page,
                    move |_| page.attach_waiting()
                ));
        }
        page.set_zoom(1.0);
        page.restyle();
        let root = page.frame.as_ref().map(|f| f.stack.clone().upcast());
        Preview {
            root: root.expect("a page of its own has its frame"),
            find: Find::new(&page),
            page,
        }
    }

    /// A page with no scroller of its own, in a notebook's rendered markdown cell: as tall as its
    /// text, its font the notebook's rule for `.accent-preview`, its margins set by
    /// [`set_margins`](Self::set_margins).
    pub fn inline(wiring: &Wiring) -> Preview {
        let view = PreviewView::new();
        view.add_css_class("accent-preview");
        let page = Page::new(view, wiring, None, None);
        page.set_zoom(1.0);
        page.restyle();
        Preview {
            root: page.view.clone().upcast(),
            find: Find::new(&page),
            page,
        }
    }
}

impl Page {
    /// The state of a page showing in `view`, standing in `frame` or inline, or a `sheet`.
    fn new(
        view: PreviewView,
        wiring: &Wiring,
        frame: Option<Frame>,
        sheet: Option<sheet::Sheet>,
    ) -> Rc<Page> {
        view.add_css_class("accent-doc");
        // A sheet's text is never shown, so no view holds it: GtkTextView lays out the text it
        // holds in idle time even when it is never shown, about 19.5 s of the 1 MB generated
        // note's 22 s.
        let buffer: gtk::TextBuffer = match &sheet {
            Some(_) => view::buffer().upcast(),
            None => view.buffer(),
        };
        if let Some(source) = buffer.downcast_ref::<sourceview5::Buffer>() {
            editor::sync_scheme(source);
        }
        let resolve = wiring.resolve.clone();
        let on_invert = wiring.on_invert.clone();
        let figures = figure::Figures::new(
            sheet.is_some(),
            &view,
            move |rel: &str| resolve(rel),
            wiring.inverted.clone(),
            wiring.web.clone(),
            move |key: &str| on_invert(key),
        );
        let page = Rc::new(Page {
            tags: Tags::new(&buffer.tag_table()),
            view,
            buffer,
            ink: Rc::default(),
            px: Cell::new(font_px(&crate::platform::document_font(), 1.0)),
            figures,
            on_open: wiring.on_open.clone(),
            on_tag: wiring.on_tag.clone(),
            on_search: wiring.on_search.clone(),
            search: wiring.search.clone(),
            saved: RefCell::default(),
            saved_dirty: Cell::new(false),
            saved_soon: crate::widgets::Debounce::new(saved::SETTLE),
            frame,
            settled_hook: Default::default(),
            anchor_hook: Default::default(),
            task_hook: Default::default(),
            margins: Cell::new((0, 0)),
            trimmed: Cell::new(false),
            zoom: Cell::new(1.0),
            column: Cell::new(None),
            prose_font: RefCell::default(),
            font: RefCell::default(),
            rises: RefCell::default(),
            shown: RefCell::default(),
            note: RefCell::new((String::new(), "".into())),
            declared: RefCell::new("".into()),
            generation: Cell::new(0),
            settled: Cell::new(true),
            whole: Cell::new(false),
            pending: Cell::new(None),
            defer: Cell::new(false),
            waiting: RefCell::default(),
            sheet,
            outputs: OnceCell::new(),
            #[cfg(feature = "bench")]
            patched: Cell::default(),
        });
        // A sheet's typesetter waits for its pictures too.
        if page.sheet.is_some() {
            let woken = Rc::downgrade(&page);
            page.figures.connect_landed(move || {
                if let Some(page) = woken.upgrade() {
                    page.wake();
                }
            });
        }
        page.view.on_width(glib::clone!(
            #[weak]
            page,
            move |_| {
                table::set_width(&page);
                saved::set_width(&page);
                figure::resize(&page);
                formula::resize(&page);
            }
        ));
        // A page out of sight while the vault changed asks its saved searches again once shown.
        page.view.connect_map(glib::clone!(
            #[weak]
            page,
            move |_| {
                if page.saved_dirty.get() {
                    saved::requery(&page);
                }
            }
        ));
        page.view.on_follow(glib::clone!(
            #[weak]
            page,
            move |href| page.follow(href)
        ));
        page.view.on_copy(glib::clone!(
            #[weak]
            page,
            #[upgrade_or]
            None,
            move || page.copy()
        ));
        page.view.connect_realize(glib::clone!(
            #[weak]
            page,
            move |_| {
                page.restyle();
            }
        ));
        wire(&page);
        page
    }
}

impl Preview {
    pub fn widget(&self) -> &gtk::Widget {
        &self.root
    }

    pub fn focus_target(&self) -> &gtk::Widget {
        self.page.view.upcast_ref()
    }

    /// The vault changed: the page's saved searches ask again once it has been still a moment.
    pub fn requery_soon(&self) {
        if self.page.saved.borrow().is_empty() {
            return;
        }
        let page = Rc::downgrade(&self.page);
        self.page.saved_soon.call(move || {
            if let Some(page) = page.upgrade() {
                saved::requery(&page);
            }
        });
    }

    /// Put `text` up, `rel` being the note it is; the same again changes nothing.
    pub fn render(&self, rel: &str, text: &str) {
        self.page.render(rel, text, "");
    }

    /// [`render`](Self::render) a part of a larger page, its formulas read after `declared`, the
    /// definitions that page makes ([`markdown::declarations`]): a notebook's cell.
    pub fn render_after(&self, rel: &str, text: &str, declared: &str) {
        self.page.render(rel, text, declared);
    }

    /// Put the notebook at `rel` up whole on a sheet, as its paper shows it (`export::paper`).
    pub(crate) fn render_notebook(&self, rel: &str, notebook: Notebook) {
        self.page.render_notebook(rel, notebook);
    }

    /// Bring source line `line` (1-based) to the top: the start of the element it is in; the
    /// first, the page's own top. Waits for a render still landing and a view not laid out yet.
    pub fn scroll_to_line(&self, line: u32) {
        self.page.scroll_to_line(line);
    }

    /// The theme's colours; whether the pictures' look changed with them.
    pub fn restyle(&self) -> bool {
        self.page.restyle()
    }

    /// The pictures recoloured, after the look changed.
    pub fn forget_images(&self) {
        figure::forget_images(&self.page);
    }

    /// The pictures of `key`, a file or a folder, read again.
    pub fn forget_image(&self, key: &str) {
        figure::forget_image(&self.page, key);
    }

    /// The document zoom, shared with the editor: its font, gutters, column and the sizes the
    /// tags measure in its pixels.
    pub fn set_zoom(&self, zoom: f64) {
        self.page.set_zoom(zoom);
    }

    /// The prose's font, Preferences' Preview Font: `None` follows the system's document font.
    /// Code keeps the monospace its tags name.
    pub fn set_font(&self, font: Option<&str>) {
        if self.page.prose_font.borrow().as_deref() != font {
            *self.page.prose_font.borrow_mut() = font.map(str::to_string);
            self.page.set_zoom(self.page.zoom.get());
        }
    }

    /// The page's width as Preferences set it: the editor's Column Width, or the whole view.
    pub fn set_column(&self, config: &Config) {
        let column = crate::export::css::column(config);
        if self.page.column.replace(column) != column {
            self.page.set_clamp();
        }
    }

    pub fn find(&self, text: &str, options: Options) {
        self.find.find(text, options);
    }

    pub fn find_next(&self) {
        self.find.next();
    }

    pub fn find_previous(&self) {
        self.find.previous();
    }

    pub fn find_clear(&self) {
        self.find.clear();
    }

    pub fn selected_query(&self) -> Option<String> {
        self.find.selected_query()
    }

    pub fn connect_found(&self, f: impl Fn(&str) + 'static) {
        self.find.connect_found(f);
    }

    /// Whether the latest render is all in.
    pub fn settled(&self) -> bool {
        self.page.settled.get()
    }

    pub fn buffer(&self) -> gtk::TextBuffer {
        self.page.buffer.clone()
    }

    /// An inline page's view.
    pub fn text_view(&self) -> gtk::TextView {
        self.page.view.clone().upcast()
    }

    /// An inline page's room around its text: `left` and `right` of it, and above and below.
    pub fn set_margins(&self, left: i32, right: i32, top: i32, bottom: i32) {
        self.page.margins.set((left, right));
        self.page.view.set_top_margin(top);
        self.page.view.set_bottom_margin(bottom);
        self.page.set_zoom(self.page.zoom.get());
    }

    /// Call `f` each time a render has all gone in.
    pub fn connect_settled(&self, f: impl Fn() + 'static) {
        self.page.settled_hook.set(Rc::new(f));
    }

    /// Hand a link to an anchor (`#heading`) to `f`, where an inline page's owner finds it in
    /// another cell, rather than looking for it on the page alone.
    pub fn connect_anchor(&self, f: impl Fn(&str) + 'static) {
        self.page.anchor_hook.set(Rc::new(f));
    }

    /// Hand a click on a task's box to `tasks`, which flips it in the note; the pointer over a
    /// box is a hand while `tasks` says a click flips it.
    pub fn connect_tasks(&self, tasks: Tasks) {
        self.page.task_hook.set(Rc::new(tasks));
    }

    /// Where source line `line` (1-based) shows: the start of the element it is in, the page's
    /// start above every block.
    pub fn iter_of_line(&self, line: u32) -> gtk::TextIter {
        (self.page.iter_of_line(line)).map_or(self.page.buffer.start_iter(), |(at, _)| at)
    }
}

impl Drop for Preview {
    /// Take the font rule off the display and free the view, as a closed editor tab does; an
    /// answer from the worker for it finds nothing to land in.
    fn drop(&mut self) {
        let page = &self.page;
        page.generation.set(page.generation.get() + 1);
        if let (Some(display), Some(provider)) =
            (gdk::Display::default(), page.font.borrow_mut().take())
        {
            gtk::style_context_remove_provider_for_display(&display, &provider);
        }
        editor::release(page.view.upcast_ref());
    }
}

impl Page {
    /// The text's width, which a table may not widen: less the pixel GtkTextView keeps at each
    /// line's end for the cursor (`SPACE_FOR_CURSOR`), by which a table as wide as the rest
    /// widened the page. Before the view is laid out, the column's cap.
    fn text_width(&self) -> i32 {
        if let Some(sheet) = &self.sheet {
            return sheet.width;
        }
        let column = match (self.view.width(), &self.frame) {
            (0, Some(frame)) => frame
                .clamp
                .maximum_size()
                .min(frame.scroller.width().max(600)),
            (0, None) => 600,
            (width, _) => width,
        };
        (column - self.view.left_margin() - self.view.right_margin() - 1).max(1)
    }

    /// The tag that lowers a paintable `descent` pixels, so its baseline is the line's: GTK puts
    /// a paintable's bottom on the baseline.
    fn rise(&self, descent: i32) -> gtk::TextTag {
        self.rises
            .borrow_mut()
            .entry(descent)
            .or_insert_with(|| {
                let tag = gtk::TextTag::builder()
                    .rise(-descent * gtk::pango::SCALE)
                    .build();
                self.buffer.tag_table().add(&tag);
                tag
            })
            .clone()
    }

    fn set_clamp(&self) {
        let Some(frame) = &self.frame else {
            return;
        };
        let max = match self.column.get() {
            Some(percent) => editor::column_max(frame.scroller.width(), percent, self.zoom.get()),
            None => i32::MAX / 4,
        };
        frame.clamp.set_maximum_size(max);
        frame.clamp.set_tightening_threshold(max * 3 / 4);
    }

    /// The zoom, and the font and margins at it: a page of its own installs its font rule and
    /// takes the editor's margins, while an inline page's owner sets both.
    fn set_zoom(&self, zoom: f64) {
        if let Some(frame) = &self.frame {
            crate::widgets::stop_coasting(&frame.scroller);
        }
        self.zoom.set(zoom);
        let font = self.prose_font.borrow().clone();
        let font = font.unwrap_or_else(crate::platform::document_font);
        match self.frame {
            Some(_) => {
                editor::set_margins(self.view.upcast_ref(), zoom);
                let name = self.view.widget_name();
                let note = Flavour::Note(Syntax::Markdown);
                editor::install_font(&self.font, note, Some(&font), zoom, &name);
            }
            None => {
                let (left, right) = self.margins.get();
                self.view.set_left_margin(left);
                self.view.set_right_margin(right);
            }
        }
        editor::refont(&self.view);
        self.px.set(font_px(&font, zoom));
        self.tags
            .resize(self.px.get(), self.view.left_margin(), &self.context());
        self.set_clamp();
        text::resize(self);
        table::set_width(self);
        figure::resize(self);
        formula::resize(self);
    }

    /// What the tags measure their font in: a sheet's own context, else the view's.
    fn context(&self) -> gtk::pango::Context {
        match &self.sheet {
            Some(sheet) => sheet.context.clone(),
            None => self.view.pango_context(),
        }
    }

    fn restyle(&self) -> bool {
        let style = adw::StyleManager::default();
        let (fg, page, accent) = match &self.sheet {
            // Paper's white and dark ink whatever the theme, the links in the accent as the HTML
            // page has them (`export::css`).
            Some(_) => {
                let (bg, fg) = crate::theme::paper();
                let bg = gdk::RGBA::parse(bg).unwrap_or(gdk::RGBA::WHITE);
                (fg, bg, style.accent_color_rgba())
            }
            None => (
                self.view.color(),
                crate::highlight::page(style.is_dark()),
                crate::highlight::text_accent(),
            ),
        };
        self.ink.fg.set(fg);
        self.ink.page.set(page);
        self.ink.accent.set(accent);
        self.tags.restyle(&self.ink);
        self.view.set_decor(Decor {
            code: self.tags.codeblock.clone(),
            quote: self.tags.quote.clone(),
            callout: self.tags.callout.clone(),
            rule: self.tags.rule.clone(),
            gap: self.tags.gap.clone(),
            fence_top: self.tags.fence_top.clone(),
            fence_bottom: self.tags.fence_bottom.clone(),
            callout_end: self.tags.callout_end.clone(),
            surface: crate::theme::at(fg, 0.07),
            accent,
            line: crate::theme::at(fg, 0.15),
        });
        if let Some(source) = self.buffer.downcast_ref::<sourceview5::Buffer>() {
            editor::sync_scheme(source);
        }
        code::restyle(self);
        table::restyle(self);
        figure::restyle(self)
    }

    fn render(self: &Rc<Self>, rel: &str, text: &str, declared: &str) {
        let another = {
            let note = self.note.borrow();
            if note.0 == rel && &*note.1 == text && &**self.declared.borrow() == declared {
                return;
            }
            note.0 != rel
        };
        let source: Rc<str> = text.into();
        *self.note.borrow_mut() = (rel.to_string(), source.clone());
        self.declared.replace(declared.into());
        let (rel, text, declared) = (rel.to_string(), text.to_string(), declared.to_string());
        self.lay_out(another, source, move || lay(&rel, &text, &declared));
    }

    /// A notebook's page on a sheet: its cells' blocks (`Notebook::page`), as another note.
    fn render_notebook(self: &Rc<Self>, rel: &str, notebook: Notebook) {
        *self.note.borrow_mut() = (rel.to_string(), "".into());
        self.lay_out(true, "".into(), move || numbered(notebook.page()));
    }

    /// The blocks `lay` makes on a worker put up as `source`'s: written afresh for `another`
    /// note, else patched over what is shown.
    fn lay_out(
        self: &Rc<Self>,
        another: bool,
        source: Rc<str>,
        lay: impl FnOnce() -> Vec<Laid> + Send + 'static,
    ) {
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        self.settled.set(false);
        let page = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let laid = crate::work::caught("preview page", lay).await;
            let Some(page) = page.upgrade() else {
                return;
            };
            if page.generation.get() != generation {
                return;
            }
            let laid = match laid {
                Ok(laid) => laid,
                Err(why) => return page.fail(&why),
            };
            if let Some(frame) = &page.frame {
                crate::loading::show(&frame.stack);
            }
            page.untrim();
            match another || !page.whole.get() {
                true => page.show(laid, source, generation),
                false => {
                    page.patch(laid, &source);
                    page.settle();
                }
            }
        });
    }

    /// The render's worker panicked: the failure page in the page's place, saying what the panic
    /// said, as a file that fails to load does (DESIGN.md, Loading). Retry renders the note again,
    /// and so does any render of it, which takes the failure page down once it goes through.
    ///
    /// An inline page shows its source as plain text instead, having no room for a failure page.
    fn fail(self: &Rc<Self>, why: &str) {
        let Some(frame) = &self.frame else {
            if let Some(sheet) = &self.sheet {
                sheet.failed.replace(Some(why.to_string()));
            }
            tracing::warn!("preview: cannot render a cell: {why}");
            let text = self.note.borrow().1.clone();
            self.clear();
            self.buffer.set_text(&text);
            return self.settle();
        };
        let (rel, text) = self.note.replace((String::new(), "".into()));
        let declared = self.declared.borrow().clone();
        let title = format!("Cannot Preview {}", crate::doc::file_name(&rel));
        let page = Rc::downgrade(self);
        let why = crate::loading::sentence(why);
        crate::loading::failed(&frame.stack, &title, &why, move || {
            if let Some(page) = page.upgrade() {
                page.render(&rel, &text, &declared);
            }
        });
    }

    fn clear(&self) {
        for shown in self.shown.borrow_mut().drain(..) {
            self.buffer.delete_mark(&shown.mark);
        }
        self.buffer.set_text("");
        self.trimmed.set(false);
        self.defer.set(false);
        self.waiting.borrow_mut().clear();
        self.saved.borrow_mut().clear();
    }

    /// An inline page's last line break out, which every block ends with: a page of its own ends
    /// in an empty line nobody sees, a cell would show it as room under its text.
    fn trim(&self) {
        let mut end = self.buffer.end_iter();
        let mut last = end;
        if !self.trimmed.get() && last.backward_char() && last.char() == '\n' {
            self.buffer.delete(&mut last, &mut end);
            self.trimmed.set(true);
        }
    }

    /// The line break [`trim`](Self::trim) took out back, before a render writes the page.
    fn untrim(&self) {
        if self.trimmed.replace(false) {
            self.buffer.insert(&mut self.buffer.end_iter(), "\n");
        }
    }

    /// Another note: the view cleared, then `laid` put in from the top by batches.
    fn show(self: &Rc<Self>, laid: Vec<Laid>, source: Rc<str>, generation: u64) {
        self.clear();
        self.whole.set(false);
        if let Some(frame) = &self.frame {
            frame.scroller.vadjustment().set_value(0.0);
        }
        let mut laid = laid.into_iter().peekable();
        let mut first = true;
        let page = Rc::downgrade(self);
        glib::idle_add_local(move || {
            let Some(page) = page.upgrade().filter(|p| p.generation.get() == generation) else {
                return glib::ControlFlow::Break;
            };
            let started = Instant::now();
            if !page.defer.get() && page.attach_some(started) {
                return glib::ControlFlow::Continue;
            }
            let mut end = page.buffer.end_iter();
            while started.elapsed() < BATCH {
                let Some(next) = laid.next() else { break };
                let shown = page.write(&mut end, next, &source);
                page.shown.borrow_mut().push(shown);
            }
            if laid.peek().is_some() {
                if std::mem::take(&mut first) {
                    page.defer.set(true);
                }
                return glib::ControlFlow::Continue;
            }
            page.defer.set(false);
            if page.attach_some(started) {
                return glib::ControlFlow::Continue;
            }
            page.whole.set(true);
            page.settle();
            glib::ControlFlow::Break
        });
    }

    /// Put `widget` in the view at `anchor`, or once the render's text is all in.
    ///
    /// GTK goes over every widget of a text view on each frame and on each stretch of text it
    /// measures, so a table put in at once costs every frame of the render after it (ISSUES.md).
    /// The first batch's, on the screen the reader sees first, go in at once; the rest by batches
    /// after the text, the text below them, out of sight, moving down, or all at once when the
    /// reader scrolls meanwhile.
    fn attach(&self, widget: &gtk::Widget, anchor: &gtk::TextChildAnchor) {
        match self.defer.get() {
            true => (self.waiting.borrow_mut()).push_back((anchor.clone(), widget.clone())),
            false => self.put(widget, anchor),
        }
    }

    /// Put waiting tables in until `started` is a batch ago; whether some still wait.
    fn attach_some(&self, started: Instant) -> bool {
        while started.elapsed() < BATCH {
            let Some((anchor, widget)) = self.waiting.borrow_mut().pop_front() else {
                return false;
            };
            self.put(&widget, &anchor);
        }
        !self.waiting.borrow().is_empty()
    }

    /// Every waiting table in, and the render's next ones at once.
    fn attach_waiting(&self) {
        self.defer.set(false);
        loop {
            let next = self.waiting.borrow_mut().pop_front();
            let Some((anchor, widget)) = next else { break };
            self.put(&widget, &anchor);
        }
    }

    fn put(&self, widget: &gtk::Widget, anchor: &gtk::TextChildAnchor) {
        if !anchor.is_deleted() {
            self.view.add_child_at_anchor(widget, anchor);
            // Measured here, within the batch, rather than in the next frame's layout.
            widget.preferred_size();
        }
    }

    fn write(&self, at: &mut gtk::TextIter, laid: Laid, source: &str) -> Shown {
        let source = source.get(laid.block.bytes.clone()).unwrap_or_default();
        let (mark, facts) = text::write(self, at, &laid, source);
        Shown { laid, mark, facts }
    }

    /// The same note again: the blocks before the first and after the last changed one stay;
    /// only the ones between are written anew.
    fn patch(&self, new: Vec<Laid>, source: &str) {
        let mut shown = self.shown.borrow_mut();
        let prefix = shown
            .iter()
            .zip(&new)
            .take_while(|(s, n)| s.laid == **n)
            .count();
        let room = shown.len().min(new.len()) - prefix;
        let suffix = (shown.iter().rev().zip(new.iter().rev()))
            .take(room)
            .take_while(|(s, n)| s.laid == **n)
            .count();
        let at = |i: usize| match shown.get(i) {
            Some(s) => self.buffer.iter_at_mark(&s.mark),
            None => self.buffer.end_iter(),
        };
        let (mut start, mut end) = (at(prefix), at(shown.len() - suffix));
        self.buffer.delete(&mut start, &mut end);
        let old = shown.len() - suffix;
        for gone in shown.drain(prefix..old) {
            self.buffer.delete_mark(&gone.mark);
        }
        let written = new.len() - suffix - prefix;
        let mut new = new.into_iter().skip(prefix);
        let added: Vec<Shown> = new
            .by_ref()
            .take(written)
            .map(|laid| self.write(&mut start, laid, source))
            .collect();
        shown.splice(prefix..prefix, added);
        if let Some(next) = shown.get(prefix + written) {
            text::collapse_margin(self, &self.buffer.iter_at_mark(&next.mark));
        }
        // The blocks below keep their text but not their place in the note.
        for (s, n) in shown[prefix + written..].iter_mut().zip(new) {
            s.laid.block.lines = n.block.lines;
            s.laid.block.bytes = n.block.bytes;
        }
        #[cfg(feature = "bench")]
        self.patched.set((prefix + suffix, written));
    }

    /// The render is in, its code coloured from here. A scroll asked meanwhile goes from an idle:
    /// GTK measures the text put in from an idle of a higher priority, so the place is measured,
    /// not estimated.
    fn settle(self: &Rc<Self>) {
        self.settled.set(true);
        code::settled();
        if self.frame.is_none() && self.sheet.is_none() {
            text::collapse_top(self);
            self.trim();
        }
        self.wake();
        if let Some(hook) = self.settled_hook.get() {
            hook();
        }
        if self.pending.get().is_none() {
            return;
        }
        let page = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            if let Some(page) = page.upgrade()
                && let Some(line) = page.pending.take()
            {
                page.scroll_to_line(line);
            }
        });
    }

    fn scroll_to_line(self: &Rc<Self>, line: u32) {
        if !self.settled.get() || self.view.height() == 0 {
            let first = self.pending.replace(Some(line)).is_none();
            if self.settled.get() && first {
                self.when_laid_out();
            }
            return;
        }
        let at = self.iter_of_line(line).filter(|(_, top)| !top);
        self.jump(at.map(|(at, _)| at));
    }

    /// Where source line `line` (1-based) shows: the start of the element it is in, and whether
    /// that is the page's first element, whose top is the page's own. `None` above every block.
    fn iter_of_line(&self, line: u32) -> Option<(gtk::TextIter, bool)> {
        let shown = self.shown.borrow();
        match shown.partition_point(|s| s.laid.block.lines.start <= line) {
            0 => None,
            i => {
                let s = &shown[i - 1];
                let within = line - s.laid.block.lines.start;
                let first = s.facts.lines.first().map_or(0, |l| l.1);
                let offset = (s.facts.lines.iter().rev())
                    .find(|(at, _)| *at <= within)
                    .map_or(first, |l| l.1);
                let start = self.buffer.iter_at_mark(&s.mark).offset();
                let top = i == 1 && offset <= first;
                Some((self.buffer.iter_at_offset(start + offset), top))
            }
        }
    }

    /// Scroll once the view is laid out, from an idle after its first frame, as the editor's
    /// `Tab::scroll_to_caret` waits.
    fn when_laid_out(self: &Rc<Self>) {
        let page = Rc::downgrade(self);
        self.view.add_tick_callback(move |view, _| {
            if view.height() == 0 {
                return glib::ControlFlow::Continue;
            }
            let page = page.clone();
            glib::idle_add_local_once(move || {
                if let Some(page) = page.upgrade()
                    && let Some(line) = page.pending.take()
                {
                    page.scroll_to_line(line);
                }
            });
            glib::ControlFlow::Break
        });
    }

    /// Put `at` at the top of the view at once, or the page's top for `None` (spike, gate G3).
    ///
    /// Not `scroll_to_mark`: it eases there from a place worked out before GTK measured the lines
    /// above, landing thousands of pixels off in a long note and painting every screen on the
    /// way. Set at once, the line is the view's first paragraph, which GTK keeps in place while
    /// it measures the rest; a wheel's easing under way gives way to it.
    fn jump(&self, at: Option<gtk::TextIter>) {
        let Some(frame) = &self.frame else {
            return;
        };
        let vadj = frame.scroller.vadjustment();
        let Some(at) = at else {
            return vadj.set_value(vadj.lower());
        };
        let below = self.view.iter_location(&at).y() - self.view.visible_rect().y();
        let wanted = vadj.value() + f64::from(below);
        // The adjustment learns how tall text just put in is only at the next allocation; until
        // then a place in it lies past the adjustment's end, which would clamp the value short.
        let upper = vadj.upper().max(wanted + vadj.page_size());
        vadj.configure(
            wanted,
            vadj.lower(),
            upper,
            vadj.step_increment(),
            vadj.page_increment(),
            vadj.page_size(),
        );
    }

    /// The anchor `id` names (a heading's slug, a block id, a footnote), at once, with no Back.
    fn scroll_to_id(&self, id: &str) {
        let at = self.shown.borrow().iter().find_map(|s| {
            let (_, offset) = s.facts.ids.iter().find(|(name, _)| name == id)?;
            Some(self.buffer.iter_at_mark(&s.mark).offset() + offset)
        });
        if let Some(offset) = at {
            self.jump(Some(self.buffer.iter_at_offset(offset)));
        }
    }

    /// The block holding character `offset`, and `offset` within it.
    fn block_at(&self, offset: i32) -> Option<(usize, i32)> {
        let shown = self.shown.borrow();
        let start = |s: &Shown| self.buffer.iter_at_mark(&s.mark).offset();
        let i = shown
            .partition_point(|s| start(s) <= offset)
            .checked_sub(1)?;
        Some((i, offset - start(&shown[i])))
    }

    fn href_at(&self, offset: i32) -> Option<Href> {
        let (i, within) = self.block_at(offset)?;
        let shown = self.shown.borrow();
        let (_, href) = shown[i]
            .facts
            .links
            .iter()
            .find(|(range, _)| range.contains(&within))?;
        Some(href.clone())
    }

    /// The line of the task whose box is character `offset`, where a click flips it: its
    /// [`Tasks`] say so, and the page shows the note's latest text, all of it in.
    fn task_at(&self, offset: i32) -> Option<u32> {
        let tasks = self.task_hook.get()?;
        if !(tasks.live)() || !self.settled.get() {
            return None;
        }
        let (i, within) = self.block_at(offset)?;
        let shown = self.shown.borrow();
        let s = &shown[i];
        let (_, line) = s.facts.tasks.iter().find(|(at, _)| *at == within)?;
        Some(s.laid.block.lines.start + line)
    }

    /// Flip the box of the task on line `line` of the note, in the text the page shows.
    fn flip(&self, line: u32) {
        let text = self.note.borrow().1.clone();
        if let Some(tasks) = self.task_hook.get().filter(|tasks| (tasks.live)()) {
            (tasks.flip)(&text, line);
        }
    }

    /// Where `href` goes on paper: out of the vault, or to an anchor on the page; `None` for the
    /// rest, which paper shows as the preview does but links nowhere (DESIGN.md, Preview).
    fn paper_target(&self, href: &Href) -> Option<Target> {
        let (click, uri) = self.route(href);
        match click {
            Click::Leave => Some(Target::Uri(uri)),
            Click::Scroll => uri
                .split_once('#')
                .map(|(_, id)| Target::Anchor(markdown::percent_decode(id))),
            _ => None,
        }
    }

    /// Where `href` goes, by `markdown::click` as on Android: a vault file or wikilink to
    /// `on_open`, a tag to `on_tag`, a search to `on_search`, a place on the page scrolled to,
    /// the web to the system.
    fn route(&self, href: &Href) -> (Click, String) {
        match href {
            Href::Open(target) => (Click::Open(target.clone()), target.clone()),
            Href::Tag(name) => (Click::Tag(name.clone()), name.clone()),
            // Followed as Go to Definition follows it, which the vault's address would not.
            Href::Url(dest)
                if let Some(out) = markdown::outside_href(&self.note.borrow().0, dest) =>
            {
                (Click::Open(out.clone()), out)
            }
            Href::Url(dest) => {
                let base = markdown::base_uri(&self.note.borrow().0);
                match glib::Uri::resolve_relative(Some(&base), dest, glib::UriFlags::NONE) {
                    Ok(uri) => (markdown::click(&uri, &base), uri.to_string()),
                    Err(_) => (Click::Nowhere, dest.clone()),
                }
            }
        }
    }

    fn follow(&self, href: &Href) {
        let (click, uri) = self.route(href);
        match click {
            Click::Open(target) => (self.on_open)(&target),
            Click::Tag(name) => (self.on_tag)(&name),
            Click::Search(query) => (self.on_search)(&query),
            Click::Task(line) => self.flip(line),
            Click::Scroll => {
                if let Some((_, id)) = uri.split_once('#') {
                    let id = markdown::percent_decode(id);
                    match self.anchor_hook.get() {
                        Some(hook) => hook(&id),
                        None => self.scroll_to_id(&id),
                    }
                }
            }
            // A `file:` URL goes to the window, which shows a folder in its Files pane.
            Click::Leave if uri.starts_with("file:") => (self.on_open)(&uri),
            Click::Leave => {
                let parent = self.view.root().and_downcast::<gtk::Window>();
                gtk::UriLauncher::new(&uri).launch(
                    parent.as_ref(),
                    gio::Cancellable::NONE,
                    |result| {
                        if let Err(e) = result {
                            tracing::warn!("preview: cannot open link: {e}");
                        }
                    },
                );
            }
            Click::Nowhere => tracing::debug!("preview: a link to nowhere: {uri}"),
        }
    }

    /// The selection as the note writes it: each picture, formula, table and task box as its
    /// source. `None` with nothing selected.
    fn copy(&self) -> Option<String> {
        let (start, end) = self.buffer.selection_bounds()?;
        let text = self.buffer.slice(&start, &end, true);
        if !text.contains('\u{fffc}') {
            return Some(text.to_string());
        }
        let (i, _) = self.block_at(start.offset())?;
        let shown = self.shown.borrow();
        let block = self.buffer.iter_at_mark(&shown[i].mark);
        let before = self
            .buffer
            .slice(&block, &start, true)
            .matches('\u{fffc}')
            .count();
        let mut sources = shown[i..]
            .iter()
            .flat_map(|s| &s.facts.objects)
            .skip(before)
            .map(|o| o.source.as_str());
        let mut out = String::with_capacity(text.len());
        for c in text.chars() {
            match c {
                '\u{fffc}' => out.push_str(sources.next().unwrap_or_default()),
                c => out.push(c),
            }
        }
        Some(out)
    }
}

/// The offset of the character at `x`, `y` of the view. By position: `iter_at_location` hands
/// back the character after the one whose right half the point is in, so a picture's right half
/// had no menu items.
fn offset_at(view: &PreviewView, x: f64, y: f64) -> Option<i32> {
    let (bx, by) = view.window_to_buffer_coords(gtk::TextWindowType::Widget, x as i32, y as i32);
    view.iter_at_position(bx, by).map(|(at, _)| at.offset())
}

/// The view's input: a click on a link follows it and one on a task's box flips it, the pointer
/// over either is a hand, Space pages, Undo and Redo step the note's history while its boxes are
/// live, and the menu offers Copy and Select All (refresh T7).
fn wire(page: &Rc<Page>) {
    let view = &page.view;
    let click = gtk::GestureClick::builder().button(1).build();
    click.connect_released(glib::clone!(
        #[weak]
        page,
        move |gesture, _, x, y| {
            // A drag that selected text is no click on a link.
            if page.buffer.has_selection() {
                return;
            }
            let Some(offset) = offset_at(&page.view, x, y) else {
                return;
            };
            if let Some(href) = page.href_at(offset) {
                gesture.set_state(gtk::EventSequenceState::Claimed);
                page.follow(&href);
            } else if let Some(line) = page.task_at(offset) {
                gesture.set_state(gtk::EventSequenceState::Claimed);
                page.flip(line);
            }
        }
    ));
    view.add_controller(click);

    let motion = gtk::EventControllerMotion::new();
    motion.connect_motion(glib::clone!(
        #[weak]
        page,
        move |_, x, y| {
            let at = offset_at(&page.view, x, y);
            let link = at.is_some_and(|o| page.href_at(o).is_some() || page.task_at(o).is_some());
            let cursor = if link { "pointer" } else { "text" };
            page.view.set_cursor_from_name(Some(cursor));
        }
    ));
    view.add_controller(motion);

    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(glib::clone!(
        #[weak]
        view,
        #[weak]
        page,
        #[upgrade_or]
        glib::Propagation::Proceed,
        move |_, key, _, state| {
            if let Some(back) = crate::multicaret::undo_or_redo(key, state) {
                let tasks = page.task_hook.get().filter(|tasks| (tasks.live)());
                return match tasks {
                    Some(tasks) => {
                        (tasks.history)(back);
                        glib::Propagation::Stop
                    }
                    None => glib::Propagation::Proceed,
                };
            }
            if key != gdk::Key::space || state.contains(gdk::ModifierType::CONTROL_MASK) {
                return glib::Propagation::Proceed;
            }
            let pages = match state.contains(gdk::ModifierType::SHIFT_MASK) {
                true => -1,
                false => 1,
            };
            view.emit_move_cursor(gtk::MovementStep::Pages, pages, false);
            glib::Propagation::Stop
        }
    ));
    view.add_controller(keys);

    let menu = gtk::GestureClick::builder()
        .button(3)
        .propagation_phase(gtk::PropagationPhase::Capture)
        .build();
    menu.connect_pressed(glib::clone!(
        #[weak]
        page,
        move |gesture, _, x, y| {
            gesture.set_state(gtk::EventSequenceState::Claimed);
            let items = gio::Menu::new();
            items.append(Some("Copy"), Some("clipboard.copy"));
            items.append(Some("Select All"), Some("selection.select-all"));
            let over = offset_at(&page.view, x, y);
            for item in over.map_or_else(Vec::new, |o| figure::menu_items(&page, o)) {
                items.append_item(&item);
            }
            let at = gdk::Rectangle::new(x as i32, y as i32, 1, 1);
            crate::widgets::popup_menu(&page.view, &items, Some(at));
        }
    ));
    view.add_controller(menu);
}

/// What a drill reads of the page.
#[cfg(feature = "bench")]
impl Preview {
    /// The failure page's title and description, while it is the one shown.
    pub fn failure(&self) -> Option<(String, String)> {
        let frame = &self.page.frame.as_ref()?.stack;
        if frame.visible_child_name().as_deref() != Some(crate::loading::FAILED) {
            return None;
        }
        let status = frame.visible_child().and_downcast::<adw::StatusPage>()?;
        Some((status.title().into(), status.description()?.into()))
    }

    /// Each task box's line and its middle, in the window's coordinates, where a click flips it.
    pub fn boxes(&self) -> Vec<(u32, (f64, f64))> {
        let page = &self.page;
        let shown = page.shown.borrow();
        let boxes = shown.iter().flat_map(|s| {
            let start = page.buffer.iter_at_mark(&s.mark).offset();
            let lines = s.laid.block.lines.start;
            s.facts
                .tasks
                .iter()
                .map(move |(at, line)| (lines + line, start + at))
        });
        let boxes: Vec<(u32, i32)> = boxes.collect();
        drop(shown);
        boxes
            .into_iter()
            .filter_map(|(line, offset)| Some((line, self.point_at(offset)?)))
            .collect()
    }

    /// The middle of the first `text` on the page, in the window's coordinates.
    pub fn point_of(&self, text: &str) -> Option<(f64, f64)> {
        let buffer = &self.page.buffer;
        let flags = gtk::TextSearchFlags::empty();
        let (start, _) = buffer.start_iter().forward_search(text, flags, None)?;
        self.point_at(start.offset() + text.chars().count() as i32 / 2)
    }

    /// The middle of character `offset`, in the window's coordinates.
    fn point_at(&self, offset: i32) -> Option<(f64, f64)> {
        let view = &self.page.view;
        let rect = view.iter_location(&self.page.buffer.iter_at_offset(offset));
        let (x, y) = view.buffer_to_window_coords(
            gtk::TextWindowType::Widget,
            rect.x() + rect.width() / 2,
            rect.y() + rect.height() / 2,
        );
        let window = view.root()?;
        let point = gtk::graphene::Point::new(x as f32, y as f32);
        let point = view.compute_point(&window, &point)?;
        Some((f64::from(point.x()), f64::from(point.y())))
    }

    /// Whether the page is all in and shows `text`.
    pub fn shows(&self, text: &str) -> bool {
        self.page.settled.get() && &*self.page.note.borrow().1 == text
    }

    /// The pointer's name over the page.
    pub fn cursor(&self) -> Option<String> {
        Some(self.page.view.cursor()?.name()?.into())
    }

    /// The failure page's Retry, clicked.
    pub fn retry(&self) {
        let failed =
            (self.page.frame.as_ref()).and_then(|f| f.stack.child_by_name(crate::loading::FAILED));
        let status = failed.and_downcast::<adw::StatusPage>();
        if let Some(button) = status.and_then(|s| s.child()).and_downcast::<gtk::Button>() {
            button.emit_clicked();
        }
    }

    pub fn scroll_y(&self) -> f64 {
        (self.page.frame.as_ref()).map_or(0.0, |f| f.scroller.vadjustment().value())
    }

    /// Blocks kept and written by the last patch.
    pub fn patched(&self) -> (usize, usize) {
        self.page.patched.get()
    }

    /// The pictures on the page, and how many reads they took.
    pub fn figures(&self) -> (Vec<figure::Probe>, u32) {
        (figure::probe(&self.page), figure::reads(&self.page))
    }

    /// Each formula's TeX, whether it is a display one, and its size as drawn against an inline
    /// one's.
    pub fn formulas(&self) -> Vec<(String, bool, f32)> {
        formula::probe(&self.page)
    }

    /// Each table cell's markup, the text selected in it and whether find painted it.
    pub fn cells(&self) -> Vec<(String, String, bool)> {
        table::cells(&self.page)
    }

    pub fn text_length(&self) -> i32 {
        self.page.buffer.char_count()
    }

    /// Each block: its lines, its text with every object as `[label]`, the named tags on its
    /// first character.
    pub fn blocks(&self) -> Vec<(std::ops::Range<u32>, String, Vec<String>)> {
        let page = &self.page;
        let shown = page.shown.borrow();
        (0..shown.len())
            .map(|i| {
                let start = page.buffer.iter_at_mark(&shown[i].mark);
                let end = shown.get(i + 1).map_or_else(
                    || page.buffer.end_iter(),
                    |s| page.buffer.iter_at_mark(&s.mark),
                );
                let mut labels = shown[i].facts.objects.iter().map(|o| o.label.as_str());
                let text: String = (page.buffer.slice(&start, &end, true).chars())
                    .map(|c| match c {
                        '\u{fffc}' => format!("[{}]", labels.next().unwrap_or("?")),
                        c => c.to_string(),
                    })
                    .collect();
                let mut tags: Vec<String> = (start.tags().iter())
                    .filter_map(|t| t.name().map(|n| n.to_string()))
                    .collect();
                tags.sort();
                (shown[i].laid.block.lines.clone(), text, tags)
            })
            .collect()
    }

    /// The text of the line at the top of the view.
    pub fn top_line(&self) -> String {
        let view = &self.page.view;
        let (start, _) = view.line_at_y(view.visible_rect().y());
        let mut end = start;
        end.forward_to_line_end();
        self.page.buffer.slice(&start, &end, true).to_string()
    }

    /// Every link's text and where a click on it goes: `open`, `tag`, `search`, `scroll`, `leave`
    /// or `nowhere`, and the address.
    pub fn links(&self) -> Vec<(String, String)> {
        let page = &self.page;
        let shown = page.shown.borrow();
        let mut out = Vec::new();
        for s in shown.iter() {
            let start = page.buffer.iter_at_mark(&s.mark).offset();
            for (range, href) in &s.facts.links {
                let at = |o: i32| page.buffer.iter_at_offset(start + o);
                let text = page.buffer.slice(&at(range.start), &at(range.end), true);
                let (click, uri) = page.route(href);
                let kind = match click {
                    Click::Open(_) => "open",
                    Click::Tag(_) => "tag",
                    Click::Search(_) => "search",
                    Click::Task(_) => "task",
                    Click::Scroll => "scroll",
                    Click::Leave => "leave",
                    Click::Nowhere => "nowhere",
                };
                out.push((text.to_string(), format!("{kind} {uri}")));
            }
        }
        out
    }

    /// Follow the first link to `tag`'s notes, as a click on it would; whether there was one.
    pub fn follow_tag(&self, tag: &str) -> bool {
        self.follow_first(Href::Tag(tag.to_string()))
    }

    /// Follow the first link to the address `dest`, as a click on it would; whether there was one.
    pub fn follow_url(&self, dest: &str) -> bool {
        self.follow_first(Href::Url(dest.to_string()))
    }

    fn follow_first(&self, href: Href) -> bool {
        let found = (self.page.shown.borrow().iter())
            .any(|s| s.facts.links.iter().any(|(_, h)| *h == href));
        if found {
            self.page.follow(&href);
        }
        found
    }

    /// Each saved search on the page: its query and its rows, a row's labels joined by `|`.
    pub fn saved(&self) -> Vec<(String, Vec<String>)> {
        saved::probe(&self.page)
    }

    /// Select All and what Copy writes for it.
    pub fn copy_all(&self) -> String {
        let (start, end) = self.page.buffer.bounds();
        self.page.buffer.select_range(&start, &end);
        let text = self.page.copy().unwrap_or_default();
        let at = self.page.buffer.start_iter();
        self.page.buffer.place_cursor(&at);
        text
    }
}

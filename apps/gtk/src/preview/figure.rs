//! Pictures in the page: a vault image (`![[cat.png]]`), a diagram's page (`![[flow.drawio]]`),
//! a markdown or an HTML image. Each is a [`Figure`] in the text, loaded as its tab shows the
//! file: through the asset resolver, which holds it to the vault (refresh N12), on a worker, and
//! recoloured as the theme and Preferences say (`look`). A picture on the web is never fetched:
//! its alt text stands in, dimmed. Over a picture the menu offers Copy Image and Invert Image
//! Colours.
//!
//! What is loaded is kept by the address the page names it with, so a block written again shows
//! its pictures at once, and a new look recolours each from the file as decoded.

use super::Keys;
use super::Page;
use super::text::{Href, Ink, Object, Writer};
use crate::assets::{self, Resolve};
use crate::diagram::files::Files;
use crate::diagram::render;
use crate::look::{self, Look};
use accent_core::markdown::{self, percent_encode};
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, gio, glib, graphene, gsk};
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

/// The side of the sign a picture that cannot be shown leaves, in pixels at zoom 1.
const MISSING: f64 = 16.0;

pub(super) fn image(w: &mut Writer, target: &str) {
    let uri = format!("accent://file/{}", percent_encode(target));
    picture(w, &uri, target, format!("![[{target}]]"), "image");
}

/// A diagram's page, inside the link a click follows to that page.
pub(super) fn diagram(w: &mut Writer, target: &str, anchor: Option<&str>) {
    let (page, href, source) = match anchor {
        Some(a) => (
            format!("?page={}", percent_encode(a)),
            format!("{target}#{a}"),
            format!("![[{target}#{a}]]"),
        ),
        None => (String::new(), target.to_string(), format!("![[{target}]]")),
    };
    let uri = format!("accent://file/{}{page}", percent_encode(target));
    w.open_link(Href::Open(href));
    picture(w, &uri, target, source, "diagram");
    w.close_link();
}

/// `![alt](dest)`, org's `[[file:x.png]]` too: `dest` is relative to the note, as a link is.
pub(super) fn markdown_image(w: &mut Writer, dest: &str, alt: &str) {
    let uri = resolved(w.page, dest);
    let name = if alt.is_empty() { dest } else { alt };
    picture(w, &uri, name, format!("![{alt}]({dest})"), "image");
}

pub(super) fn html_image(w: &mut Writer, src: &str, alt: &str) {
    let uri = resolved(w.page, src);
    let name = if alt.is_empty() { src } else { alt };
    let source = format!("<img src=\"{src}\" alt=\"{alt}\">");
    picture(w, &uri, name, source, "image");
}

/// `dest` against the note's folder (`markdown::base_uri`).
fn resolved(page: &Page, dest: &str) -> String {
    let base = markdown::base_uri(&page.note.borrow().0);
    glib::Uri::resolve_relative(Some(&base), dest, glib::UriFlags::NONE)
        .map_or_else(|_| dest.to_string(), |uri| uri.to_string())
}

/// A picture with no file behind it, a notebook's output or one a markdown cell carries: `data`
/// as the notebook stores it, a PNG's or a JPEG's base64 or an SVG's text.
pub(super) fn data(w: &mut Writer, mime: &str, data: &str) {
    let uri = match mime {
        "image/svg+xml" => format!(
            "data:{mime};base64,{}",
            glib::base64_encode(data.as_bytes())
        ),
        _ => format!("data:{mime};base64,{data}"),
    };
    shown(w, &uri, Object::new(format!("image {mime}"), String::new()));
}

/// The bytes of a picture [`data`] names, and whether they are an SVG's.
fn carried(uri: &str) -> Option<(bool, Vec<u8>)> {
    let (mime, data) = uri.strip_prefix("data:")?.split_once(";base64,")?;
    Some((mime == "image/svg+xml", glib::base64_decode(data)))
}

/// The picture at `uri`, or, for one the vault does not hold (the web's), `name` dimmed. A table
/// cell, which holds text, gets the name.
fn picture(w: &mut Writer, uri: &str, name: &str, source: String, kind: &str) {
    let page = w.page;
    if w.in_cell() || markdown::accent_file(uri).is_none() {
        w.push(&page.tags.figure);
        w.text(name);
        w.pop();
        return;
    }
    shown(w, uri, Object::new(format!("{kind} {name}"), source));
}

/// The picture at `uri` in the text, read or shown as loaded.
fn shown(w: &mut Writer, uri: &str, object: Object) {
    let page = w.page;
    let figure = Figure::new(uri, page.ink.clone());
    figure.fit(page.zoom.get(), page.text_width());
    page.figures.0.show(&figure, page);
    // A picture in a link is not underlined, as a browser underlines none.
    let link = (w.tags.iter()).position(|t| *t == page.tags.link);
    let link = link.map(|i| (i, w.tags.remove(i)));
    w.push(&page.figures.solid(page));
    w.paintable(&figure, 0, object);
    w.pop();
    if let Some((i, tag)) = link {
        w.tags.insert(i, tag);
    }
}

/// The menu's own items over the picture at `offset`, if any: Copy Image, by the picture's
/// address, and Invert Image Colours, by its file's key.
pub(super) fn menu_items(page: &Page, offset: i32) -> Vec<gio::MenuItem> {
    let figure = page.buffer.iter_at_offset(offset).paintable();
    let Some(figure) = figure.and_then(|f| f.downcast::<Figure>().ok()) else {
        return Vec::new();
    };
    let loaded = figure.imp().loaded.borrow().clone();
    let shown = loaded.filter(|l| l.shown.is_some());
    let Some(key) = shown.as_ref().and_then(|l| l.key.as_ref()) else {
        return Vec::new();
    };
    // Labelled as the palette's commands, which do the same over an image's tab.
    let item = |command, action, target: &str| {
        let item = gio::MenuItem::new(Some(crate::actions::label_of(command)), None);
        item.set_action_and_target_value(Some(action), Some(&target.to_variant()));
        item
    };
    vec![
        item("win.image-copy", "preview.copy-image", figure.uri()),
        item("win.image-invert", "preview.invert-image", key),
    ]
}

/// Whether the look the pictures are drawn in changed with the theme, which
/// [`forget_images`] then draws them in.
pub(super) fn restyle(page: &Page) -> bool {
    let look = Look::now();
    page.figures.0.look.replace(look) != look
}

/// Every picture recoloured in the look now, from the file as decoded (an SVG drawn again),
/// each shown as it was until then.
pub(super) fn forget_images(page: &Page) {
    let state = &page.figures.0;
    state.prune();
    let again: Vec<(String, Option<look::Decoded>)> = (state.loaded.borrow().iter())
        .map(|(uri, l)| {
            (
                uri.clone(),
                l.shown.as_ref().and_then(|s| s.0.original.clone()),
            )
        })
        .chain(state.loading.borrow().keys().map(|uri| (uri.clone(), None)))
        .collect();
    for (uri, original) in again {
        state.load(uri, page, original);
    }
}

/// The pictures of `key` (a file, or a folder under it) read again: it changed, came, went, moved
/// or was inverted. So are those not found or still being read whose address may name it.
pub(super) fn forget_image(page: &Page, key: &str) {
    let state = &page.figures.0;
    state.prune();
    let folder = format!("{key}/");
    let again: Vec<String> = (state.loaded.borrow().iter())
        .filter(|(uri, l)| match l.key.as_deref() {
            Some(k) => k == key || k.starts_with(&folder),
            None => may_name(uri, key),
        })
        .map(|(uri, _)| uri.clone())
        .chain(
            state
                .loading
                .borrow()
                .keys()
                .filter(|uri| may_name(uri, key))
                .cloned(),
        )
        .collect();
    for uri in again {
        state.loaded.borrow_mut().remove(&uri);
        state.load(uri, page, None);
    }
}

/// Every picture fitted to the zoom and the text's width; an SVG or a diagram drawn for another
/// zoom drawn again for this one, as an image tab draws one, and a raster reduced for a narrower
/// column read again for this one.
pub(super) fn resize(page: &Page) {
    let (zoom, width) = (page.zoom.get(), page.text_width());
    let state = &page.figures.0;
    state.need.set(need(page));
    for figure in state.live() {
        if figure.fit(zoom, width) {
            figure.invalidate_size();
        }
    }
    let loading = state.loading.borrow().clone();
    let again: Vec<String> = (state.loaded.borrow().iter())
        .filter(|(uri, l)| l.outgrown(zoom, state.need.get()) && !loading.contains_key(*uri))
        .map(|(uri, _)| uri.clone())
        .collect();
    for uri in again {
        state.load(uri, page, None);
    }
}

/// The device pixels across the text's column, which a raster wider than that is reduced to.
fn need(page: &Page) -> i32 {
    page.text_width() * page.view.scale_factor()
}

/// Whether the picture at `uri` may be the vault file `key` (or under the folder `key`) before
/// the vault has said which file it names: `![[cat.png]]` names `Attachments/cat.png` too.
fn may_name(uri: &str, key: &str) -> bool {
    let Some(rel) = markdown::accent_file(uri) else {
        return false;
    };
    let name = |p: &str| p.rsplit('/').next().unwrap_or(p).to_string();
    rel == key || rel.starts_with(&format!("{key}/")) || name(&rel) == name(key)
}

// ------------------------------------------------------------------------------------ figures

/// A picture as loaded: the vault key of its file and the copy on this disk it was read from,
/// and what it shows with what is drawn of it, `None` for no such file or one that does not read.
#[derive(Default)]
struct Loaded {
    key: Option<String>,
    path: Option<PathBuf>,
    shown: Option<(look::Shown, gdk::Paintable)>,
    /// A sheet's diagram, painted as vectors in its place.
    drawn: Option<Rc<render::Drawn>>,
    /// The zoom an SVG was drawn for.
    zoom: f64,
}

impl Loaded {
    /// A raster reduced for a narrower column than `need` device pixels.
    fn short_of(&self, need: i32) -> bool {
        let original = self.shown.as_ref().and_then(|(s, _)| s.original.as_ref());
        original.is_some_and(|d| !d.serves(need))
    }

    /// Whether it is read again for the page at `zoom` and `need`: drawn for another zoom (an
    /// SVG, a diagram) or reduced for a narrower column (a raster).
    fn outgrown(&self, zoom: f64, need: i32) -> bool {
        let drawn = self
            .shown
            .as_ref()
            .is_some_and(|(s, _)| s.original.is_none() && s.size.is_some());
        (drawn && self.zoom != zoom.max(1.0)) || self.short_of(need)
    }
}

/// How many pictures a page reads at once, the rest waiting their turn: each read holds its file
/// decoded whole until it is reduced, and GLib's pool would run about ten.
const READING: usize = 2;

/// A page's pictures: how they are found and drawn, and each one loaded, by its address.
pub(super) struct Figures(Rc<State>);

struct State {
    /// Whether the page is a sheet, whose pictures are read for paper.
    sheet: bool,
    resolve: Arc<Resolve>,
    inverted: Keys,
    web: Keys,
    /// The look the pictures were last drawn in.
    look: Cell<Look>,
    loaded: RefCell<HashMap<String, Rc<Loaded>>>,
    /// The addresses being read, each with its latest read's ticket: an earlier read lands
    /// nowhere.
    loading: RefCell<HashMap<String, u64>>,
    tickets: Cell<u64>,
    /// The reads waiting for a turn, oldest first, with their tickets, and how many run.
    queued: RefCell<VecDeque<(u64, Read, Option<look::Decoded>)>>,
    reading: Cell<usize>,
    /// The device pixels across the column now ([`need`]).
    need: Cell<i32>,
    figures: RefCell<Vec<glib::WeakRef<Figure>>>,
    /// Line height 1 for a picture or a formula: the prose's 1.6 would lead its whole height.
    solid: OnceCell<gtk::TextTag>,
    /// Told each time a read lands, which a sheet waits on.
    landed: RefCell<Option<Box<dyn Fn()>>>,
    #[cfg(feature = "bench")]
    reads: Cell<u32>,
}

impl Figures {
    /// The pictures of the page `view` shows, found through `resolve` and drawn as `inverted` and
    /// `web` say (the window's keys); Invert Image Colours hands `on_invert` a picture's key, and
    /// Copy Image puts one on `view`'s clipboard ([`State::copy`]). A `sheet`'s are read for
    /// paper: each file as it is, a raster at its own pixels and a diagram as vectors.
    pub(super) fn new(
        sheet: bool,
        view: &impl IsA<gtk::Widget>,
        resolve: impl Fn(&str) -> Option<(String, PathBuf)> + Send + Sync + 'static,
        inverted: Keys,
        web: Keys,
        on_invert: impl Fn(&str) + 'static,
    ) -> Figures {
        let invert = gio::SimpleAction::new("invert-image", Some(glib::VariantTy::STRING));
        invert.connect_activate(move |_, key| {
            if let Some(key) = key.and_then(|k| k.str()) {
                on_invert(key);
            }
        });
        let copy = gio::SimpleAction::new("copy-image", Some(glib::VariantTy::STRING));
        let actions = gio::SimpleActionGroup::new();
        actions.add_action(&invert);
        actions.add_action(&copy);
        view.insert_action_group("preview", Some(&actions));
        let state = Rc::new(State {
            sheet,
            resolve: Arc::new(resolve),
            inverted,
            web,
            look: Cell::new(Look::now()),
            loaded: RefCell::default(),
            loading: RefCell::default(),
            tickets: Cell::new(0),
            queued: RefCell::default(),
            reading: Cell::new(0),
            need: Cell::new(0),
            figures: RefCell::default(),
            solid: OnceCell::new(),
            landed: RefCell::default(),
            #[cfg(feature = "bench")]
            reads: Cell::new(0),
        });
        let view = view.upcast_ref::<gtk::Widget>().downgrade();
        let copied = Rc::downgrade(&state);
        copy.connect_activate(move |_, uri| {
            let (Some(state), Some(view)) = (copied.upgrade(), view.upgrade()) else {
                return;
            };
            if let Some(uri) = uri.and_then(|u| u.str()) {
                state.copy(uri, &view);
            }
        });
        Figures(state)
    }

    /// See [`State::solid`]; made after the page's tags, so it wins over them.
    pub(super) fn solid(&self, page: &Page) -> gtk::TextTag {
        self.0
            .solid
            .get_or_init(|| {
                let table = page.buffer.tag_table();
                let tag = gtk::TextTag::builder().line_height(1.0).build();
                table.add(&tag);
                tag.set_priority(table.size() - 1);
                tag
            })
            .clone()
    }

    /// Whether no picture is being read or waits to be.
    pub(super) fn idle(&self) -> bool {
        self.0.loading.borrow().is_empty()
    }

    /// Call `f` each time a read lands.
    pub(super) fn connect_landed(&self, f: impl Fn() + 'static) {
        self.0.landed.replace(Some(Box::new(f)));
    }
}

impl State {
    /// Show what is loaded of `figure`'s address, or read it.
    fn show(self: &Rc<Self>, figure: &Figure, page: &Page) {
        {
            let mut figures = self.figures.borrow_mut();
            // Before the list grows, so dropping the dead costs nothing in the long run.
            if figures.len() == figures.capacity() {
                figures.retain(|f| f.upgrade().is_some());
            }
            figures.push(figure.downgrade());
        }
        let uri = figure.uri();
        if let Some(loaded) = self.loaded.borrow().get(uri) {
            figure.set_loaded(loaded.clone());
            return;
        }
        if !self.loading.borrow().contains_key(uri) {
            self.load(uri.to_string(), page, None);
        }
    }

    fn live(&self) -> Vec<Figure> {
        self.figures
            .borrow()
            .iter()
            .filter_map(|f| f.upgrade())
            .collect()
    }

    /// Forget what no picture on the page shows.
    fn prune(&self) {
        let shown: HashSet<String> = self.live().iter().map(|f| f.uri().to_string()).collect();
        self.loaded
            .borrow_mut()
            .retain(|uri, _| shown.contains(uri));
    }

    /// Read `uri` for `page`'s note in the look now, from `original` where the file is decoded
    /// already, and show it in every picture of it once read.
    fn load(self: &Rc<Self>, uri: String, page: &Page, original: Option<look::Decoded>) {
        self.need.set(need(page));
        let read = match self.sheet {
            // Paper's: the file as it is, whatever the reader inverted, and every pixel of it.
            true => Read {
                look: Look::paper(),
                inverted: HashSet::new(),
                scale: 1,
                zoom: 1.0,
                fit: None,
                ..self.read(uri, page)
            },
            false => self.read(uri, page),
        };
        self.queue(read, original);
    }

    /// How the screen reads `uri` for `page`.
    fn read(&self, uri: String, page: &Page) -> Read {
        Read {
            uri,
            note: page.note.borrow().0.clone(),
            resolve: self.resolve.clone(),
            look: self.look.get(),
            inverted: self.inverted.borrow().clone(),
            web: self.web.borrow().clone(),
            scale: page.view.scale_factor(),
            zoom: page.zoom.get().max(1.0),
            fit: Some(self.need.get()),
        }
    }

    /// Give `read` a ticket and its turn.
    fn queue(self: &Rc<Self>, read: Read, original: Option<look::Decoded>) {
        let ticket = self.tickets.get() + 1;
        self.tickets.set(ticket);
        self.loading.borrow_mut().insert(read.uri.clone(), ticket);
        #[cfg(feature = "bench")]
        self.reads.set(self.reads.get() + 1);
        self.queued.borrow_mut().push_back((ticket, read, original));
        self.next();
    }

    /// Start the reads waiting, while fewer than [`READING`] run, each for the column as it is
    /// now, passing over those a later read of the same address replaced meanwhile.
    fn next(self: &Rc<Self>) {
        while self.reading.get() < READING {
            let Some((ticket, mut read, original)) = self.queued.borrow_mut().pop_front() else {
                return;
            };
            if self.loading.borrow().get(&read.uri) != Some(&ticket) {
                continue;
            }
            read.fit = read.fit.map(|_| self.need.get());
            self.reading.set(self.reading.get() + 1);
            let state = Rc::downgrade(self);
            glib::spawn_future_local(async move {
                let (uri, again) = (read.uri.clone(), read.clone());
                let loaded = read.read(original).await;
                let Some(state) = state.upgrade() else {
                    return;
                };
                state.reading.set(state.reading.get() - 1);
                state.next();
                state.land(ticket, uri, loaded, again);
            });
        }
    }

    /// Copy Image: the picture at `uri` on `view`'s clipboard as its file is, neither recoloured
    /// nor inverted, from the copy on this disk it was read from: a raster's every pixel, held
    /// whole or decoded again, and an SVG or a diagram's page drawn at the scale and zoom the page
    /// draws it at.
    fn copy(&self, uri: &str, view: &gtk::Widget) {
        let Some(loaded) = self.loaded.borrow().get(uri).cloned() else {
            return;
        };
        let (Some(key), Some(path)) = (loaded.key.clone(), loaded.path.clone()) else {
            return;
        };
        let (clipboard, scale, zoom) = (view.clipboard(), view.scale_factor(), loaded.zoom);
        if !accent_core::path::is_diagram(&key) {
            let original = loaded.shown.as_ref().and_then(|(s, _)| s.original.clone());
            // One reduced to the column has fewer pixels than its file.
            let original = original.filter(|decoded| decoded.size.is_none());
            return crate::clipboard::set_texture(&clipboard, move || {
                look::show(&path, original, Look::paper(), false, scale, zoom, None)
                    .map(|shown| shown.texture)
            });
        }
        let (page, web) = (assets::diagram_page(uri), self.web.borrow().contains(&key));
        let files = Files::new(self.resolve.clone(), &key);
        glib::spawn_future_local(async move {
            let embed = crate::diagram::embed::svg(&path, page.as_deref(), web, Some(files));
            let Some(svg) = embed.await else {
                return;
            };
            let svg = svg.to_string();
            crate::clipboard::set_texture(&clipboard, move || {
                look::show_diagram(&svg, Look::paper(), false, scale, zoom).map(|s| s.texture)
            });
        });
    }

    /// Show what the read of `ticket` found in every picture of `uri`, unless a later read
    /// replaced it, and read again (`again`) a raster reduced for a column that grew meanwhile.
    fn land(self: &Rc<Self>, ticket: u64, uri: String, loaded: Loaded, again: Read) {
        if self.loading.borrow().get(&uri) != Some(&ticket) {
            return;
        }
        self.loading.borrow_mut().remove(&uri);
        let loaded = Rc::new(loaded);
        self.loaded.borrow_mut().insert(uri.clone(), loaded.clone());
        for figure in self.live().iter().filter(|f| f.uri() == uri) {
            figure.set_loaded(loaded.clone());
            figure.invalidate_size();
        }
        if loaded.short_of(self.need.get()) {
            self.queue(again, None);
        }
        if let Some(landed) = self.landed.borrow().as_ref() {
            landed();
        }
    }
}

/// What reading a picture takes off the main thread.
#[derive(Clone)]
struct Read {
    uri: String,
    note: String,
    resolve: Arc<Resolve>,
    look: Look,
    inverted: HashSet<String>,
    web: HashSet<String>,
    scale: i32,
    zoom: f64,
    /// The device pixels across the column, which a raster is reduced to ([`look::show`]); `None`
    /// for paper, which draws a diagram as vectors too.
    fit: Option<i32>,
}

impl Read {
    /// The picture: a file's on a worker, a diagram's page drawn on the main thread as the
    /// diagram's tab draws it, then recoloured on a worker.
    async fn read(self, original: Option<look::Decoded>) -> Loaded {
        let Read {
            uri,
            note,
            resolve,
            look,
            inverted,
            web,
            scale,
            zoom,
            fit,
        } = self;
        if let Some((svg, bytes)) = carried(&uri) {
            let shown = crate::work::off_thread("picture", move || {
                look::show_bytes(&bytes, svg, look, scale, zoom).ok()
            });
            return Loaded {
                shown: shown.await.flatten().map(|(s, _)| {
                    let paintable = s.paintable();
                    (s, paintable)
                }),
                zoom,
                ..Loaded::default()
            };
        }
        let page = assets::diagram_page(&uri);
        let resolver = resolve.clone();
        let file = crate::work::off_thread("picture", move || {
            let (key, path) = assets::asset_of(&*resolve, &note, &uri)?;
            let inverted = inverted.contains(&key);
            let shown = (!accent_core::path::is_diagram(&key))
                .then(|| look::show(&path, original, look, inverted, scale, zoom, fit).ok());
            Some((key, path, inverted, shown))
        });
        let Some(Some((key, path, inverted, shown))) = file.await else {
            return Loaded {
                zoom,
                ..Loaded::default()
            };
        };
        let web = web.contains(&key);
        if fit.is_none() && shown.is_none() {
            let files = Some(Files::new(resolver, &key));
            let drawn = crate::diagram::embed::drawn(&path, page.as_deref(), web, files).await;
            return Loaded {
                key: Some(key),
                path: Some(path),
                drawn: drawn.map(Rc::new),
                zoom,
                ..Loaded::default()
            };
        }
        let shown = match shown {
            Some(shown) => shown,
            None => {
                let files = Some(Files::new(resolver, &key));
                let page = page.as_deref();
                match crate::diagram::embed::svg(&path, page, web, files).await {
                    Some(svg) => {
                        let svg = svg.to_string();
                        let drawn = crate::work::off_thread("diagram picture", move || {
                            look::show_diagram(&svg, look, inverted, scale, zoom).ok()
                        });
                        drawn.await.flatten()
                    }
                    None => None,
                }
            }
        };
        Loaded {
            key: Some(key),
            path: Some(path),
            shown: shown.map(|s| {
                let paintable = s.paintable();
                (s, paintable)
            }),
            drawn: None,
            zoom,
        }
    }
}

// ------------------------------------------------------------------------------------- figure

glib::wrapper! {
    /// A picture in the text: nothing while it is read, then the picture at its size times the
    /// zoom, no wider than the text, or a missing-image sign where there is none to show. Nothing
    /// fades in (refresh T5).
    pub struct Figure(ObjectSubclass<imp::Figure>) @implements gdk::Paintable;
}

impl Figure {
    fn new(uri: &str, ink: Rc<Ink>) -> Figure {
        let figure: Figure = glib::Object::new();
        let _ = figure.imp().uri.set(uri.to_string());
        let _ = figure.imp().ink.set(ink);
        figure
    }

    fn uri(&self) -> &str {
        self.imp().uri.get().map_or("", String::as_str)
    }

    /// Fit to `zoom` and a text `width`; whether that changed what it asks for.
    fn fit(&self, zoom: f64, width: i32) -> bool {
        self.imp().fit.replace((zoom, width)) != (zoom, width)
    }

    /// Show `loaded`, drawn again as an animation in it moves on a frame: the text redraws the
    /// figure, not what it holds.
    fn set_loaded(&self, loaded: Rc<Loaded>) {
        let imp = self.imp();
        imp.stop_following();
        if let Some((_, p)) = &loaded.shown
            && p.is::<look::Animated>()
        {
            let figure = self.downgrade();
            let handler = p.connect_invalidate_contents(move |_| {
                if let Some(figure) = figure.upgrade() {
                    figure.invalidate_contents();
                }
            });
            imp.following.replace(Some((p.clone(), handler)));
        }
        imp.loaded.replace(Some(loaded));
    }

    /// What paper draws in its place (`export::paper`).
    pub(super) fn drawing(&self) -> Drawing {
        let loaded = self.imp().loaded.borrow();
        let Some(loaded) = loaded.as_deref() else {
            return Drawing::Missing;
        };
        if let Some(drawn) = &loaded.drawn {
            return Drawing::Diagram(drawn.clone());
        }
        let svg = match (&loaded.shown, &loaded.path) {
            (None, _) => return Drawing::Missing,
            (_, Some(path)) => look::svg(path).then(|| std::fs::read(path).ok()).flatten(),
            (_, None) => carried(self.uri()).and_then(|(svg, bytes)| svg.then_some(bytes)),
        };
        match (svg, &loaded.shown) {
            (Some(bytes), _) => Drawing::Svg(glib::Bytes::from_owned(bytes)),
            (None, Some((shown, _))) => Drawing::Raster(shown.texture.clone()),
            (None, None) => Drawing::Missing,
        }
    }
}

/// What paper draws for a picture.
pub(crate) enum Drawing {
    /// A raster at its own pixels: a still, or an animation's first frame.
    Raster(gdk::Texture),
    /// An SVG's text, a file's or a notebook's picture's, drawn as vectors.
    Svg(glib::Bytes),
    /// A diagram's page, painted as vectors.
    Diagram(Rc<render::Drawn>),
    /// No such file, or one that does not read: the missing-image sign, as the screen draws it.
    Missing,
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Figure {
        pub(super) uri: OnceCell<String>,
        pub(super) ink: OnceCell<Rc<Ink>>,
        /// `None` while it is read.
        pub(super) loaded: RefCell<Option<Rc<Loaded>>>,
        /// The zoom and the text's width.
        pub(super) fit: Cell<(f64, i32)>,
        /// The animation it shows, and its handler that redraws the figure.
        pub(super) following: RefCell<Option<(gdk::Paintable, glib::SignalHandlerId)>>,
    }

    impl Figure {
        pub(super) fn stop_following(&self) {
            if let Some((paintable, handler)) = self.following.take() {
                paintable.disconnect(handler);
            }
        }

        /// Its size on the page: the picture's times the zoom, shrunk to the text's width.
        fn size(&self) -> (i32, i32) {
            let natural = match self.loaded.borrow().as_deref() {
                None => return (0, 0),
                Some(Loaded {
                    shown: Some((_, p)),
                    ..
                }) => (
                    f64::from(p.intrinsic_width()),
                    f64::from(p.intrinsic_height()),
                ),
                Some(Loaded {
                    drawn: Some(drawn), ..
                }) => (drawn.area.w, drawn.area.h),
                Some(_) => (MISSING, MISSING),
            };
            let (zoom, width) = self.fit.get();
            let (w, h) = (natural.0 * zoom, natural.1 * zoom);
            let shrink = (f64::from(width) / w).min(1.0);
            ((w * shrink).round() as i32, (h * shrink).round() as i32)
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Figure {
        const NAME: &'static str = "AccentPreviewFigure";
        type Type = super::Figure;
        type Interfaces = (gdk::Paintable,);
    }

    impl ObjectImpl for Figure {
        fn dispose(&self) {
            self.stop_following();
        }
    }

    impl PaintableImpl for Figure {
        fn intrinsic_width(&self) -> i32 {
            self.size().0
        }

        fn intrinsic_height(&self) -> i32 {
            self.size().1
        }

        fn snapshot(&self, snapshot: &gdk::Snapshot, width: f64, height: f64) {
            let Some(snapshot) = snapshot.downcast_ref::<gtk::Snapshot>() else {
                return;
            };
            let loaded = self.loaded.borrow();
            match loaded.as_deref().and_then(|l| l.shown.as_ref()) {
                // Mipmapped, so a photo shrunk to the column is not grainy, nor a reduced one
                // or an SVG drawn for the display's scale inside `Scaled`.
                Some((_, p)) => match p
                    .downcast_ref::<gdk::Texture>()
                    .cloned()
                    .or_else(|| p.downcast_ref::<look::Scaled>().map(look::Scaled::texture))
                {
                    Some(texture) => {
                        let rect = graphene::Rect::new(0.0, 0.0, width as f32, height as f32);
                        snapshot.append_scaled_texture(
                            &texture,
                            gsk::ScalingFilter::Trilinear,
                            &rect,
                        );
                    }
                    None => p.snapshot(snapshot, width, height),
                },
                None if loaded.is_some() => missing(snapshot, width, height, self.ink.get()),
                None => {}
            }
        }
    }

    /// The theme's missing-image sign, dimmed as a figure's name is.
    fn missing(snapshot: &gtk::Snapshot, width: f64, height: f64, ink: Option<&Rc<Ink>>) {
        let (Some(display), Some(ink)) = (gdk::Display::default(), ink) else {
            return;
        };
        let icon = gtk::IconTheme::for_display(&display).lookup_icon(
            "image-missing-symbolic",
            &[],
            width as i32,
            1,
            gtk::TextDirection::None,
            gtk::IconLookupFlags::empty(),
        );
        let colour = crate::highlight::dim(ink.fg.get(), ink.page.get(), 0.55);
        icon.snapshot_symbolic(snapshot, width, height, &[colour]);
    }
}

/// A picture on the page as a drill reads it: its address and vault key, whether it is being
/// read, whether it shows the file, whether that is an animation, its size, its own size at the
/// zoom and whether its size is that shrunk to the text's width now, the pixels its texture
/// holds, two of its pixels as drawn (`r,g,b`), its middle in the view's coordinates, and an
/// animation's frame on show and whether its timer runs.
#[cfg(feature = "bench")]
pub struct Probe {
    pub uri: String,
    pub key: Option<String>,
    pub pending: bool,
    pub loaded: bool,
    pub animated: bool,
    pub size: (i32, i32),
    pub natural: (i32, i32),
    pub fits: bool,
    pub pixels: (i32, i32),
    pub corner: String,
    pub centre: String,
    pub at: (i32, i32),
    pub playing: Option<(usize, bool)>,
}

/// Every picture on the page, in order.
#[cfg(feature = "bench")]
pub(super) fn probe(page: &Page) -> Vec<Probe> {
    let mut out = Vec::new();
    let mut at = page.buffer.start_iter();
    loop {
        if let Some(figure) = at.paintable().and_then(|p| p.downcast::<Figure>().ok()) {
            out.push(probed(page, &figure, &at));
        }
        if !at.forward_find_char(|c| c == '\u{fffc}', None) {
            return out;
        }
    }
}

#[cfg(feature = "bench")]
fn probed(page: &Page, figure: &Figure, at: &gtk::TextIter) -> Probe {
    let loaded = figure.imp().loaded.borrow().clone();
    let shown = loaded.as_ref().and_then(|l| l.shown.as_ref());
    let size = (figure.intrinsic_width(), figure.intrinsic_height());
    let zoomed = |n: i32| (f64::from(n) * page.zoom.get()).round() as i32;
    let natural = shown.map_or((0, 0), |(_, p)| {
        (zoomed(p.intrinsic_width()), zoomed(p.intrinsic_height()))
    });
    let fits = size.0 == natural.0.min(page.text_width());
    let pixel = |fx: f64, fy: f64| {
        let Some((shown, _)) = shown else {
            return "-".to_string();
        };
        let texture = &shown.texture;
        let mut downloader = gdk::TextureDownloader::new(texture);
        downloader.set_format(gdk::MemoryFormat::R8g8b8a8);
        let (bytes, stride) = downloader.download_bytes();
        let (w, h) = (texture.width() as usize, texture.height() as usize);
        let x = ((fx * w as f64) as usize).min(w - 1);
        let y = ((fy * h as f64) as usize).min(h - 1);
        let i = y * stride + x * 4;
        format!("{},{},{}", bytes[i], bytes[i + 1], bytes[i + 2])
    };
    // The picture's pixel (2, 2) as drawn.
    let corner = pixel(
        2.0 / f64::from(size.0.max(1)),
        2.0 / f64::from(size.1.max(1)),
    );
    let rect = page.view.iter_location(at);
    let (x, y) = page.view.buffer_to_window_coords(
        gtk::TextWindowType::Widget,
        rect.x() + rect.width() / 2,
        rect.y() + rect.height() / 2,
    );
    Probe {
        uri: figure.uri().to_string(),
        key: loaded.as_ref().and_then(|l| l.key.clone()),
        pending: page.figures.0.loading.borrow().contains_key(figure.uri()),
        loaded: shown.is_some(),
        animated: shown.is_some_and(|s| !s.0.frames.is_empty()),
        size,
        natural,
        fits,
        pixels: shown.map_or((0, 0), |(s, _)| (s.texture.width(), s.texture.height())),
        corner,
        centre: pixel(0.5, 0.5),
        at: (x, y),
        playing: shown
            .and_then(|(_, p)| p.downcast_ref::<look::Animated>())
            .map(look::Animated::playing),
    }
}

/// How many reads the page's pictures took: none for a render that shows only what it showed.
#[cfg(feature = "bench")]
pub(super) fn reads(page: &Page) -> u32 {
    page.figures.0.reads.get()
}

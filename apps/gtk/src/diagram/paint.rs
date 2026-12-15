//! Paint display lists with GSK paths, Pango labels and textures. [`Tint`] applies
//! file or theme colours; the frame transforms page units to screen coordinates.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use accent_core::recolour;
use accent_drawio::scene::{Snap, line_height, line_width, wrap_width};
use accent_drawio::{
    Align, Cap, Color, ImageSource, Join, Marks, Paint, PathCmd, Point, Prim, Rect, Run, Stroke,
};
use gtk::prelude::*;
use gtk::{cairo, gdk, glib, graphene, gsk, pango};

use super::files::{Files, is_file};
use super::geometry::Frame;
use super::render::Out;
use super::sharp::{self, Canvas, Svg, Want};
use crate::theme::gsk_matrix;
use crate::{math, theme};

/// Cached label layouts at their layout scale and decoded images, reused between frames.
#[derive(Default)]
pub struct Cache {
    /// By prim index.
    layouts: RefCell<HashMap<usize, Laid>>,
    /// By prim index, for the display list on screen: its picture's key in `decoded`, or `None`
    /// for a picture on the web not downloaded yet, or named by a path with no folder to look in.
    keys: RefCell<HashMap<usize, Option<u64>>>,
    /// By a hash of the data URI or the address, across display lists, so an edit does not
    /// decode every picture on the page again; shared with the caches [`Cache::carried`] and
    /// [`Cache::sharing`] make.
    decoded: Rc<RefCell<HashMap<u64, Decoding>>>,
    /// Where pictures are decoded for the screen, one after another, shared as `decoded` is.
    queue: sharp::Queue,
    /// Whether a picture not decoded yet is asked of the worker, drawn as its box until it lands:
    /// on the canvas (`begin`) and the Outline's thumbnails on screen (`on_screen`), not in an
    /// output or a thumbnail taken as a picture.
    deferred: Cell<bool>,
    /// Whether a picture painted since `forget` was still being decoded, so the display list is
    /// to be painted again once it lands.
    waiting: Cell<bool>,
    /// By prim index: where each label on screen was painted, for finding a label by its text.
    boxes: RefCell<HashMap<usize, Painted>>,
    /// Whether pictures on the web are drawn, from the download cache (`super::web`): the
    /// reader said Load for this diagram.
    web: Cell<bool>,
    /// Where the pictures the diagram names by a path are read, `None` where it has no folder.
    files: RefCell<Option<Files>>,
    /// The canvas's frame being painted, whose SVG pictures are drawn at its pixels (`sharp`).
    canvas: Cell<Option<Canvas>>,
    /// The copies of SVG pictures the frame asked for.
    wants: RefCell<Vec<(Rc<Svg>, Want)>>,
    /// What the page goes out as, `None` on screen: a PDF and an SVG take SVG pictures as vectors
    /// and a raster one at its own pixels, an SVG puts shapes on whole pixels as draw.io's SVG
    /// export does (`Snap::offset`), and a PNG takes SVG pictures at its pixels.
    out: Cell<Option<Out>>,
    /// The definitions the display list's formulas make, which each of them is read after
    /// (`accent_core::markdown::declarations`): the page is MathJax's page.
    declared: RefCell<Option<Rc<str>>>,
}

/// Where a label was painted, in page units: the block its text took, turned `rotation`
/// degrees about `anchor`.
#[derive(Clone, Copy)]
struct Painted {
    block: Rect,
    anchor: Point,
    rotation: f64,
}

impl Cache {
    /// A new display list is on screen: its prims are numbered afresh.
    pub fn forget(&self) {
        self.layouts.borrow_mut().clear();
        self.keys.borrow_mut().clear();
        self.boxes.borrow_mut().clear();
        self.declared.take();
        self.waiting.set(false);
    }

    /// A cache of its own for the Outline's thumbnails of the same diagram, sharing this one's
    /// pictures, so each is decoded once and held once.
    pub fn sharing(&self) -> Cache {
        Cache {
            decoded: self.decoded.clone(),
            queue: self.queue.clone(),
            ..Cache::default()
        }
    }

    /// Run `paint` for the screen, as the canvas paints: a picture not decoded yet is asked of
    /// the worker, drawn as its box until it lands and the widget painting it is drawn again.
    pub fn on_screen(&self, paint: impl FnOnce()) {
        let was = self.deferred.replace(true);
        paint();
        self.deferred.set(was);
    }

    /// Whether a picture painted since `forget` was still being decoded.
    pub fn waiting(&self) -> bool {
        self.waiting.get()
    }

    /// Read the definitions the formulas of `prims`, the display list on screen, make, unless
    /// they are known; called before its prims are painted.
    pub fn declare(&self, prims: &[Prim]) {
        if self.declared.borrow().is_some() {
            return;
        }
        let formulas = prims.iter().flat_map(|prim| match prim {
            Prim::Text { runs, .. } => runs.as_slice(),
            _ => &[],
        });
        let formulas = formulas.filter_map(|run| match run {
            Run::Math { tex, .. } => Some(tex.as_str()),
            _ => None,
        });
        let declared = accent_core::markdown::declarations(formulas);
        self.declared.replace(Some(declared.into()));
    }

    /// Reuse label and image layouts between drag-preview frames when prims retain
    /// the same cell, kind and wrapping width. This is valid only for geometry-only
    /// drags that leave cell content unchanged.
    pub fn carried(&self, old: &[Prim], new: &[Prim]) -> Cache {
        let keep = |i: usize| old.len() == new.len() && alike(&old[i], &new[i]);
        Cache {
            layouts: kept(&self.layouts, keep),
            keys: kept(&self.keys, keep),
            decoded: self.decoded.clone(),
            queue: self.queue.clone(),
            deferred: self.deferred.clone(),
            waiting: Cell::default(),
            boxes: RefCell::default(),
            web: self.web.clone(),
            files: self.files.clone(),
            canvas: Cell::default(),
            wants: RefCell::default(),
            out: self.out.clone(),
            declared: self.declared.clone(),
        }
    }

    /// Paint the SVG pictures of the canvas's frame `canvas` at its pixels, noting the copies it
    /// still lacks, and any picture not decoded yet on the worker.
    pub fn begin(&self, canvas: Canvas) {
        self.canvas.set(Some(canvas));
        self.deferred.set(true);
        self.wants.borrow_mut().clear();
    }

    /// The copies the frame lacked, as many as [`sharp::BUDGET`] holds beside those it drew, once
    /// those it did not draw are let go of.
    pub fn end(&self) -> Vec<(Rc<Svg>, Want)> {
        let mut room = sharp::BUDGET;
        if let Some(canvas) = self.canvas.get() {
            let decoded = self.decoded.borrow();
            for svg in decoded.values().filter_map(Decoding::svg) {
                svg.sweep(canvas.frame);
                room -= svg.held(canvas.frame);
            }
        }
        let wants = self.wants.take().into_iter();
        wants
            .filter(|(_, want)| {
                room -= want.pixels();
                room >= 0.0
            })
            .collect()
    }

    /// The copies of the SVG pictures decoded, for a drill.
    #[cfg(feature = "bench")]
    pub fn svg_copies(&self) -> Vec<Want> {
        let decoded = self.decoded.borrow();
        let svgs = decoded.values().filter_map(Decoding::svg);
        svgs.flat_map(|svg| svg.copies()).collect()
    }

    /// How many pictures of the display list on screen are drawn, for a drill.
    #[cfg(feature = "bench")]
    pub fn pictures_drawn(&self) -> usize {
        let decoded = self.decoded.borrow();
        let keys = self.keys.borrow();
        let drawn = |key: &&u64| matches!(decoded.get(key), Some(Decoding::Done(Some(_))));
        keys.values().flatten().filter(drawn).count()
    }

    /// Paint the page as it goes `out` rather than for the screen.
    pub fn set_out(&self, out: Out) {
        self.out.set(Some(out));
    }

    /// How far right and down `snap` puts its shape on `frame`'s whole pixels, in content units.
    fn over(&self, snap: Option<Snap>, frame: &Frame) -> f64 {
        let svg = self.out.get() == Some(Out::Svg);
        let over = snap.map_or(0.0, |s| s.offset(frame.pixels, svg));
        over * frame.scale / frame.pixels
    }

    /// Draw pictures on the web from the download cache, or not at all (their boxes on screen).
    pub fn set_web(&self, on: bool) {
        self.web.set(on);
    }

    /// Read the pictures the diagram names by a path through `files`, or draw none of them (their
    /// boxes on screen).
    pub fn set_files(&self, files: Option<Files>) {
        self.files.replace(files);
    }

    /// Hit-test the topmost unlocked label by its painted text. Edge labels have
    /// only an anchor in the display list, so their painted bounds are needed.
    pub fn label_at<'a>(&self, prims: &'a [Prim], p: Point) -> Option<&'a str> {
        let boxes = self.boxes.borrow();
        prims
            .iter()
            .enumerate()
            .rev()
            .find(|(i, prim)| {
                !prim.locked()
                    && boxes.get(i).is_some_and(|b| {
                        b.block
                            .contains(accent_drawio::geom::rotate(p, b.anchor, -b.rotation))
                    })
            })
            .map(|(_, prim)| prim.cell())
    }

    /// Where label `index` was painted, in page units: the upright box round its turned block.
    pub fn label_box(&self, index: usize) -> Option<Rect> {
        let b = *self.boxes.borrow().get(&index)?;
        accent_drawio::geom::bounds_of(accent_drawio::geom::corners(&b.block, b.anchor, b.rotation))
    }

    /// Keep where label `index` was painted: `block` in content coordinates, turned about the
    /// label's `anchor` (page units).
    fn painted(&self, index: usize, frame: &Frame, block: Rect, anchor: Point, rotation: f64) {
        let o = frame.to_page(Point::new(block.x, block.y));
        let block = Rect::new(o.x, o.y, block.w / frame.scale, block.h / frame.scale);
        let painted = Painted {
            block,
            anchor,
            rotation,
        };
        self.boxes.borrow_mut().insert(index, painted);
    }

    /// The picture prim `index` draws from the data URI `uri`.
    fn picture(&self, index: usize, uri: &str, widget: &gtk::Widget) -> Option<Rc<Picture>> {
        self.shown(index, widget, || {
            let uri = uri.to_string();
            Some((hash(&uri), move || accent_drawio::decode_data_uri(&uri)))
        })
    }

    /// The picture prim `index` draws from the file `src` names beside the diagram.
    fn file_picture(&self, index: usize, src: &str, widget: &gtk::Widget) -> Option<Rc<Picture>> {
        self.shown(index, widget, || {
            let files = self.files.borrow().clone()?;
            let src = src.to_string();
            Some((file_key(&files, &src), move || files.read(&src)))
        })
    }

    /// Read again the pictures `files` names by `srcs`, whose files changed, came or went, each
    /// drawn as it was until it lands. One not shown yet is read once it is.
    pub fn reread(&self, files: &Files, srcs: &[String]) {
        for src in srcs {
            let key = file_key(files, src);
            if self.decoded.borrow().contains_key(&key) {
                let (files, src) = (files.clone(), src.clone());
                self.decode(key, move || files.read(&src));
            }
        }
    }

    /// The picture prim `index` draws from the download cache, `None` before it is downloaded:
    /// the page is shown afresh once it is (`DiagramTab::sync_web`).
    fn web_picture(&self, index: usize, url: &str, widget: &gtk::Widget) -> Option<Rc<Picture>> {
        self.shown(index, widget, || {
            if !super::web::path(url).is_file() {
                return None;
            }
            let url = url.to_string();
            Some((hash(&url), move || {
                let bytes = super::web::cached(&url)?;
                let mime = gtk::gio::content_type_guess(None::<&str>, Some(bytes.as_slice())).0;
                Some((mime.to_string(), bytes))
            }))
        })
    }

    /// The picture prim `index` draws, `None` until it is decoded, `widget` drawn again once it
    /// is. The first time, `source` says where it comes from: its key in `decoded`, and what
    /// reads its type and bytes, or `None` for nothing to draw.
    fn shown<R>(
        &self,
        index: usize,
        widget: &gtk::Widget,
        source: impl FnOnce() -> Option<(u64, R)>,
    ) -> Option<Rc<Picture>>
    where
        R: FnOnce() -> Option<(String, Vec<u8>)> + Send + 'static,
    {
        let known = self.keys.borrow().get(&index).copied();
        let key = known.unwrap_or_else(|| {
            let key = source().map(|(key, read)| {
                self.ask(key, read);
                key
            });
            self.keys.borrow_mut().insert(index, key);
            key
        })?;
        match self.decoded.borrow_mut().get_mut(&key)? {
            Decoding::Done(picture) => picture.clone(),
            Decoding::Asked {
                waiting, before, ..
            } => {
                if !waiting.iter().any(|w| w.upgrade().as_ref() == Some(widget)) {
                    waiting.push(widget.downgrade());
                }
                self.waiting.set(true);
                before.clone()
            }
        }
    }

    /// Decode what `read` reads as the picture under `key`, unless it has been asked for: at
    /// once, or for the screen on a worker ([`Cache::decode`]).
    fn ask(&self, key: u64, read: impl FnOnce() -> Option<(String, Vec<u8>)> + Send + 'static) {
        if self.decoded.borrow().contains_key(&key) {
            return;
        }
        if !self.deferred.get() {
            let picture = read().and_then(|(mime, bytes)| decode(bytes, &mime));
            let done = Decoding::Done(picture.map(Picture::new));
            self.decoded.borrow_mut().insert(key, done);
            return;
        }
        self.decode(key, read);
    }

    /// Decode what `read` reads as the picture under `key` on a worker (`sharp::Queue`), which
    /// measures it too (`Picture::document`), the widgets showing it drawn again once it lands.
    /// Asked again meanwhile, its file having changed, it lands from the last read alone.
    fn decode(&self, key: u64, read: impl FnOnce() -> Option<(String, Vec<u8>)> + Send + 'static) {
        static ASKS: AtomicU64 = AtomicU64::new(0);
        let ask = ASKS.fetch_add(1, Ordering::Relaxed);
        {
            let mut decoded = self.decoded.borrow_mut();
            let (waiting, before) = match decoded.remove(&key) {
                Some(Decoding::Asked {
                    waiting, before, ..
                }) => (waiting, before),
                Some(Decoding::Done(before)) => (Vec::new(), before),
                None => (Vec::new(), None),
            };
            let asked = Decoding::Asked {
                ask,
                waiting,
                before,
            };
            decoded.insert(key, asked);
        }
        let decoded = Rc::downgrade(&self.decoded);
        self.queue.push(async move {
            // Not for a tab closed meanwhile.
            if decoded.strong_count() == 0 {
                return;
            }
            let done = crate::work::off_thread("diagram picture", move || {
                let decoded = read().and_then(|(mime, bytes)| decode(bytes, &mime))?;
                let measure = || crate::look::measure(&decoded.texture).document;
                decoded.document.get_or_init(measure);
                Some(decoded)
            })
            .await;
            let Some(decoded) = decoded.upgrade() else {
                return;
            };
            let mut decoded = decoded.borrow_mut();
            let last =
                matches!(decoded.get(&key), Some(Decoding::Asked { ask: a, .. }) if *a == ask);
            if !last {
                return;
            }
            let picture = done.flatten().map(Picture::new);
            let Some(Decoding::Asked { waiting, .. }) =
                decoded.insert(key, Decoding::Done(picture))
            else {
                return;
            };
            drop(decoded);
            for widget in waiting.iter().filter_map(|w| w.upgrade()) {
                widget.queue_draw();
            }
        });
    }
}

/// A picture of `Cache::decoded`: being decoded on a worker by the ask numbered `ask`, for the
/// widgets waiting on it, which draw it as it was `before` its file changed meanwhile; or decoded,
/// `None` for one that does not decode.
enum Decoding {
    Asked {
        ask: u64,
        waiting: Vec<glib::WeakRef<gtk::Widget>>,
        before: Option<Rc<Picture>>,
    },
    Done(Option<Rc<Picture>>),
}

impl Decoding {
    /// The picture drawn, if it is an SVG, which draws copies of itself (`sharp`).
    fn svg(&self) -> Option<&Rc<Svg>> {
        match self {
            Decoding::Done(Some(picture))
            | Decoding::Asked {
                before: Some(picture),
                ..
            } => picture.svg.as_ref(),
            _ => None,
        }
    }
}

fn hash(s: &str) -> u64 {
    let mut h = DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

/// The key in `Cache::decoded` of the picture `files` reads at `src`, which tells it from another
/// diagram's of the same path, and from another version's in a comparison.
fn file_key(files: &Files, src: &str) -> u64 {
    hash(&format!("{}\n{:?}\n{src}", files.key(), files.rev()))
}

/// A picture decoded, on any thread: its pixels, an SVG's text, a JPEG's bytes where an output
/// keeps them ([`as_drawn`]), and whether it reads as a document where its kind says.
struct Decoded {
    texture: gdk::Texture,
    svg: Option<glib::Bytes>,
    jpeg: Option<glib::Bytes>,
    document: OnceCell<bool>,
}

/// A picture's bytes, of type `mime`, decoded under the raster allowance (`look::picture`).
fn decode(bytes: Vec<u8>, mime: &str) -> Option<Decoded> {
    // As the image tab takes them: an SVG is line art, an animation its own content.
    let document = match mime {
        "image/svg+xml" => OnceCell::from(true),
        _ if accent_core::animation::animated(&bytes[..]) => OnceCell::from(false),
        _ => OnceCell::new(),
    };
    let bytes = glib::Bytes::from_owned(bytes);
    let texture = crate::look::picture(&bytes, mime).ok()?;
    let jpeg = (mime == "image/jpeg" && as_drawn(&bytes)).then(|| bytes.clone());
    let svg = (mime == "image/svg+xml").then_some(bytes);
    Some(Decoded {
        texture,
        svg,
        jpeg,
        document,
    })
}

/// Whether a PDF or an SVG holding `jpeg` as it is shows what GDK decoded from it: upright, since
/// GDK leaves an EXIF turn out where a browser drawing the SVG makes it, with no colour profile,
/// which such a browser applies and GDK does not, and a baseline or progressive frame in grey or
/// RGB, which a PDF's `DCTDecode` reads, some writers storing a CMYK JPEG's ink inverted.
fn as_drawn(jpeg: &[u8]) -> bool {
    if accent_core::orientation::read(&mut std::io::Cursor::new(jpeg)) != 1 {
        return false;
    }
    let mut at = 2;
    while let Some(&[0xFF, marker, hi, lo, ref rest @ ..]) = jpeg.get(at..) {
        match marker {
            0xE2 if rest.starts_with(b"ICC_PROFILE\0") => return false,
            // The frame header's components, after its precision, height and width.
            0xC0..=0xC2 => return matches!(rest.get(5), Some(1 | 3)),
            // A lossless or arithmetic-coded frame (DHT, JPG and DAC share the range).
            0xC3..=0xCF if !matches!(marker, 0xC4 | 0xC8 | 0xCC) => return false,
            _ => at += 2 + usize::from(u16::from_be_bytes([hi, lo])),
        }
    }
    false
}

/// A cell's picture, decoded, and whether it reads as a document.
pub struct Picture {
    texture: gdk::Texture,
    /// An SVG's text, which librsvg draws at the size shown (`sharp`).
    svg: Option<Rc<Svg>>,
    /// A JPEG's own bytes, which a PDF and an SVG hold in place of its pixels ([`own_pixels`]).
    jpeg: Option<glib::Bytes>,
    /// Set for an SVG and an animation; a still raster's is measured on the canvas's worker as it
    /// is decoded, or else the first time a theme that remaps documents asks (`look::measure`).
    document: OnceCell<bool>,
}

impl Picture {
    fn new(decoded: Decoded) -> Rc<Picture> {
        let texture = decoded.texture;
        let own = (f64::from(texture.width()), f64::from(texture.height()));
        let svg = decoded.svg.map(|text| Rc::new(Svg::new(text, own)));
        Rc::new(Picture {
            texture,
            svg,
            jpeg: decoded.jpeg,
            document: decoded.document,
        })
    }

    fn document(&self) -> bool {
        *self
            .document
            .get_or_init(|| crate::look::measure(&self.texture).document)
    }
}

/// The entries of `map` whose prim `keep` keeps.
fn kept<V: Clone>(
    map: &RefCell<HashMap<usize, V>>,
    keep: impl Fn(usize) -> bool,
) -> RefCell<HashMap<usize, V>> {
    let map = map.borrow();
    RefCell::new(
        map.iter()
            .filter(|(i, _)| keep(**i))
            .map(|(i, v)| (*i, v.clone()))
            .collect(),
    )
}

/// Whether `b` paints what `a` does, wherever it is: the same cell's same kind of prim, a label
/// wrapping at the same width.
fn alike(a: &Prim, b: &Prim) -> bool {
    match (a, b) {
        (
            Prim::Text {
                cell, wrap, rect, ..
            },
            Prim::Text {
                cell: c,
                wrap: w,
                rect: r,
                ..
            },
        ) => cell == c && wrap == w && (!wrap || rect.w == r.w),
        (Prim::Image { cell, .. }, Prim::Image { cell: c, .. })
        | (Prim::Path { cell, .. }, Prim::Path { cell: c, .. }) => cell == c,
        _ => false,
    }
}

/// A colour as the file writes it, which the Properties pane shows; the canvas paints through
/// [`Tint::rgba`].
pub fn rgba(c: Color) -> gdk::RGBA {
    theme::rgba([c.r, c.g, c.b], f32::from(c.a) / 255.0)
}

/// Canvas colours: original or mapped onto theme paper/ink (`accent_core::recolour`).
/// White maps to paper, black to ink, other colours retain chroma. Pass tint explicitly
/// so print and export can use [`Tint::FILE`] independently of the current theme.
#[derive(Clone, Copy, PartialEq, Default)]
pub struct Tint(Option<theme::Page>);

impl Tint {
    /// The file's own colours.
    pub const FILE: Tint = Tint(None);

    /// Onto `page`'s paper and ink, or the file's colours for `None` (`theme::page_colours`).
    pub fn onto(page: Option<theme::Page>) -> Tint {
        Tint(page)
    }

    /// Map `c` while preserving alpha. The affine remap preserves the appearance of
    /// colours faded over the corresponding paper.
    pub fn colour(self, c: Color) -> Color {
        let Some((paper, ink)) = self.0 else {
            return c;
        };
        let [r, g, b, a] = recolour::recolour_pixel([c.r, c.g, c.b, c.a], paper, ink);
        Color { r, g, b, a }
    }

    pub fn rgba(self, c: Color) -> gdk::RGBA {
        rgba(self.colour(c))
    }

    /// The tint for a picture: this one for a document, asked only when this one remaps, and the
    /// file's colours for a photo, as an image tab shows one.
    fn picture(self, document: impl FnOnce() -> bool) -> Tint {
        match self.0 {
            Some(_) if document() => self,
            _ => Tint::FILE,
        }
    }

    /// Paint under the remap as a colour matrix, for pixels painting does not choose one by one:
    /// a picture's.
    fn under(self, snapshot: &gtk::Snapshot, paint: impl FnOnce()) {
        let Some((paper, ink)) = self.0 else {
            return paint();
        };
        let (matrix, offset) = gsk_matrix(&recolour::colour_matrix(paper, ink));
        snapshot.push_color_matrix(
            &graphene::Matrix::from_float(matrix),
            &graphene::Vec4::from_float(offset),
        );
        paint();
        snapshot.pop();
    }
}

fn gpoint(p: Point) -> graphene::Point {
    graphene::Point::new(p.x as f32, p.y as f32)
}

pub fn grect(r: &Rect) -> graphene::Rect {
    graphene::Rect::new(r.x as f32, r.y as f32, r.w as f32, r.h as f32)
}

/// Paint one prim, `index` being its place in the display list.
pub fn prim(
    snapshot: &gtk::Snapshot,
    widget: &gtk::Widget,
    index: usize,
    prim: &Prim,
    frame: &Frame,
    cache: &Cache,
    tint: Tint,
) {
    match prim {
        Prim::Path {
            path,
            fill,
            stroke,
            opacity,
            shadow,
            snap,
            ..
        } => {
            // As far over as draw.io draws the shape, which keeps a one-pixel line on whole
            // pixels.
            let over = cache.over(*snap, frame) as f32;
            snapshot.save();
            snapshot.translate(&graphene::Point::new(over, over));
            outline(
                snapshot,
                &to_gsk(path, frame),
                fill.as_ref(),
                stroke.as_ref(),
                *opacity,
                *shadow,
                frame,
                tint,
            );
            snapshot.restore();
        }
        Prim::Text {
            anchor,
            wrap,
            rotation,
            font,
            background,
            border,
            opacity,
            snap,
            ..
        } => {
            let look = Look {
                background: *background,
                border: *border,
                opacity: *opacity,
            };
            let laid = {
                let mut layouts = cache.layouts.borrow_mut();
                match layouts.get(&index) {
                    Some(laid) if laid.scale == frame.scale => laid.clone(),
                    _ => {
                        let declared = cache.declared.borrow().clone().unwrap_or_default();
                        let Some(laid) = lay_out(widget, prim, frame.scale, tint, &declared) else {
                            return;
                        };
                        layouts.insert(index, laid.clone());
                        laid
                    }
                }
            };
            // Where draw.io sets the text, from the block Pango laid out, in page units.
            let layout = &laid.layout;
            let (_, logical) = layout.extents();
            let unit = |v: i32| f64::from(v) / f64::from(pango::SCALE) / frame.scale;
            let block = (unit(logical.width()), unit(logical.height()));
            let baseline = unit(layout.baseline());
            let origin = prim.text_origin(block, baseline, &laid.tops, laid.metrics);
            let (origin, downs) = origin.unwrap_or_default();
            // A wrapped label's lines are aligned across its layout, an unwrapped one's block
            // starts at its widest line.
            let left = if *wrap { 0.0 } else { unit(logical.x()) };
            let placed = Placed {
                origin: frame.to_content(Point::new(origin.x - left, origin.y)),
                downs: downs.iter().map(|down| down * frame.scale).collect(),
                anchor: frame.to_content(*anchor),
            };
            // A stencil's text moves with its lines, and is kept where it is set.
            let over = cache.over(*snap, frame) as f32;
            snapshot.save();
            snapshot.translate(&graphene::Point::new(over, over));
            let block = label(snapshot, &laid, &placed, *rotation, font.color, look, tint);
            snapshot.restore();
            cache.painted(index, frame, block, *anchor, *rotation);
        }
        Prim::Image {
            rect,
            source,
            keep_aspect,
            crop,
            rotation,
            flip_h,
            flip_v,
            opacity,
            snap,
            ..
        } => {
            // A stencil's picture moves with its lines, where an SVG's copy is drawn too.
            let over = cache.over(*snap, frame);
            let r = frame.rect(rect).translate(over, over);
            // A cropped picture fills the box it was cropped from, clipped to the cell's.
            let whole = crop.map_or(r, |c| frame.rect(&c.picture).translate(over, over));
            let picture = match source {
                ImageSource::DataUri(uri) => cache.picture(index, uri, widget),
                ImageSource::Url(src) if is_file(src) => cache.file_picture(index, src, widget),
                ImageSource::Url(url) if cache.web.get() => cache.web_picture(index, url, widget),
                ImageSource::Url(_) => None,
            };
            placed(snapshot, r.centre(), *rotation, (*flip_h, *flip_v), || {
                with_opacity(snapshot, *opacity, || match &picture {
                    Some(p) => {
                        let t = &p.texture;
                        let dest = match keep_aspect {
                            true => fitted(t.width() as f64, t.height() as f64, &whole),
                            false => whole,
                        };
                        if let Some(c) = crop {
                            let (rx, ry) = (c.radius.0 * frame.scale, c.radius.1 * frame.scale);
                            let corner = graphene::Size::new(rx as f32, ry as f32);
                            snapshot.push_rounded_clip(&gsk::RoundedRect::new(
                                grect(&r),
                                corner,
                                corner,
                                corner,
                                corner,
                            ));
                        }
                        tint.picture(|| p.document()).under(snapshot, || {
                            match (&p.svg, cache.out.get(), cache.canvas.get()) {
                                (Some(svg), Some(Out::Pdf | Out::Svg), _) => {
                                    svg.vectors(&snapshot.append_cairo(&grect(&dest)), &dest)
                                }
                                (Some(svg), Some(Out::Png(pixels)), _) => {
                                    svg.at_pixels(snapshot, t, &dest, &r, pixels / frame.scale)
                                }
                                (Some(svg), _, Some(canvas)) => {
                                    let flips = (*flip_h, *flip_v);
                                    let need = sharp::want(&dest, *rotation, flips, &canvas);
                                    if svg.paint(snapshot, t, &dest, need, canvas.frame)
                                        && let Some((want, _)) = need
                                    {
                                        cache.wants.borrow_mut().push((svg.clone(), want));
                                    }
                                }
                                (None, Some(Out::Pdf | Out::Svg), _) => {
                                    let cr = snapshot.append_cairo(&grect(&dest));
                                    own_pixels(&cr, t, &dest, p.jpeg.as_ref())
                                }
                                _ => snapshot.append_scaled_texture(
                                    t,
                                    gsk::ScalingFilter::Linear,
                                    &grect(&dest),
                                ),
                            }
                        });
                        if crop.is_some() {
                            snapshot.pop();
                        }
                    }
                    // Nothing in an output, which keeps the file's own look, where the canvas
                    // shows the box in the theme's (user decision 2026-12-07).
                    None if cache.out.get().is_some() => {}
                    None => {
                        let edge = theme::at(widget.color(), theme::PAGE_EDGE_ALPHA * 3.0);
                        let stroke = gsk::Stroke::new(1.0);
                        stroke.set_dash(&[4.0, 4.0]);
                        let builder = gsk::PathBuilder::new();
                        builder.add_rect(&grect(&r));
                        snapshot.append_stroke(&builder.to_path(), &stroke, &edge);
                    }
                })
            });
        }
    }
}

/// Draw a grid of `step` (`geometry::grid_step`) over `area` in page units
/// (`mxGraphView.createSvgGrid`); emphasize every fourth line, others at a fifth
/// opacity, black on light paper and white on dark.
pub fn grid(snapshot: &gtk::Snapshot, frame: &Frame, area: Rect, step: f64, paper: Color) {
    const STRONG_EVERY: i64 = 4;
    let light =
        0.299 * f64::from(paper.r) + 0.587 * f64::from(paper.g) + 0.114 * f64::from(paper.b);
    let ink = if light > 127.0 {
        gdk::RGBA::BLACK
    } else {
        gdk::RGBA::WHITE
    };
    let (strong, faint) = (gsk::PathBuilder::new(), gsk::PathBuilder::new());
    let lines = |from: f64, to: f64, line: &dyn Fn(f64, &gsk::PathBuilder)| {
        let mut i = (from / step).ceil() as i64;
        while i as f64 * step <= to {
            let pick = if i % STRONG_EVERY == 0 {
                &strong
            } else {
                &faint
            };
            line(i as f64 * step, pick);
            i += 1;
        }
    };
    let at = |p: Point| frame.to_content(p);
    lines(area.x, area.right(), &|x, b| {
        let (a, e) = (at(Point::new(x, area.y)), at(Point::new(x, area.bottom())));
        b.move_to(a.x as f32, a.y as f32);
        b.line_to(e.x as f32, e.y as f32);
    });
    lines(area.y, area.bottom(), &|y, b| {
        let (a, e) = (at(Point::new(area.x, y)), at(Point::new(area.right(), y)));
        b.move_to(a.x as f32, a.y as f32);
        b.line_to(e.x as f32, e.y as f32);
    });
    let stroke = gsk::Stroke::new(1.0);
    let colour = theme::at(ink, theme::GRID_ALPHA);
    snapshot.append_stroke(
        &faint.to_path(),
        &stroke,
        &theme::at(ink, theme::GRID_ALPHA / 5.0),
    );
    snapshot.append_stroke(&strong.to_path(), &stroke, &colour);
}

/// A path's commands in content coordinates.
pub fn to_gsk(path: &[PathCmd], frame: &Frame) -> gsk::Path {
    let builder = gsk::PathBuilder::new();
    let at = |p: &Point| {
        let c = frame.to_content(*p);
        (c.x as f32, c.y as f32)
    };
    for cmd in path {
        match cmd {
            PathCmd::MoveTo(p) => {
                let (x, y) = at(p);
                builder.move_to(x, y);
            }
            PathCmd::LineTo(p) => {
                let (x, y) = at(p);
                builder.line_to(x, y);
            }
            PathCmd::QuadTo(c, p) => {
                let ((cx, cy), (x, y)) = (at(c), at(p));
                builder.quad_to(cx, cy, x, y);
            }
            PathCmd::CurveTo(c1, c2, p) => {
                let ((ax, ay), (bx, by), (x, y)) = (at(c1), at(c2), at(p));
                builder.cubic_to(ax, ay, bx, by, x, y);
            }
            PathCmd::Close => builder.close(),
        }
    }
    builder.to_path()
}

/// A stroke as draw.io's SVG draws one on `frame`: a tenth of a pixel wide at the least, its caps
/// and joins, dashes in multiples of the width (the crate has already scaled them by it).
pub fn stroke_of(s: &Stroke, frame: &Frame) -> gsk::Stroke {
    let scale = frame.scale;
    let stroke = gsk::Stroke::new((line_width(s.width, frame.pixels) * scale) as f32);
    match s.join {
        Join::Miter(limit) => {
            stroke.set_line_join(gsk::LineJoin::Miter);
            stroke.set_miter_limit(limit as f32);
        }
        Join::Round => stroke.set_line_join(gsk::LineJoin::Round),
        Join::Bevel => stroke.set_line_join(gsk::LineJoin::Bevel),
    }
    stroke.set_line_cap(match s.cap {
        Cap::Butt => gsk::LineCap::Butt,
        Cap::Square => gsk::LineCap::Square,
        Cap::Round => gsk::LineCap::Round,
    });
    if let Some(dash) = &s.dash {
        let dash: Vec<f32> = dash.iter().map(|d| (d * scale) as f32).collect();
        stroke.set_dash(&dash);
    }
    stroke
}

/// An outline: its shadow, its fill, its stroke, all under one opacity.
#[allow(clippy::too_many_arguments)]
pub fn outline(
    snapshot: &gtk::Snapshot,
    path: &gsk::Path,
    fill: Option<&Paint>,
    stroke: Option<&Stroke>,
    opacity: f64,
    shadow: bool,
    frame: &Frame,
    tint: Tint,
) {
    with_opacity(snapshot, opacity, || {
        if shadow {
            let off = accent_drawio::scene::SHADOW_OFFSET;
            let colour = tint.rgba(accent_drawio::scene::SHADOW_COLOR);
            snapshot.save();
            snapshot.translate(&graphene::Point::new(
                (off.x * frame.scale) as f32,
                (off.y * frame.scale) as f32,
            ));
            match (fill, stroke) {
                (Some(_), _) => snapshot.append_fill(path, gsk::FillRule::Winding, &colour),
                (None, Some(s)) => snapshot.append_stroke(path, &stroke_of(s, frame), &colour),
                (None, None) => {}
            }
            snapshot.restore();
        }
        match fill {
            Some(Paint::Solid(c)) => {
                snapshot.append_fill(path, gsk::FillRule::Winding, &tint.rgba(*c))
            }
            Some(Paint::Linear {
                from,
                to,
                start,
                end,
            }) => {
                if let Some(bounds) = path.bounds() {
                    snapshot.push_fill(path, gsk::FillRule::Winding);
                    snapshot.append_linear_gradient(
                        &bounds,
                        &gpoint(frame.to_content(*start)),
                        &gpoint(frame.to_content(*end)),
                        &[
                            gsk::ColorStop::new(0.0, tint.rgba(*from)),
                            gsk::ColorStop::new(1.0, tint.rgba(*to)),
                        ],
                    );
                    snapshot.pop();
                }
            }
            Some(Paint::Radial {
                from,
                to,
                centre,
                radii: (rx, ry),
                rotation,
            }) => {
                // An outline with no area fills nothing, and GSK refuses a zero radius.
                if let Some(bounds) = path.bounds().filter(|_| *rx > 0.0 && *ry > 0.0) {
                    let c = frame.to_content(*centre);
                    // A square about the centre reaching the outline's far corner covers it
                    // under any turn.
                    let mid = bounds.center();
                    let reach = (bounds.width().hypot(bounds.height()) / 2.0) as f64
                        + c.distance(Point::new(mid.x() as f64, mid.y() as f64));
                    let cover = Rect::new(c.x - reach, c.y - reach, 2.0 * reach, 2.0 * reach);
                    snapshot.push_fill(path, gsk::FillRule::Winding);
                    rotated(snapshot, c, *rotation, || {
                        snapshot.append_radial_gradient(
                            &grect(&cover),
                            &gpoint(c),
                            (rx * frame.scale) as f32,
                            (ry * frame.scale) as f32,
                            0.0,
                            1.0,
                            &[
                                gsk::ColorStop::new(0.0, tint.rgba(*from)),
                                gsk::ColorStop::new(1.0, tint.rgba(*to)),
                            ],
                        )
                    });
                    snapshot.pop();
                }
            }
            None => {}
        }
        if let Some(s) = stroke {
            snapshot.append_stroke(path, &stroke_of(s, frame), &tint.rgba(s.color));
        }
    });
}

/// `texture` over `dest` on `cr` as its own pixels, which a PDF or an SVG keeps as they are and
/// scales as it is viewed or printed: GSK's scaled texture would put it in at the frame's
/// resolution, three pixels a unit (`render::DETAIL`), nine times a picture's own at its size.
/// Given the `jpeg` it was decoded from, they hold its bytes instead, which cairo neither
/// compresses nor encodes: a 12-megapixel photo of 1.6 MB had been a 22 MB PDF exported in 3 s
/// and a 20 MB SVG in 8 s (2026-12-15).
pub(crate) fn own_pixels(
    cr: &cairo::Context,
    texture: &gdk::Texture,
    dest: &Rect,
    jpeg: Option<&glib::Bytes>,
) {
    let (w, h) = (texture.width(), texture.height());
    let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, w, h);
    let Some(mut surface) = surface.ok().filter(|_| dest.w > 0.0 && dest.h > 0.0) else {
        return;
    };
    let stride = surface.stride() as usize;
    match surface.data() {
        // Cairo's ARGB32 is the format a texture downloads in.
        Ok(mut pixels) => texture.download(&mut pixels, stride),
        Err(_) => return,
    }
    // After the pixels, whose write lets go of any.
    if let Some(jpeg) = jpeg {
        let _ = surface.set_mime_data(cairo::MIME_TYPE_JPEG, jpeg.clone());
    }
    cr.translate(dest.x, dest.y);
    cr.scale(dest.w / f64::from(w), dest.h / f64::from(h));
    if cr.set_source_surface(&surface, 0.0, 0.0).is_ok() {
        let _ = cr.paint();
    }
}

fn with_opacity(snapshot: &gtk::Snapshot, opacity: f64, paint: impl FnOnce()) {
    if opacity < 1.0 {
        snapshot.push_opacity(opacity.max(0.0));
        paint();
        snapshot.pop();
    } else {
        paint();
    }
}

/// Paint under a rotation of `degrees` about `centre` (content coordinates).
fn rotated(snapshot: &gtk::Snapshot, centre: Point, degrees: f64, paint: impl FnOnce()) {
    if degrees == 0.0 {
        return paint();
    }
    snapshot.save();
    snapshot.translate(&gpoint(centre));
    snapshot.rotate(degrees as f32);
    snapshot.translate(&graphene::Point::new(-centre.x as f32, -centre.y as f32));
    paint();
    snapshot.restore();
}

/// `paint` mirrored across `centre` by `(flip_h, flip_v)`, then turned `degrees` about it, as
/// draw.io's canvas composes a shape's flips and rotation (`mxSvgCanvas2D.rotate`).
fn placed(
    snapshot: &gtk::Snapshot,
    centre: Point,
    degrees: f64,
    (flip_h, flip_v): (bool, bool),
    paint: impl FnOnce(),
) {
    rotated(snapshot, centre, degrees, || {
        if !flip_h && !flip_v {
            return paint();
        }
        let sign = |flip: bool| if flip { -1.0 } else { 1.0 };
        snapshot.save();
        snapshot.translate(&gpoint(centre));
        snapshot.scale(sign(flip_h), sign(flip_v));
        snapshot.translate(&graphene::Point::new(-centre.x as f32, -centre.y as f32));
        paint();
        snapshot.restore();
    })
}

/// The largest rectangle of a `w`×`h` picture's shape that fits in `r`, centred.
fn fitted(w: f64, h: f64, r: &Rect) -> Rect {
    if w <= 0.0 || h <= 0.0 {
        return *r;
    }
    let s = (r.w / w).min(r.h / h);
    let (fw, fh) = (w * s, h * s);
    Rect::new(r.x + (r.w - fw) / 2.0, r.y + (r.h - fh) / 2.0, fw, fh)
}

/// What a label's box looks like around its text.
#[derive(Clone, Copy)]
struct Look {
    background: Option<Color>,
    border: Option<Color>,
    opacity: f64,
}

impl Look {
    /// The box's background and border around `block` (content coordinates).
    fn frame(&self, snapshot: &gtk::Snapshot, block: &Rect, tint: Tint) {
        if let Some(bg) = self.background {
            snapshot.append_color(&tint.rgba(bg), &grect(block));
        }
        if let Some(b) = self.border {
            let c = tint.rgba(b);
            snapshot.append_border(
                &gsk::RoundedRect::from_rect(grect(block), 0.0),
                &[1.0; 4],
                &[c; 4],
            );
        }
    }
}

/// Where a label goes, in content coordinates: its layout's top-left, how far below where the
/// layout sets them its lines are drawn (each line's own, or one for all), and the point it is
/// turned about.
struct Placed {
    origin: Point,
    downs: Vec<f64>,
    anchor: Point,
}

/// A label laid out at a scale, with its formulas where Pango set their placeholders, and in page
/// units each line's top and its font's ascent and descent.
#[derive(Clone)]
struct Laid {
    scale: f64,
    layout: pango::Layout,
    formulas: Rc<[Set]>,
    tops: Rc<[f64]>,
    metrics: (f64, f64),
}

/// A formula in a laid-out label, and the left end of its baseline in the layout's pixels.
struct Set {
    formula: Rc<accent_math::Layout>,
    at: (f32, f32),
}

/// A laid-out label, painted; the block its text took is returned (content coordinates,
/// unturned).
fn label(
    snapshot: &gtk::Snapshot,
    laid: &Laid,
    at: &Placed,
    rotation: f64,
    colour: Color,
    look: Look,
    tint: Tint,
) -> Rect {
    let layout = &laid.layout;
    let (_, logical) = layout.extents();
    let px = |v: i32| f64::from(v) / f64::from(pango::SCALE);
    let (x, y) = (at.origin.x, at.origin.y);
    let block = Rect::new(
        x + px(logical.x()),
        y + px(logical.y()),
        px(logical.width()),
        px(logical.height()),
    );
    rotated(snapshot, at.anchor, rotation, || {
        with_opacity(snapshot, look.opacity, || {
            look.frame(snapshot, &block, tint);
            snapshot.save();
            snapshot.translate(&graphene::Point::new(x as f32, y as f32));
            let ink = tint.rgba(colour);
            // How far below where the layout sets it a line is drawn, and its top in the layout,
            // far below past the last line.
            const FAR: f32 = 1e6;
            let down = |line: usize| at.downs.get(line).or(at.downs.last()).copied();
            let top = |line: usize| laid.tops.get(line).map_or(FAR, |t| (t * laid.scale) as f32);
            let shifted = |line: usize, paint: &dyn Fn()| {
                snapshot.save();
                let down = down(line).unwrap_or_default() as f32;
                snapshot.translate(&graphene::Point::new(0.0, down));
                paint();
                snapshot.restore();
            };
            let lines = at.downs.len();
            if lines < 2 {
                shifted(0, &|| snapshot.append_layout(layout, &ink));
            } else {
                // The layout drawn once a line, moved by that line's own offset and clipped to
                // that line, the first open above and the last below for ink past them.
                for line in 0..lines {
                    let from = if line == 0 { -FAR } else { top(line) };
                    let to = top(line + 1);
                    shifted(line, &|| {
                        let band = graphene::Rect::new(-FAR, from, 2.0 * FAR, to - from);
                        snapshot.push_clip(&band);
                        snapshot.append_layout(layout, &ink);
                        snapshot.pop();
                    });
                }
            }
            // A formula moves with the line it is set on.
            let line_at = |y: f32| (1..lines).take_while(|&line| top(line) <= y).count();
            let colour = |c: accent_math::Color| {
                tint.rgba(Color {
                    r: c.r,
                    g: c.g,
                    b: c.b,
                    a: c.a,
                })
            };
            for set in laid.formulas.iter() {
                shifted(line_at(set.at.1), &|| {
                    math::paint(
                        snapshot,
                        &set.formula,
                        set.at,
                        laid.scale as f32,
                        &ink,
                        colour,
                    )
                });
            }
            snapshot.restore();
        })
    });
    block
}

/// What a byte range of a label's text is.
#[derive(Debug, PartialEq)]
enum Span {
    Text(Marks),
    /// A formula's TeX, shown dimmed: it does not lay out.
    Source,
    /// A formula's placeholder, which Pango gives the room the formula takes.
    Formula {
        formula: Rc<accent_math::Layout>,
        display: bool,
    },
}

/// The character a formula's room is kept by.
const PLACEHOLDER: char = '\u{FFFC}';

/// A label's text as one string, with what each byte range is. A formula `laid` lays out is a
/// [`PLACEHOLDER`], a display formula on a line of its own; one it does not is its source.
fn text_of(
    runs: &[Run],
    laid: impl Fn(&str, bool) -> Option<Rc<accent_math::Layout>>,
) -> (String, Vec<(Range<usize>, Span)>) {
    let (mut text, mut spans) = (String::new(), Vec::new());
    for (i, run) in runs.iter().enumerate() {
        let start = text.len();
        match run {
            Run::Text { text: t, marks } => {
                text.push_str(t);
                spans.push((start..text.len(), Span::Text(marks.clone())));
            }
            Run::Math { tex, display } => match laid(tex, *display) {
                Some(formula) => {
                    if *display && !text.is_empty() && !text.ends_with('\n') {
                        text.push('\n');
                    }
                    let start = text.len();
                    text.push(PLACEHOLDER);
                    let span = Span::Formula {
                        formula,
                        display: *display,
                    };
                    spans.push((start..text.len(), span));
                    if *display && !matches!(runs.get(i + 1), None | Some(Run::Break)) {
                        text.push('\n');
                    }
                }
                None => {
                    match display {
                        true => text.push_str(&format!("$${tex}$$")),
                        false => text.push_str(&format!("\\({tex}\\)")),
                    }
                    spans.push((start..text.len(), Span::Source));
                }
            },
            Run::Break => text.push('\n'),
            Run::Bullet => text.push_str("• "),
        }
    }
    (text, spans)
}

/// A Pango layout of label `prim` at `scale`, wrapped where it wraps and its lines as far apart
/// as draw.io sets them, its runs' own colours through `tint`, and where its formulas are set;
/// `None` for anything but a label. A formula is laid out at the label's font size, in page
/// units, so a zoom lays out only the Pango layout again, and read after `declared`.
fn lay_out(
    widget: &gtk::Widget,
    prim: &Prim,
    scale: f64,
    tint: Tint,
    declared: &str,
) -> Option<Laid> {
    let Prim::Text {
        rect,
        align,
        wrap,
        html,
        font,
        runs,
        ..
    } = prim
    else {
        return None;
    };
    let size = font.size as f32;
    let (text, spans) = text_of(runs, |tex, display| {
        math::formula(widget, &format!("{declared}{tex}"), display, size)
    });
    let layout = widget.create_pango_layout(Some(&text));
    let px = |size: f64| (size * scale * f64::from(pango::SCALE)) as i32;
    let mut desc = pango::FontDescription::new();
    desc.set_family(&face(widget, &font.family));
    desc.set_absolute_size(f64::from(px(font.size)));
    if font.bold {
        desc.set_weight(pango::Weight::Bold);
    }
    if font.italic {
        desc.set_style(pango::Style::Italic);
    }
    layout.set_font_description(Some(&desc));
    let attrs = pango::AttrList::new();
    let put = |mut attr: pango::Attribute, range: &Range<usize>| {
        attr.set_start_index(range.start as u32);
        attr.set_end_index(range.end as u32);
        attrs.insert(attr);
    };
    if font.underline {
        put(
            pango::AttrInt::new_underline(pango::Underline::Single).into(),
            &(0..text.len()),
        );
    }
    // Each run's lines as far apart as its size sets them; a formula keeps the room it is given,
    // as the inline block MathJax sets one in does.
    let line = |size: f64| pango::AttrInt::new_line_height_absolute(px(line_height(size, *html)));
    put(line(font.size).into(), &(0..text.len()));
    for (range, span) in &spans {
        let marks = match span {
            Span::Text(marks) => marks,
            Span::Source => {
                put(pango::AttrString::new_family("monospace").into(), range);
                put(
                    pango::AttrInt::new_foreground_alpha(u16::MAX / 5 * 3).into(),
                    range,
                );
                continue;
            }
            Span::Formula {
                formula: f,
                display,
            } => {
                let units =
                    |v: f32| (f64::from(v) * scale * f64::from(pango::SCALE)).round() as i32;
                let (ascent, height) = (units(f.ascent), units(f.ascent + f.descent));
                let ink = pango::Rectangle::new(0, -ascent, units(f.width), height);
                // A display formula's line has an em of room above and below it, as MathJax's
                // display container has (`margin: .7em 0; padding: .3em 2px`).
                let em = if *display { px(font.size) } else { 0 };
                let room = pango::Rectangle::new(0, -ascent - em, ink.width(), height + 2 * em);
                put(pango::AttrShape::new(&ink, &room).into(), range);
                put(pango::AttrFloat::new_line_height(1.0).into(), range);
                continue;
            }
        };
        if marks.bold {
            put(
                pango::AttrInt::new_weight(pango::Weight::Bold).into(),
                range,
            );
        }
        if marks.italic {
            put(
                pango::AttrInt::new_style(pango::Style::Italic).into(),
                range,
            );
        }
        if marks.underline {
            put(
                pango::AttrInt::new_underline(pango::Underline::Single).into(),
                range,
            );
        }
        if let Some(c) = marks.color.map(|c| tint.colour(c)) {
            let wide = |v: u8| u16::from(v) * 257;
            put(
                pango::AttrColor::new_foreground(wide(c.r), wide(c.g), wide(c.b)).into(),
                range,
            );
        }
        if let Some(size) = marks.size {
            put(pango::AttrSize::new_size_absolute(px(size)).into(), range);
            put(line(size).into(), range);
        }
    }
    layout.set_attributes(Some(&attrs));
    if *wrap {
        layout.set_width(px(wrap_width(rect.w)).max(1));
        // Words only: draw.io's labels let a word too long for its box run over rather than
        // break it (CSS `word-wrap: normal`).
        layout.set_wrap(pango::WrapMode::Word);
    }
    layout.set_alignment(match align {
        Align::Left => pango::Alignment::Left,
        Align::Center => pango::Alignment::Center,
        Align::Right => pango::Alignment::Right,
    });
    let formulas = set(&layout, &spans);
    let unit = |v: i32| f64::from(v) / f64::from(pango::SCALE) / scale;
    let mut iter = layout.iter();
    let mut tops = vec![unit(iter.line_yrange().0)];
    while iter.next_line() {
        tops.push(unit(iter.line_yrange().0));
    }
    let metrics = layout.context().load_font(&desc).map(|f| f.metrics(None));
    let metrics = metrics.map_or((0.0, 0.0), |m| (unit(m.ascent()), unit(m.descent())));
    Some(Laid {
        scale,
        layout,
        formulas,
        tops: tops.into(),
        metrics,
    })
}

/// The family the CSS family list `css` is drawn in (`super::face`), asked of Pango once a list.
fn face(widget: &gtk::Widget, css: &str) -> String {
    thread_local! {
        static CHOSEN: RefCell<HashMap<String, String>> = RefCell::default();
    }
    CHOSEN.with_borrow_mut(|chosen| {
        let context = widget.pango_context();
        let matched = |family: &str| {
            let mut desc = pango::FontDescription::new();
            desc.set_family(family);
            desc.set_absolute_size(f64::from(12 * pango::SCALE));
            let font = context.load_font(&desc)?;
            Some(font.describe().family()?.to_string())
        };
        let face = chosen.entry(css.to_string());
        let face = face.or_insert_with(|| super::face::chosen(css, matched));
        face.clone()
    })
}

/// Where Pango set each formula of `spans` in `layout`: its placeholder's left end and line's
/// baseline.
fn set(layout: &pango::Layout, spans: &[(Range<usize>, Span)]) -> Rc<[Set]> {
    let mut formulas = spans
        .iter()
        .filter_map(|(range, span)| match span {
            Span::Formula { formula, .. } => Some((range.start, formula)),
            _ => None,
        })
        .peekable();
    let mut sets = Vec::new();
    let mut iter = layout.iter();
    let px = |v: i32| v as f32 / pango::SCALE as f32;
    while let Some(&(start, formula)) = formulas.peek() {
        if iter.index() as usize == start {
            let at = (px(iter.char_extents().x()), px(iter.baseline()));
            sets.push(Set {
                formula: formula.clone(),
                at,
            });
            formulas.next();
        } else if !iter.next_char() {
            break;
        }
    }
    sets.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A JPEG goes out as its own bytes only where they show what GDK decoded: upright, with no
    /// colour profile, and a baseline or progressive frame in grey or RGB.
    #[test]
    fn a_jpeg_goes_out_as_its_bytes_only_where_they_show_what_gdk_decoded() {
        // The start, `app`, and a frame header of `n` components, with no tables or scan.
        let jpeg = |app: &[u8], n: u8| {
            let frame = [0xFF, 0xC2, 0, 8 + 3 * n, 8, 0, 2, 0, 2, n];
            [&[0xFF, 0xD8][..], app, &frame, &[0xFF, 0xDA, 0, 2]].concat()
        };
        // An Exif segment turning it a quarter (orientation 6).
        let entry = [0x12, 0x01, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0];
        let exif = [&b"Exif\0\0II*\0\x08\0\0\0\x01\0"[..], &entry].concat();
        let turned = [&[0xFF, 0xE1, 0, 34][..], &exif].concat();
        assert!(as_drawn(&jpeg(&[], 3)) && as_drawn(&jpeg(&[], 1)));
        assert!(!as_drawn(&jpeg(&[], 4)), "CMYK");
        assert!(!as_drawn(&jpeg(&turned, 3)), "turned");
        let profile = [&[0xFF, 0xE2, 0, 16][..], b"ICC_PROFILE\0\x01\x01"].concat();
        assert!(!as_drawn(&jpeg(&profile, 3)), "a colour profile");
        let mut arithmetic = jpeg(&[], 3);
        arithmetic[3] = 0xC9;
        assert!(!as_drawn(&arithmetic), "arithmetic-coded");
        assert!(!as_drawn(b"\x89PNG\r\n\x1a\n"));
    }

    /// A formula that lays out is a placeholder, a display one on a line of its own; one that
    /// does not is its source.
    #[test]
    fn runs_become_one_string_with_their_marks() {
        let bold = Marks {
            bold: true,
            ..Marks::default()
        };
        let math = |tex: &str, display| Run::Math {
            tex: tex.into(),
            display,
        };
        let runs = [
            Run::Bullet,
            Run::Text {
                text: "ab".into(),
                marks: bold.clone(),
            },
            math("x^2", false),
            math("y", true),
            math("bad", false),
        ];
        let formula = Rc::new(accent_math::Layout {
            width: 10.0,
            ascent: 8.0,
            descent: 2.0,
            items: Vec::new(),
        });
        let (text, spans) = text_of(&runs, |tex, _| (tex != "bad").then(|| formula.clone()));
        assert_eq!(text, "• ab\u{FFFC}\n\u{FFFC}\n\\(bad\\)");
        assert_eq!(spans[0], ("• ".len().."• ab".len(), Span::Text(bold)));
        let laid = |display| Span::Formula {
            formula: formula.clone(),
            display,
        };
        assert_eq!(spans[1].1, laid(false));
        assert_eq!(
            (&text[spans[2].0.clone()], &spans[2].1),
            ("\u{FFFC}", &laid(true))
        );
        assert_eq!(
            (&text[spans[3].0.clone()], &spans[3].1),
            ("\\(bad\\)", &Span::Source)
        );
    }

    #[test]
    fn a_tint_puts_white_on_paper_and_black_on_ink() {
        let (paper, ink) = ([29, 29, 32], [235, 235, 235]);
        let fill = Color {
            r: 0xda,
            g: 0xe8,
            b: 0xfc,
            a: 128,
        };
        assert_eq!(Tint::FILE.colour(fill), fill);
        let dark = Tint::onto(Some((paper, ink)));
        assert_eq!(dark.colour(Color::WHITE), Color::rgb(29, 29, 32));
        assert_eq!(dark.colour(Color::BLACK), Color::rgb(235, 235, 235));
        // Any other colour as a PDF page's pixel is moved, its alpha kept.
        let [r, g, b, a] = recolour::recolour_pixel([0xda, 0xe8, 0xfc, 128], paper, ink);
        assert_eq!(dark.colour(fill), Color { r, g, b, a });
    }

    #[test]
    fn the_gsk_matrix_is_the_pixel_remap() {
        let (paper, ink) = ([0xfd, 0xf6, 0xe3], [0x65, 0x7b, 0x83]);
        let (m, offset) = gsk_matrix(&recolour::colour_matrix(paper, ink));
        for r in (0..=255u8).step_by(51) {
            for g in (0..=255u8).step_by(51) {
                for b in (0..=255u8).step_by(51) {
                    let c = [r, g, b, 255].map(|v| f32::from(v) / 255.0);
                    let want = recolour::recolour_pixel([r, g, b, 255], paper, ink);
                    // GSK takes the pixel as a row vector times the matrix, then the offset.
                    for i in 0..4 {
                        let out = (0..4).map(|j| m[j * 4 + i] * c[j]).sum::<f32>() + offset[i];
                        let out = (out * 255.0).round().clamp(0.0, 255.0);
                        assert!((out - f32::from(want[i])).abs() <= 1.0, "{r},{g},{b}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_picture_keeping_its_aspect_is_centred_in_its_box() {
        let r = fitted(200.0, 100.0, &Rect::new(0.0, 0.0, 100.0, 100.0));
        assert_eq!(r, Rect::new(0.0, 25.0, 100.0, 50.0));
    }
}

//! Apply the same image appearance in tabs and previews.
//!
//! Theme recolouring puts document-like images on the page's paper and ink, leaving photos
//! unchanged. Inversion uses the opposite theme half, as PDF pages do. Disabling recolouring
//! leaves images unchanged and puts inverted images on the theme page.
//!
//! [`Look::palette`] snapshots the theme on the main thread; workers decode, classify and
//! recolour through GDK and `accent_core::recolour` ([`show`], [`serve`]).

use std::cell::{Cell, OnceCell};
use std::collections::HashMap;
use std::io::{Read, Seek};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use accent_core::recolour::{self, Verdict};
use accent_core::shrink::Shrink;
use accent_core::{animation, dimensions, orientation};
use gtk::prelude::*;
use gtk::subclass::prelude::ObjectSubclassIsExt;
use gtk::{gdk, gdk_pixbuf, gio, glib};

use crate::theme::{self, Page};

/// What the theme in force asks of images, as a worker can carry it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Look {
    /// The page of the half on screen, `None` in Light, which leaves every image alone.
    theme: Option<Page>,
    /// The other half's page, which an inverted image goes onto, as an inverted PDF page does.
    opposite: Option<Page>,
    /// Whether the theme recolours images, and the diagrams a note embeds, unasked (Preferences).
    images: bool,
    diagrams: bool,
}

impl Look {
    /// The look now. On the main thread only: `theme.rs` keeps the choice there.
    pub fn now() -> Look {
        let dark = adw::StyleManager::default().is_dark();
        let kinds = theme::recolour();
        Look {
            theme: theme::page_colours(dark),
            opposite: theme::page_colours(!dark),
            images: kinds.images,
            diagrams: kinds.diagrams,
        }
    }

    /// The look of a printout or an export: every image as its file is, whatever the theme on
    /// screen and whatever the reader inverted.
    pub fn paper() -> Look {
        Look {
            theme: None,
            opposite: None,
            images: false,
            diagrams: false,
        }
    }

    /// Return recolouring paper and ink, or `None` to show the image unchanged.
    ///
    /// Theme recolouring affects documents, leaving photos alone. Inversion applies
    /// `accent_core::recolour::onto` regardless of content; Dark's opposite Light half shows
    /// images unchanged when recolouring is enabled.
    pub fn palette(&self, document: bool, inverted: bool) -> Option<Page> {
        let own = self.theme.filter(|_| document || inverted);
        recolour::onto(self.images, inverted, own, self.opposite)
    }

    /// [`Self::palette`] for a diagram a note embeds, under the diagrams' switch: the canvas's
    /// rule (`DiagramTab::restyle`).
    fn diagram(&self, inverted: bool) -> Option<Page> {
        recolour::onto(self.diagrams, inverted, self.theme, self.opposite)
    }

    /// Whether an image recoloured onto `page` has its transparent parts filled with the paper:
    /// on any page but the window's own, which would otherwise show through in the wrong colour.
    pub fn fills(&self, page: Page) -> bool {
        self.theme != Some(page)
    }

    /// Whether the answer turns on what the image shows: only for the theme's own recolouring,
    /// so Light and an inverted image never have one classified.
    fn asks(&self, inverted: bool) -> bool {
        self.palette(true, inverted) != self.palette(false, inverted)
    }
}

/// What an image tab shows: the file as decoded, and that texture under the look it was asked for.
pub struct Shown {
    /// A raster's decoding, kept so a restyle need not read it again; `None` for an SVG, which a
    /// restyle draws again from its text, so it is held only as shown.
    pub original: Option<Decoded>,
    pub texture: gdk::Texture,
    /// The logical size where the texture's pixels differ from it: an SVG's, drawn for the
    /// display's scale and the zoom, or a raster's reduced to a preview's column ([`Decoded`]).
    /// `None` for a raster held whole and for an animation.
    pub size: Option<(i32, i32)>,
    /// An animation's frames, recoloured as `texture`, its first, is; none for a still.
    pub frames: Vec<Frame>,
}

/// A raster as decoded and turned upright, which a restyle recolours without reading the file.
#[derive(Clone)]
pub struct Decoded {
    pub texture: gdk::Texture,
    /// The file's own size, upright, where `texture` holds fewer pixels: reduced for a preview.
    pub size: Option<(i32, i32)>,
}

impl Decoded {
    /// The file decoded whole.
    fn whole(texture: gdk::Texture) -> Decoded {
        Decoded {
            texture,
            size: None,
        }
    }

    /// Whether it holds what a column `need` device pixels wide draws: every pixel of the file,
    /// or at least `need` across.
    pub fn serves(&self, need: i32) -> bool {
        self.size
            .is_none_or(|(width, _)| self.texture.width() >= need.min(width))
    }

    /// What recolouring may work on: nothing for a file past [`recolour::MAX_PIXELS`], which is
    /// left alone however small the copy held of it, as its tab leaves it.
    fn recolourable(&self) -> Option<gdk::Texture> {
        let (width, height) = (self.size).unwrap_or((self.texture.width(), self.texture.height()));
        (width as u64 * height as u64 <= recolour::MAX_PIXELS).then(|| self.texture.clone())
    }
}

/// A frame of an animation, and how long it shows: `None` for good, the last of one that plays
/// once.
pub type Frame = (gdk::Texture, Option<Duration>);

impl Shown {
    /// What the picture is handed: the texture at its logical size, or the animation playing.
    pub fn paintable(&self) -> gdk::Paintable {
        match self.size {
            None if !self.frames.is_empty() => Animated::new(self.frames.clone()).upcast(),
            None => self.texture.clone().upcast(),
            Some((width, height)) => Scaled::new(&self.texture, width, height).upcast(),
        }
    }
}

/// Choose SVG render zoom above 100 %, capped by [`MAX_ZOOMED`] at display `scale`.
/// Fit and zoomed-out views render at intrinsic size; rasters have only their original pixels.
pub fn drawn_zoom(path: &Path, zoom: Option<f64>, size: Option<(i32, i32)>, scale: i32) -> f64 {
    match (svg(path), zoom) {
        (true, Some(zoom)) => size.map_or(zoom.max(1.0), |size| capped(zoom, size, scale)),
        _ => 1.0,
    }
}

/// Decode `path`, unless `original` already holds it, and recolour it as `look` asks, an SVG drawn
/// at `scale` (the display's) and `zoom` ([`drawn_zoom`]). A raster is held whole, or for a
/// preview whose column is `fit` device pixels wide, reduced to that ([`reduced`]). On a worker:
/// a large scan takes a while to decode, and longer to recolour.
pub fn show(
    path: &Path,
    original: Option<Decoded>,
    look: Look,
    inverted: bool,
    scale: i32,
    zoom: f64,
    fit: Option<i32>,
) -> Result<Shown, glib::Error> {
    if svg(path) {
        return show_svg(path, look, inverted, scale, zoom);
    }
    // An animation keeps no decoding: a restyle reads its frames again.
    if original.is_none()
        && let Some(frames) = frames(path, look, inverted)
    {
        return Ok(Shown {
            original: None,
            texture: frames[0].0.clone(),
            size: None,
            frames,
        });
    }
    // A reduced decoding a wider column has outgrown is read again.
    let original = match original.filter(|d| fit.is_none_or(|need| d.serves(need))) {
        Some(decoded) => decoded,
        None => reduced(path, decode(path)?, fit),
    };
    let texture = recoloured(path, look, inverted, || original.recolourable())
        .map_or_else(|| original.texture.clone(), |t| t.upcast());
    Ok(Shown {
        size: original.size,
        original: Some(original),
        texture,
        frames: Vec::new(),
    })
}

/// `texture`, the file at `path` decoded whole, reduced for a column `fit` device pixels wide
/// where it is wider than that and a quarter, the quarter sparing a column that grows a little a
/// read. Its verdict is taken on every pixel first, so the preview recolours it as the tab
/// does, and it is reduced a band of rows at a time ([`bands`]), so even a scan past
/// [`recolour::MAX_PIXELS`] is held at the column's size without being held twice meanwhile.
fn reduced(path: &Path, texture: gdk::Texture, fit: Option<i32>) -> Decoded {
    let (width, height) = (texture.width(), texture.height());
    let Some(wide) = fit
        .map(|need| need.max(1) + need / 4)
        .filter(|&w| width > w)
    else {
        return Decoded::whole(texture);
    };
    classified(path, || Some(measure(&texture)));
    let high = ((f64::from(height) * f64::from(wide) / f64::from(width)).round() as i32).max(1);
    let mut shrink = Shrink::new(width as u32, height as u32, wide as u32, high as u32);
    bands(&texture, |rows| shrink.rows(rows));
    let small = Pixels {
        data: shrink.finish(),
        width: wide as u32,
        height: high as u32,
    };
    Decoded {
        texture: small.texture().upcast(),
        size: Some((width, height)),
    }
}

/// How many pixels [`bands`] converts at a time: 16 MB of them.
const BAND: i32 = 4_000_000;

/// `texture`'s pixels handed to `each` as straight RGBA8 a band of whole rows at a time, each
/// band converted from the texture's own bytes, which a memory texture hands over as they are.
fn bands(texture: &gdk::Texture, mut each: impl FnMut(&[u8])) {
    let format = texture.format();
    let mut downloader = gdk::TextureDownloader::new(texture);
    downloader.set_format(format);
    let (bytes, stride) = downloader.download_bytes();
    let (width, height) = (texture.width(), texture.height());
    let rows = (BAND / width).clamp(1, height) as usize;
    for top in (0..height as usize).step_by(rows) {
        let band = rows.min(height as usize - top);
        let end = ((top + band) * stride).min(bytes.len());
        let slice = glib::Bytes::from_bytes(&bytes, top * stride..end);
        let band = gdk::MemoryTexture::new(width, band as i32, format, &slice, stride);
        if let Some(p) = pixels(band.upcast_ref()) {
            each(&p.data);
        }
    }
}

/// Render SVG text through a vector recolouring filter at display scale.
/// Create a plain texture only when shown to avoid another large allocation at deep zoom.
fn show_svg(
    path: &Path,
    look: Look,
    inverted: bool,
    scale: i32,
    zoom: f64,
) -> Result<Shown, glib::Error> {
    let (text, _) = gio::File::for_path(path).load_bytes(gio::Cancellable::NONE)?;
    if html_only(&text) {
        let why = "it holds HTML, which Accent does not draw";
        return Err(glib::Error::new(gio::IOErrorEnum::NotSupported, why));
    }
    let recoloured = look
        .palette(true, inverted)
        .and_then(|page| filtered(std::str::from_utf8(&text).ok()?, page, look.fills(page)))
        .and_then(|svg| rasterise(svg.as_bytes(), scale, zoom).ok());
    let (texture, size) = match recoloured {
        Some(drawn) => drawn,
        None => rasterise(&text, scale, zoom)?,
    };
    Ok(Shown {
        original: None,
        texture,
        size: Some(size),
        frames: Vec::new(),
    })
}

/// Whether the SVG `text` is HTML in a `<foreignObject>` and nothing else librsvg draws, which
/// only a browser engine renders. librsvg skips the HTML, so asking it what ink the document has
/// tells the two apart: an SVG that draws something besides keeps its picture, and an empty one
/// without HTML stays an empty picture.
pub(crate) fn html_only(text: &[u8]) -> bool {
    use librsvg_rebind::prelude::*;
    let html = text.windows(14).any(|w| w == b"<foreignObject");
    let ink = || {
        let handle = librsvg_rebind::Handle::from_data(text).ok()?;
        let viewport = librsvg_rebind::Rectangle::new(0.0, 0.0, 100.0, 100.0);
        let (ink, _) = handle.geometry_for_layer(None, &viewport).ok()?;
        Some(ink.width() > 0.0 && ink.height() > 0.0)
    };
    html && ink() == Some(false)
}

/// SVG zoom budget: 16 megapixels or 64 MB. Beyond it, enlarge the existing render.
/// Display scale alone is never reduced, but for a drawing past [`MAX_DECODED`].
const MAX_ZOOMED: f64 = 16e6;

/// `zoom`, at least 1, as far as [`MAX_ZOOMED`] lets a drawing of `size` go at `scale`. One that
/// would take more than [`MAX_DECODED`] at its own size is drawn at [`MAX_ZOOMED`] whatever the
/// zoom, as a raster that large would not be decoded at all.
fn capped(zoom: f64, (width, height): (i32, i32), scale: i32) -> f64 {
    let pixels = f64::from(width) * f64::from(height) * f64::from(scale * scale);
    let budget = (MAX_ZOOMED / pixels).sqrt();
    match pixels * 4.0 > MAX_DECODED as f64 {
        true => budget,
        false => zoom.min(budget).max(1.0),
    }
}

/// Rasterise an SVG through gdk-pixbuf at display `scale` and capped `zoom`, returning its intrinsic size.
pub(crate) fn rasterise(
    svg: &[u8],
    scale: i32,
    zoom: f64,
) -> Result<(gdk::Texture, (i32, i32)), glib::Error> {
    let loader = gdk_pixbuf::PixbufLoader::new();
    let size = Rc::new(Cell::new((0, 0)));
    let own = size.clone();
    loader.connect_size_prepared(move |loader, w, h| {
        own.set((w, h));
        let times = f64::from(scale) * capped(zoom, (w, h), scale);
        let (w, h) = (f64::from(w) * times, f64::from(h) * times);
        loader.set_size(w.round() as i32, h.round() as i32);
    });
    loader.write(svg)?;
    loader.close()?;
    let pixbuf = loader
        .pixbuf()
        .ok_or_else(|| glib::Error::new(gdk_pixbuf::PixbufError::Failed, "no image"))?;
    Ok((texture(&pixbuf, &pixbuf.read_pixel_bytes()), size.get()))
}

/// `pixbuf` as a texture of its pixels, `bytes`.
fn texture(pixbuf: &gdk_pixbuf::Pixbuf, bytes: &glib::Bytes) -> gdk::Texture {
    let format = match pixbuf.has_alpha() {
        true => gdk::MemoryFormat::R8g8b8a8,
        false => gdk::MemoryFormat::R8g8b8,
    };
    let stride = pixbuf.rowstride() as usize;
    gdk::MemoryTexture::new(pixbuf.width(), pixbuf.height(), format, bytes, stride).upcast()
}

/// What an exported page holds for an image: the file as it is, or new bytes of a type.
pub enum Served {
    File,
    Bytes(glib::Bytes, &'static str),
}

/// Serve an exported page's images unchanged unless recolouring, EXIF correction or unsupported
/// formats require PNG. Failures fall back to the original file.
pub fn serve(path: &Path, look: Look, inverted: bool) -> Served {
    if svg(path) {
        return match look
            .palette(true, inverted)
            .and_then(|page| svg_filtered(path, page, look.fills(page)))
        {
            Some(svg) => Served::Bytes(glib::Bytes::from_owned(svg), "image/svg+xml"),
            None => Served::File,
        };
    }
    // A browser draws no TIFF, and turns a JPEG the way its EXIF says but no other image.
    let converted = || match extension(path).as_str() {
        "tif" | "tiff" => true,
        "jpg" | "jpeg" => false,
        _ => tag(path) != 1,
    };
    // An animation as it is: recoloured, it would be a still.
    let recoloured = (!animated(path))
        .then(|| recoloured(path, look, inverted, || decode(path).ok()))
        .flatten();
    match recoloured {
        Some(texture) => Served::Bytes(texture.save_to_png_bytes(), "image/png"),
        None if converted() => match decode(path) {
            Ok(texture) => Served::Bytes(texture.save_to_png_bytes(), "image/png"),
            Err(_) => Served::File,
        },
        None => Served::File,
    }
}

/// What the classifier said about `path`, while the file is as it was then: `None` where it has
/// not been asked, which in Light is every image.
pub fn verdict(path: &Path) -> Option<Verdict> {
    let stamp = stamp(path)?;
    let cache = verdicts().lock().ok()?;
    cache
        .get(path)
        .filter(|(at, _)| *at == stamp)
        .map(|(_, v)| *v)
}

/// How many bytes a raster may decode to, at four a pixel as recolouring holds one: 1 GB, so a
/// 200-megapixel phone camera's photo still fits under it.
const MAX_DECODED: u64 = 1_000_000_000;

/// Refuse the raster in `file` whose header declares more pixels than [`MAX_DECODED`] holds,
/// before a decoder allocates them, as a file that does not read is refused. One whose header
/// `dimensions` does not read is left to the decoder.
fn allowed(mut file: impl Read + Seek) -> Result<(), glib::Error> {
    match dimensions::read(&mut file) {
        Some((w, h)) if u64::from(w) * u64::from(h) * 4 > MAX_DECODED => Err(glib::Error::new(
            gdk::TextureError::TooLarge,
            &format!("{w} × {h} pixels is too large to show"),
        )),
        _ => Ok(()),
    }
}

/// [`allowed`] for the file at `path`, leaving one that does not open to the decoder to report.
fn allowed_file(path: &Path) -> Result<(), glib::Error> {
    std::fs::File::open(path).map_or(Ok(()), allowed)
}

/// A diagram's picture, `bytes` of type `mime`, decoded under the allowance an image file is: a
/// raster past [`MAX_DECODED`] refused ([`allowed`]), an SVG drawn at its own size, or smaller
/// past it ([`capped`]).
pub(crate) fn picture(bytes: &glib::Bytes, mime: &str) -> Result<gdk::Texture, glib::Error> {
    if mime == "image/svg+xml" {
        return rasterise(bytes, 1, 1.0).map(|(texture, _)| texture);
    }
    allowed(std::io::Cursor::new(&bytes[..]))?;
    gdk::Texture::from_bytes(bytes)
}

/// `path` decoded by GDK and turned the way up its EXIF says, which GDK's decoders ignore. One
/// too large to hold twice is left as it is, as the recolouring leaves it.
pub(crate) fn decode(path: &Path) -> Result<gdk::Texture, glib::Error> {
    allowed_file(path)?;
    let texture = gdk::Texture::from_filename(path)?;
    let tag = match extension(path).as_str() {
        "tif" | "tiff" => after_libtiff(tag(path)),
        _ => tag(path),
    };
    let Some(p) = (tag != 1).then(|| pixels(&texture)).flatten() else {
        return Ok(texture);
    };
    let (data, width, height) = orientation::apply(&p.data, p.width, p.height, tag);
    Ok(Pixels {
        data,
        width,
        height,
    }
    .texture()
    .upcast())
}

/// The EXIF Orientation tag of the image at `path`, 1 where there is none.
fn tag(path: &Path) -> u8 {
    std::fs::File::open(path).map_or(1, |mut file| orientation::read(&mut file))
}

/// Remaining TIFF orientation after libtiff decoding: tags 2–4 are upright, 5–8 still need diagonal turns.
/// `TIFFReadRGBAImageOriented` performs mirroring but not the required quarter turn.
fn after_libtiff(tag: u8) -> u8 {
    match tag {
        5 | 7 => 5,
        6 | 8 => 7,
        _ => 1,
    }
}

/// Straight RGBA8 pixels and their size.
pub(crate) struct Pixels {
    pub(crate) data: Vec<u8>,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

impl Pixels {
    fn texture(self) -> gdk::MemoryTexture {
        gdk::MemoryTexture::new(
            self.width as i32,
            self.height as i32,
            gdk::MemoryFormat::R8g8b8a8,
            &glib::Bytes::from_owned(self.data),
            self.width as usize * 4,
        )
    }
}

/// Recolour a raster for `look`, or return `None` to preserve it.
/// Decode at most once and only when classification or recolouring needs pixels.
fn recoloured(
    path: &Path,
    look: Look,
    inverted: bool,
    decode: impl Fn() -> Option<gdk::Texture>,
) -> Option<gdk::MemoryTexture> {
    let texture = OnceCell::new();
    let decoded = || texture.get_or_init(&decode).clone();
    let page = recolouring(path, look, inverted, decoded)?;
    paint(&decoded()?, look, page)
}

/// The page `look` puts the raster at `path` onto, `None` to leave it as it is; its pixels,
/// `decoded`, are asked for only where the classifier has to look at them.
fn recolouring(
    path: &Path,
    look: Look,
    inverted: bool,
    decoded: impl Fn() -> Option<gdk::Texture>,
) -> Option<Page> {
    look.palette(true, inverted)?;
    let document = look.asks(inverted)
        && classified(path, || decoded().map(|t| measure(&t))).is_some_and(|v| v.document);
    look.palette(document, inverted)
}

/// How many pixels an animation's frames may hold in all, 64 MB of them: one past it shows its
/// first frame, as a still does.
const FRAMES: i64 = 16_000_000;

/// The frames of the animation at `path` as gdk-pixbuf plays it, each recoloured as a still
/// would be, judged by the first; `None` for a still, for a file gdk-pixbuf plays no animation of
/// (glycin's loaders read no APNG) and for one past [`FRAMES`] or [`MAX_DECODED`], which
/// [`decode`] then refuses. Reads the file, so on a worker.
fn frames(path: &Path, look: Look, inverted: bool) -> Option<Vec<Frame>> {
    if !animated(path) || allowed_file(path).is_err() {
        return None;
    }
    let animation = gdk_pixbuf::PixbufAnimation::from_file(path).ok()?;
    // A clock of its own, stepped a frame's delay at a time, so each frame is read once.
    let mut clock = SystemTime::UNIX_EPOCH;
    let iter = animation.iter(Some(clock));
    let (mut frames, mut first, mut pixels) = (Vec::new(), None::<glib::Bytes>, 0);
    loop {
        let pixbuf = iter.pixbuf();
        let bytes = pixbuf.read_pixel_bytes();
        // glycin's loader (gdk-pixbuf 2.44) learns which frame is its last only by looking past
        // it, and then hands back the first frame's own pixels.
        if first.as_ref().is_some_and(|f| f.as_ptr() == bytes.as_ptr()) {
            break;
        }
        pixels += i64::from(pixbuf.width()) * i64::from(pixbuf.height());
        if pixels > FRAMES {
            return None;
        }
        let delay = iter.delay_time();
        frames.push((texture(&pixbuf, &bytes), delay));
        first.get_or_insert(bytes);
        // gdk-pixbuf's own loaders know their last frame from the start.
        match delay {
            Some(delay) if !iter.on_currently_loading_frame() => {
                clock += delay;
                // Just past the frame's end, as gdk-pixbuf's glycin loader before 2.44.5
                // (Fedora 44 ships 2.44.4) moves on only once that end has passed.
                iter.advance(clock + Duration::from_millis(1));
            }
            _ => break,
        }
    }
    if frames.len() < 2 {
        return None;
    }
    let first = frames[0].0.clone();
    let Some(page) = recolouring(path, look, inverted, || Some(first.clone())) else {
        return Some(frames);
    };
    let recoloured = |(texture, delay): Frame| match paint(&texture, look, page) {
        Some(painted) => (painted.upcast(), delay),
        None => (texture, delay),
    };
    Some(frames.into_iter().map(recoloured).collect())
}

/// `texture` recoloured onto `page`, its transparent parts filled where [`Look::fills`] says.
fn paint(texture: &gdk::Texture, look: Look, (paper, ink): Page) -> Option<gdk::MemoryTexture> {
    let mut pixels = pixels(texture)?;
    if look.fills((paper, ink)) {
        recolour::onto_white(&mut pixels.data);
    }
    recolour::recolour(&mut pixels.data, paper, ink);
    Some(pixels.texture())
}

/// A picture with no file behind it, a notebook's output: `bytes` decoded, or an SVG's text drawn
/// at `scale` and `zoom`, recoloured as [`show`] recolours an image file (the image rule), and
/// whether the look changed it. Nothing is cached, there being no file to keep a verdict for. On a
/// worker.
pub fn show_bytes(
    bytes: &[u8],
    svg: bool,
    look: Look,
    scale: i32,
    zoom: f64,
) -> Result<(Shown, bool), glib::Error> {
    if svg {
        let filtered = look
            .palette(true, false)
            .and_then(|page| filtered(&String::from_utf8_lossy(bytes), page, look.fills(page)));
        let drawn = filtered.as_deref().map_or(bytes, str::as_bytes);
        let (texture, size) = rasterise(drawn, scale, zoom)?;
        let shown = Shown {
            original: None,
            texture,
            size: Some(size),
            frames: Vec::new(),
        };
        return Ok((shown, filtered.is_some()));
    }
    allowed(std::io::Cursor::new(bytes))?;
    let original = gdk::Texture::from_bytes(&glib::Bytes::from(bytes))?;
    let document = look.asks(false) && measure(&original).document;
    let recoloured = look
        .palette(document, false)
        .and_then(|page| paint(&original, look, page));
    let shown = Shown {
        original: Some(Decoded::whole(original.clone())),
        texture: recoloured.clone().map_or(original, |t| t.upcast()),
        size: None,
        frames: Vec::new(),
    };
    Ok((shown, recoloured.is_some()))
}

/// A diagram's page a note embeds, as its SVG `svg` (`diagram::embed`), drawn at `scale` and `zoom`
/// as [`show`] draws an SVG file, recoloured under the diagrams' switch. On a worker.
pub fn show_diagram(
    svg: &str,
    look: Look,
    inverted: bool,
    scale: i32,
    zoom: f64,
) -> Result<Shown, glib::Error> {
    let filtered = look
        .diagram(inverted)
        .and_then(|page| filtered(svg, page, look.fills(page)));
    let (texture, size) = rasterise(filtered.as_deref().unwrap_or(svg).as_bytes(), scale, zoom)?;
    Ok(Shown {
        original: None,
        texture,
        size: Some(size),
        frames: Vec::new(),
    })
}

/// The classifier's verdict on `texture`. One too large to look at is not a document, unmeasured.
pub(crate) fn measure(texture: &gdk::Texture) -> Verdict {
    match pixels(texture) {
        Some(p) => recolour::classify(&p.data, p.width, p.height),
        None => Verdict {
            paper: 0.0,
            colours: 0,
            document: false,
        },
    }
}

/// `texture`'s pixels, or `None` above [`recolour::MAX_PIXELS`]: such an image is left alone
/// rather than held twice.
pub(crate) fn pixels(texture: &gdk::Texture) -> Option<Pixels> {
    let (width, height) = (texture.width() as u32, texture.height() as u32);
    if u64::from(width) * u64::from(height) > recolour::MAX_PIXELS {
        return None;
    }
    let mut downloader = gdk::TextureDownloader::new(texture);
    downloader.set_format(gdk::MemoryFormat::R8g8b8a8);
    let (bytes, stride) = downloader.download_bytes();
    // `recolour` wants the rows packed, as a download nearly always is; a padded one is cut
    // down to its pixels.
    let row = width as usize * 4;
    let data = match stride == row {
        true => bytes.to_vec(),
        false => bytes
            .chunks(stride)
            .flat_map(|r| &r[..row])
            .copied()
            .collect(),
    };
    Some(Pixels {
        data,
        width,
        height,
    })
}

/// [`verdict`], measured by `measure` when there is none yet. A measurement that could not be
/// taken is not kept.
fn classified(path: &Path, measure: impl FnOnce() -> Option<Verdict>) -> Option<Verdict> {
    if let Some(verdict) = verdict(path) {
        return Some(verdict);
    }
    let verdict = measure()?;
    if let (Some(stamp), Ok(mut cache)) = (stamp(path), verdicts().lock()) {
        cache.insert(path.to_path_buf(), (stamp, verdict));
    }
    Some(verdict)
}

/// Process-wide file-classification cache shared by image tabs and previews.
fn verdicts() -> &'static Mutex<HashMap<PathBuf, (Stamp, Verdict)>> {
    static VERDICTS: OnceLock<Mutex<HashMap<PathBuf, (Stamp, Verdict)>>> = OnceLock::new();
    VERDICTS.get_or_init(Mutex::default)
}

/// Which version of a file a verdict was taken on: its mtime and size.
pub(crate) type Stamp = (SystemTime, u64);

pub(crate) fn stamp(path: &Path) -> Option<Stamp> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// An SVG's text with the recolouring filter around its content, drawn over its own paper when
/// `fill` asks for it ([`Look::fills`]).
fn svg_filtered(path: &Path, page: Page, fill: bool) -> Option<Vec<u8>> {
    let text = std::fs::read_to_string(path).ok()?;
    filtered(&text, page, fill).map(String::into_bytes)
}

/// [`svg_filtered`] of an SVG's text.
fn filtered(text: &str, (paper, ink): Page, fill: bool) -> Option<String> {
    match fill {
        true => recolour::recolour_svg_on_paper(text, paper, ink),
        false => recolour::recolour_svg(text, paper, ink),
    }
}

/// Line art, always recoloured: the vector counterpart of a scan.
pub(crate) fn svg(path: &Path) -> bool {
    extension(path) == "svg"
}

/// Whether `path` is an animated GIF, WebP or PNG, which [`frames`] plays and an export carries
/// as it is. Reads the file, so off the main thread.
fn animated(path: &Path) -> bool {
    std::fs::File::open(path).is_ok_and(animation::animated)
}

/// A GIF of two 1 × 1 frames, red then blue, a tenth of a second each, looping.
#[cfg(any(test, feature = "bench"))]
pub(crate) const TWO_FRAMES: &[u8] = b"GIF89a\x01\0\x01\0\x80\0\0\xE6\x1E\x1E\x1E\x1E\xE6\
    \x21\xFF\x0BNETSCAPE2.0\x03\x01\0\0\0\
    \x21\xF9\x04\x04\x0A\0\0\0\x2C\0\0\0\0\x01\0\x01\0\0\x02\x02\x44\x01\0\
    \x21\xF9\x04\x04\x0A\0\0\0\x2C\0\0\0\0\x01\0\x01\0\0\x02\x02\x4C\x01\0\x3B";

fn extension(path: &Path) -> String {
    path.extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

mod imp {
    use std::cell::{Cell, OnceCell, RefCell};

    use gtk::prelude::*;
    use gtk::subclass::prelude::*;
    use gtk::{gdk, glib};

    #[derive(Default)]
    pub struct Scaled {
        pub texture: OnceCell<gdk::Texture>,
        pub size: Cell<(i32, i32)>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Scaled {
        const NAME: &'static str = "AccentScaled";
        type Type = super::Scaled;
        type Interfaces = (gdk::Paintable,);
    }

    impl ObjectImpl for Scaled {}

    impl PaintableImpl for Scaled {
        fn flags(&self) -> gdk::PaintableFlags {
            gdk::PaintableFlags::STATIC_SIZE | gdk::PaintableFlags::STATIC_CONTENTS
        }

        fn intrinsic_width(&self) -> i32 {
            self.size.get().0
        }

        fn intrinsic_height(&self) -> i32 {
            self.size.get().1
        }

        fn snapshot(&self, snapshot: &gdk::Snapshot, width: f64, height: f64) {
            if let Some(texture) = self.texture.get() {
                texture.snapshot(snapshot, width, height);
            }
        }
    }

    #[derive(Default)]
    pub struct Animated {
        pub frames: OnceCell<Vec<super::Frame>>,
        /// The frame on show.
        pub at: Cell<usize>,
        /// The timer to the next frame.
        pub next: RefCell<Option<glib::SourceId>>,
        /// Whether it was drawn since the timer last moved it on.
        pub drawn: Cell<bool>,
    }

    impl Animated {
        pub fn frame(&self) -> &gdk::Texture {
            &self.frames.get().expect("set in `new`")[self.at.get()].0
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Animated {
        const NAME: &'static str = "AccentAnimated";
        type Type = super::Animated;
        type Interfaces = (gdk::Paintable,);
    }

    impl ObjectImpl for Animated {
        fn dispose(&self) {
            if let Some(next) = self.next.take() {
                next.remove();
            }
        }
    }

    impl PaintableImpl for Animated {
        fn flags(&self) -> gdk::PaintableFlags {
            gdk::PaintableFlags::STATIC_SIZE
        }

        fn intrinsic_width(&self) -> i32 {
            self.frame().width()
        }

        fn intrinsic_height(&self) -> i32 {
            self.frame().height()
        }

        fn current_image(&self) -> gdk::Paintable {
            self.frame().clone().upcast()
        }

        fn snapshot(&self, snapshot: &gdk::Snapshot, width: f64, height: f64) {
            self.frame().snapshot(snapshot, width, height);
            self.drawn.set(true);
            if self.next.borrow().is_none() {
                self.obj().play();
            }
        }
    }
}

glib::wrapper! {
    /// Show a high-resolution texture at its logical size, matching GTK's private GtkScaler.
    pub struct Scaled(ObjectSubclass<imp::Scaled>) @implements gdk::Paintable;
}

impl Scaled {
    fn new(texture: &gdk::Texture, width: i32, height: i32) -> Scaled {
        let scaled: Scaled = glib::Object::new();
        let _ = scaled.imp().texture.set(texture.clone());
        scaled.imp().size.set((width, height));
        scaled
    }

    /// The texture it draws.
    pub fn texture(&self) -> gdk::Texture {
        self.imp().texture.get().cloned().expect("set in `new`")
    }
}

glib::wrapper! {
    /// An animation's frames in turn, each for its delay, while it is drawn: one nothing draws —
    /// scrolled away, its tab behind another or closed — stops on its frame, its timer gone, and
    /// goes on once drawn again.
    pub struct Animated(ObjectSubclass<imp::Animated>) @implements gdk::Paintable;
}

impl Animated {
    fn new(frames: Vec<Frame>) -> Animated {
        let animated: Animated = glib::Object::new();
        let _ = animated.imp().frames.set(frames);
        animated
    }

    /// The timer to the next frame, after this one's delay, unless this is the last of an
    /// animation that plays once. When it fires, the next frame shows if this one was drawn
    /// meanwhile, and the animation stops if not.
    fn play(&self) {
        let imp = self.imp();
        let frames = imp.frames.get().expect("set in `new`");
        let Some(delay) = frames[imp.at.get()].1 else {
            return;
        };
        let animated = self.downgrade();
        let next = glib::timeout_add_local_once(delay, move || {
            let Some(animated) = animated.upgrade() else {
                return;
            };
            let imp = animated.imp();
            imp.next.take();
            if imp.drawn.replace(false) {
                let count = imp.frames.get().map_or(1, Vec::len);
                imp.at.set((imp.at.get() + 1) % count);
                animated.invalidate_contents();
                animated.play();
            }
        });
        imp.next.replace(Some(next));
    }

    /// The frame on show, and whether its timer runs, for a drill.
    #[cfg(feature = "bench")]
    pub fn playing(&self) -> (usize, bool) {
        (self.imp().at.get(), self.imp().next.borrow().is_some())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const DARK: Page = ([29, 29, 32], [235, 235, 235]);
    const CREAM: Page = ([253, 246, 227], [101, 123, 131]);
    const NIGHT: Page = ([0, 43, 54], [131, 148, 150]);

    /// An SVG whose drawing is HTML alone is told from one that draws besides, and from an empty
    /// one without HTML.
    #[test]
    fn an_svg_of_html_alone_is_known() {
        let svg = |body: &str| {
            format!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"64\" height=\"64\"><style>p {{ color: red; }}</style>{body}</svg>"
            )
        };
        let html = "<foreignObject width=\"100%\" height=\"100%\"><body xmlns=\"http://www.w3.org/1999/xhtml\"><p>hi</p><svg><rect width=\"9\" height=\"9\"/></svg></body></foreignObject>";
        assert!(html_only(svg(html).as_bytes()));
        let drawn = format!("<rect width=\"8\" height=\"8\"/>{html}");
        assert!(!html_only(svg(&drawn).as_bytes()));
        assert!(!html_only(svg("").as_bytes()));
    }

    /// Verify document recolouring, opposite-half inversion and transparent-paper filling.
    /// Only pages differing from the window background fill transparent areas.
    #[test]
    fn a_theme_recolours_a_document_and_inverting_takes_the_other_half() {
        let light = Look {
            theme: None,
            opposite: Some(DARK),
            images: true,
            diagrams: true,
        };
        let dark = Look {
            theme: Some(DARK),
            opposite: None,
            images: true,
            diagrams: true,
        };
        let cream = Look {
            theme: Some(CREAM),
            opposite: Some(NIGHT),
            images: true,
            diagrams: true,
        };
        // Images left alone: none recoloured, and an inverted one, photo or not, on the theme's.
        let off = Look {
            images: false,
            ..dark
        };
        // (look, document, inverted) -> (palette, filled)
        let table = [
            (light, false, false, None),
            (light, true, false, None),
            (light, false, true, Some((DARK, true))),
            (light, true, true, Some((DARK, true))),
            (dark, false, false, None),
            (dark, true, false, Some((DARK, false))),
            (dark, false, true, None),
            (dark, true, true, None),
            (cream, true, false, Some((CREAM, false))),
            (cream, false, true, Some((NIGHT, true))),
            (off, true, false, None),
            (off, false, true, Some((DARK, false))),
        ];
        for (look, document, inverted, want) in table {
            let got = look.palette(document, inverted).map(|p| (p, look.fills(p)));
            assert_eq!(
                got, want,
                "{look:?} document={document} inverted={inverted}"
            );
        }
        // Paper shows every image as its file, inverted or not.
        for (document, inverted) in [(false, false), (true, false), (false, true), (true, true)] {
            assert_eq!(Look::paper().palette(document, inverted), None);
        }
        // Only a theme's own recolouring turns on what the image shows.
        assert!(!light.asks(false) && dark.asks(false) && cream.asks(false));
        assert!(!light.asks(true) && !dark.asks(true) && !cream.asks(true));
    }

    /// The shades of [`grey_tiff`]'s six pixels, row by row.
    const SHADES: [u8; 6] = [10, 20, 30, 40, 50, 60];

    /// A 3 × 2 grey TIFF, each pixel its own shade, stored the way `tag` says to turn it.
    pub(crate) fn grey_tiff(tag: u16) -> Vec<u8> {
        // Little-endian: the header, the pixels, then the directory.
        let entries: [(u16, u16, u32); 10] = [
            (256, 3, 3), // width
            (257, 3, 2), // height
            (258, 3, 8), // bits per sample
            (259, 3, 1), // no compression
            (262, 3, 1), // black is zero
            (273, 4, 8), // the strip's offset
            (274, 3, u32::from(tag)),
            (277, 3, 1), // samples per pixel
            (278, 3, 2), // rows per strip
            (279, 4, 6), // the strip's length
        ];
        let mut file = [&b"II*\0"[..], &14u32.to_le_bytes(), &SHADES].concat();
        file.extend(10u16.to_le_bytes());
        for (id, kind, value) in entries {
            file.extend(
                [
                    &id.to_le_bytes()[..],
                    &kind.to_le_bytes(),
                    &1u32.to_le_bytes(),
                ]
                .concat(),
            );
            file.extend(value.to_le_bytes());
        }
        file.extend(0u32.to_le_bytes());
        file
    }

    /// An animation shows each of its frames in turn, each recoloured as a still would be:
    /// inverted under Light, onto Dark's page. A still has none.
    #[test]
    fn an_animation_shows_every_frame_recoloured() {
        let light = Look {
            theme: None,
            opposite: Some(DARK),
            images: true,
            diagrams: true,
        };
        let dir = std::env::temp_dir();
        let (gif, tif) = (
            dir.join(format!("accent-{}.gif", std::process::id())),
            dir.join(format!("accent-{}-still.tif", std::process::id())),
        );
        std::fs::write(&gif, TWO_FRAMES).unwrap();
        std::fs::write(&tif, grey_tiff(1)).unwrap();
        let plain = show(&gif, None, light, false, 1, 1.0, None).unwrap();
        let inverted = show(&gif, None, light, true, 1, 1.0, None).unwrap();
        let still = show(&tif, None, light, false, 1, 1.0, None).unwrap();
        std::fs::remove_file(&gif).unwrap();
        std::fs::remove_file(&tif).unwrap();

        let delays: Vec<_> = plain.frames.iter().map(|f| f.1).collect();
        assert_eq!(delays, [Some(Duration::from_millis(100)); 2]);
        let shade = |frame: &Frame| pixels(&frame.0).unwrap().data[..3].to_vec();
        let shades = |shown: &Shown| shown.frames.iter().map(shade).collect::<Vec<_>>();
        assert_eq!(shades(&plain), [[230, 30, 30], [30, 30, 230]]);
        let (plain, inverted) = (shades(&plain), shades(&inverted));
        assert!(inverted[0] != plain[0] && inverted[1] != plain[1] && inverted[0] != inverted[1]);
        assert!(still.frames.is_empty());
    }

    /// A raster whose header claims more than [`MAX_DECODED`] is refused before GDK is handed
    /// it, file or bytes, and the error is the one a file that does not read gets: the tab says
    /// why it cannot open it, the preview shows the missing-image sign. GDK would map 14.4 GB
    /// for this file before finding it holds no pixels, and says so in words of its own, so the
    /// message tells which of the two refused it.
    #[test]
    fn a_raster_past_the_allowance_is_refused_before_it_is_decoded() {
        // A PNG of 60000 × 60000 RGBA whose image data is an empty zlib stream.
        let png = [
            &b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR"[..],
            &60000u32.to_be_bytes(),
            &60000u32.to_be_bytes(),
            b"\x08\x06\0\0\0\x80\xd2\x75\x42",
            b"\0\0\0\x08IDAT\x78\x9c\x03\0\0\0\0\x01\x48\x06\x89\xd2",
            b"\0\0\0\0IEND\xae\x42\x60\x82",
        ]
        .concat();
        let path = std::env::temp_dir().join(format!("accent-{}-huge.png", std::process::id()));
        std::fs::write(&path, &png).unwrap();
        let shown = show(&path, None, Look::paper(), false, 1, 1.0, None).err();
        let decoded = decode(&path).err();
        std::fs::remove_file(&path).unwrap();

        let bytes = show_bytes(&png, false, Look::paper(), 1, 1.0).err();
        let picture = picture(&glib::Bytes::from(&png[..]), "image/png").err();
        for e in [shown, decoded, bytes, picture] {
            let e = e.expect("refused");
            assert!(e.matches(gdk::TextureError::TooLarge), "{e}");
            assert_eq!(e.message(), "60000 × 60000 pixels is too large to show");
        }
    }

    /// An SVG is drawn at its own size and the display's scale, zoomed up to [`MAX_ZOOMED`]; one
    /// that would take more than [`MAX_DECODED`] at its own size is drawn within [`MAX_ZOOMED`]
    /// whatever the zoom, a diagram's picture too, still the size it declares.
    #[test]
    fn an_svg_past_the_allowance_is_drawn_within_the_zoom_budget() {
        let across = |zoom, size: (i32, i32), scale| {
            let times = f64::from(scale) * capped(zoom, size, scale);
            (f64::from(size.0) * times).round() as i32
        };
        assert_eq!(across(1.0, (800, 600), 2), 1600, "at the display's scale");
        assert_eq!(
            across(8.0, (1000, 1000), 1),
            4000,
            "zoomed within the budget"
        );
        assert_eq!(
            across(1.0, (6000, 6000), 2),
            12000,
            "at its own size past the budget"
        );
        assert_eq!(across(4.0, (60000, 60000), 1), 4000, "past the allowance");

        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="60000" height="60000"><rect width="60000" height="60000" fill="red"/></svg>"#;
        let (texture, size) = rasterise(svg, 1, 1.0).unwrap();
        assert_eq!(
            (texture.width(), texture.height(), size),
            (4000, 4000, (60000, 60000))
        );
        let picture = picture(&glib::Bytes::from_static(svg), "image/svg+xml").unwrap();
        assert_eq!((picture.width(), picture.height()), (4000, 4000));
    }

    /// A preview's column gets a raster reduced to it and a quarter, upright, its size the file's
    /// and its verdict taken on the whole; a restyle recolours that without reading the file, a
    /// column twice as wide reads it again, and the tab gets every pixel.
    #[test]
    fn a_preview_holds_a_raster_reduced_to_its_column() {
        // 400 × 200: a black quarter on the left, white paper for the rest.
        let data: Vec<u8> = (0..200 * 400)
            .flat_map(|i| match i % 400 < 100 {
                true => [0, 0, 0, 255],
                false => [255, 255, 255, 255],
            })
            .collect();
        let png = Pixels {
            data,
            width: 400,
            height: 200,
        }
        .texture()
        .save_to_png_bytes();
        let dark = Look {
            theme: Some(DARK),
            opposite: None,
            images: true,
            diagrams: true,
        };
        let path = std::env::temp_dir().join(format!("accent-{}-wide.png", std::process::id()));
        std::fs::write(&path, &png).unwrap();
        let tab = show(&path, None, Look::paper(), false, 1, 1.0, None).unwrap();
        assert!(verdict(&path).is_none(), "Light has nothing to judge");
        let preview = show(&path, None, Look::paper(), false, 1, 1.0, Some(100)).unwrap();
        let wider = show(
            &path,
            preview.original.clone(),
            dark,
            false,
            1,
            1.0,
            Some(200),
        );
        let judged = verdict(&path);
        std::fs::remove_file(&path).unwrap();
        let restyled = show(
            &path,
            preview.original.clone(),
            dark,
            false,
            1,
            1.0,
            Some(100),
        );

        let pixels_of = |s: &Shown| (s.texture.width(), s.texture.height());
        assert_eq!((pixels_of(&tab), tab.size), ((400, 200), None));
        assert_eq!(
            (pixels_of(&preview), preview.size),
            ((125, 63), Some((400, 200)))
        );
        let paintable = preview.paintable();
        assert_eq!(
            (paintable.intrinsic_width(), paintable.intrinsic_height()),
            (400, 200)
        );
        let p = pixels(&preview.texture).unwrap();
        let at = |x: usize| p.data[(30 * 125 + x) * 4];
        assert_eq!((at(10), at(115)), (0, 255), "black left, white right");
        assert!(judged.is_some_and(|v| v.document), "judged on the whole");
        let restyled = restyled.expect("recoloured as held, the file gone");
        assert_eq!(
            (pixels_of(&restyled), restyled.size),
            ((125, 63), Some((400, 200)))
        );
        assert_ne!(
            pixels(&restyled.texture).unwrap().data,
            p.data,
            "onto Dark's page"
        );
        assert_eq!(pixels_of(&wider.unwrap()), (250, 125), "read again");
    }

    /// A raster is turned upright before it is reduced, so its size is the upright file's.
    #[test]
    fn a_reduced_raster_is_upright() {
        let path = std::env::temp_dir().join(format!("accent-{}-turned.tif", std::process::id()));
        std::fs::write(&path, grey_tiff(6)).unwrap();
        let shown = show(&path, None, Look::paper(), false, 1, 1.0, Some(1)).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(shown.size, Some((2, 3)));
        assert_eq!((shown.texture.width(), shown.texture.height()), (1, 2));
    }

    /// A TIFF comes out of [`decode`] upright whatever its tag, GDK having done part of the turn
    /// ([`after_libtiff`]).
    #[test]
    fn a_tiff_is_decoded_upright() {
        for tag in 1..=8u16 {
            let path =
                std::env::temp_dir().join(format!("accent-{}-{tag}.tif", std::process::id()));
            std::fs::write(&path, grey_tiff(tag)).unwrap();
            let decoded = pixels(&decode(&path).unwrap()).unwrap();
            std::fs::remove_file(&path).unwrap();

            let grey: Vec<u8> = SHADES.iter().flat_map(|&v| [v, v, v, 255]).collect();
            let (want, width, height) = orientation::apply(&grey, 3, 2, tag as u8);
            let got = (decoded.data, decoded.width, decoded.height);
            assert_eq!(got, (want, width, height), "tag {tag}");
        }
    }
}

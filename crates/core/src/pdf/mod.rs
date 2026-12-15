//! Shared PDF rendering, glyph geometry, selections and annotations, with plain data for GTK,
//! CLI and Android: pdfium renders and reads the text, `accent_pdf` reads the outline, links and
//! information dictionary and writes every edit (`cos`).
//!
//! All [`Rect`]s use points of the page as it is shown, with a top-left origin and downward y.
//! Everything read off a page comes from its own space, bottom-left and turned by its `/Rotate`,
//! through its `Space` (`doc.rs`), as [`Rect::from_pdf`] brings pdfium's rectangles, and the
//! writers take what they write back through it.

mod annot;
mod appearance;
mod clip;
mod cos;
mod doc;
mod form;
mod ink;
pub mod ledger;
mod pages;
mod picture;
#[cfg(test)]
mod tests;
mod text;
mod typed;
mod xfa;

pub use crate::page_edit::PageEdit;
/// An object of the document, what a form field and its widgets are named by, and what a form
/// says as a whole.
pub use accent_pdf::{Form, Ref};
pub use annot::{LinkHighlights, highlight_quads, link_annotations};
pub use clip::Clip;
pub use doc::{A4, PdfDoc, TexPage, blank_pdf};
pub use form::{Da, FieldAction, FieldKind, FieldValue, Filled, FormField, Reset};
pub use ink::{
    Drawn, IDENTITY, Matrix, apply, catmull_rom, cut, hit, invert, lassoed, rotation, swept, then,
    thin,
};
pub use ledger::{Ink, NamedInk, NamedPicture, NamedText, Renamed, Walked, fresh_id};
pub use picture::{MAX_SIDE, Picture, PlacedPicture, picture_corners, picture_size, upright};
pub use text::{
    line_at, line_top, link_with_alias, same_quads, selection_link, selection_quads, word_at,
};
pub use typed::{BASELINE, LEADING, PADDING, TextStyle, Typed, TypedText, typeable};

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};

use crate::{Error, Result};
use pdfium_render::prelude::*;
use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------------------------------------
// Library location + global binding
// ---------------------------------------------------------------------------------------------

/// Directory that contains libpdfium (`libpdfium.so`, `libpdfium.dylib` on macOS).
///
/// `ACCENT_PDFIUM_DIR` overrides it, then `../lib/accent` next to the executable, which is where
/// `make install` and the Flatpak manifest put the library; otherwise `<workspace>/vendor/pdfium`.
///
// ponytail: the last fallback is baked in from `CARGO_MANIFEST_DIR` at build time and is only
// correct in this checkout, which is all `cargo test` and `cargo run` need. The exe-relative step
// above it is what a shipped desktop app needs. Android is still uncovered: the APK's `jniLibs`
// has no such layout, so there this yields a nonexistent directory and `bind_to_system_library()`
// does the work.
pub fn library_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("ACCENT_PDFIUM_DIR") {
        return PathBuf::from(dir);
    }
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|bin| bin.join("../lib/accent")))
        .filter(|dir| Pdfium::pdfium_platform_library_name_at_path(dir).exists())
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vendor/pdfium"))
}

// `Pdfium` may be initialised exactly once per process (it asserts on a second `Pdfium::new`), and
// a document borrows it. Parking it in a `OnceLock` is what buys us `PdfDocument<'static>` and
// therefore a `PdfDoc` that callers can move around freely.
static PDFIUM: OnceLock<Option<Pdfium>> = OnceLock::new();

pub(super) fn pdfium() -> Result<&'static Pdfium> {
    PDFIUM
        .get_or_init(|| {
            Pdfium::bind_to_library(Pdfium::pdfium_platform_library_name_at_path(&library_dir()))
                .or_else(|_| Pdfium::bind_to_system_library())
                .map(Pdfium::new)
                .ok()
        })
        .as_ref()
        .ok_or_else(|| {
            Error::Pdf(format!(
                "libpdfium not found in {} nor in the system library path \
                 (set ACCENT_PDFIUM_DIR)",
                library_dir().display()
            ))
        })
}

/// What pdfium refused while doing `what`. Its own `Display` is a `{:#?}` over several lines, so a
/// message takes the one-line `Debug`.
pub(super) fn refused(what: impl std::fmt::Display) -> impl FnOnce(PdfiumError) -> Error {
    move |e| Error::Pdf(format!("{what}: {e:?}"))
}

/// Whether a usable `libpdfium` was found. Callers that can degrade (and tests) check this first.
pub fn available() -> bool {
    pdfium().is_ok()
}

// Pdfium is not thread-safe; its authors recommend parallel *processes*, not threads. pdfium-render
// 0.9.4's `thread_safe` puts each call behind a process-wide mutex of its own (0.9.0 to 0.9.3 only
// added `Send`/`Sync`, and two threads touching pdfium aborted with `free(): invalid size`). One
// call at a time is not one operation at a time, though: a tile loads or reuses a page, draws it
// and copies its bitmap, and pdfium's last error and pdfium-render's page cache are shared. So
// every entry point below still holds this lock for the whole operation, closing a document
// included; the reader pdfium calls back into (`doc::Tail`) takes neither lock.
//
// ponytail: a global lock means page renders never overlap, so a background pre-render blocks the
// visible one. That is the ceiling. Upgrade path when it bites: give each worker its own pdfium in
// a separate process and ship bitmaps over a pipe, which is what upstream recommends anyway.
static CALLS: Mutex<()> = Mutex::new(());

pub(super) fn lock() -> MutexGuard<'static, ()> {
    // A panic mid-call leaves pdfium's own state untouched, so a poisoned lock is still usable.
    CALLS.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------------------------------------------------------------------------------------------
// Plain data types
// ---------------------------------------------------------------------------------------------

/// A rectangle in page points, origin top-left, `top <= bottom`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Rect {
    pub const ZERO: Rect = Rect {
        left: 0.0,
        top: 0.0,
        right: 0.0,
        bottom: 0.0,
    };

    /// The rectangle two corners span, in either order: what a drag from `a` to `b` covers.
    pub fn from_corners(a: (f32, f32), b: (f32, f32)) -> Rect {
        Rect {
            left: a.0.min(b.0),
            top: a.1.min(b.1),
            right: a.0.max(b.0),
            bottom: a.1.max(b.1),
        }
    }

    /// Whether a point is inside, edges included.
    pub fn contains(&self, (x, y): (f32, f32)) -> bool {
        (self.left..=self.right).contains(&x) && (self.top..=self.bottom).contains(&y)
    }

    /// A rectangle pdfium reads in the page's own space, as `space` shows it.
    fn from_pdf(r: PdfRect, space: doc::Space) -> Self {
        space.rect([r.left(), r.bottom(), r.right(), r.top()].map(|e| e.value))
    }

    /// The same rectangle with `by` points of room on every side, which is the grip a hit test
    /// allows itself.
    pub fn grow(self, by: f32) -> Rect {
        Rect {
            left: self.left - by,
            top: self.top - by,
            right: self.right + by,
            bottom: self.bottom + by,
        }
    }

    /// Smallest rectangle containing both.
    pub fn union(self, o: Rect) -> Rect {
        Rect {
            left: self.left.min(o.left),
            top: self.top.min(o.top),
            right: self.right.max(o.right),
            bottom: self.bottom.max(o.bottom),
        }
    }

    pub fn width(&self) -> f32 {
        self.right - self.left
    }

    pub fn height(&self) -> f32 {
        self.bottom - self.top
    }

    /// The box round this one under `m`: exact for a map that keeps the axes, and round the
    /// turned box for one that turns it.
    pub fn under(self, m: Matrix) -> Rect {
        let corners = self.quad_corners().map(|q| apply(m, q));
        let at = |q: (f32, f32)| Rect::from_corners(q, q);
        corners
            .into_iter()
            .map(at)
            .reduce(Rect::union)
            .unwrap_or(self)
    }

    /// The four corners in the Z-order a PDF `/QuadPoints` array expects:
    /// top-left, top-right, bottom-left, bottom-right. Still in top-left-origin points; the
    /// writer flips y when it eventually emits the annotation.
    pub fn quad_corners(&self) -> [(f32, f32); 4] {
        [
            (self.left, self.top),
            (self.right, self.top),
            (self.left, self.bottom),
            (self.right, self.bottom),
        ]
    }
}

/// How a free-hand stroke is drawn: what the pen, the highlighter and anything later put on the
/// page differ by.
///
/// `multiply` is what makes a highlighter one: the stroke darkens what is under it instead of
/// covering it, so the text stays readable through the colour.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct InkStyle {
    /// Stroke width in page points.
    pub width: f32,
    pub rgba: [u8; 4],
    pub multiply: bool,
}

/// A shape drawn in one drag, in top-left page points.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Shape {
    Line { a: (f32, f32), b: (f32, f32) },
    Rect(Rect),
    Circle { centre: (f32, f32), radius: f32 },
}

/// One `/Ink` annotation as the Select tool sees it: its object, its path flattened to a
/// polyline, its `/Rect`, and how it is drawn.
#[derive(Debug, Clone, PartialEq)]
pub struct InkShape {
    pub at: accent_pdf::Ref,
    pub points: Vec<(f32, f32)>,
    pub bounds: Rect,
    pub style: InkStyle,
    /// Whether the partial eraser cuts it: ours, along its path, and another editor's along its
    /// `/InkList` when every path it draws is drawn alike, so the pieces, drawn as ours, look as
    /// it did. One without an `/InkList`, which may draw in a space of its own, or whose paths
    /// differ in colour or width, is taken whole.
    pub cuttable: bool,
    /// Whether it is a stroke of ours, which Select All takes, and not another editor's.
    pub ours: bool,
}

/// What a cut did to one stroke: what it drew, the objects of the pieces drawn in its place, and
/// how much of the page that changed.
#[derive(Debug, Clone)]
pub struct Cut {
    pub was: Drawn,
    pub left: Vec<accent_pdf::Ref>,
    pub area: Rect,
}

/// What a recolour did to one stroke or text, and the box it covered and now covers.
#[derive(Debug, Clone)]
pub enum Recoloured {
    /// One of ours, given the colour in its place: the colour it had.
    InPlace { was: [u8; 3], area: Rect },
    /// Another editor's stroke, taken off as an erase takes it and drawn again as strokes of
    /// ours, one for each stroke of its `/InkList`.
    Redrawn {
        was: Drawn,
        pieces: Vec<accent_pdf::Ref>,
        area: Rect,
    },
}

/// A rendered page. `data` is tightly packed RGBA8, `width * height * 4` bytes.
pub struct RgbaImage {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

/// How a page is recoloured on its way to the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Theme {
    /// Exactly as the document defines it.
    Plain,
    /// Remapped so the document's paper lands on `paper` and its ink on `ink`, keeping each
    /// pixel's own chroma so a coloured figure stays coloured.
    Recolour { paper: [u8; 3], ink: [u8; 3] },
}

/// One character with its box on the page. `index` is pdfium's character index and is what
/// [`Selection`] refers to.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Glyph {
    pub ch: char,
    pub rect: Rect,
    pub index: usize,
}

/// A range of glyph indices on one page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Selection {
    pub page: usize,
    pub start: usize,
    pub end: usize,
}

/// An Obsidian-style selection link plus everything needed to re-anchor it ourselves.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SelectionLink {
    pub link: String,
    pub quads: Vec<Rect>,
    pub text: String,
}

/// An existing `/Highlight` annotation read out of the document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Highlight {
    pub page: usize,
    pub quads: Vec<Rect>,
    pub color: [u8; 4],
    pub contents: Option<String>,
}

/// What another reader wrote on a page: an annotation's `/Contents`, its author, and where it
/// answers the pointer. A comment, not a note: a note is a markdown file here.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Comment {
    pub areas: Vec<Rect>,
    pub text: String,
    pub author: Option<String>,
}

/// Where a `/Link` annotation points.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum LinkTarget {
    /// Another page of the same document. `top` is the y the viewer should scroll to, in points
    /// of the *target* page, top-left origin; `None` means "keep the current position".
    Page {
        page: usize,
        top: Option<f32>,
    },
    Uri(String),
    File(Elsewhere),
}

/// A place in another PDF (`/GoToR`): the file as a link or a bookmark names it, relative to
/// this document's folder unless absolute, and where in it, which that file's
/// [`PdfDoc::destination`] reads.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Elsewhere {
    pub file: String,
    pub dest: Remote,
}

/// Where in another PDF a link leads: a page of it and the y its view wants at the top, in that
/// page's own space (y up), its height being that file's to know; or a destination it names.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Remote {
    Page { page: usize, y: Option<f32> },
    Named(Vec<u8>),
}

/// A `/Link` annotation: the clickable box and where it leads.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Link {
    pub rect: Rect,
    pub target: LinkTarget,
}

/// One entry of the document outline, flattened depth-first: the page it leads to, or the place
/// in another PDF.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Outline {
    pub depth: usize,
    pub title: String,
    pub page: Option<usize>,
    pub file: Option<Elsewhere>,
}

/// What a document says about itself: its information dictionary, each entry `None` where it
/// says nothing, and the PDF version its header declares.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Info {
    pub title: Option<String>,
    pub author: Option<String>,
    pub subject: Option<String>,
    pub keywords: Option<String>,
    /// The application that made the document; `producer` is what turned it into a PDF.
    pub creator: Option<String>,
    pub producer: Option<String>,
    /// When the document was made, and last changed, in seconds since the epoch.
    pub created: Option<i64>,
    pub modified: Option<i64>,
    pub version: Option<String>,
}

/// A PDF date, `D:YYYYMMDDHHmmSSOHH'mm'` with everything after the year optional (PDF 32000-1,
/// 7.9.4), as seconds since the epoch; `None` where it does not read as one. Lenient as readers
/// are: the `D:` may be missing and the zone's apostrophes too, and no zone is UTC.
pub fn parse_date(text: &str) -> Option<i64> {
    let text = text.trim();
    let text = text.strip_prefix("D:").unwrap_or(text);
    let digits = text
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(text.len());
    let (stamp, zone) = text.split_at(digits);
    if !(4..=14).contains(&stamp.len()) || stamp.len() % 2 != 0 {
        return None;
    }
    let field = |at: usize, unset: i64| -> Option<i64> {
        stamp
            .get(at..at + 2)
            .map_or(Some(unset), |f| f.parse().ok())
    };
    let year: i64 = stamp[..4].parse().ok()?;
    let (month, day) = (field(4, 1)?, field(6, 1)?);
    let (hour, minute, second) = (field(8, 0)?, field(10, 0)?, field(12, 0)?);
    let clock = hour <= 23 && minute <= 59 && second <= 59;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || !clock {
        return None;
    }
    let offset = match zone.chars().next() {
        None | Some('Z') => 0,
        Some(sign @ ('+' | '-')) => {
            let hm: String = zone[1..].chars().filter(|c| *c != '\'').collect();
            let hours: i64 = hm.get(..2)?.parse().ok()?;
            let minutes: i64 = hm.get(2..4).map_or(Some(0), |m| m.parse().ok())?;
            let east = hours * 3600 + minutes * 60;
            if sign == '+' { east } else { -east }
        }
        _ => return None,
    };
    let days = days_from_civil(year, month, day);
    Some(days * 86_400 + hour * 3600 + minute * 60 + second - offset)
}

/// Days from 1970-01-01 to a date of the proleptic Gregorian calendar: Howard Hinnant's
/// `days_from_civil` (<https://howardhinnant.github.io/date_algorithms.html>).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let of_era = year - era * 400;
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let of_cycle = of_era * 365 + of_era / 4 - of_era / 100 + of_year;
    era * 146_097 + of_cycle - 719_468
}

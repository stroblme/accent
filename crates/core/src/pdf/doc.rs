//! The document: opening, page sizes, rendering, text, links, the outline, search and saving.
//!
//! pdfium renders the document and reads its text, and never writes it; `accent_pdf` reads its
//! links, outline and information dictionary. An edit goes into the session's update
//! ([`Objects`]), and pdfium is opened again over the file with that update after it ([`Tail`]),
//! which is also what a save writes: the file's bytes as they were read, then one section.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::{Arc, Mutex};

use super::cos::{Objects, number};
use super::refused;
use crate::{Error, Result};
use accent_pdf::{Object, Pdf, Ref, Source};
use pdfium_render::prelude::*;

use super::text::word_edge;
use super::{
    Elsewhere, Glyph, Info, Link, LinkTarget, Matrix, Outline, Rect, Remote, RgbaImage, Theme,
    apply, invert, lock, parse_date, pdfium, then,
};
use crate::fs::Etag;
use crate::recolour::recolour;
use crate::search::Options;

pub struct PdfDoc {
    // `Option` only so that `Drop` can close the document while still holding `CALLS`; it is
    // `Some` for the whole life of the value.
    doc: Option<PdfDocument<'static>>,
    /// The last page rendered, retaining its parsed paths and decoded images across tiles.
    /// Closed under CALLS before the document is replaced or dropped.
    rendered: Mutex<Option<(usize, PdfPage<'static>)>>,
    /// What each node of the page tree gives the pages under it of what a [`Space`] is read from
    /// ([`PdfDoc::given`]), by its object, read once: nothing in a session changes a page's boxes
    /// or turn.
    nodes: Mutex<HashMap<Ref, Given>>,
    /// The file the document was read from, and what it looked like when it was opened. See
    /// [`PdfDoc::intact`].
    file: (Arc<File>, Etag),
    /// What the session's update follows: that file, or the bytes pdfium repaired a damaged one
    /// into, which are then `repaired` and saved whole.
    base: Arc<dyn Source>,
    base_len: u64,
    repaired: bool,
    pub(super) cos: Objects,
    /// The update as pdfium was last opened over it, which a save writes after the base.
    section: Arc<Vec<u8>>,
}

impl Drop for PdfDoc {
    fn drop(&mut self) {
        let _guard = lock();
        self.rendered
            .get_mut()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        drop(self.doc.take());
    }
}

/// What pdfium reads: the base's first `base_len` bytes, then the session's section. The base is
/// read at offsets (`pread`), so no file position is shared with anything else reading it.
struct Tail {
    base: Arc<dyn Source>,
    base_len: u64,
    section: Arc<Vec<u8>>,
    at: u64,
}

impl Read for Tail {
    /// As much of `buf` as there is: pdfium takes a short read of a block for the whole of it.
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut done = 0;
        while done < buf.len() {
            let n = match self.at.checked_sub(self.base_len) {
                None => {
                    let want = (buf.len() - done).min((self.base_len - self.at) as usize);
                    self.base.read_at(self.at, &mut buf[done..done + want])?
                }
                Some(from) => {
                    let rest = self.section.get(from as usize..).unwrap_or_default();
                    let n = rest.len().min(buf.len() - done);
                    buf[done..done + n].copy_from_slice(&rest[..n]);
                    n
                }
            };
            if n == 0 {
                break;
            }
            self.at += n as u64;
            done += n;
        }
        Ok(done)
    }
}

impl Seek for Tail {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let len = self.base_len + self.section.len() as u64;
        let at = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::End(by) => len.checked_add_signed(by),
            SeekFrom::Current(by) => self.at.checked_add_signed(by),
        };
        self.at = at.ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.at)
    }
}

/// The objects of `base` and its pages, as `accent_pdf` reads them.
fn objects_of(base: &Arc<dyn Source>) -> accent_pdf::Result<(Pdf, Vec<Ref>)> {
    let pdf = Pdf::open(base.clone())?;
    let pages = pdf.pages()?;
    Ok((pdf, pages))
}

impl PdfDoc {
    pub fn open(path: impl AsRef<Path>) -> Result<PdfDoc> {
        let path = path.as_ref();
        PdfDoc::from_file(File::open(path).map_err(|e| Error::io(path.display(), e))?)
    }

    /// A document read from a file already open, which is read as it is needed for as long as
    /// the document lives.
    pub(super) fn from_file(file: File) -> Result<PdfDoc> {
        let read = Etag::from_meta(&file.metadata().map_err(|e| Error::io("the pdf", e))?);
        PdfDoc::over(Arc::new(file), read)
    }

    /// Whether the file this document is read from is still the one it was opened on.
    ///
    /// pdfium reads a file as it needs it, a page at a time, so a file written into in place —
    /// which is how pdflatex writes its output — leaves every page not read yet rendering blank
    /// and every search on it finding nothing. A file replaced by a rename, as every save here,
    /// Syncthing and a remote fetch replace one, leaves the document reading the file it opened.
    pub fn intact(&self) -> bool {
        let (file, read) = &self.file;
        file.metadata()
            .is_ok_and(|meta| Etag::from_meta(&meta) == *read)
    }

    /// The document `file` holds, read by pdfium and by `accent_pdf`.
    ///
    /// A file `accent_pdf` cannot read as pdfium does — an xref that does not parse, an object
    /// that is not where the xref says, a page tree that loops or counts other pages — is nothing
    /// to append to. pdfium, which repairs what it reads, writes it out once, before it
    /// has rendered anything into it, and those bytes are the base: the first save writes them
    /// whole, and the file saved is sound for the next session to append to.
    ///
    /// A file whose xref names more objects than it can hold is refused before pdfium reads it,
    /// since pdfium holds an entry for each: 3 GB for 24 KB of xref stream (ISSUES.md).
    fn over(file: Arc<File>, etag: Etag) -> Result<PdfDoc> {
        let pdfium = pdfium()?;
        let base: Arc<dyn Source> = file.clone();
        let read = objects_of(&base);
        if let Err(accent_pdf::Error::TooManyObjects) = read {
            return Err(accent_pdf::Error::TooManyObjects.into());
        }
        let (doc, base, (pdf, pages), repaired) = {
            let _guard = lock();
            let tail = Tail {
                base: base.clone(),
                base_len: base.size(),
                section: Arc::default(),
                at: 0,
            };
            // Declared after the guard, so an early return closes it under the lock.
            let doc = pdfium
                .load_pdf_from_reader(tail, None)
                .map_err(refused("open pdf"))?;
            let count = doc.pages().len() as usize;
            match read {
                Ok((pdf, pages)) if pages.len() == count => (doc, base, (pdf, pages), false),
                _ => {
                    let bytes = doc.save_to_bytes().map_err(refused("repair pdf"))?;
                    let repaired: Arc<dyn Source> = Arc::new(bytes);
                    let read = objects_of(&repaired)?;
                    (doc, repaired, read, true)
                }
            }
        };
        let mut made = PdfDoc {
            doc: Some(doc),
            rendered: Mutex::new(None),
            nodes: Mutex::default(),
            file: (file, etag),
            base_len: base.size(),
            base,
            repaired,
            cos: Objects::new(pdf, pages),
            section: Arc::default(),
        };
        if repaired {
            made.reopen()?;
        }
        Ok(made)
    }

    /// pdfium opened again over the base and the session's update as it now stands: what every
    /// edit ends in. Whatever pdfium generated into the document it closes goes with it.
    pub(super) fn reopen(&mut self) -> Result<()> {
        let section = Arc::new(match self.cos.update.is_empty() {
            true => Vec::new(),
            false => self.cos.update.section(),
        });
        let tail = Tail {
            base: self.base.clone(),
            base_len: self.base_len,
            section: section.clone(),
            at: 0,
        };
        let pdfium = pdfium()?;
        let _guard = lock();
        let doc = pdfium
            .load_pdf_from_reader(tail, None)
            .map_err(refused("read the edited pdf"))?;
        // The document it replaces is closed here, under the lock.
        self.rendered
            .get_mut()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        self.doc = Some(doc);
        self.section = section;
        Ok(())
    }

    pub fn page_count(&self) -> usize {
        let _guard = lock();
        self.doc().pages().len() as usize
    }

    pub(super) fn doc(&self) -> &PdfDocument<'static> {
        self.doc.as_ref().expect("document is closed only in Drop")
    }

    pub(super) fn page(&self, page: usize) -> Result<PdfPage<'_>> {
        self.doc()
            .pages()
            .get(page as PdfPageIndex)
            .map_err(|e| Error::Pdf(format!("page {page}: {e:?}")))
    }

    /// Keep one parsed page across renders, under the same lock as every pdfium operation.
    /// Other readers load their own pages without evicting the one being drawn.
    fn rendering<T>(&self, page: usize, draw: impl FnOnce(&PdfPage<'_>) -> Result<T>) -> Result<T> {
        let _guard = lock();
        let mut rendered = self.rendered.lock().unwrap_or_else(|e| e.into_inner());
        if rendered.as_ref().is_none_or(|(at, _)| *at != page) {
            // Release a large page before loading another one.
            rendered.take();
            let loaded = self
                .doc()
                .pages()
                .get(page as PdfPageIndex)
                .map_err(|e| Error::Pdf(format!("page {page}: {e:?}")))?;
            *rendered = Some((page, loaded));
        }
        draw(&rendered.as_ref().expect("page loaded above").1)
    }

    /// Page width and height in points without loading its content. `FPDF_GetPageSizeByIndexF`
    /// reads the page tree, avoiding a costly parse for every page.
    pub fn page_size(&self, page: usize) -> Result<(f32, f32)> {
        let _guard = lock();
        let rect = self
            .doc()
            .pages()
            .page_size(page as PdfPageIndex)
            .map_err(|e| Error::Pdf(format!("page {page}: {e:?}")))?;
        Ok((rect.width().value, rect.height().value))
    }

    /// How page `page`'s own space lies on it as it is shown ([`Space`]).
    pub(super) fn space(&self, page: usize) -> Result<Space> {
        Ok(self.boxes(page)?.1)
    }

    /// Where page `page` as it is shown has SyncTeX's points ([`TexPage`]).
    pub fn tex_page(&self, page: usize) -> Result<TexPage> {
        let ([left, _, _, top], space) = self.boxes(page)?;
        Ok(TexPage {
            space,
            corner: (left, top),
        })
    }

    /// Page `page`'s `/MediaBox`, `[left, bottom, right, top]`, US Letter for none, and how its
    /// own space lies on it as it is shown: its `/CropBox` within that box, turned by its
    /// `/Rotate`, each inherited, as pdfium reads them (`CPDF_Page`).
    fn boxes(&self, page: usize) -> Result<([f32; 4], Space)> {
        let at = self.cos.page(page)?;
        let mut nodes = self.nodes.lock().unwrap_or_else(|e| e.into_inner());
        let [media, crop, rotate] = self.given(at, &mut nodes, 0)?;
        // `[left, bottom, right, top]`, its y up.
        let edges = |o: Option<Object>| {
            let r = self.cos.area(&o?)?;
            (r.width() > 0.0 && r.height() > 0.0).then_some([r.left, r.top, r.right, r.bottom])
        };
        let media = edges(media).unwrap_or([0.0, 0.0, 612.0, 792.0]);
        let [l, b, r, t] = media;
        let shown = edges(crop).map_or(media, |[cl, cb, cr, ct]| {
            [cl.max(l), cb.max(b), cr.min(r), ct.min(t)]
        });
        let rotate = rotate.and_then(|o| number(&self.cos.resolve(&o).ok()?));
        let rotate = rotate.map_or(0, |n| n as i64);
        let turn = (rotate / 90).rem_euclid(4) as u16 * 90;
        Ok((media, Space::new(shown, turn)))
    }

    /// The `/MediaBox`, `/CropBox` and `/Rotate` the page tree's node `at` gives a page under it,
    /// or is as a page: its own, else what the node above it gives (ISO 32000-1 §7.7.3.4), each
    /// node read once into `nodes`. A node's dictionary lists every page under it, so reading it
    /// again for each page took 1.8 ms a page on a flat tree of 2000 pages, where this takes 5 µs
    /// (2026-11-29).
    fn given(&self, at: Ref, nodes: &mut HashMap<Ref, Given>, depth: usize) -> Result<Given> {
        if let Some(given) = nodes.get(&at) {
            return Ok(given.clone());
        }
        // Deeper than any page tree but one that loops.
        if depth > 1024 {
            return Err(Error::Pdf("the page tree loops".to_string()));
        }
        let node = self.cos.dict(at)?;
        let mut given = [&b"MediaBox"[..], b"CropBox", b"Rotate"].map(|key| node.get(key).cloned());
        if let Some(parent) = node.get(b"Parent").and_then(Object::reference)
            && given.iter().any(Option::is_none)
        {
            let above = self.given(parent, nodes, depth + 1)?;
            for (own, above) in given.iter_mut().zip(above) {
                if own.is_none() {
                    *own = above;
                }
            }
        }
        nodes.insert(at, given.clone());
        Ok(given)
    }

    /// Every page's size in points, in one pass and without loading a single page.
    pub fn page_sizes(&self) -> Result<Vec<(f32, f32)>> {
        let _guard = lock();
        let sizes = self
            .doc()
            .pages()
            .page_sizes()
            .map_err(|e| Error::Pdf(format!("page sizes: {e:?}")))?;
        Ok(sizes
            .into_iter()
            .map(|rect| (rect.width().value, rect.height().value))
            .collect())
    }

    /// Render one page at `scale` pixels per point.
    pub fn render_page(&self, page: usize, scale: f32, theme: Theme) -> Result<RgbaImage> {
        let (width, height, mut data) = self.rendering(page, |p| {
            let config = PdfRenderConfig::new()
                .scale_page_by_factor(scale)
                .limit_render_image_cache_size(true)
                .render_annotations(true);
            let bitmap = p
                .render_with_config(&config)
                .map_err(|e| Error::Pdf(format!("render page {page}: {e:?}")))?;
            Ok((
                bitmap.width() as u32,
                bitmap.height() as u32,
                bitmap.as_rgba_bytes(),
            ))
        })?;
        // Outside the lock on purpose: the theme pass costs about as much as the render itself
        // and touches nothing but our own buffer, so it must not block other pdfium callers.
        if let Theme::Recolour { paper, ink } = theme {
            recolour(&mut data, paper, ink);
        }
        Ok(RgbaImage {
            width,
            height,
            data,
        })
    }

    /// One tile of a page, `(x, y, w, h)` in device pixels of the page scaled to `scale` px/pt.
    ///
    /// The tile must lie inside the page: pdfium clears only the part of the destination bitmap
    /// the page covers, so pixels beyond the page edge would be whatever the freshly allocated
    /// bitmap happens to hold. `w` and `h` are therefore clamped to what is left of
    /// `round(page_size * scale)`, and an origin outside the page is an error.
    // The rectangle stays four plain arguments: the caller is a tile cache that has them loose
    // anyway, and a wrapper struct would only be unpacked again here.
    #[allow(clippy::too_many_arguments)]
    pub fn render_tile(
        &self,
        page: usize,
        scale: f32,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        theme: Theme,
    ) -> Result<RgbaImage> {
        let (width, height, mut data) = self.rendering(page, |p| {
            let page_w = (p.width().value * scale).round() as i32;
            let page_h = (p.height().value * scale).round() as i32;
            let (w, h) = (w.min(page_w - x), h.min(page_h - y));
            if x < 0 || y < 0 || w <= 0 || h <= 0 {
                return Err(Error::Invalid(format!(
                    "tile ({x},{y}) {w}x{h} is outside page {page} at {page_w}x{page_h} px"
                )));
            }
            // A negative origin shifts the page up and left; the render is clipped to the bitmap.
            let config = PdfRenderConfig::new()
                .scale_page_by_factor(scale)
                .set_origin(-x, -y)
                .limit_render_image_cache_size(true)
                .render_annotations(true);
            let mut bitmap = PdfBitmap::empty(w, h, PdfBitmapFormat::BGRA)
                .map_err(|e| Error::Pdf(format!("tile bitmap {w}x{h}: {e:?}")))?;
            p.render_into_bitmap_with_config(&mut bitmap, &config)
                .map_err(|e| Error::Pdf(format!("render tile of page {page}: {e:?}")))?;
            Ok((w as u32, h as u32, bitmap.as_rgba_bytes()))
        })?;
        if let Theme::Recolour { paper, ink } = theme {
            recolour(&mut data, paper, ink);
        }
        Ok(RgbaImage {
            width,
            height,
            data,
        })
    }

    /// Every character on the page with its box, in pdfium's character order (reading order for
    /// ordinary documents).
    pub fn page_text(&self, page: usize) -> Result<Vec<Glyph>> {
        let _guard = lock();
        self.page_text_locked(page)
    }

    /// The page's text as one string, as pdfium reads it out (`FPDFText_GetText`): the text its
    /// [`search`](Self::search) runs over, which is what the index holds of a PDF.
    pub fn page_plain_text(&self, page: usize) -> Result<String> {
        let _guard = lock();
        let text = self
            .page(page)?
            .text()
            .map_err(|e| Error::Pdf(format!("text page {page}: {e:?}")))?
            .all();
        Ok(text)
    }

    /// [`Self::page_text`] without taking `CALLS`, for callers that already hold it.
    fn page_text_locked(&self, page: usize) -> Result<Vec<Glyph>> {
        let p = self.page(page)?;
        let space = self.space(page)?;
        let text = p
            .text()
            .map_err(|e| Error::Pdf(format!("text page {page}: {e:?}")))?;
        let chars = text.chars();
        let mut out = Vec::with_capacity(chars.len());
        for c in chars.iter() {
            // Loose bounds include the font's ascent/descent, which is what a selection highlight
            // should cover; tight bounds are the inked extent and are the fallback for glyphs
            // pdfium synthesised (generated spaces have no outline).
            let rect = c
                .loose_bounds()
                .or_else(|_| c.tight_bounds())
                .map(|r| Rect::from_pdf(r, space))
                .unwrap_or(Rect::ZERO);
            out.push(Glyph {
                ch: c.unicode_char().unwrap_or(char::REPLACEMENT_CHARACTER),
                rect,
                index: c.index(),
            });
        }
        Ok(out)
    }

    /// The document as it now stands, as the bytes of a file: the base as it was read, then the
    /// session's section. What Android's `save_bytes` and a print copy hand on.
    pub fn save(&self) -> Result<Vec<u8>> {
        let mut bytes = self.base_bytes()?;
        bytes.extend_from_slice(&self.section);
        Ok(bytes)
    }

    /// The base's bytes as they were read, which every save of the session starts with.
    pub(super) fn base_bytes(&self) -> Result<Vec<u8>> {
        let bytes =
            (self.base.read_vec(0, self.base_len as usize)).map_err(|e| Error::io("the pdf", e))?;
        match bytes.len() as u64 == self.base_len {
            true => Ok(bytes),
            false => Err(Error::Pdf(
                "the pdf is shorter than when it was read".to_string(),
            )),
        }
    }

    /// Write the document to `path` as [`crate::fs::write_bytes`] writes a file, gated on
    /// `expected`: the file it was read from is copied as it is (a reflink where the file system
    /// has them) and the section written after it, so every save of a session leaves one update
    /// after the original bytes. A repaired file is written whole.
    pub fn save_to(&self, path: &Path, expected: Option<Etag>) -> Result<Etag> {
        let (file, _) = &self.file;
        match self.repaired {
            false => crate::fs::write_appended(path, file, self.base_len, &self.section, expected),
            true => crate::fs::write_bytes(path, &self.save()?, expected),
        }
    }

    /// How many of the file's first bytes a [`save_to`](Self::save_to) keeps as they were read,
    /// the session's section following them; `None` for a repaired file, which it writes whole.
    pub fn base_len(&self) -> Option<u64> {
        (!self.repaired).then_some(self.base_len)
    }

    /// The document as `accent_pdf` reads it now: the file, with the session's update over it.
    fn document(&self) -> accent_pdf::Document<'_> {
        accent_pdf::Document::new(&self.cos.pdf, Some(&self.cos.update), &self.cos.pages)
    }

    /// What `read` makes of the document; where an object is not where the xref puts it, what
    /// it makes of the document's bytes read through an xref rebuilt from them, as pdfium
    /// repairs a file.
    pub(super) fn reading<T>(
        &self,
        read: impl Fn(&accent_pdf::Document) -> accent_pdf::Result<T>,
    ) -> Result<T> {
        match read(&self.document()) {
            Err(accent_pdf::Error::Broken(_) | accent_pdf::Error::Syntax { .. }) => {
                let pdf = Pdf::rebuilt(Arc::new(self.save()?))?;
                Ok(read(&accent_pdf::Document::new(
                    &pdf,
                    None,
                    &self.cos.pages,
                ))?)
            }
            read => Ok(read?),
        }
    }

    /// The `/Link` annotations of a page that lead to a page of the document or of another PDF,
    /// or to a URI, in `/Annots` order.
    pub fn links(&self, page: usize) -> Result<Vec<Link>> {
        let at = self.cos.page(page)?;
        let links = self.reading(|doc| doc.links(at))?;
        let space = self.space(page)?;
        Ok(links
            .into_iter()
            .map(|link| Link {
                rect: space.rect(link.rect),
                target: match link.target {
                    accent_pdf::Target::Page(dest) => LinkTarget::Page {
                        page: dest.page,
                        top: self.top_of(dest.page, dest.top),
                    },
                    accent_pdf::Target::Uri(uri) => LinkTarget::Uri(uri),
                    accent_pdf::Target::File(to) => LinkTarget::File(elsewhere(to)),
                },
            })
            .collect())
    }

    /// How far down page `page` as it is shown a destination's `top` lies, a y of that page's
    /// own space.
    pub(super) fn top_of(&self, page: usize, top: Option<f32>) -> Option<f32> {
        self.space(page).ok()?.top(top?)
    }

    /// Where a link from another PDF leads in this one: a page and the y to scroll to, as
    /// [`LinkTarget::Page`] has them; `None` for a page or a name this document has not.
    pub fn destination(&self, dest: &Remote) -> Result<Option<(usize, Option<f32>)>> {
        let (page, y) = match dest {
            Remote::Page { page, y } => (*page, *y),
            Remote::Named(name) => match self.reading(|doc| doc.destination(name))? {
                Some(dest) => (dest.page, dest.top),
                None => return Ok(None),
            },
        };
        if page >= self.page_count() {
            return Ok(None);
        }
        Ok(Some((page, self.top_of(page, y))))
    }

    /// The document outline (`/Outlines`), flattened depth-first.
    pub fn outline(&self) -> Result<Vec<Outline>> {
        let outline = self.reading(|doc| doc.outline())?;
        Ok(outline
            .into_iter()
            .map(|b| Outline {
                depth: b.depth,
                title: b.title,
                page: b.page,
                file: b.file.map(elsewhere),
            })
            .collect())
    }

    /// What the document says about itself, blank entries left out (`Info`).
    pub fn info(&self) -> Info {
        let info = self.reading(|doc| doc.info()).unwrap_or_else(|e| {
            tracing::debug!("reading the information dictionary: {e:#}");
            Default::default()
        });
        Info {
            title: info.title,
            author: info.author,
            subject: info.subject,
            keywords: info.keywords,
            creator: info.creator,
            producer: info.producer,
            created: info.created.as_deref().and_then(parse_date),
            modified: info.modified.as_deref().and_then(parse_date),
            version: info.version,
        }
    }

    /// Text matches on one page: one entry per match, one rect per line the match spans, round
    /// what it inks. Without regard to case unless `options` says Match Case, and only whole
    /// words where it says Match Whole Word, a word ending where the editor's `\b` ends one
    /// ([`word_edge`]); the query is literal whatever it says of a regular expression, which
    /// pdfium has no way to match. An empty query finds nothing.
    pub fn search(&self, page: usize, query: &str, options: Options) -> Result<Vec<Vec<Rect>>> {
        let found = self.matches(page, query, options, false)?;
        Ok(found.into_iter().map(|(lines, _)| lines).collect())
    }

    /// [`search`](Self::search)'s matches as the find bar marks them: each the box round its
    /// glyphs as [`page_text`](Self::page_text) reads them, a line of the font high, as a
    /// selection of them is painted.
    pub fn search_marks(&self, page: usize, query: &str, options: Options) -> Result<Vec<Rect>> {
        let found = self.matches(page, query, options, true)?;
        Ok(found
            .into_iter()
            .filter_map(|(lines, glyphs)| glyphs.or_else(|| lines.into_iter().reduce(Rect::union)))
            .collect())
    }

    /// pdfium's matches of `query` on `page`, each its rectangles, a line each, and with `loose`
    /// the box round its glyphs' loose boxes. pdfium is asked for every match, and under Match
    /// Whole Word those that run on into a word are left out here.
    fn matches(
        &self,
        page: usize,
        query: &str,
        options: Options,
        loose: bool,
    ) -> Result<Vec<(Vec<Rect>, Option<Rect>)>> {
        if query.is_empty() {
            return Ok(Vec::new());
        }
        let _guard = lock();
        let p = self.page(page)?;
        let space = self.space(page)?;
        let text = p
            .text()
            .map_err(|e| Error::Pdf(format!("text page {page}: {e:?}")))?;
        let search = text
            .search(query, &PdfSearchOptions::new().match_case(options.case))
            .map_err(|e| Error::Pdf(format!("search page {page}: {e:?}")))?;
        let hits: Vec<Vec<Rect>> = search
            .iter(PdfSearchDirection::SearchForward)
            .map(|hit| {
                hit.iter()
                    .map(|s| Rect::from_pdf(s.bounds(), space))
                    .collect()
            })
            .collect();
        if hits.is_empty() || !(options.word || loose) {
            return Ok(hits.into_iter().map(|lines| (lines, None)).collect());
        }
        // Which glyphs a match covers, which pdfium-render does not say: those whose inked box
        // has its middle in one of the match's rectangles, each being the union of those boxes on
        // a line (`FPDFText_GetRect`). pdfium's own spaces have no box and are none of them. The
        // matches come in the text's order, so each is looked for from where the last one ended.
        let glyphs: Vec<(char, Rect, Rect)> = (text.chars().iter())
            .map(|c| {
                let tight = (c.tight_bounds()).map_or(Rect::ZERO, |r| Rect::from_pdf(r, space));
                let loose = (c.loose_bounds()).map_or(tight, |r| Rect::from_pdf(r, space));
                let ch = c.unicode_char().unwrap_or(char::REPLACEMENT_CHARACTER);
                (ch, tight, loose)
            })
            .collect();
        let solid = |r: &Rect| r.width() > 0.0 && r.height() > 0.0;
        let ch = |i: Option<usize>| i.and_then(|i| glyphs.get(i)).map(|g| g.0);
        let mut from = 0;
        Ok(hits
            .into_iter()
            .filter_map(|lines| {
                let within = |i: &usize| {
                    let r = glyphs[*i].1;
                    let middle = ((r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0);
                    lines.iter().any(|line| line.contains(middle))
                };
                let solids = (from..glyphs.len()).filter(|&i| solid(&glyphs[i].1));
                let covered: Vec<usize> = (solids.skip_while(|i| !within(i)))
                    .take_while(|i| within(i))
                    .collect();
                if let Some(&last) = covered.last() {
                    from = last + 1;
                }
                let (Some(&first), Some(&last)) = (covered.first(), covered.last()) else {
                    return Some((lines, None));
                };
                let whole = word_edge(ch(first.checked_sub(1)), ch(Some(first)))
                    && word_edge(ch(Some(last)), ch(Some(last + 1)));
                if options.word && !whole {
                    return None;
                }
                let boxed = (covered.iter().map(|&i| glyphs[i].2))
                    .filter(solid)
                    .reduce(Rect::union);
                Some((lines, boxed.filter(|_| loose)))
            })
            .collect())
    }
}

/// How a page's own space, its y up (ISO 32000-1 §8.3.2.3), lies on the page as it is shown:
/// turned by its `/Rotate` and with the corner of the box shown at the top left, in the top-left
/// points every [`Rect`] is in. It is pdfium's page matrix (`CPDF_Page`) with its y turned down,
/// and what everything read off a page and written onto it goes through.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Space {
    /// From the page's own space to the page as it is shown, and back.
    pub(super) matrix: Matrix,
    pub(super) back: Matrix,
    /// The page's `/Rotate`, clockwise: 0, 90, 180 or 270.
    pub turn: u16,
    /// How tall the page shows.
    height: f32,
}

impl Space {
    /// A page showing the box `[left, bottom, right, top]` of its space turned `turn` degrees
    /// clockwise.
    pub(super) fn new([l, b, r, t]: [f32; 4], turn: u16) -> Space {
        let matrix = match turn {
            90 => [0.0, 1.0, 1.0, 0.0, -b, -l],
            180 => [-1.0, 0.0, 0.0, 1.0, r, -b],
            270 => [0.0, -1.0, -1.0, 0.0, t, r],
            _ => [1.0, 0.0, 0.0, -1.0, -l, t],
        };
        let height = match turn % 180 {
            0 => t - b,
            _ => r - l,
        };
        Space {
            matrix,
            back: invert(matrix),
            turn,
            height,
        }
    }

    /// Where the page as it is shown has the point `p` of its own space.
    pub(super) fn shown(&self, p: (f32, f32)) -> (f32, f32) {
        apply(self.matrix, p)
    }

    /// The point of the page's own space that the page as it is shown has at `p`.
    pub(super) fn own(&self, p: (f32, f32)) -> (f32, f32) {
        apply(self.back, p)
    }

    /// The rectangle `[x0, y0, x1, y1]` of the page's space as it is shown.
    pub(super) fn rect(&self, [x0, y0, x1, y1]: [f32; 4]) -> Rect {
        Rect::from_corners(self.shown((x0, y0)), self.shown((x1, y1)))
    }

    /// The rectangle `[left, bottom, right, top]` of the page's space as a mark that does not turn
    /// with the page shows it (`/F` NoRotate, ISO 32000-1 §12.5.3): as large as it is, upright,
    /// from the corner its top left turns to, as pdfium draws it.
    pub(super) fn unturned(&self, [l, b, r, t]: [f32; 4]) -> Rect {
        let (x, y) = self.shown((l, t));
        Rect::from_corners((x, y), (x + r - l, y + t - b))
    }

    /// The rectangle `r` of the page as it is shown in the page's own space, as a file writes one:
    /// `[left, bottom, right, top]`.
    pub(super) fn edges(&self, r: Rect) -> [f32; 4] {
        let (a, b) = (self.own((r.left, r.top)), self.own((r.right, r.bottom)));
        [a.0.min(b.0), a.1.min(b.1), a.0.max(b.0), a.1.max(b.1)]
    }

    /// What puts a drawing set upright as the page is shown into the page's own space: from the
    /// space of an unturned page as tall as this one shows, its corner 0 0 and its y up, where
    /// [`Space::up`] takes a point. The identity on a page shown unturned from 0 0.
    pub(super) fn upright(&self) -> Matrix {
        then([1.0, 0.0, 0.0, -1.0, 0.0, self.height], self.back)
    }

    /// The point `p` of the page as it is shown in the space [`Space::upright`] draws from.
    pub(super) fn up(&self, (x, y): (f32, f32)) -> (f32, f32) {
        (x, self.height - y)
    }

    /// How far down the page as it is shown the y `y` of its space lies: nowhere in particular on
    /// a page turned a quarter either way, across which a y runs.
    pub(super) fn top(&self, y: f32) -> Option<f32> {
        self.turn
            .is_multiple_of(180)
            .then(|| self.shown((0.0, y)).1)
    }
}

/// How SyncTeX's points lie on a page as it is shown. TeX sets a page from the top left of its
/// `/MediaBox` with the y down, which is where SyncTeX gives and takes points, so a `/CropBox` or
/// a `/Rotate` shows them elsewhere, and a point goes through the page's own space and [`Space`]
/// as everything else on the page does.
///
/// What TeX turned itself is recorded unturned, since SyncTeX knows nothing of `\rotatebox`, so the
/// body `pdflscape` turns that way before its `/Rotate` turns it back stays where TeX set it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TexPage {
    space: Space,
    /// The `/MediaBox`'s top left in the page's own space.
    corner: (f32, f32),
}

impl TexPage {
    /// Where the page as it is shown has SyncTeX's point `(x, y)`.
    pub fn shown(&self, (x, y): (f32, f32)) -> (f32, f32) {
        self.space.shown((self.corner.0 + x, self.corner.1 - y))
    }

    /// SyncTeX's point for `p` of the page as it is shown.
    pub fn tex(&self, p: (f32, f32)) -> (f32, f32) {
        let (x, y) = self.space.own(p);
        (x - self.corner.0, self.corner.1 - y)
    }
}

/// A page tree node's `/MediaBox`, `/CropBox` and `/Rotate`, its own or inherited, as
/// [`PdfDoc::given`] reads them.
type Given = [Option<Object>; 3];

/// A4 in points, portrait: the paper a blank document starts on unless another shape is picked.
pub const A4: (f32, f32) = (595.28, 841.89);

/// A blank single-page document `size` points across, for a sketch or a drawing to be made on.
///
/// Insert Sketch asks for [`A4`] portrait, because a note reads top-down and that is the shape
/// that embeds in its flow; New Drawing is where the other shapes are picked. Whatever the size,
/// the result is a PDF every reader on the machine opens and our own pen draws on.
pub fn blank_pdf(size: (f32, f32)) -> Result<Vec<u8>> {
    Ok(accent_pdf::new_document(size))
}

/// A place in another PDF as `accent_pdf` reads it, its y left in that file's page's own space.
fn elsewhere(to: accent_pdf::Elsewhere) -> Elsewhere {
    let dest = match to.dest {
        accent_pdf::Remote::Page(dest) => Remote::Page {
            page: dest.page,
            y: dest.top,
        },
        accent_pdf::Remote::Named(name) => Remote::Named(name),
    };
    Elsewhere {
        file: to.file,
        dest,
    }
}

//! Highlight and ink annotations, with safe appearance-stream colour handling.

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use crate::{Error, Result};
use accent_pdf::{Content, Dict, Object, Ref, form};
use pdfium_render::prelude::*;

use super::cos::{Objects, dict, name, number, real, reals, text};
use super::doc::Space;
use super::ink::{
    Drawn, IDENTITY, Seg, apply, catmull_rom, cut, flatten, points_of, polyline, segments_of, then,
    thin, transformed,
};
use super::picture::PlacedPicture;
use super::text::{line_top, same_quads, selection_quads};
use super::typed::{TextStyle, Typed};
use super::{
    Clip, Comment, Cut, Glyph, Highlight, InkShape, InkStyle, Matrix, PdfDoc, Recoloured, Rect,
    Shape, lock,
};
use crate::index::PdfLink;

/// Where the note links that highlight a document land, per page: the quads to paint and the
/// index of the link they came from.
pub type LinkHighlights = HashMap<usize, Vec<(Vec<Rect>, usize)>>;

/// Locate note-link highlights by page and link index.
///
/// Try the stored glyph numbers first, then the quoted text if a rebuild moved them. Omit quads
/// already covered by an exported `/Highlight` annotation.
///
/// `glyphs` caches extracted page text across selection and export.
pub fn highlight_quads(
    doc: &PdfDoc,
    glyphs: &mut HashMap<usize, Vec<Glyph>>,
    links: &[PdfLink],
) -> LinkHighlights {
    let mut existing: HashMap<usize, Vec<Highlight>> = HashMap::new();
    let mut out = LinkHighlights::new();
    for (at, link) in links.iter().enumerate() {
        let page = link.page;
        // A page pdfium would not read is searched as one without text this time but not kept
        // so, or the next ask, a selection's as well, would find it empty.
        if !glyphs.contains_key(&page)
            && let Ok(text) = doc.page_text(page)
        {
            glyphs.insert(page, text);
        }
        let found = glyphs.get(&page).map_or(&[][..], Vec::as_slice);
        let quads = selection_quads(found, link.selection)
            .map(|(_, quads)| quads)
            .or_else(|| {
                let text = link.alias.as_deref()?;
                let hits = doc.search(page, text, Default::default()).ok()?;
                // The link's own line number is still a hint at where on the page it was, even
                // when its numbering no longer fits: the nearest hit to that line, rather than
                // the first on the page, is what a second copy of the same phrase above it used
                // to steal.
                let Some(want) = line_top(found, link.selection[0]) else {
                    return hits.into_iter().next();
                };
                let distance =
                    |quads: &[Rect]| quads.first().map_or(f32::MAX, |q| (q.top - want).abs());
                hits.into_iter()
                    .min_by(|a, b| distance(a).total_cmp(&distance(b)))
            });
        let Some(quads) = quads.filter(|q| !q.is_empty()) else {
            continue;
        };
        let already = existing
            .entry(page)
            .or_insert_with(|| doc.highlights_on(page).unwrap_or_default());
        if already.iter().any(|h| same_quads(&h.quads, &quads)) {
            continue;
        }
        out.entry(page).or_default().push((quads, at));
    }
    out
}

/// Where the note links land ([`highlight_quads`]) as `/Highlight` annotations in `color`, each
/// carrying the text its link quotes: what Export Highlights and a print copy write.
pub fn link_annotations(
    found: LinkHighlights,
    links: &[PdfLink],
    color: [u8; 4],
) -> Vec<Highlight> {
    found
        .into_iter()
        .flat_map(|(page, quads)| quads.into_iter().map(move |(quads, at)| (page, quads, at)))
        .map(|(page, quads, at)| Highlight {
            page,
            quads,
            color,
            contents: links.get(at).and_then(|l| l.alias.clone()),
        })
        .collect()
}

impl PdfDoc {
    /// Existing `/Highlight` annotations on one page.
    pub fn highlights_on(&self, page: usize) -> Result<Vec<Highlight>> {
        let _guard = lock();
        Ok(highlights_of(page, &self.page(page)?, self.space(page)?))
    }

    /// Existing `/Highlight` annotations across the whole document.
    pub fn highlights(&self) -> Result<Vec<Highlight>> {
        let _guard = lock();
        let mut out = Vec::new();
        for (page, p) in self.doc().pages().iter().enumerate() {
            out.extend(highlights_of(page, &p, self.space(page)?));
        }
        Ok(out)
    }

    /// What other readers wrote on one page: each viewable annotation's `/Contents`, in `/Annots`
    /// order. A link's and a form field's text is no comment, a popup's is its parent's, and a
    /// `/FreeText`'s is already on the page.
    pub fn comments(&self, page: usize) -> Result<Vec<Comment>> {
        use PdfPageAnnotationType::{FreeText, Link, Popup, Widget, XfaWidget};
        let _guard = lock();
        let p = self.page(page)?;
        let space = self.space(page)?;
        Ok(p.annotations()
            .iter()
            .filter(|a| {
                !matches!(
                    a.annotation_type(),
                    Link | Popup | Widget | XfaWidget | FreeText
                )
            })
            .filter(|a| !a.is_hidden() && !a.is_printable_but_not_viewable())
            .filter_map(|a| {
                let text = a.contents().filter(|t| !t.trim().is_empty())?;
                Some(Comment {
                    areas: areas(&a, space),
                    text,
                    author: a.creator().filter(|t| !t.trim().is_empty()),
                })
            })
            .collect())
    }

    /// Write `/Highlight` annotations into the document, and say how many were written.
    ///
    /// A highlight whose quads a highlight on that page already covers is skipped, so exporting
    /// the same note links twice adds nothing and the painted overlay can step aside for the
    /// annotation as soon as it is in the file.
    ///
    /// Nothing reaches the disk here: [`PdfDoc::save_to`] is the second half.
    pub fn add_highlights(&mut self, highlights: &[Highlight]) -> Result<usize> {
        let new = self.new_highlights(highlights)?;
        for (h, space) in &new {
            self.cos.put_highlight(h, *space)?;
        }
        if !new.is_empty() {
            self.reopen()?;
        }
        Ok(new.len())
    }

    /// The document as it now stands with `highlights` written in, as the bytes of a file of its
    /// own: what Export as PDF writes and Print prints. This document gains nothing — the
    /// highlights go into a copy of the session's update.
    pub fn copy_with_highlights(&self, highlights: &[Highlight]) -> Result<Vec<u8>> {
        let new = self.new_highlights(highlights)?;
        if new.is_empty() {
            return self.save();
        }
        let mut copy = self.cos.clone();
        for (h, space) in &new {
            copy.put_highlight(h, *space)?;
        }
        let mut bytes = self.base_bytes()?;
        bytes.extend(copy.update.section());
        Ok(bytes)
    }

    /// Those of `highlights` no highlight on their page already covers, nor one before them, each
    /// with its page's space.
    fn new_highlights<'h>(
        &self,
        highlights: &'h [Highlight],
    ) -> Result<Vec<(&'h Highlight, Space)>> {
        let _guard = lock();
        // What each page already carries, read once for that page and kept up to date as the
        // list grows. Asking the page again per highlight walked its `/Annots` array for every one
        // of them, which on a page with many is quadratic.
        let mut known: HashMap<usize, (Vec<Vec<Rect>>, Space)> = HashMap::new();
        let mut new = Vec::new();
        for h in highlights {
            let (existing, space) = match known.entry(h.page) {
                Entry::Occupied(found) => found.into_mut(),
                Entry::Vacant(slot) => {
                    let (p, space) = (self.page(h.page)?, self.space(h.page)?);
                    let quads = highlights_of(h.page, &p, space)
                        .into_iter()
                        .map(|e| e.quads);
                    slot.insert((quads.collect(), space))
                }
            };
            if existing.iter().any(|quads| same_quads(quads, &h.quads)) {
                continue;
            }
            existing.push(h.quads.clone());
            new.push((h, *space));
        }
        Ok(new)
    }

    /// Draw one free-hand stroke onto a page as an `/Ink` annotation.
    ///
    /// `points` are in this module's top-left-origin page points, `width` is the stroke width in
    /// points, `rgb` its colour. `scale` is the screen pixels per point it was drawn at: the curve
    /// is fitted through the points a pixel apart there, so it stays within about a pixel of what
    /// the hand saw at any zoom.
    ///
    /// The box it covers on the page comes back, so a viewer can re-render that much and no
    /// more, and its object.
    pub fn add_ink(
        &mut self,
        page: usize,
        points: &[(f32, f32)],
        style: InkStyle,
        scale: f32,
    ) -> Result<(Rect, Ref)> {
        let thinned = thin(points, 1.0 / scale);
        let Some(&first) = thinned.first() else {
            return Err(Error::Invalid("a stroke of no points".to_string()));
        };
        let mut segs = vec![Seg::Move(first)];
        match thinned.len() {
            // A stroke that never moved: a zero-length segment, which the round cap draws as the
            // dot the reader meant.
            1 => segs.push(Seg::Line(first)),
            _ => segs.extend(
                catmull_rom(&thinned)
                    .into_iter()
                    .map(|[c1, c2, end]| Seg::Bezier(c1, c2, end)),
            ),
        }
        self.drawn(page, &segs, style, None)
    }

    /// Draw a line, a rectangle or a circle as an `/Ink` annotation, exactly as the pen draws.
    ///
    // ponytail: an `/Ink` rather than a `/Line`, `/Square` or `/Circle`: the eraser, Select and
    // every read here know ink alone. Every viewer renders the appearance stream; what it costs is
    // another editor's shape palette seeing a stroke.
    pub fn add_shape(&mut self, page: usize, shape: Shape, style: InkStyle) -> Result<(Rect, Ref)> {
        self.drawn(page, &segments_of(shape), style, None)
    }

    /// `segs` drawn onto `page` as a stroke of ours, into the stroke `into` or a new one, the
    /// document opened again; the box it covers, and its object.
    fn drawn(
        &mut self,
        page: usize,
        segs: &[Seg],
        style: InkStyle,
        into: Option<Ref>,
    ) -> Result<(Rect, Ref)> {
        let space = self.space(page)?;
        let drawn = self.cos.put_ink(page, space, segs, style, into)?;
        self.reopen()?;
        Ok(drawn)
    }

    /// How many annotations of every kind a page carries.
    #[cfg(test)]
    pub(super) fn annotation_count(&self, page: usize) -> Result<usize> {
        let _guard = lock();
        Ok(self.page(page)?.annotations().len())
    }

    /// Take one `/Ink` annotation or text of ours off a page by its object — which is all an
    /// erase is, and all its undo is — and say what box it left. Its object stays in the file, as
    /// another editor's popup does, which goes with it: [`PdfDoc::redraw_ink`] puts them back (see
    /// [`Drawn`]). Any other kind of annotation is refused, and so is one no longer on the page.
    pub fn take_ink(&mut self, page: usize, at: Ref) -> Result<(Drawn, Rect)> {
        let taken = self.take(page, at)?;
        self.reopen()?;
        Ok(taken)
    }

    /// Take each of `ats` off `page` as [`PdfDoc::take_ink`] takes one, in that order, the
    /// document opened again once: what each left, or why it could not go. Every one is read
    /// off the page before any is taken, while pdfium still lists the page as `/Annots` does.
    pub fn take_inks(&mut self, page: usize, ats: &[Ref]) -> Result<Vec<Result<(Drawn, Rect)>>> {
        let held: Vec<_> = ats.iter().map(|&at| self.hold(page, at)).collect();
        let taken = (ats.iter().zip(held))
            .map(|(&at, held)| held.and_then(|held| self.taken(page, at, held)))
            .collect();
        self.reopen()?;
        Ok(taken)
    }

    /// Put back a stroke or text [`PdfDoc::take_ink`] took where it was in the page's `/Annots`,
    /// and say what box it covers.
    pub fn redraw_ink(&mut self, page: usize, drawn: &Drawn) -> Result<Rect> {
        let area = self.put_back(page, drawn)?;
        self.reopen()?;
        Ok(area)
    }

    /// Put back each of `drawn` as [`PdfDoc::redraw_ink`] puts back one, in that order, the
    /// document opened again once: the box each covers, or why it could not go back. Taken in
    /// the reverse of that order, each goes back to the place it had.
    pub fn redraw_inks(&mut self, page: usize, drawn: &[&Drawn]) -> Result<Vec<Result<Rect>>> {
        let put = drawn.iter().map(|d| self.put_back(page, d)).collect();
        self.reopen()?;
        Ok(put)
    }

    /// [`PdfDoc::redraw_ink`] without opening the document again.
    fn put_back(&mut self, page: usize, drawn: &Drawn) -> Result<Rect> {
        match drawn {
            Drawn::Ours { at, index, area } => {
                self.cos.put_at(page, *at, *index)?;
                Ok(*area)
            }
            Drawn::Foreign { entries, area } => {
                let mut list = self.cos.annots(page)?;
                for (at, entry) in entries {
                    list.insert((*at).min(list.len()), entry.clone());
                }
                self.cos.set_annots(page, list)?;
                Ok(*area)
            }
        }
    }

    /// Return visible `/Ink` annotations with flattened strokes, bounds and style for the Select
    /// tool. Sampling curves makes hit testing follow the painted edge.
    ///
    /// Read external strokes from `/InkList` in page coordinates. Their appearance streams may
    /// use a separate transform that pdfium does not expose.
    ///
    /// Each is named by its object; one written into `/Annots` itself has none, and is left out.
    ///
    // ponytail: one polyline through every stroke of the `/InkList`, so the gap between two
    // strokes answers to the pointer too, as `flatten` joins two sub-paths.
    pub fn inks(&self, page: usize) -> Result<Vec<InkShape>> {
        let _guard = lock();
        let (p, space) = (self.page(page)?, self.space(page)?);
        let annots = self.cos.annots(page).unwrap_or_default();
        Ok(p.annotations()
            .iter()
            .zip(&annots)
            .filter_map(|(a, entry)| self.shape(space, &a, entry.reference()?))
            .collect())
    }

    /// The annotation `at` of `page` as [`PdfDoc::inks`] lists it, read alone: a stroke just
    /// drawn costs the same however many the page already carries. `None` if it is no visible
    /// `/Ink` one on the page.
    pub fn ink_at(&self, page: usize, at: Ref) -> Result<Option<InkShape>> {
        let _guard = lock();
        let p = self.page(page)?;
        let Ok(index) = self.cos.index_of(page, at) else {
            return Ok(None);
        };
        let Ok(a) = p.annotations().get(index as PdfPageAnnotationIndex) else {
            return Ok(None);
        };
        Ok(self.shape(self.space(page)?, &a, at))
    }

    /// The annotation `a`, the object `at`, on a page shown as `space` says, as the tools see a
    /// stroke. The caller holds the lock.
    fn shape(&self, space: Space, a: &PdfPageAnnotation<'_>, at: Ref) -> Option<InkShape> {
        let read = self.read(space, a, Some(&Object::Ref(at)))?;
        Some(InkShape {
            at,
            cuttable: read.cuttable,
            ours: read.ours,
            points: match read.ours || read.strokes.is_empty() {
                true => flatten(&read.segs),
                false => read.strokes.concat(),
            },
            bounds: read.bounds,
            style: read.style,
        })
    }

    /// Erase the painted stroke `at` within `radius` of the path from `from` to `to`. Replace the
    /// original with straight `/Ink` segments where it stood among the page's annotations,
    /// preserving its style.
    ///
    /// Return `None` without changes when the path misses or the stroke is not cuttable.
    ///
    // ponytail: the pieces are straight polylines at the flattening tolerance rather than curves
    // fitted again through `catmull_rom`, which is a spline *through* its points: fitted through
    // a rectangle's corners it bows each edge outwards by a few points, where straight lines
    // drawn from a curve flattened to `FLAT` stay on it. The cost is a longer path per piece.
    pub fn cut_ink(
        &mut self,
        page: usize,
        at: Ref,
        from: (f32, f32),
        to: (f32, f32),
        radius: f32,
    ) -> Result<Option<Cut>> {
        let read = self.read_at(page, at)?;
        if !read.cuttable {
            return Ok(None);
        }
        let reach = radius + read.style.width / 2.0;
        let strokes = match read.ours {
            true => vec![flatten(&read.segs)],
            false => read.strokes,
        };
        // A stroke of an `/InkList` the path missed is left whole, as a piece of its own.
        let mut touched = false;
        let mut runs = Vec::new();
        for stroke in strokes {
            match cut(&stroke, from, to, reach) {
                Some(left) => {
                    touched = true;
                    runs.extend(left);
                }
                None => runs.push(stroke),
            }
        }
        if !touched {
            return Ok(None);
        }
        let (was, mut area) = self.take(page, at)?;
        let space = self.space(page)?;
        let mut left = Vec::with_capacity(runs.len());
        for run in runs {
            let segs = polyline(&run);
            let (piece, at) = self.cos.put_ink(page, space, &segs, read.style, None)?;
            area = area.union(piece);
            left.push(at);
        }
        self.stand(page, slot(&was, at), &left)?;
        self.reopen()?;
        Ok(Some(Cut { was, left, area }))
    }

    /// The stroke, text or picture of ours `at` on `page` as plain geometry, which a paste draws
    /// again as ours: ours along its flattened path, another editor's one clip per stroke of its
    /// `/InkList`, as the partial eraser cuts it, a text as typed and a picture with its image's
    /// bytes, which a paste into this document then shares. Nothing for another editor's stroke
    /// without an `/InkList`, which may draw in a space of its own.
    pub fn clip(&mut self, page: usize, at: Ref) -> Result<Vec<Clip>> {
        if let Ok((typed, _)) = self.typed_at(page, at) {
            return Ok(vec![Clip::Text(typed)]);
        }
        if let Ok((placed, image)) = self.picture_at(page, at) {
            let picture = self.cos.picture_data(image)?;
            self.cos.pictures.entry(picture.key()).or_insert(image);
            let place = placed.place;
            return Ok(vec![Clip::Image { place, picture }]);
        }
        let read = self.read_at(page, at)?;
        let strokes = match read.ours {
            true => vec![flatten(&read.segs)],
            false => read.strokes,
        };
        let style = read.style;
        Ok((strokes.into_iter())
            .map(|points| Clip::Ink { points, style })
            .collect())
    }

    /// Transform one `/Ink` annotation, returning the union of old and new bounds. Each keeps
    /// its object.
    ///
    /// Our strokes are redrawn to preserve line width, in their place among the page's
    /// annotations. External strokes keep their position and are resized through `/Rect`,
    /// preserving their appearance and `/InkList`; a turn, which no `/Rect` can fit, turns their
    /// appearance as a picture (`Objects::turn`). A text of ours moves in its place, its corner
    /// where `m` takes it, set as it was.
    pub fn transform_ink(&mut self, page: usize, at: Ref, m: Matrix) -> Result<Rect> {
        let held = self.hold(page, at)?;
        let area = self.moved(page, at, m, held)?;
        self.reopen()?;
        Ok(area)
    }

    /// Transform each of `moves` on `page` as [`PdfDoc::transform_ink`] transforms one, in that
    /// order, the document opened again once: on 2069 pages that is 4–5 ms, and a move of 20
    /// strokes took 95 ms opening it after each, 7 ms opening it once. The box each covered and
    /// now covers comes back, or why it could not move. Every one is read off the page before
    /// any is written, while pdfium still lists the page as `/Annots` does.
    pub fn transform_inks(
        &mut self,
        page: usize,
        moves: &[(Ref, Matrix)],
    ) -> Result<Vec<Result<Rect>>> {
        let held: Vec<_> = moves.iter().map(|&(at, _)| self.hold(page, at)).collect();
        let moved = (moves.iter().zip(held))
            .map(|(&(at, m), held)| held.and_then(|held| self.moved(page, at, m, held)))
            .collect();
        self.reopen()?;
        Ok(moved)
    }

    /// Give each stroke and text of `colours` on `page` its colour, in that order, the document
    /// opened again once, every one read off the page before any is written: what each had, or
    /// why it could not take one.
    ///
    /// Ours keep their place in `/Annots`, and a stroke its opacity and blend, so a highlighter
    /// stays one. Another editor's stroke is drawn again as ours along its `/InkList`, as the
    /// partial eraser draws its pieces, where it stood among the page's annotations; one the
    /// eraser takes whole keeps its colour, and so does a picture.
    pub fn recolour_inks(
        &mut self,
        page: usize,
        colours: &[(Ref, [u8; 3])],
    ) -> Result<Vec<Result<Recoloured>>> {
        let held: Vec<_> = colours.iter().map(|&(at, _)| self.hold(page, at)).collect();
        let made: Vec<_> = (colours.iter().zip(held))
            .map(|(&(at, rgb), held)| held.and_then(|held| self.recoloured(page, at, rgb, held)))
            .collect();
        // Once every stroke is off, each one's pieces go to its place, the last taken first so
        // each place still holds. Put there at once, they would count in the places of the
        // strokes taken after them, which Undo puts back with every piece already gone.
        for (&(at, _), made) in colours.iter().zip(&made).rev() {
            if let Ok(Recoloured::Redrawn { was, pieces, .. }) = made {
                self.stand(page, slot(was, at), pieces)?;
            }
        }
        self.reopen()?;
        Ok(made)
    }

    /// `pieces`, drawn at the end of `page`'s `/Annots`, moved to stand from `slot` on in their
    /// order: where what they are drawn in place of stood.
    fn stand(&mut self, page: usize, slot: usize, pieces: &[Ref]) -> Result<()> {
        let mut entries = self.cos.annots(page)?;
        entries.retain(|e| !e.reference().is_some_and(|r| pieces.contains(&r)));
        let at = slot.min(entries.len());
        entries.splice(at..at, pieces.iter().map(|&r| Object::Ref(r)));
        self.cos.set_annots(page, entries)
    }

    /// `held`, the object `at`, given `rgb` in the update, without opening the document again.
    fn recoloured(&mut self, page: usize, at: Ref, rgb: [u8; 3], held: Held) -> Result<Recoloured> {
        let space = self.space(page)?;
        let read = match held {
            Held::Text(typed, bounds) => {
                let was = typed.style.rgb;
                let style = TextStyle { rgb, ..typed.style };
                let typed = Typed { style, ..typed };
                let (now, _) = self.cos.put_text(page, space, &typed, Some(at))?;
                let area = bounds.union(now);
                return Ok(Recoloured::InPlace { was, area });
            }
            Held::Picture(..) => return Err(Error::Invalid("a picture keeps its colours".into())),
            Held::Ink(read) => read,
        };
        let [r, g, b, alpha] = read.style.rgba;
        let style = InkStyle {
            rgba: [rgb[0], rgb[1], rgb[2], alpha],
            ..read.style
        };
        if read.ours {
            let (now, _) = self.cos.put_ink(page, space, &read.segs, style, Some(at))?;
            let area = read.bounds.union(now);
            return Ok(Recoloured::InPlace {
                was: [r, g, b],
                area,
            });
        }
        if !read.cuttable {
            return Err(Error::Invalid(
                "its paths are drawn in more than one way".into(),
            ));
        }
        let strokes = read.strokes.clone();
        let (was, mut area) = self.taken(page, at, Held::Ink(read))?;
        let mut pieces = Vec::with_capacity(strokes.len());
        for stroke in strokes {
            let (piece, at) = self
                .cos
                .put_ink(page, space, &polyline(&stroke), style, None)?;
            area = area.union(piece);
            pieces.push(at);
        }
        Ok(Recoloured::Redrawn { was, pieces, area })
    }

    /// The stroke, text or picture `at` on `page` as a move or a take needs it, read through
    /// pdfium, so before anything of the page is written.
    fn hold(&self, page: usize, at: Ref) -> Result<Held> {
        if let Ok((typed, was)) = self.typed_at(page, at) {
            return Ok(Held::Text(typed, was));
        }
        if let Ok((placed, image)) = self.picture_at(page, at) {
            return Ok(Held::Picture(placed, image));
        }
        Ok(Held::Ink(self.read_at(page, at)?))
    }

    /// `held`, the object `at`, moved by `m` in the update, without opening the document again.
    fn moved(&mut self, page: usize, at: Ref, m: Matrix, held: Held) -> Result<Rect> {
        let space = self.space(page)?;
        let read = match held {
            Held::Text(typed, was) => {
                let moved = Typed {
                    at: apply(m, typed.at),
                    ..typed
                };
                let (now, _) = self.cos.put_text(page, space, &moved, Some(at))?;
                return Ok(was.union(now));
            }
            Held::Picture(placed, image) => {
                let place = then(placed.place, m);
                let (now, _) = (self.cos).put_stamp(page, space, image, place, Some(at))?;
                return Ok(placed.bounds.union(now));
            }
            Held::Ink(read) => read,
        };
        if read.ours {
            let segs = transformed(&read.segs, m);
            let (now, _) = self.cos.put_ink(page, space, &segs, read.style, Some(at))?;
            return Ok(read.bounds.union(now));
        }
        let was = read.bounds;
        let strokes: Vec<Vec<(f32, f32)>> = (read.strokes.iter())
            .map(|stroke| stroke.iter().map(|&q| apply(m, q)).collect())
            .collect();
        let now = match m[1] == 0.0 && m[2] == 0.0 {
            true => was.under(m),
            false => (self.cos.turn(at, space, m)?).unwrap_or(was.under(m)),
        };
        self.cos.place(at, space, now, &strokes)?;
        Ok(was.union(now))
    }

    /// The `/Ink` annotation `at` on a page, as [`Read`]; refused for anything else.
    fn read_at(&self, page: usize, at: Ref) -> Result<Read> {
        let _guard = lock();
        let (p, space) = (self.page(page)?, self.space(page)?);
        let index = self.cos.index_of(page, at)?;
        (self.read(space, &annotation(&p, page, index)?, Some(&Object::Ref(at))))
            .ok_or_else(|| not_drawn(page, at))
    }

    /// Take the `/Ink` annotation or the text of ours `at` off a page, as [`PdfDoc::take_ink`]
    /// does, without opening the document again, and say what box it left.
    fn take(&mut self, page: usize, at: Ref) -> Result<(Drawn, Rect)> {
        let held = self.hold(page, at)?;
        self.taken(page, at, held)
    }

    /// `held`, the object `at`, taken off `page` in the update, without opening the document
    /// again.
    fn taken(&mut self, page: usize, at: Ref, held: Held) -> Result<(Drawn, Rect)> {
        let read = match held {
            Held::Text(_, area) => {
                let mut entries = self.cos.annots(page)?;
                let index = self.cos.index_of(page, at)?;
                entries.remove(index);
                self.cos.set_annots(page, entries)?;
                return Ok((Drawn::Ours { at, index, area }, area));
            }
            // A picture goes back where it was among the page's annotations, as it moves there.
            Held::Picture(placed, _) => {
                let mut entries = self.cos.annots(page)?;
                let index = self.cos.index_of(page, at)?;
                let entry = entries.remove(index);
                self.cos.set_annots(page, entries)?;
                let (entries, area) = (vec![(index, entry)], placed.bounds);
                return Ok((Drawn::Foreign { entries, area }, area));
            }
            Held::Ink(read) => read,
        };
        let mut entries = self.cos.annots(page)?;
        let index = self.cos.index_of(page, at)?;
        let drawn = match read.ours {
            true => {
                entries.remove(index);
                Drawn::Ours {
                    at,
                    index,
                    area: read.bounds,
                }
            }
            false => {
                let popup = (read.popup.map(Object::Ref))
                    .and_then(|popup| entries.iter().position(|e| *e == popup))
                    .filter(|&at| at != index);
                let mut places: Vec<usize> = [Some(index), popup].into_iter().flatten().collect();
                places.sort_unstable();
                // The last first, so each place still holds; put back in the order they had.
                let mut taken: Vec<(usize, Object)> = (places.iter().rev())
                    .map(|&at| (at, entries.remove(at)))
                    .collect();
                taken.reverse();
                Drawn::Foreign {
                    entries: taken,
                    area: read.bounds,
                }
            }
        };
        self.cos.set_annots(page, entries)?;
        Ok((drawn, read.bounds))
    }

    /// The annotation `a`, at `entry` of its page's `/Annots`, on a page shown as `space` says,
    /// as [`Read`]; `None` for a hidden one, any other kind of annotation, or one without a path.
    /// The caller holds the lock.
    fn read(
        &self,
        space: Space,
        a: &PdfPageAnnotation<'_>,
        entry: Option<&Object>,
    ) -> Option<Read> {
        if a.is_hidden() {
            return None;
        }
        let (segs, mut style) = read_ink(a, space)?;
        let bounds = Rect::from_pdf(a.bounds().ok()?, space);
        let dict = (entry.and_then(|e| self.cos.resolve(e).ok()))
            .and_then(|o| o.as_dict().cloned())
            .unwrap_or_default();
        let strokes = self.ink_list(&dict, space);
        let named = matches!(dict.get(b"NM"), Some(Object::String(nm)) if nm.starts_with(OURS));
        let points = flatten(&segs);
        let inside = bounds.grow(1.0);
        // Named as ours, or one of ours from before they were named: one path of one stroke
        // inside its `/Rect`, without an `/InkList`, a note or an author.
        let ours = named
            || (strokes.is_empty()
                && a.contents().is_none()
                && a.creator().is_none()
                && a.objects().len() == 1
                && segs.iter().skip(1).all(|s| !matches!(s, Seg::Move(_)))
                && points.iter().all(|&q| inside.contains(q)));
        if !ours {
            style.width *= self.cos.drawn_scale(&dict);
        }
        let cuttable = ours || (!strokes.is_empty() && one_style(a));
        Some(Read {
            segs,
            style,
            bounds,
            strokes,
            ours,
            cuttable,
            popup: dict.get(b"Popup").and_then(Object::reference),
        })
    }

    /// The strokes of an annotation's `/InkList` on a page shown as `space` says, in top-left
    /// page points; none for one that has none.
    fn ink_list(&self, annot: &Dict, space: Space) -> Vec<Vec<(f32, f32)>> {
        let resolved = |o: &Object| self.cos.resolve(o).ok();
        let Some(Object::Array(strokes)) = annot.get(b"InkList").and_then(resolved) else {
            return Vec::new();
        };
        (strokes.iter().filter_map(resolved))
            .filter_map(|stroke| {
                let values: Vec<f32> = (stroke.as_array()?.iter())
                    .filter_map(|v| number(&resolved(v)?))
                    .collect();
                let points: Vec<(f32, f32)> = (values.as_chunks::<2>().0.iter())
                    .map(|&[x, y]| space.shown((x, y)))
                    .collect();
                (!points.is_empty()).then_some(points)
            })
            .collect()
    }
}

/// What every stroke and text of ours is named by (`/NM`), followed by its object number: unique
/// on its page, as the name must be, and ours to recognise.
pub(super) const OURS: &[u8] = b"accent-";

impl Objects {
    /// One stroke of ours, `segs` in top-left points of a page shown as `space` says, written into
    /// the stroke `into` in its place or a new one at the end of the page's `/Annots`: the box it
    /// covers, and its object.
    ///
    /// The appearance stream draws in the page's own space, its `/BBox` being the `/Rect`, so a
    /// reader fits it where it was drawn; the `/InkList`, the flattened path, is what another
    /// editor reshapes it by.
    pub(super) fn put_ink(
        &mut self,
        page: usize,
        space: Space,
        segs: &[Seg],
        style: InkStyle,
        into: Option<Ref>,
    ) -> Result<(Rect, Ref)> {
        let InkStyle {
            width,
            rgba,
            multiply,
        } = style;
        let Some(&Seg::Move(first)) = segs.first() else {
            return Err(Error::Invalid("an ink path starts with a move".to_string()));
        };
        let up = |p: (f32, f32)| space.own(p);
        // Control points included: a Bézier stays inside its control polygon, so this box holds
        // the curve without evaluating it.
        let bounds = points_of(segs)
            .fold(Rect::from_corners(first, first), |r, p| {
                r.union(Rect::from_corners(p, p))
            })
            .grow(width / 2.0 + 1.0);
        let rect = space.edges(bounds);
        let [r, g, b, alpha] = rgba.map(|c| f32::from(c) / 255.0);

        let mut drawing = Content::default();
        drawing.save();
        let shaded = alpha < 1.0 || multiply;
        if shaded {
            drawing.state(b"GS");
        }
        drawing.stroke_rgb([r, g, b]).width(width).cap(1).join(1);
        for seg in segs {
            match *seg {
                Seg::Move(p) => drawing.move_to(up(p)),
                Seg::Line(p) => drawing.line_to(up(p)),
                Seg::Bezier(c1, c2, end) => drawing.curve_to(up(c1), up(c2), up(end)),
                Seg::Close => drawing.close(),
            };
        }
        drawing.stroke().restore();
        let mut state = dict([(b"Type", name(b"ExtGState")), (b"CA", real(alpha))]);
        if multiply {
            state.set(b"BM", name(b"Multiply"));
        }
        let resources = match shaded {
            true => dict([(
                b"ExtGState",
                Object::Dict(dict([(b"GS", Object::Dict(state))])),
            )]),
            false => Dict::default(),
        };
        let appearance = form(rect, drawing.finish(), resources);
        let appearance = self.update.add(Object::Stream(appearance));

        let ink_list = (segs.chunk_by(|_, next| !matches!(next, Seg::Move(_))))
            .map(|path| {
                reals(
                    flatten(path)
                        .into_iter()
                        .flat_map(|q| <[f32; 2]>::from(up(q))),
                )
            })
            .collect();
        let annot = dict([
            (b"Type", name(b"Annot")),
            (b"Subtype", name(b"Ink")),
            (b"Rect", reals(rect)),
            (b"InkList", Object::Array(ink_list)),
            (b"C", reals([r, g, b])),
            (b"CA", real(alpha)),
            (b"BS", Object::Dict(dict([(b"W", real(width))]))),
            (b"F", Object::Int(PRINT)),
            (b"AP", Object::Dict(dict([(b"N", Object::Ref(appearance))]))),
        ]);
        let at = self.append_annot(page, annot, into)?;
        self.name_ours(at)?;
        Ok((bounds, at))
    }

    /// The annotation `at` named as ours, by [`OURS`] and its object number.
    pub(super) fn name_ours(&mut self, at: accent_pdf::Ref) -> Result<()> {
        let mut named = self.dict(at)?;
        let mut nm = OURS.to_vec();
        nm.extend(at.num.to_string().bytes());
        named.set(b"NM", Object::String(nm));
        self.update.set(at, Object::Dict(named));
        Ok(())
    }

    /// One `/Highlight` over `h.quads` on a page shown as `space` says, at the end of its page's
    /// `/Annots`, its quote its `/Contents`.
    ///
    /// Its appearance stream is the one pdfium generates for a highlight without one: each quad
    /// filled in `/C`, multiplied onto the page at `/CA`, so it reads as it did when pdfium drew it.
    pub(super) fn put_highlight(&mut self, h: &Highlight, space: Space) -> Result<()> {
        let bounds = h
            .quads
            .iter()
            .copied()
            .reduce(Rect::union)
            .unwrap_or(Rect::ZERO);
        let rect = space.edges(bounds);
        let [r, g, b, alpha] = h.color.map(|c| f32::from(c) / 255.0);
        let mut fill = Content::default();
        fill.state(b"GS").fill_rgb([r, g, b]);
        let mut corners = Vec::with_capacity(h.quads.len() * 8);
        for q in &h.quads {
            // Corner by corner, so they keep the order the text reads in on a turned page.
            let [top_left, top_right, bottom_left, bottom_right] =
                q.quad_corners().map(|q| space.own(q));
            fill.move_to(top_left)
                .line_to(top_right)
                .line_to(bottom_right)
                .line_to(bottom_left)
                .close()
                .fill();
            corners.extend(
                [top_left, top_right, bottom_left, bottom_right]
                    .into_iter()
                    .flat_map(<[f32; 2]>::from),
            );
        }
        let state = dict([
            (b"Type", name(b"ExtGState")),
            (b"CA", real(alpha)),
            (b"ca", real(alpha)),
            (b"AIS", Object::Bool(false)),
            (b"BM", name(b"Multiply")),
        ]);
        let resources = dict([(
            b"ExtGState",
            Object::Dict(dict([(b"GS", Object::Dict(state))])),
        )]);
        let appearance = self
            .update
            .add(Object::Stream(form(rect, fill.finish(), resources)));
        let mut annot = dict([
            (b"Type", name(b"Annot")),
            (b"Subtype", name(b"Highlight")),
            (b"Rect", reals(rect)),
            (b"QuadPoints", reals(corners)),
            (b"C", reals([r, g, b])),
            (b"CA", real(alpha)),
            (b"F", Object::Int(PRINT)),
            (b"AP", Object::Dict(dict([(b"N", Object::Ref(appearance))]))),
        ]);
        if let Some(quote) = &h.contents {
            annot.set(b"Contents", text(quote));
        }
        self.append_annot(h.page, annot, None).map(drop)
    }

    /// The appearance of the annotation `at`, on a page shown as `space` says, turned by `m`
    /// (top-left page points) as a picture is turned: each stream of its `/AP` swapped for a copy
    /// whose `/Matrix` puts the form straight where `m` takes it, so the `/Rect` round it has
    /// nothing left to fit (ISO 32000-1 §12.5.5). The box the turned appearance covers, or `None`
    /// with no stream to turn, a reader drawing one from the `/InkList`.
    pub(super) fn turn(&mut self, at: Ref, space: Space, m: Matrix) -> Result<Option<Rect>> {
        let mut annot = self.dict(at)?;
        let ap = annot.get(b"AP").map(|ap| self.resolve(ap)).transpose()?;
        let (Some(mut ap), Some(rect)) = (
            ap.and_then(|ap| ap.as_dict().cloned()),
            annot.get(b"Rect").and_then(|r| self.area(r)),
        ) else {
            return Ok(None);
        };
        // In the file's space: onto the page as it is shown, turned, and back.
        let turn = then(then(space.matrix, m), space.back);
        let mut turned = None;
        for key in [&b"N"[..], b"D", b"R"] {
            let Some(&Object::Ref(r)) = ap.get(key) else {
                continue;
            };
            let Object::Stream(mut stream) = self.get(r)? else {
                continue;
            };
            let Some((bbox, fitted)) = self.fitted(&stream.dict, rect) else {
                continue;
            };
            let placed = then(fitted, turn);
            stream.dict.set(b"Matrix", reals(placed));
            if key == b"N" {
                turned = Some(bbox.under(placed));
            }
            ap.set(key, Object::Ref(self.update.add(Object::Stream(stream))));
        }
        annot.set(b"AP", Object::Dict(ap));
        self.update.set(at, Object::Dict(annot));
        Ok(turned.map(|b| space.rect([b.left, b.top, b.right, b.bottom])))
    }

    /// The box of the form `stream` and the matrix that puts it on the page, in the file's space:
    /// its `/Matrix`, then the fit of the box that makes into the annotation's `rect` (ISO 32000-1
    /// §12.5.5, Algorithm 8.1). `None` for a form without a `/BBox`.
    pub(super) fn fitted(&self, stream: &Dict, rect: Rect) -> Option<(Rect, Matrix)> {
        let bbox = stream.get(b"BBox").and_then(|b| self.area(b))?;
        let form = (stream.get(b"Matrix").and_then(|m| self.resolve(m).ok()))
            .and_then(|m| <[f32; 6]>::try_from(numbers(&m)?).ok())
            .unwrap_or(IDENTITY);
        let shown = bbox.under(form);
        let scale = |extent: f32, into: f32| if extent > 0.0 { into / extent } else { 1.0 };
        let fx = scale(shown.width(), rect.width());
        let fy = scale(shown.height(), rect.height());
        let fit = [
            fx,
            0.0,
            0.0,
            fy,
            rect.left - fx * shown.left,
            rect.top - fy * shown.top,
        ];
        Some((bbox, then(form, fit)))
    }

    /// How many page points a unit of the space the annotation `annot`'s appearance draws in
    /// covers: the scale of its form fitted into its `/Rect`, which a turn leaves as it was. 1
    /// without an appearance stream.
    fn drawn_scale(&self, annot: &Dict) -> f32 {
        let resolved = |o: Option<&Object>| self.resolve(o?).ok();
        let normal = resolved(annot.get(b"AP")).and_then(|ap| resolved(ap.as_dict()?.get(b"N")));
        let (Some(Object::Stream(form)), Some(rect)) =
            (normal, annot.get(b"Rect").and_then(|r| self.area(r)))
        else {
            return 1.0;
        };
        self.fitted(&form.dict, rect)
            .map_or(1.0, |(_, m)| determinant_scale(m))
    }

    /// A rectangle as the file writes one, `[x0 y0 x1 y1]` in its own space, normalised.
    pub(super) fn area(&self, o: &Object) -> Option<Rect> {
        let [x0, y0, x1, y1] = <[f32; 4]>::try_from(numbers(&self.resolve(o).ok()?)?).ok()?;
        Some(Rect::from_corners((x0, y0), (x1, y1)))
    }

    /// The annotation `at` moved where `rect` and `strokes` say, in top-left points of a page
    /// shown as `space` says, and nothing else of it changed: its `/Rect`, which every reader fits
    /// its appearance stream into, and its `/InkList`, unless it has none.
    pub(super) fn place(
        &mut self,
        at: Ref,
        space: Space,
        rect: Rect,
        strokes: &[Vec<(f32, f32)>],
    ) -> Result<()> {
        let mut annot = self.dict(at)?;
        annot.set(b"Rect", reals(space.edges(rect)));
        if !strokes.is_empty() {
            let up = |&p: &(f32, f32)| <[f32; 2]>::from(space.own(p));
            let list = strokes
                .iter()
                .map(|s| reals(s.iter().flat_map(up)))
                .collect();
            annot.set(b"InkList", Object::Array(list));
        }
        self.update.set(at, Object::Dict(annot));
        Ok(())
    }
}

/// `/F 4`: printed, as a mark on the page should be.
pub(super) const PRINT: i64 = 4;

/// The numbers of an array, or `None` for anything else.
fn numbers(o: &Object) -> Option<Vec<f32>> {
    o.as_array()?.iter().map(number).collect()
}

/// A stroke, a text or a picture of ours as a move or a take reads it.
enum Held {
    /// A text of ours, and its `/Rect`.
    Text(Typed, Rect),
    /// A picture of ours, and its image.
    Picture(PlacedPicture, Ref),
    Ink(Read),
}

/// One `/Ink` annotation as it was read off its page.
struct Read {
    /// What its appearance stream draws, every path of it, in the stream's own space; for ours
    /// that is the page's.
    segs: Vec<Seg>,
    /// How its first path is drawn, its width in page points.
    style: InkStyle,
    bounds: Rect,
    /// Its `/InkList`, in top-left page points: where it shows.
    strokes: Vec<Vec<(f32, f32)>>,
    /// One of ours, which `segs` and `style` are all there is to, so it can be drawn again from
    /// them. Anything else is another editor's, and only its own dictionary draws it as it was.
    ours: bool,
    /// See [`InkShape::cuttable`]: one of ours, or another editor's with an `/InkList` to cut by,
    /// every path drawn alike.
    cuttable: bool,
    /// Its `/Popup`, which goes with another editor's stroke.
    popup: Option<accent_pdf::Ref>,
}

/// How long a unit length is under `m`: the square root of how much it scales an area, which a
/// turn leaves as it was and a stretch one way averages.
fn determinant_scale(m: Matrix) -> f32 {
    (m[0] * m[3] - m[1] * m[2]).abs().sqrt()
}

/// Whether every path an annotation's appearance stream draws is drawn alike, so a piece cut from
/// it can be drawn as it was.
fn one_style(a: &PdfPageAnnotation<'_>) -> bool {
    let mut styles = (a.objects().iter()).map(|o| o.as_path_object().and_then(style_of));
    let first = styles.next().flatten();
    first.is_some() && styles.all(|s| s == first)
}

/// The annotation at `index` of a loaded page.
fn annotation<'a>(p: &'a PdfPage<'_>, page: usize, index: usize) -> Result<PdfPageAnnotation<'a>> {
    (p.annotations())
        .get(index as PdfPageAnnotationIndex)
        .map_err(|e| Error::Pdf(format!("annotation {index} of page {page}: {e:?}")))
}

/// Where in its page's `/Annots` what is drawn in place of `at` stands once `was` took it off: its
/// own index, less the entries taken with it from before it, as its popup may be.
fn slot(was: &Drawn, at: Ref) -> usize {
    match was {
        Drawn::Ours { index, .. } => *index,
        Drawn::Foreign { entries, .. } => (entries.iter().enumerate())
            .find(|(_, (_, entry))| *entry == Object::Ref(at))
            .map_or(usize::MAX, |(before, (index, _))| index - before),
    }
}

/// The refusal of an annotation that is no ink stroke to take or move.
fn not_drawn(page: usize, at: Ref) -> Error {
    Error::Pdf(format!(
        "object {} of page {page} is not a drawn path",
        at.num
    ))
}

/// Read annotation colour without pdfium-render's unsafe appearance-stream fallback.
///
/// On annotations with an appearance stream, `fill_color()` and `stroke_color()` fall back from
/// `FPDFAnnot_GetColor()` by casting an annotation handle to an unrelated page-object handle,
/// causing undefined behaviour and crashes. Rendering can generate the stream, so subsequent
/// reads trigger it. Reproduced with pdfium-render 0.9.3 and pdfium 7881 and 8035 (ISSUES.md).
///
/// Read the actual path object's fill colour when a stream exists; otherwise
/// `FPDFAnnot_GetColor()` safely reads `/C`.
// ponytail: the one uncovered case is an annotation whose `/AP` exists but contains no page
// objects — then `stroke_color()` still takes the crashing branch. Never seen in the wild, and
// the real fix is upstream (or our own `FPDFAnnot_GetColor` call, which needs the raw
// `FPDF_ANNOTATION` handle that pdfium-render keeps private).
/// The `/Highlight` annotations of one loaded page. Shared by the whole-document read, the
/// per-page one and the export's own "is this already here" check, so the three cannot drift.
fn highlights_of(page: usize, p: &PdfPage<'_>, space: Space) -> Vec<Highlight> {
    let mut out = Vec::new();
    for a in p.annotations().iter() {
        if a.annotation_type() != PdfPageAnnotationType::Highlight {
            continue;
        }
        let c = annotation_color(&a).unwrap_or(PdfColor::new(255, 255, 0, 255));
        out.push(Highlight {
            page,
            quads: areas(&a, space),
            color: [c.red(), c.green(), c.blue(), c.alpha()],
            contents: a.contents(),
        });
    }
    out
}

/// Where an annotation sits on a page shown as `space` says: its `/QuadPoints`, or its `/Rect`
/// for one without — not every producer writes quads, and most kinds of annotation have none —
/// upright where it does not turn with the page, as a sticky note's icon does not.
fn areas(a: &PdfPageAnnotation<'_>, space: Space) -> Vec<Rect> {
    let mut quads: Vec<Rect> = a
        .attachment_points()
        .iter()
        .map(|q| Rect::from_pdf(q.to_rect(), space))
        .collect();
    if quads.is_empty()
        && let Ok(b) = a.bounds()
    {
        quads.push(match a.is_rotatable() {
            true => Rect::from_pdf(b, space),
            false => space.unturned([b.left(), b.bottom(), b.right(), b.top()].map(|e| e.value)),
        });
    }
    quads
}

fn annotation_color(a: &PdfPageAnnotation<'_>) -> Option<PdfColor> {
    if a.objects().len() > 0 {
        return a.objects().iter().find_map(|o| o.fill_color().ok());
    }
    a.stroke_color().ok()
}

/// An `/Ink` annotation's paths and the style of the first, read back out of its appearance
/// stream as a page shown as `space` says has them; `None` for any other annotation, or one
/// without a path. pdfium reports a cubic as three consecutive Bézier points — two controls, then
/// the end.
fn read_ink(a: &PdfPageAnnotation<'_>, space: Space) -> Option<(Vec<Seg>, InkStyle)> {
    if a.annotation_type() != PdfPageAnnotationType::Ink {
        return None;
    }
    let mut segs = Vec::new();
    let mut style = None;
    for o in a.objects().iter() {
        let Some(path) = o.as_path_object() else {
            continue;
        };
        let Some(drawn) = style_of(path) else {
            continue;
        };
        style = style.or(Some(drawn));
        let mut controls = Vec::new();
        for s in path.segments().iter() {
            let p = space.shown((s.x().value, s.y().value));
            match s.segment_type() {
                PdfPathSegmentType::MoveTo => segs.push(Seg::Move(p)),
                PdfPathSegmentType::LineTo => segs.push(Seg::Line(p)),
                PdfPathSegmentType::BezierTo => {
                    controls.push(p);
                    if let [c1, c2, end] = controls[..] {
                        segs.push(Seg::Bezier(c1, c2, end));
                        controls.clear();
                    }
                }
                PdfPathSegmentType::Unknown => {}
            }
            if s.is_close() {
                segs.push(Seg::Close);
            }
        }
    }
    Some((segs, style?))
}

/// How a path is drawn. The page-object getters, never the annotation's own: those cast the
/// handle into a page object once an appearance stream exists (see `annotation_color`).
fn style_of(path: &PdfPagePathObject<'_>) -> Option<InkStyle> {
    let c = path.stroke_color().ok()?;
    // In the space of the form it is drawn in: pdfium's matrix of a path in an appearance stream
    // is what the stream's `cm`s make, its `/Matrix` left out.
    let m = path.matrix().ok()?;
    let cm = [m.a(), m.b(), m.c(), m.d(), m.e(), m.f()];
    Some(InkStyle {
        width: path.stroke_width().ok()?.value * determinant_scale(cm),
        rgba: [c.red(), c.green(), c.blue(), c.alpha()],
        // ponytail: pdfium-render has no blend-mode getter, and a translucent stroke of ours is
        // the highlighter, so alpha stands in for `/Multiply`.
        multiply: c.alpha() < 255,
    })
}

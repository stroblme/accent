//! Pictures from outside a PDF, read into what a paste writes: a JPEG as it is, an SVG as its
//! vectors, drawn by librsvg onto a page of a cairo PDF, anything else decoded by GDK and deflated
//! (`accent_core::pdf::Picture`). Run on a worker: a large image takes a while to decode and to
//! deflate.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;

use accent_core::orientation;
use accent_core::pdf::{Clip, Matrix, Picture, picture_size, then, upright};
use gtk::prelude::*;
use gtk::{cairo, gdk};
use librsvg_rebind::prelude::*;

use crate::look;

/// How much larger than its own size an SVG librsvg can give no size is drawn by GDK as pixels, so
/// it stays sharp zoomed in a little.
const SVG_SCALE: i32 = 2;

/// A picture read for a paste: what it writes, the turn its EXIF asks for, its size upright in
/// pixels, which is what it lands at, and what tells it from another pasted before.
pub struct Incoming {
    pub picture: Picture,
    tag: u8,
    natural: (u32, u32),
    pub key: u64,
}

impl Incoming {
    /// A JPEG's bytes as they are, turned as its EXIF says when it lands; `None` for one a PDF
    /// reader may not draw.
    pub fn jpeg(bytes: Vec<u8>) -> Option<Incoming> {
        let tag = orientation::read(&mut std::io::Cursor::new(&bytes));
        let picture = Picture::jpeg(bytes)?;
        let (w, h) = (picture.width, picture.height);
        let natural = if tag >= 5 { (h, w) } else { (w, h) };
        Some(Incoming::of(picture, tag, natural))
    }

    /// A texture's pixels, upright as they are, at `natural` pixels.
    fn texture(texture: &gdk::Texture, natural: (u32, u32)) -> Option<Incoming> {
        let pixels = look::pixels(texture)?;
        let picture = Picture::pixels(pixels.width, pixels.height, &pixels.data);
        Some(Incoming::of(picture, 1, natural))
    }

    /// A pasted or dropped image, upright.
    pub fn pasted(texture: &gdk::Texture) -> Option<Incoming> {
        let natural = (texture.width() as u32, texture.height() as u32);
        Incoming::texture(texture, natural)
    }

    /// The image at `path`: a JPEG as it is, an SVG as its vectors, or where librsvg gives it
    /// neither a size nor a viewBox drawn by GDK at twice the size it lands at, and anything else
    /// decoded by GDK and turned the way up its EXIF says.
    pub fn file(path: &Path) -> Option<Incoming> {
        let bytes = std::fs::read(path)
            .inspect_err(|e| tracing::debug!("reading {}: {e}", path.display()))
            .ok()?;
        let svg = (path.extension()).is_some_and(|e| e.eq_ignore_ascii_case("svg"));
        if let Some((size, drawn)) = vectors(&bytes).filter(|_| svg) {
            return Some(Incoming::of(Picture::svg(bytes, size, drawn), 1, size));
        }
        if svg {
            let (texture, (w, h)) = look::rasterise(&bytes, SVG_SCALE, 1.0)
                .inspect_err(|e| tracing::debug!("drawing {}: {e}", path.display()))
                .ok()?;
            return Incoming::texture(&texture, (w as u32, h as u32));
        }
        if let Some(jpeg) = Incoming::jpeg(bytes) {
            return Some(jpeg);
        }
        let texture = look::decode(path)
            .inspect_err(|e| tracing::debug!("decoding {}: {e}", path.display()))
            .ok()?;
        Incoming::pasted(&texture)
    }

    fn of(picture: Picture, tag: u8, natural: (u32, u32)) -> Incoming {
        let mut hasher = DefaultHasher::new();
        picture.data.hash(&mut hasher);
        let key = hasher.finish();
        Incoming {
            picture,
            tag,
            natural,
            key,
        }
    }

    /// Where its unit square goes to land centred on `centre` of a page of `page` points: at its
    /// natural size, up to half the page each way, and wholly on the paper.
    pub fn place(&self, (x, y): (f32, f32), page: (f32, f32)) -> Matrix {
        let (w, h) = picture_size(self.natural, page);
        let x = x.clamp(w / 2.0, (page.0 - w / 2.0).max(w / 2.0));
        let y = y.clamp(h / 2.0, (page.1 - h / 2.0).max(h / 2.0));
        then(
            upright(self.tag),
            [w, 0.0, 0.0, h, x - w / 2.0, y - h / 2.0],
        )
    }
}

/// The SVG `source`'s vectors: librsvg drawing it at its own size, or where it says none at its
/// viewBox's as GDK's loader reads one, onto a cairo PDF of one page that many points, and that
/// size in pixels. `None` for one it cannot draw, or which says neither.
pub fn vectors(source: &[u8]) -> Option<((u32, u32), Vec<u8>)> {
    let handle = librsvg_rebind::Handle::from_data(source).ok()?;
    let (w, h) = handle.intrinsic_size_in_pixels().or_else(|| {
        let (_, _, viewbox) = handle.intrinsic_dimensions();
        viewbox.map(|b| (b.width(), b.height()))
    })?;
    let size = (w.round().max(1.0) as u32, h.round().max(1.0) as u32);
    let (w, h) = (f64::from(size.0), f64::from(size.1));
    let surface = cairo::PdfSurface::for_stream(w, h, Vec::<u8>::new()).ok()?;
    let cr = cairo::Context::new(&surface).ok()?;
    let page = librsvg_rebind::Rectangle::new(0.0, 0.0, w, h);
    (handle.render_document(&cr, &page))
        .inspect_err(|e| tracing::debug!("librsvg drew no vectors: {e}"))
        .ok()?;
    drop(cr);
    let drawn = surface
        .finish_output_stream()
        .ok()?
        .downcast::<Vec<u8>>()
        .ok()?;
    Some((size, *drawn))
}

/// The vectors of every SVG among `clips` drawn again from its source, which a copy carries
/// without them, for a paste into a document that may not have them.
pub fn draw_vectors(clips: &mut [Clip]) {
    for clip in clips {
        if let Clip::Image { picture, .. } = clip
            && picture.svg
        {
            picture.drawn = vectors(&picture.data).map(|(_, drawn)| drawn);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An SVG goes in as a page of vectors its own size, or its viewBox's where it says none, and
    /// one saying neither is left to GDK.
    #[test]
    fn an_svg_is_drawn_at_its_size_or_its_view_boxs() {
        let svg =
            |attributes: &str| format!("<svg xmlns='http://www.w3.org/2000/svg' {attributes}/>");
        let sized = vectors(svg("width='120' height='60'").as_bytes());
        let boxed = vectors(svg("viewBox='0 0 90 30'").as_bytes());
        let pdf = |drawn: &Option<((u32, u32), Vec<u8>)>| {
            drawn.as_ref().map(|(_, d)| d.starts_with(b"%PDF"))
        };
        assert_eq!(
            (sized.as_ref().map(|s| s.0), pdf(&sized)),
            (Some((120, 60)), Some(true))
        );
        assert_eq!(
            (boxed.as_ref().map(|s| s.0), pdf(&boxed)),
            (Some((90, 30)), Some(true))
        );
        assert!(vectors(svg("").as_bytes()).is_none());
    }
}

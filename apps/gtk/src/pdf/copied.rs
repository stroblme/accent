//! What a copy of the Select tool's drawing offers other applications beside our own: a PNG and
//! an SVG of it, drawn by cairo from its strokes, texts and pictures as the file draws them, on a
//! worker once an application asks for one, so a copy itself costs nothing: a 12-megapixel
//! photo's PNG took 4.3 s to reach a reader (AMCOMP, 2026-12-16).

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use accent_core::pdf::{BASELINE, Clip, LEADING, PADDING, Picture, Rect};
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{cairo, gdk, gio, glib};
use librsvg_rebind::prelude::*;

/// Pixels per page point of the PNG: twice 96 an inch, as a diagram's Export as PNG is drawn to
/// be sharp on a display at twice the scale (`diagram::render::PNG_SCALE`).
const PNG_SCALE: f64 = 2.0 * 96.0 / 72.0;

/// What the picture is offered as, the PNG first (user decision 2026-11-03).
pub const PNG: &str = "image/png";
pub const SVG: &str = "image/svg+xml";

glib::wrapper! {
    /// The PNG and the SVG of a copy's `clips`, drawn when an application reads one.
    pub struct Copied(ObjectSubclass<imp::Copied>) @extends gdk::ContentProvider;
}

impl Copied {
    pub fn new(clips: Vec<Clip>) -> Copied {
        let copied: Copied = glib::Object::new();
        copied.imp().clips.replace(Arc::new(clips));
        copied
    }
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Copied {
        pub clips: std::cell::RefCell<Arc<Vec<Clip>>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Copied {
        const NAME: &'static str = "AccentPdfCopied";
        type Type = super::Copied;
        type ParentType = gdk::ContentProvider;
    }

    impl ObjectImpl for Copied {}

    impl ContentProviderImpl for Copied {
        // Not as a texture, which would offer other applications every image type GDK writes a
        // texture as, and this gives none of them.
        fn formats(&self) -> gdk::ContentFormats {
            gdk::ContentFormats::new(&[PNG, SVG])
        }

        fn write_mime_type_future(
            &self,
            mime: &str,
            stream: &gio::OutputStream,
            priority: glib::Priority,
        ) -> Pin<Box<dyn Future<Output = Result<(), glib::Error>> + 'static>> {
            let (clips, mime, stream) = (
                self.clips.borrow().clone(),
                mime.to_string(),
                stream.clone(),
            );
            Box::pin(async move {
                let draw = move || match mime.as_str() {
                    PNG => png(&clips),
                    SVG => svg(&clips),
                    _ => None,
                };
                let refused = || glib::Error::new(gio::IOErrorEnum::NotSupported, "nothing drawn");
                let bytes = (crate::work::off_thread("draw the copy", draw).await)
                    .flatten()
                    .ok_or_else(refused)?;
                match stream.write_all_future(bytes, priority).await {
                    Ok((_, _, None)) => Ok(()),
                    Ok((_, _, Some(e))) | Err((_, e)) => Err(e),
                }
            })
        }
    }
}

/// `clips` as a PNG, or `None` where cairo would not draw them. A picture alone goes in at its
/// own pixels, as it shows on the page.
pub fn png(clips: &[Clip]) -> Option<Vec<u8>> {
    let bounds = clips.iter().map(Clip::bounds).reduce(Rect::union)?;
    let scale = match clips {
        [Clip::Image { place, picture }] => {
            f64::from(picture.width) / f64::from(place[0].hypot(place[1]))
        }
        _ => PNG_SCALE,
    };
    let pixels = |side: f32| (f64::from(side) * scale).round().max(1.0) as i32;
    let (w, h) = (pixels(bounds.width()), pixels(bounds.height()));
    let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, w, h).ok()?;
    draw(&cairo::Context::new(&surface).ok()?, clips, bounds, scale)?;
    let mut png = Vec::new();
    surface.write_to_png(&mut png).ok()?;
    Some(png)
}

/// `clips` as an SVG a point a unit, or `None` where cairo would not draw them.
pub fn svg(clips: &[Clip]) -> Option<Vec<u8>> {
    let bounds = clips.iter().map(Clip::bounds).reduce(Rect::union)?;
    let (w, h) = (f64::from(bounds.width()), f64::from(bounds.height()));
    let surface = cairo::SvgSurface::for_stream(w, h, Vec::<u8>::new()).ok()?;
    draw(&cairo::Context::new(&surface).ok()?, clips, bounds, 1.0)?;
    Some(
        *surface
            .finish_output_stream()
            .ok()?
            .downcast::<Vec<u8>>()
            .ok()?,
    )
}

/// `clips` onto `cr` at `scale` per page point, the top-left corner of `bounds` at its origin.
fn draw(cr: &cairo::Context, clips: &[Clip], bounds: Rect, scale: f64) -> Option<()> {
    cr.scale(scale, scale);
    cr.translate(-f64::from(bounds.left), -f64::from(bounds.top));
    for clip in clips {
        cr.save().ok()?;
        match clip {
            Clip::Ink { points, style } => {
                let [r, g, b, a] = style.rgba.map(|c| f64::from(c) / 255.0);
                cr.set_source_rgba(r, g, b, a);
                cr.set_line_width(f64::from(style.width));
                cr.set_line_cap(cairo::LineCap::Round);
                cr.set_line_join(cairo::LineJoin::Round);
                if style.multiply {
                    cr.set_operator(cairo::Operator::Multiply);
                }
                for &(x, y) in points {
                    cr.line_to(f64::from(x), f64::from(y));
                }
                cr.stroke().ok()?;
            }
            // Set as the file sets it (`Objects::put_text`), in the face fontconfig gives for
            // Helvetica.
            Clip::Text(typed) => {
                let size = f64::from(typed.style.size);
                let [r, g, b] = typed.style.rgb.map(|c| f64::from(c) / 255.0);
                cr.set_source_rgb(r, g, b);
                cr.select_font_face(
                    "Helvetica",
                    cairo::FontSlant::Normal,
                    cairo::FontWeight::Normal,
                );
                cr.set_font_size(size);
                let (x, y) = (f64::from(typed.at.0), f64::from(typed.at.1));
                let pad = f64::from(PADDING) * size;
                for (i, line) in typed.text.split('\n').enumerate() {
                    let down = f64::from(BASELINE) + i as f64 * f64::from(LEADING);
                    cr.move_to(x + pad, y + pad + down * size);
                    cr.show_text(line).ok()?;
                }
            }
            Clip::Image { place, picture } => {
                let [a, b, c, d, e, f] = place.map(f64::from);
                cr.transform(cairo::Matrix::new(a, b, c, d, e, f));
                // An SVG as vectors, from its source.
                if picture.svg {
                    let handle = librsvg_rebind::Handle::from_data(&picture.data).ok()?;
                    let unit = librsvg_rebind::Rectangle::new(0.0, 0.0, 1.0, 1.0);
                    handle.render_document(cr, &unit).ok()?;
                    cr.restore().ok()?;
                    continue;
                }
                let image = surface_of(picture)?;
                cr.scale(
                    1.0 / f64::from(picture.width),
                    1.0 / f64::from(picture.height),
                );
                cr.set_source_surface(&image, 0.0, 0.0).ok()?;
                cr.paint().ok()?;
            }
        }
        cr.restore().ok()?;
    }
    Some(())
}

/// `picture`'s pixels as cairo holds them, premultiplied: a JPEG decoded by GDK, and handed to
/// an SVG as it is.
fn surface_of(picture: &Picture) -> Option<cairo::ImageSurface> {
    let rgba = match picture.jpeg {
        true => {
            let texture = gdk::Texture::from_bytes(&glib::Bytes::from(&picture.data)).ok()?;
            crate::look::pixels(&texture)?.data
        }
        false => picture.rgba()?,
    };
    let (w, h) = (picture.width, picture.height);
    let stride = cairo::Format::ARgb32.stride_for_width(w).ok()?;
    let mut data = vec![0u8; stride as usize * h as usize];
    let rows = data.chunks_exact_mut(stride as usize);
    for (row, from) in rows.zip(rgba.chunks_exact(w as usize * 4)) {
        let pixels = row.as_chunks_mut::<4>().0.iter_mut();
        for (to, &[r, g, b, a]) in pixels.zip(from.as_chunks::<4>().0) {
            let times = |c: u8| ((u16::from(c) * u16::from(a) + 127) / 255) as u8;
            *to = u32::from_be_bytes([a, times(r), times(g), times(b)]).to_ne_bytes();
        }
    }
    let surface = cairo::ImageSurface::create_for_data(
        data,
        cairo::Format::ARgb32,
        w as i32,
        h as i32,
        stride,
    )
    .ok()?;
    if picture.jpeg {
        surface
            .set_mime_data("image/jpeg", picture.data.clone())
            .ok()?;
    }
    Some(surface)
}

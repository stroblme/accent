//! Shared diagram rendering for exports, printing and note embeds (`paint::prim`).
//! Use file colours and paper (`Tint::FILE`) independently of the screen theme.
//! Keep fills, strokes, text, formulas and SVG pictures (`sharp`) as PDF/SVG vectors; other
//! pictures remain images, at their own pixels.
//! Drawing goes through GTK, so it runs on the main loop in slices (`work::Slices`), a prim or a
//! part of the picture at a time; a PNG is encoded on a worker.

use accent_drawio::{Color, File, Prim, Rect};
use gtk::prelude::*;
use gtk::{cairo, gsk};

use super::files::Files;
use super::geometry::Frame;
use super::paint::{self, Cache, Tint};
use crate::work::Slices;

/// Points per page unit: draw.io's unit is a CSS pixel, 1/96 in, and a PDF's point 1/72 in, so
/// a Letter page of 850 × 1100 is a Letter sheet.
const PDF_POINT: f64 = 0.75;

/// Pixels per page unit in an exported PNG: sharp on a display at twice the scale.
const PNG_SCALE: f64 = 2.0;

/// Render detail in content units per page unit: GSK's cairo path rasterizes a scaled picture at
/// this resolution, whatever the output's scale, so a PDF and an SVG take a raster picture at its
/// own pixels instead (`paint::Cache::set_own_pixels`).
const DETAIL: f64 = 3.0;

/// What of a page goes out, as draw.io's export takes it by default.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Area {
    /// The page's sheet, what is drawn past it cut off, as Export as PDF… and Print… take it; a
    /// page with no sheet (`page="0"`) is its drawing alone.
    Sheet,
    /// The drawing alone, as Export as PNG…, Export as SVG… and an embed take it.
    Drawing,
}

/// What a page goes out as, which says the pixels its lines are put on whole ones of
/// (`Frame::pixels`), and whether as draw.io's SVG export puts them (`Cache::set_svg`).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Out {
    /// A PDF or a printout, a pixel a unit, as draw.io's browser draws the page it prints.
    Pdf,
    /// An SVG, a pixel a unit.
    Svg,
    /// A PNG of so many pixels a unit.
    Png(f64),
}

/// A page painted: the picture at [`DETAIL`], the part of it that goes out, and its paper.
pub struct Drawn {
    node: Option<gsk::RenderNode>,
    /// In page units, whole ones.
    pub area: Rect,
    paper: Color,
}

impl Drawn {
    /// The area onto `cr` at `scale` per page unit, its top-left at the origin, on its paper,
    /// with nothing of the picture past it.
    pub fn paint(&self, cr: &cairo::Context, scale: f64) -> Result<(), cairo::Error> {
        self.under(cr, scale)?;
        if let Some(node) = &self.node {
            node.draw(cr);
        }
        cr.restore()
    }

    /// [`paint`](Self::paint) in `slices`: a container's children one after another, as it draws
    /// them itself.
    async fn paint_in(
        &self,
        cr: &cairo::Context,
        scale: f64,
        slices: &Slices,
    ) -> Result<(), String> {
        self.under(cr, scale).map_err(say)?;
        let nodes = match self.node.as_ref() {
            Some(node) => match node.downcast_ref::<gsk::ContainerNode>() {
                Some(container) => (0..container.n_children())
                    .map(|i| container.child(i))
                    .collect(),
                None => vec![node.clone()],
            },
            None => Vec::new(),
        };
        for node in nodes {
            node.draw(cr);
            slices.pause().await?;
        }
        cr.restore().map_err(say)
    }

    /// `cr` saved and made ready for the picture: its paper filled, clipped to the area, and at
    /// the picture's [`DETAIL`].
    fn under(&self, cr: &cairo::Context, scale: f64) -> Result<(), cairo::Error> {
        let (a, p) = (self.area, self.paper);
        cr.save()?;
        cr.scale(scale, scale);
        cr.translate(-a.x, -a.y);
        let unit = |v: u8| f64::from(v) / 255.0;
        cr.set_source_rgba(unit(p.r), unit(p.g), unit(p.b), unit(p.a));
        cr.rectangle(a.x, a.y, a.w, a.h);
        cr.fill_preserve()?;
        cr.clip();
        cr.scale(1.0 / DETAIL, 1.0 / DETAIL);
        Ok(())
    }
}

/// The pictures an output draws that are not written into the diagram: those on the web, as
/// downloaded, where `web` (the reader said Load for it), and those it names by a path, read
/// through `files`. Any other is drawn as its box.
#[derive(Clone, Copy, Default)]
pub struct Pictures<'a> {
    pub web: bool,
    pub files: Option<&'a Files>,
}

/// Page `i` of `file` with `pictures`, to go `out`, drawn in `slices`.
pub async fn draw(
    file: &File,
    i: usize,
    area: Area,
    pictures: Pictures<'_>,
    out: Out,
    slices: &Slices,
) -> Result<Drawn, String> {
    let page = file.pages.get(i).ok_or("there is no such page")?;
    let scene = accent_drawio::scene_with(page, &super::shown(i, file.pages.len()));
    // Pango lays labels out through a widget; their sizes are absolute, so any one does.
    let widget = gtk::DrawingArea::new();
    let cache = Cache::default();
    cache.declare(&scene.prims);
    cache.set_web(pictures.web);
    cache.set_files(pictures.files.cloned());
    cache.set_vectors(true);
    let pixels = match out {
        Out::Pdf | Out::Svg => 1.0,
        Out::Png(pixels) => pixels,
    };
    cache.set_svg(out == Out::Svg);
    cache.set_own_pixels(matches!(out, Out::Pdf | Out::Svg));
    let frame = Frame {
        scale: DETAIL,
        pixels,
        ..Frame::default()
    };
    let snapshot = gtk::Snapshot::new();
    for (j, prim) in scene.prims.iter().enumerate() {
        let widget = widget.upcast_ref();
        paint::prim(&snapshot, widget, j, prim, &frame, &cache, Tint::FILE);
        slices.pause().await?;
    }
    let node = snapshot.to_node();
    let (w, h) = page.size();
    let sheet = page.page_view().then(|| Rect::new(0.0, 0.0, w, h));
    // Out to whole units, so nothing drawn is cut.
    let drawing = painted(&scene.prims, &cache).map(|d| {
        let (x, y) = (d.x.floor(), d.y.floor());
        Rect::new(x, y, d.right().ceil() - x, d.bottom().ceil() - y)
    });
    let area = match (area, sheet, drawing) {
        // The sheet alone, so every page of a PDF is its sheet in the same place (user decision
        // 2026-10-19).
        (Area::Sheet, Some(s), _) => s,
        (_, _, Some(d)) => d,
        (_, _, None) => Rect::new(0.0, 0.0, w, h),
    };
    Ok(Drawn {
        node,
        area,
        paper: scene.background.unwrap_or(Color::WHITE),
    })
}

/// What `prims` painted, in page units: each outline with half its line and its shadow, each
/// picture, and each label where `cache` says it was laid out. Not the render node's bounds,
/// which pad every line by its miter limit, ten widths in draw.io's files.
fn painted(prims: &[Prim], cache: &Cache) -> Option<Rect> {
    let shadow = accent_drawio::scene::SHADOW_OFFSET;
    let boxes = prims.iter().enumerate().flat_map(|(i, prim)| match prim {
        Prim::Path {
            fill: None,
            stroke: None,
            ..
        } => [None, None],
        Prim::Path { shadow: true, .. } => {
            let b = prim.bounds();
            [Some(b), Some(b.translate(shadow.x, shadow.y))]
        }
        Prim::Path { .. } | Prim::Image { .. } => [Some(prim.bounds()), None],
        Prim::Text { .. } => [cache.label_box(i), None],
    });
    boxes.flatten().reduce(|a, b| a.union(&b))
}

/// Every page of `file` cut to its sheet, as a PDF and Print… take them, drawn in `slices`,
/// `told` how many are done of how many as each begins.
pub async fn sheets(
    file: &File,
    pictures: Pictures<'_>,
    slices: &Slices,
    told: impl Fn(usize, usize),
) -> Result<Vec<Drawn>, String> {
    let total = file.pages.len();
    let mut pages = Vec::with_capacity(total);
    for i in 0..total {
        told(i, total);
        pages.push(draw(file, i, Area::Sheet, pictures, Out::Pdf, slices).await?);
    }
    Ok(pages)
}

/// Every page of `file` as a PDF, or page `only` alone, a PDF page the size of each sheet with a
/// bookmark leading to it, named as the Outline lists the page, drawn in `slices` and `told` as
/// [`sheets`] is.
pub async fn pdf(
    file: &File,
    only: Option<usize>,
    pictures: Pictures<'_>,
    slices: &Slices,
    told: impl Fn(usize, usize),
) -> Result<Vec<u8>, String> {
    let surface = cairo::PdfSurface::for_stream(1.0, 1.0, Vec::<u8>::new()).map_err(say)?;
    let names = file.page_names();
    let pages: Vec<usize> = match only {
        Some(i) => vec![i],
        None => (0..names.len()).collect(),
    };
    let total = pages.len();
    for (n, &i) in pages.iter().enumerate() {
        told(n, total);
        let name = names.get(i).ok_or("there is no such page")?;
        let drawn = draw(file, i, Area::Sheet, pictures, Out::Pdf, slices).await?;
        let (w, h) = (drawn.area.w * PDF_POINT, drawn.area.h * PDF_POINT);
        surface.set_size(w, h).map_err(say)?;
        // cairo-rs panics on a NUL in the C string it makes of the name, and nothing keeps a raw
        // one, which XML forbids, out of a file's attributes. The bookmark leads to the page's
        // top-left, since a page alone (`/XYZ null null`) keeps the viewer's offset as it was.
        let (name, link) = (name.replace('\0', ""), format!("page={} pos=[0 0]", n + 1));
        let plain = cairo::PdfOutline::empty();
        surface
            .add_outline(cairo::PDF_OUTLINE_ROOT, &name, &link, plain)
            .map_err(say)?;
        let cr = cairo::Context::new(&surface).map_err(say)?;
        drawn.paint_in(&cr, PDF_POINT, slices).await?;
        // Writing the page out is one step that cannot be cut, so it has a slice to itself.
        slices.yield_now().await?;
        cr.show_page().map_err(say)?;
    }
    slices.yield_now().await?;
    bytes_of(surface.finish_output_stream())
}

/// Page `i` of `file` as an SVG of `area`, a page unit to a pixel, drawn in `slices`.
pub async fn svg(
    file: &File,
    i: usize,
    area: Area,
    pictures: Pictures<'_>,
    slices: &Slices,
) -> Result<Vec<u8>, String> {
    let drawn = draw(file, i, area, pictures, Out::Svg, slices).await?;
    let mut surface =
        cairo::SvgSurface::for_stream(drawn.area.w, drawn.area.h, Vec::<u8>::new()).map_err(say)?;
    surface.set_document_unit(cairo::SvgUnit::Px);
    let cr = cairo::Context::new(&surface).map_err(say)?;
    drawn.paint_in(&cr, 1.0, slices).await?;
    drop(cr);
    // The file is written out at the finish, one step that cannot be cut.
    slices.yield_now().await?;
    bytes_of(surface.finish_output_stream())
}

/// Page `i` of `file`, its drawing, as a PNG at [`PNG_SCALE`] pixels per page unit, or fewer
/// where its longer side would be more than `longest` pixels, drawn in `slices` and encoded on a
/// worker.
pub async fn png(
    file: &File,
    i: usize,
    pictures: Pictures<'_>,
    longest: Option<f64>,
    slices: &Slices,
) -> Result<Vec<u8>, String> {
    let at = |pixels| draw(file, i, Area::Drawing, pictures, Out::Png(pixels), slices);
    let mut drawn = at(PNG_SCALE).await?;
    let scale = png_scale((drawn.area.w, drawn.area.h), longest);
    // Its area is known once drawn, and a page shrunk to fit is drawn again at the pixels it goes
    // out at, which its lines are put on whole ones of.
    if scale < PNG_SCALE {
        drawn = at(scale).await?;
    }
    let (w, h) = (drawn.area.w * scale, drawn.area.h * scale);
    let surface =
        cairo::ImageSurface::create(cairo::Format::ARgb32, w as i32, h as i32).map_err(say)?;
    let cr = cairo::Context::new(&surface).map_err(say)?;
    drawn.paint_in(&cr, scale, slices).await?;
    drop(cr);
    // The pixels alone cross to the worker, which cairo-rs allows of a surface no one else holds.
    let pixels = surface.take_data().map_err(say)?;
    let encode = move || {
        let mut bytes = Vec::new();
        pixels.into_inner().write_to_png(&mut bytes).map_err(say)?;
        Ok(bytes)
    };
    crate::work::off_thread("png", encode)
        .await
        .unwrap_or_else(|| Err("the worker stopped".to_string()))
}

/// Pixels per page unit for a PNG of an `area` big drawing: [`PNG_SCALE`], or what keeps its
/// longer side within `longest` pixels.
fn png_scale(area: (f64, f64), longest: Option<f64>) -> f64 {
    let side = area.0.max(area.1).max(1.0);
    longest.map_or(PNG_SCALE, |longest| PNG_SCALE.min(longest / side))
}

/// How an `area` big page goes onto `paper`: the scale that fills it, aspect kept, and where its
/// top-left lands for it to be centred.
pub fn fit(area: (f64, f64), paper: (f64, f64)) -> (f64, f64, f64) {
    let scale = (paper.0 / area.0.max(1.0)).min(paper.1 / area.1.max(1.0));
    let (dx, dy) = (
        (paper.0 - area.0 * scale) / 2.0,
        (paper.1 - area.1 * scale) / 2.0,
    );
    (scale, dx, dy)
}

/// The name page `i` of `file` is told apart by in an export's name: only a page of several, and
/// only one that has a name.
pub fn page_name(file: &File, i: usize) -> Option<&str> {
    let name = file.pages.get(i)?.name();
    (file.pages.len() > 1 && !name.is_empty()).then_some(name)
}

/// Suggested export name: file stem plus a hyphenated page name when present, matching draw.io.
pub fn export_name(key: &str, page: Option<&str>, extension: &str) -> String {
    let name = accent_core::path::basename(key);
    let lower = name.to_ascii_lowercase();
    let stem = [".drawio.xml", ".drawio", ".dio"]
        .iter()
        .find(|e| lower.ends_with(*e))
        .map_or(name, |e| &name[..name.len() - e.len()]);
    match page {
        // A page's name may hold a slash, which would make a folder of it.
        Some(page) => format!("{stem}-{}.{extension}", page.replace('/', "-")),
        None => format!("{stem}.{extension}"),
    }
}

fn say(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// What a stream surface wrote into its `Vec`.
fn bytes_of(
    finished: Result<Box<dyn std::any::Any>, cairo::StreamWithError>,
) -> Result<Vec<u8>, String> {
    let stream = finished.map_err(|e| e.error.to_string())?;
    stream
        .downcast::<Vec<u8>>()
        .map(|bytes| *bytes)
        .map_err(|_| "the surface wrote nowhere".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_is_fitted_to_the_paper_and_centred() {
        assert_eq!(fit((100.0, 50.0), (200.0, 200.0)), (2.0, 0.0, 50.0));
        assert_eq!(fit((850.0, 1100.0), (425.0, 1100.0)), (0.5, 0.0, 275.0));
    }

    #[test]
    fn a_png_is_two_pixels_a_unit_unless_that_passes_its_longest_side() {
        assert_eq!(png_scale((400.0, 300.0), None), PNG_SCALE);
        assert_eq!(png_scale((400.0, 300.0), Some(1568.0)), PNG_SCALE);
        assert_eq!(png_scale((1568.0, 300.0), Some(1568.0)), 1.0);
        assert_eq!(png_scale((100.0, 3136.0), Some(1568.0)), 0.5);
    }

    #[test]
    fn an_export_is_named_after_the_diagram_and_its_page() {
        assert_eq!(export_name("Figures/flow.drawio", None, "pdf"), "flow.pdf");
        assert_eq!(
            export_name("flow.drawio.xml", Some("Page-2"), "png"),
            "flow-Page-2.png"
        );
        assert_eq!(export_name("a.DIO", Some("in/out"), "svg"), "a-in-out.svg");
    }
}

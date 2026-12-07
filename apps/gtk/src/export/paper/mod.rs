//! A note's own paper (DESIGN.md, Preview), and a notebook's (Notebook): its sheet, the preview's
//! page written for paper and never shown (`preview::Preview::sheet`), typeset into Pango layouts as GtkTextView
//! would lay it out ([`typeset`], [`table`]), cut into pages by the printout's rules
//! ([`paginate`]) and drawn with cairo into a PDF ([`draw`]), its text kept as text, its links,
//! anchors and headings the PDF's links, destinations and outline. Export as PDF… writes it,
//! Print… prints it and `accent --export` writes it from the command line.

mod draw;
mod paginate;
#[cfg(feature = "bench")]
pub(crate) mod record;
mod table;
mod typeset;

use super::{Job, Paper, dest_name, html::written, page_setup};
use crate::App;
use crate::preview::{Kind, Preview, Room, Wiring};
use crate::work::Slices;
use accent_core::note::Syntax;
use accent_core::notebook::Notebook;
use gtk::{cairo, gdk, gio, glib};
use paginate::{Group, Keep, Unit};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

/// Points per pixel: a CSS pixel is 1/96 in, a PDF's point 1/72 in, so the Preview Font's 11 pt
/// are 11 pt on paper.
const PDF_POINT: f64 = 0.75;

/// The paper a note is laid out on: its size in points, its margins, and the text's width and
/// height inside them, in pixels.
pub(crate) struct Sheet {
    pub size: (f64, f64),
    pub margin: (f64, f64),
    pub width: f64,
    pub height: f64,
}

impl Sheet {
    pub(crate) fn of(setup: &gtk::PageSetup) -> Sheet {
        let pt = gtk::Unit::Points;
        let size = (setup.paper_width(pt), setup.paper_height(pt));
        let (left, right) = (setup.left_margin(pt), setup.right_margin(pt));
        let (top, bottom) = (setup.top_margin(pt), setup.bottom_margin(pt));
        Sheet {
            size,
            margin: (left / PDF_POINT, top / PDF_POINT),
            width: (size.0 - left - right) / PDF_POINT,
            height: (size.1 - top - bottom) / PDF_POINT,
        }
    }
}

/// The colours paper draws by hand: the text's, and the decorations' as the view's.
pub(super) struct Ink {
    fg: gdk::RGBA,
    surface: gdk::RGBA,
    accent: gdk::RGBA,
    line: gdk::RGBA,
    room: Room,
}

/// What a unit of a group is: a paragraph's line, or a row of the table a paragraph stands for.
#[derive(Clone, Copy, Debug)]
pub(super) enum Refer {
    Line(usize, usize),
    /// The paragraph, its table and the row.
    Row(usize, usize, usize),
}

/// A sheet typeset: its paragraphs and tables, the groups the paginator places with what each
/// unit is, and the destinations its anchors and headings are.
pub(super) struct Typeset {
    paras: Vec<typeset::Laid>,
    tables: Vec<table::Laid>,
    groups: Vec<Group>,
    units: Vec<Vec<Refer>>,
    /// Each anchor's destination, by its name, the first of one name winning as a click on the
    /// screen finds it.
    dests: HashMap<String, usize>,
    /// Each heading's own destination, by its paragraph, which the outline leads to.
    headings: HashMap<usize, usize>,
    /// The destinations each paragraph holds, by its paragraph: each one's byte and number, a
    /// heading's own at its start, each drawn once.
    owned: HashMap<usize, Vec<(usize, usize)>>,
    ink: Ink,
    /// Each tag of the sheet that sets what the typesetter does not read (`record`).
    #[cfg(feature = "bench")]
    unread: Vec<String>,
    /// How long the sheet took to write, and its lines to lay out, in ms (`record`).
    #[cfg(feature = "bench")]
    took: (f64, f64),
}

/// What a note is: its path in the vault and its text.
pub(crate) struct Note<'a> {
    pub rel: &'a str,
    pub text: &'a str,
}

impl App {
    /// Export as PDF…, once the chooser has answered: the note's or the notebook's paper written
    /// to `dest`.
    pub(crate) fn pdf_to(self: &Rc<Self>, paper: Paper, dest: PathBuf) {
        let name = dest_name(&dest);
        let app = self.clone();
        self.busy_with(
            format!("Exporting {name}…"),
            format!("export {name}"),
            move |job| async move {
                let bytes = app.paper_pdf(&paper, &job).await?;
                written(dest, bytes).await?;
                Ok(Some(format!("Exported {name}")))
            },
        );
    }

    /// Print… over a note or a notebook: its paper made as Export as PDF… makes it, in the cache
    /// under its name, and handed to the print dialog as a PDF's tab hands its copy
    /// (`pdf::export::print`). The copy goes once the dialog is done with it.
    pub(crate) fn print_paper(self: &Rc<Self>, paper: Paper) {
        let name = crate::doc::file_name(paper.rel()).to_string();
        let file = glib::user_cache_dir()
            .join("accent")
            .join("print")
            .join(format!("{}.pdf", stem(paper.rel())));
        let app = self.clone();
        self.busy_with(
            format!("Printing {name}…"),
            format!("print {name}"),
            move |job| async move {
                let bytes = app.paper_pdf(&paper, &job).await?;
                written(file.clone(), bytes).await?;
                job.settle();
                let dialog = gtk::PrintDialog::builder()
                    .title(name.as_str())
                    .modal(true)
                    .build();
                let printed = dialog
                    .print_file_future(Some(&app.window), None, &gio::File::for_path(&file))
                    .await;
                let _ = std::fs::remove_file(&file);
                match printed {
                    // Closing the dialog is an answer, not a failure.
                    Err(e) if !e.matches(gtk::DialogError::Dismissed) => Err(e.to_string()),
                    _ => Ok(None),
                }
            },
        );
    }

    /// `paper`'s PDF in Preferences' Preview Font and on its Paper Size, the pages counted on
    /// `job`'s line, which a Stop ends.
    pub(crate) async fn paper_pdf(
        self: &Rc<Self>,
        paper: &Paper,
        job: &Job,
    ) -> Result<Vec<u8>, String> {
        let (font, setup) = {
            let config = self.config.borrow();
            (config.preview_font.clone(), page_setup(&config))
        };
        let slices = job.slices();
        let told = |done, total| job.pages(done, total);
        let wiring = self.preview_wiring();
        pdf_of(
            paper.source(),
            &wiring,
            font.as_deref(),
            &setup,
            &slices,
            told,
        )
        .await
    }
}

/// What a sheet is written from: a note, or the notebook at a path.
pub(crate) enum Source<'a> {
    Note(Note<'a>),
    Notebook(&'a str, &'a Notebook),
}

/// `source`'s PDF: a note's ([`pdf`]) or a notebook's ([`notebook_pdf`]).
pub(crate) async fn pdf_of(
    source: Source<'_>,
    wiring: &Wiring,
    font: Option<&str>,
    setup: &gtk::PageSetup,
    slices: &Slices,
    told: impl Fn(usize, usize),
) -> Result<Vec<u8>, String> {
    match source {
        Source::Note(note) => pdf(note, wiring, font, setup, slices, told).await,
        Source::Notebook(rel, nb) => {
            notebook_pdf(rel, nb.clone(), wiring, font, setup, slices, told).await
        }
    }
}

/// `note` as a PDF on the paper `setup` says, its prose in `font` (Preferences' Preview Font,
/// `None` the document font), its pictures found through `wiring`, drawn in `slices` and `told`
/// how many pages are done of how many as each begins.
pub(crate) async fn pdf(
    note: Note<'_>,
    wiring: &Wiring,
    font: Option<&str>,
    setup: &gtk::PageSetup,
    slices: &Slices,
    told: impl Fn(usize, usize),
) -> Result<Vec<u8>, String> {
    let sheet = Sheet::of(setup);
    let set = typeset(&note, wiring, font, &sheet, slices).await?;
    let pages = paginate::paginate(&set.groups, sheet.height);
    let title = title(&note).await;
    write(&set, &pages, &sheet, &title, slices, told).await
}

/// `notebook`, the one at `rel`, as a PDF, as [`pdf`] makes a note's: its cells one after another
/// as `Notebook::page` has them, its title its file's stem.
async fn notebook_pdf(
    rel: &str,
    notebook: Notebook,
    wiring: &Wiring,
    font: Option<&str>,
    setup: &gtk::PageSetup,
    slices: &Slices,
    told: impl Fn(usize, usize),
) -> Result<Vec<u8>, String> {
    let sheet = Sheet::of(setup);
    let put = |preview: &Preview| preview.render_notebook(rel, notebook);
    let set = typeset_sheet(put, wiring, font, &sheet, slices).await?;
    let pages = paginate::paginate(&set.groups, sheet.height);
    write(&set, &pages, &sheet, &stem(rel), slices, told).await
}

/// The PDF of `set` cut into `pages` on `sheet`, called `title`.
async fn write(
    set: &Typeset,
    pages: &[Vec<paginate::Placed>],
    sheet: &Sheet,
    title: &str,
    slices: &Slices,
    told: impl Fn(usize, usize),
) -> Result<Vec<u8>, String> {
    let surface =
        cairo::PdfSurface::for_stream(sheet.size.0, sheet.size.1, Vec::<u8>::new()).map_err(say)?;
    surface
        .set_metadata(cairo::PdfMetadata::Title, &title.replace('\0', ""))
        .map_err(say)?;
    surface
        .set_metadata(cairo::PdfMetadata::Creator, "accent")
        .map_err(say)?;
    let total = pages.len();
    for (n, page) in pages.iter().enumerate() {
        told(n, total);
        let cr = cairo::Context::new(&surface).map_err(say)?;
        draw::page(&cr, set, sheet, page);
        if let Err(e) = cr.status() {
            return Err(format!("page {} did not draw: {e}", n + 1));
        }
        slices.pause().await?;
        cr.show_page().map_err(say)?;
    }
    outline(&surface, set)?;
    // Writing the file out is one step that cannot be cut, so it has a slice to itself.
    slices.yield_now().await?;
    let bytes = bytes_of(surface.finish_output_stream())?;
    // A tag cairo could not write is said only now, and leaves a file nothing reads.
    surface
        .status()
        .map_err(|e| format!("the PDF did not write: {e}"))?;
    Ok(bytes)
}

/// The note's sheet written, then each of its lines laid out in `slices`, and the groups the
/// paginator takes made of them.
async fn typeset(
    note: &Note<'_>,
    wiring: &Wiring,
    font: Option<&str>,
    sheet: &Sheet,
    slices: &Slices,
) -> Result<Typeset, String> {
    let put = |preview: &Preview| preview.render(note.rel, note.text);
    typeset_sheet(put, wiring, font, sheet, slices).await
}

/// A sheet written by `put`, then each of its lines laid out in `slices`, and the groups the
/// paginator takes made of them.
async fn typeset_sheet(
    put: impl FnOnce(&Preview),
    wiring: &Wiring,
    font: Option<&str>,
    sheet: &Sheet,
    slices: &Slices,
) -> Result<Typeset, String> {
    #[cfg(feature = "bench")]
    let started = std::time::Instant::now();
    let preview = Preview::sheet(wiring, font, sheet.width as i32);
    put(&preview);
    preview.whole().await?;
    #[cfg(feature = "bench")]
    let written = started.elapsed().as_secs_f64() * 1e3;
    let (context, px) = (preview.context(), preview.px());
    let mut font = context.font_description().unwrap_or_default();
    font.set_absolute_size(px * f64::from(gtk::pango::SCALE));
    let ink = preview
        .decor(|d| Ink {
            fg: crate::theme::paper().1,
            surface: d.surface,
            accent: d.accent,
            line: d.line,
            room: d.room(),
        })
        .ok_or("the sheet has no decorations")?;
    let accent = hex(&ink.accent);
    let mut waiting: Vec<_> = preview.tables().into_iter().map(Some).collect();
    let (mut paras, mut tables) = (Vec::new(), Vec::new());
    let mut looks = typeset::Looks::new(&context, px);
    for mut para in preview.paragraphs() {
        let table = match para.kind {
            Kind::Table(i) => waiting.get_mut(i).and_then(Option::take),
            _ => None,
        };
        // No table kept for its anchor: a line of its own, as the screen would leave it.
        if let (Kind::Table(_), None) = (para.kind, &table) {
            para.kind = Kind::Prose;
        }
        let laid = typeset::lay(para, &context, &mut looks, sheet.width as i32, sheet.height);
        // As wide as its line's text, inside a quote's or an item's margin.
        if let Some(table) = table {
            tables.push(table::lay(table, &context, &font, laid.width, &accent));
        }
        paras.push(laid);
        slices.pause().await?;
    }
    let (groups, units) = groups(&paras, &tables);
    let (mut dests, mut headings) = (HashMap::new(), HashMap::new());
    let mut owned: HashMap<usize, Vec<(usize, usize)>> = HashMap::new();
    for (p, laid) in paras.iter().enumerate() {
        if let Kind::Heading(_) = laid.para.kind {
            let n = dests.len() + headings.len();
            headings.insert(p, n);
            owned.entry(p).or_default().push((0, n));
        }
        for (name, at) in &laid.para.anchors {
            if !dests.contains_key(name) {
                let n = dests.len() + headings.len();
                dests.insert(name.clone(), n);
                owned.entry(p).or_default().push((*at, n));
            }
        }
    }
    Ok(Typeset {
        paras,
        tables,
        groups,
        units,
        dests,
        headings,
        owned,
        ink,
        #[cfg(feature = "bench")]
        unread: record::unread(&preview.buffer()),
        #[cfg(feature = "bench")]
        took: (written, started.elapsed().as_secs_f64() * 1e3 - written),
    })
}

/// The groups the paginator places, and what each of their units is: a heading's or a
/// caption's lines kept with what follows, a code block's and a conflict block's lines and a
/// table's rows kept whole, a paragraph's lines and a notebook output's kept two at either side
/// of a cut.
fn groups(paras: &[typeset::Laid], tables: &[table::Laid]) -> (Vec<Group>, Vec<Vec<Refer>>) {
    let (mut groups, mut units) = (Vec::new(), Vec::new());
    let mut table = 0;
    let mut p = 0;
    while p < paras.len() {
        let laid = &paras[p];
        let mut group = Group::default();
        let mut refers = Vec::new();
        match laid.para.kind {
            Kind::Table(_) => {
                let t = &tables[table];
                let rows = t.rows.len();
                for (r, row) in t.rows.iter().enumerate() {
                    group.units.push(Unit {
                        above: if r == 0 { laid.above } else { 0.0 },
                        height: row.height * t.scale,
                        below: if r + 1 == rows { laid.below } else { 0.0 },
                    });
                    refers.push(Refer::Row(p, table, r));
                }
                group.keep = Keep::Whole;
                group.head = t.head;
                table += 1;
                p += 1;
            }
            kind @ (Kind::Code | Kind::Conflict | Kind::Output) => {
                let block = laid.para.block;
                while let Some(next) = paras.get(p)
                    && next.para.kind == kind
                    && next.para.block == block
                {
                    lines(next, p, &mut group, &mut refers);
                    p += 1;
                    // Two code blocks one after another are two groups.
                    if kind == Kind::Code && next.para.decor.fence_bottom {
                        break;
                    }
                }
                // An output's lines are cut anywhere, two kept on either side (user decision
                // 2026-12-07).
                group.keep = match kind {
                    Kind::Output => Keep::Lines,
                    _ => Keep::Whole,
                };
            }
            kind => {
                lines(laid, p, &mut group, &mut refers);
                group.keep = match kind {
                    Kind::Heading(_) | Kind::Caption => Keep::Next,
                    _ => Keep::Lines,
                };
                p += 1;
            }
        }
        groups.push(group);
        units.push(refers);
    }
    (groups, units)
}

/// Paragraph `p`'s lines into `group`, its room above its first and below its last.
fn lines(laid: &typeset::Laid, p: usize, group: &mut Group, refers: &mut Vec<Refer>) {
    let n = laid.lines.len();
    for (l, line) in laid.lines.iter().enumerate() {
        group.units.push(Unit {
            above: if l == 0 { laid.above } else { 0.0 },
            height: line.height,
            below: if l + 1 == n { laid.below } else { 0.0 },
        });
        refers.push(Refer::Line(p, l));
    }
}

/// Each heading in the PDF's outline, under the last heading before it of a higher level.
fn outline(surface: &cairo::PdfSurface, set: &Typeset) -> Result<(), String> {
    let mut headings: Vec<(usize, usize, String)> = Vec::new();
    for (p, laid) in set.paras.iter().enumerate() {
        if let (Kind::Heading(level), Some(&n)) = (laid.para.kind, set.headings.get(&p)) {
            let title = laid.para.text.replace(['\u{fffc}', '\u{2028}', '\0'], " ");
            headings.push((level, n, title.trim().to_string()));
        }
    }
    let levels: Vec<usize> = headings.iter().map(|h| h.0).collect();
    let mut ids = Vec::with_capacity(headings.len());
    for ((_, n, title), parent) in headings.iter().zip(outline_parents(&levels)) {
        let parent = parent.map_or(cairo::PDF_OUTLINE_ROOT, |i| ids[i]);
        let link = format!("dest={}", draw::quoted(&draw::dest_name(*n)));
        let open = cairo::PdfOutline::OPEN;
        ids.push(
            surface
                .add_outline(parent, title, &link, open)
                .map_err(say)?,
        );
    }
    Ok(())
}

/// Each heading's parent in the outline, by its index: the last before it of a higher level
/// (a smaller number), `None` at the top.
fn outline_parents(levels: &[usize]) -> Vec<Option<usize>> {
    let mut open: Vec<usize> = Vec::new();
    levels
        .iter()
        .enumerate()
        .map(|(i, &level)| {
            while open.last().is_some_and(|&o| levels[o] >= level) {
                open.pop();
            }
            let parent = open.last().copied();
            open.push(i);
            parent
        })
        .collect()
}

/// The PDF's title: the note's, as accent names a note, else its file's stem.
async fn title(note: &Note<'_>) -> String {
    let (rel, text) = (note.rel.to_string(), note.text.to_string());
    let stem = stem(&rel);
    let found =
        crate::work::off_thread("paper title", move || Syntax::of(&rel).analyze(&text).title);
    found.await.flatten().unwrap_or(stem)
}

/// The stem of the name of the file at `rel`.
fn stem(rel: &str) -> String {
    std::path::Path::new(crate::doc::file_name(rel))
        .file_stem()
        .map_or_else(String::new, |s| s.to_string_lossy().into_owned())
}

/// `rgba` as `#rrggbb`, which Pango's markup reads.
fn hex(rgba: &gdk::RGBA) -> String {
    let byte = |c: f32| (c.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!(
        "#{:02x}{:02x}{:02x}",
        byte(rgba.red()),
        byte(rgba.green()),
        byte(rgba.blue())
    )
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
    fn a_heading_is_under_the_last_one_of_a_higher_level() {
        assert_eq!(
            outline_parents(&[1, 2, 2, 3, 1, 3]),
            [None, Some(0), Some(0), Some(2), None, Some(4)]
        );
        assert_eq!(outline_parents(&[2, 1, 2]), [None, None, Some(1)]);
    }

    #[test]
    fn a_tags_values_are_quoted_as_cairo_reads_them() {
        assert_eq!(draw::quoted("it's a\\b\0c"), "'it\\'s a\\\\bc'");
        assert_eq!(
            draw::link_attrs(&[(1.0, 2.0, 3.5, 4.0)], "uri='x'"),
            "rect=[1.00 2.00 3.50 4.00] uri='x'"
        );
        assert_eq!(
            draw::dest_attrs("d3", (5.0, 6.25)),
            "name='d3' x=5.00 y=6.25"
        );
        assert_eq!(
            draw::ascii_uri("https://example.org/café a?b=c"),
            "https://example.org/caf%C3%A9%20a?b=c"
        );
    }
}

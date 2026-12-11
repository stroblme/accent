//! The notebook paper drill (`ACCENT_BENCH_NOTEBOOK_PAPER`): a notebook's PDF through its tab's
//! Export as PDF…, read back against the notebook (DESIGN.md, Notebook).

use super::*;
use accent_core::pdf::PdfDoc;

/// `<rel>,…`: each notebook's PDF as Export as PDF… writes it over its tab, into `$TMPDIR`, read
/// back with pdfium ([`check`]).
pub(super) fn bench_notebook_paper(app: &Rc<App>, rels: &str) {
    let (app, rels) = (app.clone(), rels.to_string());
    glib::spawn_future_local(async move {
        for rel in rels.split(',') {
            check(&app, rel).await;
        }
        bench_quit(&app);
    });
}

/// What core's `analysis.ipynb` fixture shows on paper and nowhere in its sources: a heading, a
/// code cell's source, stdout, stderr's progress bar played out, a data frame's value, JSON as
/// JSON, a traceback and a plain result.
const SHOWN: [&str; 8] = [
    "Readout analysis",
    "import numpy as np",
    "Loaded 4 batches",
    "100%|",
    "0.931",
    "\"calibrated\": true",
    "ZeroDivisionError",
    "(12, 3)",
];

/// What paper leaves out of it: the execution counts and the raw cell (user decisions 2026-12-07),
/// and sympy's LaTeX source, drawn as its formula.
const LEFT_OUT: [&str; 3] = ["[3]", "\\newpage", "\\displaystyle"];

/// `rel`'s PDF: whether it has pages and the notebook's file stem as its title, its outline, how
/// many raster pictures it holds, which of [`SHOWN`] it lacks and which of [`LEFT_OUT`] it has,
/// whether the first cell's inline formula stands after the text before it ([`formula`]), and
/// the toast; then its pages and how long it took, the longest the main loop was held.
async fn check(app: &Rc<App>, rel: &str) {
    app.open_path(rel);
    let paper = until("notebook_paper", "tab", 20_000, || {
        app.doc_for(rel).as_ref().and_then(crate::export::Paper::of)
    })
    .await;
    let Some(paper) = paper else {
        return println!("bench notebook_paper rel={rel:?} no_tab");
    };
    // The tab's own first frames, which build a long notebook's cells in view, out of the timing.
    glib::timeout_future(Duration::from_secs(1)).await;
    let name = format!("{}.pdf", rel.replace('/', "_"));
    let dest = std::env::temp_dir().join(&name);
    let _ = std::fs::remove_file(&dest);
    let beat = native::Beat::start();
    let t = Instant::now();
    app.pdf_to(paper, dest.clone());
    let said = super::export::toast(app, &format!("Exported {name}")).await;
    let total = ms_since(t);
    let (worst, _) = beat.stop();
    let Ok(doc) = PdfDoc::open(&dest) else {
        return println!("bench notebook_paper rel={rel:?} unreadable said={said:?}");
    };
    let words = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let text = words(
        &(0..doc.page_count())
            .map(|p| doc.page_plain_text(p).unwrap_or_default())
            .collect::<Vec<_>>()
            .join("\n"),
    );
    let missing: Vec<&str> = SHOWN.into_iter().filter(|s| !text.contains(s)).collect();
    let stray: Vec<&str> = LEFT_OUT.into_iter().filter(|s| text.contains(s)).collect();
    let outline: Vec<String> = (doc.outline().unwrap_or_default().into_iter())
        .map(|o| o.title)
        .collect();
    // A raster is an image XObject; one with transparency brings its mask, another, which it
    // names as `/SMask <n> 0 R`.
    let bytes = std::fs::read(&dest).unwrap_or_default();
    let images = (bytes.windows(15))
        .filter(|w| *w == b"/Subtype /Image")
        .count();
    let masks = (bytes.windows(8))
        .filter(|w| w.starts_with(b"/SMask ") && w[7].is_ascii_digit())
        .count();
    let rasters = images - masks;
    let stem = Path::new(rel).file_stem().map(|s| s.to_string_lossy());
    println!(
        "bench notebook_paper rel={rel:?} pages={} title={} outline={outline:?} \
         rasters={rasters} missing={missing:?} stray={stray:?} formula={} said={said:?}",
        doc.page_count() > 0,
        doc.info().title.as_deref() == stem.as_deref(),
        formula(&doc),
    );
    println!(
        "bench notebook_paper time rel={rel:?} pages={} bytes={} worst_ms={worst:.0} \
         total_ms={total:.0}",
        doc.page_count(),
        bytes.len()
    );
}

/// Whether the formula in `analysis.ipynb`'s first cell, `$F = …$` after `sweep-raw.log:`, stands
/// right of that colon on the first page: its minus and its numerator's plus, two sizes and so two
/// runs of glyphs, which once stood at the line's start. Not its italic F, outside the Basic
/// Multilingual Plane, which pdfium's text did not give back as itself.
fn formula(doc: &PdfDoc) -> bool {
    let glyphs = doc.page_text(0).unwrap_or_default();
    let colon = (glyphs.windows(4))
        .find(|w| w.iter().map(|g| g.ch).eq("log:".chars()))
        .map(|w| w[3].rect.right);
    let left = |ch: char| glyphs.iter().find(|g| g.ch == ch).map(|g| g.rect.left);
    match (colon, left('\u{2212}'), left('+')) {
        (Some(colon), Some(minus), Some(plus)) => minus.min(plus) >= colon - 1.0,
        _ => false,
    }
}

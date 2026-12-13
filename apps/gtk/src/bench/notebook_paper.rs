//! The notebook paper drill (`ACCENT_BENCH_NOTEBOOK_PAPER`): a notebook's PDF through its tab's
//! Export as PDF…, read back against the notebook (DESIGN.md, Notebook).

use super::*;
use accent_core::pdf::{PdfDoc, Theme};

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

/// Whether the formula in `analysis.ipynb`'s first cell, `$F = …$` between `sweep-raw.log:` and
/// the sentence's full stop, stands there on the first page: ink a third of the line tall in the
/// gap's first third, `F = 1 −` at the text's size, and in its last, the fraction at script size.
/// Those two runs of glyphs once stood at the line's start, which left only the fraction's rule in
/// the gap, and a rule is not that tall. Read off the page as pdfium draws it, as the glyphs are
/// text only in a system math font and paths in the bundled STIX Two Math (CI's Fedora has none).
fn formula(doc: &PdfDoc) -> bool {
    const SCALE: f32 = 2.0;
    let glyphs = doc.page_text(0).unwrap_or_default();
    let Some(at) = (glyphs.windows(4)).position(|w| w.iter().map(|g| g.ch).eq("log:".chars()))
    else {
        return false;
    };
    let colon = glyphs[at + 3].rect;
    let stop = (glyphs[at + 4..].iter())
        .find(|g| g.ch == '.' && g.rect.top < colon.bottom && colon.top < g.rect.bottom);
    let (Some(stop), Ok(page)) = (stop, doc.render_page(0, SCALE, Theme::Plain)) else {
        return false;
    };
    let line = colon.bottom - colon.top;
    let px = |v: f32| (v * SCALE).max(0.0) as usize;
    let (w, h) = (page.width as usize, page.height as usize);
    // The line with half of it again above and below, where a fraction reaches.
    let rows = px(colon.top - line / 2.0)..px(colon.bottom + line / 2.0).min(h);
    // How tall the dark ink between `x0` and `x1` stands, in points.
    let tall = |x0: f32, x1: f32| {
        let dark = |y: usize| {
            (px(x0)..px(x1)).any(|x| page.data[(y * w + x) * 4..][..3].iter().any(|&c| c < 128))
        };
        let first = rows.clone().find(|&y| dark(y));
        let last = rows.clone().rev().find(|&y| dark(y));
        (first.zip(last)).map_or(0.0, |(a, b)| (b + 1 - a) as f32 / SCALE)
    };
    let third = (stop.rect.left - colon.right) / 3.0;
    tall(colon.right, colon.right + third) > line / 3.0
        && tall(stop.rect.left - third, stop.rect.left) > line / 3.0
}

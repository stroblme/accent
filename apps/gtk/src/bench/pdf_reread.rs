//! A PDF drawn on in another tab, `ACCENT_BENCH_PDF=reread`: what the tab that did not draw shows
//! while it reads the file again.

use super::loose::opened_apart;
use super::pdf::{opened, settled};
use super::*;

const NAME: &str = "reread-drill.pdf";
/// A second path to the file in the vault, a symlink, which opens in a tab of its own.
const ALIAS: &str = "reread-alias.pdf";
/// Pages of the drill's document, lines of text on each, and points of the plot under them.
const PAGES: usize = 4;
const LINES: usize = 60;
const PLOT: u32 = 30_000;
/// A stroke near a page's top left corner, above the text: inside its first tile at 100 %.
const STROKE: [(f32, f32); 3] = [(60.0, 60.0), (100.0, 80.0), (140.0, 60.0)];

/// Write a few pages of text into the vault, and an alias of them, open both, and open the file
/// again in a window of its own as Open in New Window does, at 100 % there with its Outline pane's
/// strip up and every page rendered once. Then draw a stroke on the first page in the vault window's tab and follow every
/// frame of the other's until it has read the file again and painted all it wants; then a stroke
/// on the last page, which the other holds out of reach, zoom in and back there, and go to that
/// page. Prints for each read how many frames after it showed a tile of the reading view or a page
/// of the strip other than sharp and which tiles and stand-ins came out different from before
/// (the stroke's alone), then which of the last page's tiles differ once it is gone to, and how
/// long each part took, and whether the alias's tab read the file again after the first stroke.
/// Takes both away again.
pub(super) fn bench_pdf_reread(app: &Rc<App>) {
    // The window Open in New Window builds runs the hooks too.
    if app.vault().is_none() {
        return;
    }
    let root = app.root();
    let made = write(&root.join(NAME))
        .map_err(anyhow::Error::from)
        .and_then(|()| {
            std::os::unix::fs::symlink(NAME, root.join(ALIAS)).map_err(anyhow::Error::from)
        });
    if let Err(e) = made {
        println!("bench pdf reread written=false {e}");
        return quit(app);
    }
    let app = app.clone();
    glib::spawn_future_local(async move {
        let Some(a) = opened(&app, NAME).await else {
            println!("bench pdf reread opened=false");
            return quit(&app);
        };
        let Some(alias) = opened(&app, ALIAS).await.filter(|c| !Rc::ptr_eq(c, &a)) else {
            println!("bench pdf reread alias_opened=false");
            return quit(&app);
        };
        let key = app.root().join(NAME).to_string_lossy().into_owned();
        let apart = opened_apart(&app, NAME).await;
        let pdf = |w: &Rc<App>| {
            w.doc_for(&key)?
                .pdf()
                .cloned()
                .filter(|p| p.page_count() > 0)
        };
        let Some((apart, b)) = until("pdf reread", "apart", 10_000, || {
            let apart = apart.clone()?;
            Some((apart.clone(), pdf(&apart)?))
        })
        .await
        else {
            return quit(&app);
        };
        apart.show_pane("outline");
        b.set_zoom(pdfview::PdfZoom::Scale(1.0));
        // Every page rendered once, and the top of the first on screen again, so the last page's
        // tiles are held out of reach.
        b.scroll_to(pdfview::Anchor {
            page: PAGES - 1,
            ..Default::default()
        });
        if settled(&b, "reread end").await {
            return quit(&app);
        }
        b.scroll_to(pdfview::Anchor::default());
        if settled(&b, "reread open").await {
            return quit(&app);
        }
        let Some(clock) = b.views()[0].frame_clock() else {
            println!("bench pdf reread clock=false");
            return quit(&app);
        };
        let alias_opens = alias.waiting().1;
        let first = reread(&a, &b, &clock, 0, "first").await;
        let read = until("pdf reread", "alias", 5000, || {
            alias.waiting().1 > alias_opens
        });
        println!("bench pdf reread alias read={}", read.await.is_some());
        reread(&a, &b, &clock, PAGES - 1, "last").await;
        b.set_zoom(pdfview::PdfZoom::Scale(2.0));
        glib::timeout_future(Duration::from_millis(300)).await;
        b.set_zoom(pdfview::PdfZoom::Scale(1.0));
        b.scroll_to(pdfview::Anchor {
            page: PAGES - 1,
            ..Default::default()
        });
        settled(&b, "reread gone to").await;
        let (tiles, _) = b.digests();
        let mut went: Vec<String> = (tiles.iter())
            .filter(|(key, _)| key.page as usize == PAGES - 1)
            .filter(|(key, digest)| first.0.get(key).is_some_and(|was| was != *digest))
            .map(|(key, _)| format!("{}:{},{}", key.page, key.tx, key.ty))
            .collect();
        went.sort();
        println!("bench pdf reread gone_to changed tiles={went:?}");
        quit(&app);
    });
}

/// Draw [`STROKE`] on `page` in tab `a` and follow `b`'s frames until it has read the file again
/// and painted all it wants, printing what it showed, under `what`. Gives back the digests `b`
/// held before.
async fn reread(
    a: &Rc<pdftab::PdfTab>,
    b: &Rc<pdftab::PdfTab>,
    clock: &gtk::gdk::FrameClock,
    page: usize,
    what: &str,
) -> pdfview::cache::Digests {
    let before = b.digests();
    let opens = b.waiting().1;
    // Every frame painted from here: when, whether the tab had read the file again by then, and
    // how much of each view it showed other than sharp.
    let frames = Rc::new(RefCell::new(Vec::new()));
    let painted = clock.connect_after_paint(glib::clone!(
        #[strong]
        b,
        #[strong]
        frames,
        move |_| {
            let (view, strip) = b.unsharp();
            let read = b.waiting().1 > opens;
            frames
                .borrow_mut()
                .push((Instant::now(), read, view, strip));
        }
    ));
    let t0 = Instant::now();
    a.draw(page, STROKE.to_vec());
    let read = until("pdf reread", what, 10_000, || b.waiting().1 > opens).await;
    settled(b, &format!("reread {what}")).await;
    clock.disconnect(painted);
    let frames = frames.take();
    let after: Vec<_> = frames.iter().filter(|(_, read, _, _)| *read).collect();
    let view = after.iter().filter(|f| f.2 > 0).count();
    let strip = after.iter().filter(|f| f.3 > 0).count();
    let worst = after
        .iter()
        .fold((0, 0), |(v, s), f| (v.max(f.2), s.max(f.3)));
    // From the stroke to the first frame after the read, and from there to the last frame that
    // was not sharp throughout.
    let t1 = after.first().map_or(t0, |f| f.0);
    let sharp_ms = (after.iter().rev())
        .find(|f| f.2 + f.3 > 0)
        .map_or(0, |f| f.0.duration_since(t1).as_millis());
    println!(
        "bench pdf reread {what} read={} view_unsharp_frames={view} strip_unsharp_frames={strip}",
        read.is_some()
    );
    let (tiles, pages) = b.digests();
    let mut changed: Vec<String> = (tiles.iter())
        .filter(|(key, digest)| before.0.get(key).is_some_and(|was| was != *digest))
        .map(|(key, _)| format!("{}:{},{}", key.page, key.tx, key.ty))
        .collect();
    changed.sort();
    let mut stand_ins: Vec<u32> = (pages.iter())
        .filter(|(page, digest)| before.1.get(page).is_some_and(|was| was != *digest))
        .map(|(page, _)| *page)
        .collect();
    stand_ins.sort();
    println!("bench pdf reread {what} changed tiles={changed:?} stand_ins={stand_ins:?}");
    println!(
        "bench pdf reread {what} timing reread_ms={} sharp_ms={sharp_ms} frames={} worst_view={} \
         worst_strip={} tiles={} stand_ins={}",
        t1.duration_since(t0).as_millis(),
        after.len(),
        worst.0,
        worst.1,
        tiles.len(),
        pages.len()
    );
    before
}

/// [`PAGES`] pages of numbered lines in cairo's own sans over a plot, which takes a page a
/// moment to render, as a paper's figures do.
fn write(path: &Path) -> Result<(), cairo::Error> {
    let surface = cairo::PdfSurface::new(595.0, 842.0, path)?;
    let cr = cairo::Context::new(&surface)?;
    cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Normal);
    cr.set_font_size(10.0);
    let mut seed: u32 = 1;
    for page in 1..=PAGES {
        // A random walk down the page under the text, light enough to read the lines over.
        cr.set_source_rgb(0.7, 0.7, 0.7);
        cr.set_line_width(0.5);
        cr.move_to(40.0, 120.0);
        for i in 0..PLOT {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let x = 40.0 + f64::from(seed >> 16) % 515.0;
            cr.line_to(x, 120.0 + 700.0 * f64::from(i) / f64::from(PLOT));
        }
        cr.stroke()?;
        cr.set_source_rgb(0.0, 0.0, 0.0);
        for line in 0..LINES {
            cr.move_to(60.0, 120.0 + 12.0 * line as f64);
            cr.show_text(&format!(
                "Page {page}, line {}: the tab that did not draw reads the file again.",
                line + 1
            ))?;
        }
        cr.show_page()?;
    }
    drop(cr);
    surface.finish();
    Ok(())
}

fn quit(app: &Rc<App>) {
    for rel in [ALIAS, NAME] {
        let _ = std::fs::remove_file(app.root().join(rel));
    }
    bench_quit(app);
}

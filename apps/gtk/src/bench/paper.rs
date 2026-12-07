//! The paper drills (`ACCENT_BENCH_PAPER`): a note's sheet beside its preview, and its PDF read
//! back against what made it (`export::paper`).

use super::*;
use accent_core::pdf::{LinkTarget, PdfDoc, Rect};

/// `sheet:<rel>`: see [`sheet`]; `check:<rel,…>[:<dir>]`: see [`check`]; `fixtures:[<dir>]`:
/// [`FIXTURES`] written and checked, each PDF kept in `<dir>` where one is given.
pub(super) fn bench_paper(app: &Rc<App>, arg: &str) {
    let (app, arg) = (app.clone(), arg.to_string());
    glib::spawn_future_local(async move {
        match arg.split_once(':') {
            Some(("sheet", rel)) => {
                if let Err(e) = fixtures(&app) {
                    println!("bench paper fixtures wrote=false {e}");
                }
                sheet(&app, rel).await;
            }
            Some(("check", rels)) => {
                let (rels, dir) = rels.split_once(':').unwrap_or((rels, ""));
                for rel in rels.split(',') {
                    check(&app, rel, dir).await;
                }
            }
            Some(("fixtures", dir)) => {
                if let Err(e) = fixtures(&app) {
                    println!("bench paper fixtures wrote=false {e}");
                }
                for rel in FIXTURES {
                    check(&app, rel, dir).await;
                }
                colours(&pdf_path(FIXTURES[0], dir));
                exported(&app, FIXTURES[0]).await;
            }
            _ => println!("bench paper unknown {arg:?}"),
        }
        bench_quit(&app);
    });
}

/// The code looks of `buffer`'s tags, by name.
fn code_looks(buffer: &gtk::TextBuffer) -> Vec<String> {
    let mut looks = Vec::new();
    buffer.tag_table().foreach(|tag| {
        if let Some(name) = tag.name().filter(|n| n.starts_with("code:")) {
            let fg = tag.foreground_rgba().map(|c| c.to_string());
            looks.push(format!("{name}={fg:?}"));
        }
    });
    looks.sort();
    looks
}

/// A sheet of `rel` made and written, in the window's Preview Font.
async fn sheet_of(app: &Rc<App>, rel: &str) -> crate::preview::Preview {
    let text = std::fs::read_to_string(app.root().join(rel)).unwrap_or_default();
    let font = app.config.borrow().preview_font.clone();
    let sheet = crate::preview::Preview::sheet(&app.preview_wiring(), font.as_deref(), 642);
    sheet.render(rel, &text);
    if let Err(e) = sheet.whole().await {
        println!("bench paper sheet failed {e}");
    }
    sheet
}

/// `sheet:<rel>`: the note's sheet beside its preview on screen, block by block: the same text,
/// objects and tags on each block's first character but where paper differs by design, a saved
/// search being its query; then its code in paper's colours whether the theme is light or dark,
/// the screen's left as they were.
async fn sheet(app: &Rc<App>, rel: &str) {
    app.open_path(rel);
    super::preview::beside(app).await;
    let Some(rendered) = super::native::settled(app).await else {
        return println!("bench paper sheet none");
    };
    let pending =
        || (rendered.preview().as_ref()).is_some_and(|p| p.figures().0.iter().any(|f| f.pending));
    until("paper", "pictures", 10_000, || !pending()).await;
    // Code coloured later than the text, by the editor's idle job.
    glib::timeout_future(Duration::from_millis(500)).await;
    let (shown, screen) = match rendered.preview().as_ref() {
        Some(p) => (p.blocks(), p.buffer()),
        None => return println!("bench paper sheet none"),
    };
    let light = sheet_of(app, rel).await;
    let paper = light.blocks();
    let (mut same, mut by_design, mut differ) = (0, 0, Vec::new());
    for (i, (a, b)) in shown.iter().zip(&paper).enumerate() {
        if a.1.starts_with("Saved search · ") {
            by_design += 1;
        } else if a.1 == b.1 && a.2 == b.2 {
            same += 1;
        } else {
            differ.push(i);
            println!("bench paper sheet differ {i} screen={:?} {:?}", a.1, a.2);
            println!("bench paper sheet differ {i} paper={:?} {:?}", b.1, b.2);
        }
    }
    println!(
        "bench paper sheet blocks={}/{} same={same} by_design={by_design} differ={differ:?}",
        shown.len(),
        paper.len()
    );
    let paper_light = code_looks(&light.buffer());
    crate::theme::apply(accent_core::config::Theme::Dark);
    app.restyle_all();
    glib::timeout_future(Duration::from_millis(500)).await;
    let screen_dark = code_looks(&screen);
    let dark = sheet_of(app, rel).await;
    let paper_dark = code_looks(&dark.buffer());
    println!(
        "bench paper sheet looks={} paper_same={} screen_kept={} screen_differs={}",
        paper_light.len(),
        paper_light == paper_dark,
        screen_dark == code_looks(&screen),
        screen_dark != paper_dark
    );
}

/// The notes [`fixtures`] writes, each a case the paginator and the typesetter have a rule for.
const FIXTURES: [&str; 2] = ["paper-drill.md", "paper-drill.org"];

/// Writes [`FIXTURES`] and the pictures they show into the vault.
fn fixtures(app: &Rc<App>) -> std::io::Result<()> {
    let root = app.root();
    // A picture taller than a page, and a small one.
    let tall = gdk::MemoryTexture::new(
        40,
        2000,
        gdk::MemoryFormat::R8g8b8,
        &glib::Bytes::from_owned(vec![90u8; 40 * 2000 * 3]),
        40 * 3,
    );
    std::fs::write(root.join("paper-tall.png"), tall.save_to_png_bytes())?;
    std::fs::write(root.join("paper-drill.drawio"), super::diagram::SAMPLE)?;
    let wide: String = (1..=12)
        .map(|c| format!("| Column {c} "))
        .collect::<String>()
        + "|\n";
    let rule: String = (1..=12).map(|_| "|---").collect::<String>() + "|\n";
    let cells: String = (1..=12)
        .map(|c| format!("| cell {c} of a wide row "))
        .collect::<String>()
        + "|\n";
    let long_rows: String = (1..=90)
        .map(|r| format!("| row {r} | {} |\n", r * r))
        .collect();
    let code: String = (1..=140)
        .map(|i| format!("value_{i} = compute({i}) # line {i}\n"))
        .collect();
    let prose = "Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor \
                 incididunt ut labore et dolore magna aliqua. ";
    let note = format!(
        "---\ntitle: Paper drill\n---\n\n# Paper drill\n\n\
         An [external link](https://example.org/a?b=c'd) and one to [the code](#code), a \
         footnote[^one], a [[Other note]] and #papertag.\n\n\
         | Linked | Tagged |\n|---|---|\n| [[Cell note]] | #celltag |\n\n\
         ## Wide table\n\n{wide}{rule}{cells}{cells}\n\
         ## Long table\n\n| Row | Square |\n|---|---|\n{long_rows}\n\
         ## Code\n\n```python\n{code}```\n\n\
         ## Formula\n\n$$\n\\sum_{{k=0}}^{{n}} k = \\frac{{n(n+1)}}{{2}}\n$$\n\n\
         ## Pictures\n\n![[paper-tall.png]]\n\n![[paper-drill.drawio]]\n\n\
         > [!note] A callout\n> {prose}\n> {prose}\n\n\
         > [!tip] A wide table in a callout\n> {wide}> {rule}> {cells}\n\
         A block named twice, the first wins. ^dup\n\nAgain. ^dup\n\n\
         Back to [the block](#^dup) and the footnote[^one] again.\n\n\
         - [ ] open\n- [x] done\n\n\
         ```search\n#papertag\n```\n\n\
         <<<<<<< ours\nOur side\n=======\nTheir side\n>>>>>>> theirs\n\n\
         ### Prose\n\n{p}\n\n{p}\n\n\
         [^one]: The footnote.\n",
        p = prose.repeat(20)
    );
    std::fs::write(root.join("paper-drill.md"), note)?;
    let org = format!(
        "#+title: Org drill\n\n* TODO A task heading\nSome text with a \
         [[https://example.org/org][link]].\n** DONE Done one\n| a | b |\n|---+---|\n| 1 | 2 |\n\n\
         * Prose\n{}\n",
        prose.repeat(30)
    );
    std::fs::write(root.join("paper-drill.org"), org)
}

/// The peak resident size, in MB.
fn peak_mb() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let kb = status
        .lines()
        .find_map(|l| l.strip_prefix("VmHWM:"))
        .and_then(|v| v.trim().trim_end_matches("kB").trim().parse::<u64>().ok());
    kb.unwrap_or(0) / 1024
}

fn landing_sorted(mut pages: Vec<usize>) -> Vec<usize> {
    pages.sort_unstable();
    pages
}

/// Whether `want`'s characters stand in `have` in order, and how many of `have`'s are left over:
/// a PDF holds every character typeset, in its order, and objects' too (a formula's glyphs).
fn conserved(want: &str, have: &str) -> (bool, usize) {
    let want: Vec<char> = want.chars().filter(|c| !c.is_whitespace()).collect();
    let have: Vec<char> = have.chars().filter(|c| !c.is_whitespace()).collect();
    let mut i = 0;
    for c in &have {
        if want.get(i) == Some(c) {
            i += 1;
        }
    }
    (i == want.len(), have.len() - i)
}

/// Where [`check`] writes `rel`'s PDF: into `dir`, or else `$TMPDIR`.
fn pdf_path(rel: &str, dir: &str) -> PathBuf {
    let dir = match dir {
        "" => std::env::temp_dir(),
        dir => PathBuf::from(dir),
    };
    dir.join(format!("{}.pdf", rel.replace('/', "_")))
}

/// What [`colours`] looks for in the drill's PDF: a link out of the vault, a link into it and a
/// tag in the prose and in a table's cell, and prose.
const COLOURED: [&str; 6] = [
    "external link",
    "Other note",
    "#papertag",
    "Cell note",
    "#celltag",
    "footnote",
];

/// Each of [`COLOURED`]'s first match in the PDF at `path`: `accent` where its strongest ink is
/// nearer the accent than the paper's ink, else `ink`, `+link` where a PDF link lies over it,
/// `missing` where it is not found. Paper keeps the preview's accent on a link into the vault
/// and on a tag, which go nowhere on paper.
fn colours(path: &Path) {
    const SCALE: f32 = 3.0;
    let doc = PdfDoc::open(path).ok();
    let rgb = |c: gdk::RGBA| [c.red(), c.green(), c.blue()].map(|v| v * 255.0);
    let accent = rgb(adw::StyleManager::default().accent_color_rgba());
    let (paper, ink) = crate::theme::paper();
    let (paper, ink) = (
        rgb(gdk::RGBA::parse(paper).unwrap_or(gdk::RGBA::WHITE)),
        rgb(ink),
    );
    let far = |a: [f32; 3], b: [f32; 3]| (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>();
    let overlap = |a: &Rect, b: &Rect| {
        a.left < b.right && b.left < a.right && a.top < b.bottom && b.top < a.bottom
    };
    let colour = |word: &str| -> Option<String> {
        let doc = doc.as_ref()?;
        let options = accent_core::search::Options {
            case: true,
            word: false,
            regex: false,
        };
        let (page, r) = (0..doc.page_count()).find_map(|page| {
            let hit = doc.search(page, word, options).ok()?.into_iter().next()?;
            Some((page, *hit.first()?))
        })?;
        let image = doc
            .render_page(page, SCALE, accent_core::pdf::Theme::Plain)
            .ok()?;
        let px = |v: f32, most: u32| ((v * SCALE) as u32).min(most);
        let (x0, x1) = (px(r.left, image.width), px(r.right, image.width));
        let (y0, y1) = (px(r.top, image.height), px(r.bottom, image.height));
        // The pixel farthest from the paper, which a glyph's stem covers whole.
        let strongest = (y0..y1)
            .flat_map(|y| (x0..x1).map(move |x| ((y * image.width + x) * 4) as usize))
            .map(|i| [0, 1, 2].map(|c| f32::from(image.data[i + c])))
            .max_by(|a, b| far(*a, paper).total_cmp(&far(*b, paper)))?;
        let linked = (doc.links(page).unwrap_or_default().iter()).any(|l| overlap(&l.rect, &r));
        let look = match far(strongest, accent) < far(strongest, ink) {
            true => "accent",
            false => "ink",
        };
        Some(format!("{look}{}", if linked { "+link" } else { "" }))
    };
    let seen: Vec<String> = (COLOURED.iter())
        .map(|&w| format!("{w:?}={}", colour(w).as_deref().unwrap_or("missing")))
        .collect();
    println!("bench paper colours {}", seen.join(" "));
}

/// `check:<rel,…>`: each note's PDF as Export as PDF… writes it, into `dir` or else `$TMPDIR`,
/// read back with pdfium and held to what made it (`export::paper::record`).
async fn check(app: &Rc<App>, rel: &str, dir: &str) {
    let Ok(text) = std::fs::read_to_string(app.root().join(rel)) else {
        return println!("bench paper check rel={rel:?} unread");
    };
    let font = app.config.borrow().preview_font.clone();
    let setup = crate::export::page_setup(&app.config.borrow());
    let note = crate::export::paper::Note { rel, text: &text };
    let beat = super::native::Beat::start();
    let t = Instant::now();
    let made = crate::export::paper::record::recorded(
        note,
        &app.preview_wiring(),
        font.as_deref(),
        &setup,
    )
    .await;
    let total = ms_since(t);
    let (worst, busy) = beat.stop();
    let (bytes, record) = match made {
        Ok(made) => made,
        Err(e) => return println!("bench paper check rel={rel:?} failed {e}"),
    };
    let path = pdf_path(rel, dir);
    let doc = std::fs::write(&path, &bytes)
        .ok()
        .and_then(|_| PdfDoc::open(&path).ok());
    let Some(doc) = doc else {
        return println!("bench paper check rel={rel:?} unreadable");
    };
    let (x, y, w, h) = record.content;
    let (mut outside, mut glyphs, mut text) = (0, 0, String::new());
    let (mut links, mut landing) = ((0, 0), Vec::new());
    let mut stray = 0;
    for page in 0..doc.page_count() {
        let (pw, ph) = doc.page_size(page).unwrap_or_default();
        for g in doc.page_text(page).unwrap_or_default() {
            if g.ch.is_whitespace() {
                continue;
            }
            glyphs += 1;
            // Its middle, as pdfium's box is the font's, taller than a line, and across its ink
            // too, which a `j` hooks a little left of where it stands.
            let r = g.rect;
            let inside =
                |v: f32, lo: f64, hi: f64, by: f64| (lo - by..=hi + by).contains(&f64::from(v));
            let (middle, centre) = ((r.top + r.bottom) / 2.0, (r.left + r.right) / 2.0);
            let ink = inside(r.left, x, x + w, 2.0) && inside(r.right, x, x + w, 2.0);
            if !(inside(centre, x, x + w, 0.5) && inside(middle, y, y + h, 0.5) && ink) {
                outside += 1;
                if outside <= 3 {
                    println!("bench paper outside page={page} {:?} {r:?}", g.ch);
                }
            }
        }
        text.push_str(&doc.page_plain_text(page).unwrap_or_default());
        text.push('\n');
        for link in doc.links(page).unwrap_or_default() {
            // Over its text, inside the text's box as the text is.
            let r = link.rect;
            let inside = |v: f32, lo: f64, hi: f64| (lo - 1.0..=hi + 1.0).contains(&f64::from(v));
            let on_page = r.right <= pw && r.bottom <= ph;
            if !(on_page && inside(r.left, x, x + w) && inside(r.right, x, x + w))
                || !(inside(r.top, y, y + h) && inside(r.bottom, y, y + h))
            {
                stray += 1;
            }
            match link.target {
                LinkTarget::Uri(_) => links.0 += 1,
                LinkTarget::Page { page, top: Some(_) } => {
                    links.1 += 1;
                    landing.push(page);
                }
                _ => stray += 1,
            }
        }
    }
    let (kept, extra) = conserved(&record.text, &text);
    let outline: Vec<(usize, String, usize)> = (doc.outline().unwrap_or_default().into_iter())
        .map(|o| (o.depth, o.title, o.page.unwrap_or(usize::MAX)))
        .collect();
    let outlined = outline == record.headings;
    println!(
        "bench paper check rel={rel:?} pages={} contained={} conserved={kept} links={} \
         outline={outlined} breaks={:?} tags={:?} title={}",
        doc.page_count() == record.pages,
        outside == 0,
        links == record.links && stray == 0 && landing_sorted(landing) == record.landing,
        record.broken,
        record.unread,
        doc.info().title.as_deref() == Some(record.title.as_str()),
    );
    println!(
        "bench paper counts rel={rel:?} pages={} glyphs={glyphs} outside={outside} extra={extra} \
         links={links:?} wanted={:?} stray={stray} outline={} bytes={} worst_ms={worst:.0} \
         busy_ms={busy:.0} total_ms={total:.0} sheet_ms={:.0} typeset_ms={:.0} draw_ms={:.0} \
         peak_mb={}",
        record.pages,
        record.links,
        outline.len(),
        bytes.len(),
        record.took.0,
        record.took.1,
        record.took.2,
        peak_mb()
    );
    if !outlined {
        for (a, b) in outline
            .iter()
            .zip(&record.headings)
            .filter(|(a, b)| a != b)
            .take(3)
        {
            println!("bench paper outline pdf={a:?} typeset={b:?}");
        }
    }
}

/// Export as PDF… over `rel`'s tab once the chooser has answered, into `$TMPDIR`: the status bar's
/// lines while it works, counting its pages, and its toast.
async fn exported(app: &Rc<App>, rel: &str) {
    app.open_path(rel);
    let paper = until("paper", "tab", 10_000, || {
        app.doc_for(rel).as_ref().and_then(crate::export::Paper::of)
    })
    .await;
    let Some(paper) = paper else {
        return println!("bench paper export no_tab");
    };
    let dest = std::env::temp_dir().join("paper-drill.pdf");
    let _ = std::fs::remove_file(&dest);
    let seen: Rc<RefCell<Vec<String>>> = Rc::default();
    let tick = app.window.add_tick_callback({
        let (app, seen) = (app.clone(), seen.clone());
        move |_, _| {
            // The count moves page by page, so a line that counts is said once.
            let line = app.statusbar.progress_text();
            let line = match line.split_once("… ") {
                Some((busy, count)) if count.ends_with(" pages") => format!("{busy}… n/m pages"),
                _ => line,
            };
            let mut seen = seen.borrow_mut();
            if seen.last() != Some(&line) {
                seen.push(line);
            }
            glib::ControlFlow::Continue
        }
    });
    app.pdf_to(paper, dest.clone());
    let said = super::export::toast(app, "Exported ").await;
    // The line goes as the toast comes, in one turn of the main loop, and the poll runs ahead of
    // GTK's redraw, so it can find the toast before any frame has drawn the bar without the line.
    until("paper", "line gone", 5_000, || {
        seen.borrow().last().is_some_and(String::is_empty)
    })
    .await;
    tick.remove();
    let pages = PdfDoc::open(&dest).map_or(0, |d| d.page_count());
    println!(
        "bench paper export pages={} seen={:?} said={said:?}",
        pages > 1,
        seen.borrow()
    );
}

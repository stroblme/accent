//! The PDF's text clicks and find drill, `ACCENT_BENCH_PDF=words`: on two lines of Helvetica,
//! through XTEST, a double click selects the word under it, a drag on from one grows by words, a
//! triple click selects the line and a fourth press starts over, as in GTK's text view. Then a
//! real Ctrl+F takes a word double-clicked as the find bar's query, leaves the query alone over a
//! selection of two lines and over one typed in the bar, takes a line triple-clicked over a bar
//! already open, and Escape gives the page the keyboard back; Ctrl+Shift+F takes a line to Search.
//! The find's readout, Match Whole Word and marks, and F3 with the bar put away (`rules`).
//! The find's matches as the window draws them at 300 %, light and dark, against the editor's
//! `search-match` colour, pictured under `ACCENT_BENCH_SHOTS=<dir>` beside a note's matches. Last
//! Ctrl+F over a note presented takes the preview's selection, a table cell's, which Ctrl+Shift+F
//! takes too, a diagram label's being edited and a notebook output's. Then a double and a triple
//! click on a link select nothing where it led (`link_clicks`). Writes and removes
//! `words-drill.pdf`, `words-drill.md`, `words-drill.drawio`, `words-drill.ipynb` and
//! `words-link.pdf`.

use super::pdf::opened;
use super::*;
use accent_core::pdf::{PdfDoc, Rect};

const NAME: &str = "words-drill.pdf";
const NOTE: &str = "words-drill.md";
const DIAGRAM: &str = "words-drill.drawio";
const NOTEBOOK: &str = "words-drill.ipynb";
const LINK: &str = "words-link.pdf";
const FIRST: &str = "alpha beta_gamma delta, e.g. done";
const SECOND: &str = "second line here";
/// What a word is in a note and on the page, the double click aimed at the glyph that follows.
const WORDS: [(&str, usize); 5] = [
    ("isn", 2),
    ("3.14", 2),
    ("a,b", 0),
    ("e.g", 2),
    ("beta_", 5),
];

/// One A4 page of three lines of Helvetica 14, 20 points apart, the third spelling `isn't` with
/// the quote Helvetica sets for `'`, which pdfium reads as U+2019, and ending in `[x]`, a whole
/// word to the editor and not to pdfium.
fn objects() -> Vec<String> {
    let content = format!(
        "BT /F1 14 Tf 60 700 Td ({FIRST}) Tj 0 -20 Td ({SECOND}) Tj 0 -20 Td (isn't 3.14 a,b [x]) Tj ET"
    );
    vec![
        "<</Type/Catalog/Pages 2 0 R>>".to_string(),
        "<</Type/Pages/Kids[3 0 R]/Count 1>>".to_string(),
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 595 842]\
         /Resources<</Font<</F1 4 0 R>>>>/Contents 5 0 R>>"
            .to_string(),
        "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>".to_string(),
        format!("<</Length {}>>stream\n{content}\nendstream", content.len()),
    ]
}

/// Two A4 pages of Helvetica 14: on the first a line that links to the top of the second, on
/// the second ten lines of words down from where the link stands, so a press there after the
/// jump is on a word.
fn link_objects() -> Vec<String> {
    let first = "BT /F1 14 Tf 60 700 Td (GOTO GOTO GOTO GOTO GOTO) Tj ET".to_string();
    let lines = (0..10).map(|n| format!("0 -16 Td (alpha bravo charlie delta {n}) Tj "));
    let second = format!("BT /F1 14 Tf 60 780 Td {} ET", lines.collect::<String>());
    let page = |content: usize, annots: &str| {
        format!(
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 595 842]\
             /Resources<</Font<</F1 5 0 R>>>>/Contents {content} 0 R{annots}>>"
        )
    };
    vec![
        "<</Type/Catalog/Pages 2 0 R>>".to_string(),
        "<</Type/Pages/Kids[3 0 R 4 0 R]/Count 2>>".to_string(),
        page(6, "/Annots[8 0 R]"),
        page(7, ""),
        "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>".to_string(),
        format!("<</Length {}>>stream\n{first}\nendstream", first.len()),
        format!("<</Length {}>>stream\n{second}\nendstream", second.len()),
        "<</Type/Annot/Subtype/Link/Rect[50 690 400 720]/Border[0 0 0]/Dest[4 0 R/XYZ 0 842 0]>>"
            .to_string(),
    ]
}

pub(super) fn run(app: &Rc<App>) {
    let paths = [NAME, NOTE, DIAGRAM, NOTEBOOK, LINK].map(|name| app.root().join(name));
    let note = "alpha beta alpha gamma alpha\n\nisn\u{2019}t 3.14 a,b e.g. beta_gamma\n\n| head |\n| --- |\n| omega psi |\n";
    let diagram = r#"<mxfile host="accent"><diagram name="Page-1" id="p"><mxGraphModel><root><mxCell id="0"/><mxCell id="1" parent="0"/><mxCell id="z" value="zeta eta" style="rounded=0;" parent="1" vertex="1"><mxGeometry x="40" y="40" width="160" height="60" as="geometry"/></mxCell></root></mxGraphModel></diagram></mxfile>"#;
    let notebook = r#"{"cells":[{"cell_type":"code","execution_count":1,"metadata":{},"outputs":[{"name":"stdout","output_type":"stream","text":["kappa lambda\n"]}],"source":["print('kappa lambda')"]}],"metadata":{},"nbformat":4,"nbformat_minor":5}"#;
    let written = std::fs::write(&paths[0], accent_pdf::fixtures::document_of(&objects()))
        .and_then(|()| std::fs::write(&paths[1], note))
        .and_then(|()| std::fs::write(&paths[2], diagram))
        .and_then(|()| std::fs::write(&paths[3], notebook))
        .and_then(|()| {
            let link = accent_pdf::fixtures::document_of(&link_objects());
            std::fs::write(&paths[4], link)
        });
    if let Err(e) = written {
        println!("bench words wrote=false {e}");
        return bench_quit(app);
    }
    let app = app.clone();
    glib::spawn_future_local(async move {
        let pdf_words = drill(&app).await;
        surfaces(&app, &pdf_words).await;
        link_clicks(&app).await;
        for path in paths {
            let _ = std::fs::remove_file(path);
        }
        bench_quit(&app);
    });
}

/// The PDF's part, and what its double clicks on [`WORDS`] selected.
async fn drill(app: &Rc<App>) -> Vec<String> {
    let Some(pdf) = opened(app, NAME).await else {
        println!("bench words no_tab");
        return Vec::new();
    };
    let view = pdf.views()[0].clone();
    let Some(reader) = view.downcast_ref::<pdfview::PdfView>().cloned() else {
        return Vec::new();
    };
    pdf.set_zoom(pdfview::PdfZoom::Scale(1.0));
    glib::timeout_future(Duration::from_secs(1)).await;
    let glyphs = PdfDoc::open(app.root().join(NAME)).and_then(|d| d.page_text(0));
    let Ok(glyphs) = glyphs else {
        println!("bench words no_text");
        return Vec::new();
    };
    let text: String = glyphs.iter().map(|g| g.ch).collect();
    let (sx, sy) = app.window.surface_transform();
    // The middle of the `nth` glyph of `word`'s first appearance, on the screen, where XTEST aims.
    let at = |word: &str, nth: usize| -> String {
        let i = text.find(word).map(|b| text[..b].chars().count() + nth);
        let r = i.and_then(|i| glyphs.get(i)).map(|g| g.rect);
        let middle = r.map(|r| ((r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0));
        let on_screen = middle.and_then(|(x, y)| {
            let r = reader.widget_rect(0, &Rect::from_corners((x, y), (x, y)))?;
            let p = graphene::Point::new(r.x() as f32, r.y() as f32);
            let p = view.compute_point(&app.window, &p)?;
            Some((f64::from(p.x()) + sx, f64::from(p.y()) + sy))
        });
        let (x, y) = on_screen.unwrap_or_default();
        format!("move {x:.0} {y:.0}")
    };
    let focus = view.upcast_ref::<gtk::Widget>();
    let selected = || pdf.selection_in(focus).unwrap_or_default();
    let settled = || glib::timeout_future(Duration::from_millis(300));
    super::git::xtest(&format!("{}; focus", at("alpha", 0))).await;

    super::git::xtest(&format!("{}; down; up; down; up", at("beta_gamma", 6))).await;
    let _ = until("words", "double", 5000, || !selected().is_empty()).await;
    println!("bench words double selected={:?}", selected());

    // Held after the second press and dragged on: from the word pressed to the one let go over.
    let drag = format!(
        "{}; down; up; down; sleep 0.1; {}; sleep 0.1; {}; sleep 0.1; up",
        at("alpha", 2),
        at("beta_gamma", 2),
        at("delta", 2)
    );
    super::git::xtest(&drag).await;
    println!("bench words double_drag selected={:?}", selected());

    super::git::xtest(&format!("{}; down; up; down; up; down; up", at("line", 1))).await;
    println!("bench words triple selected={:?}", selected());
    super::git::xtest(&format!(
        "{}; down; up; down; up; down; up; down; up",
        at("line", 1)
    ))
    .await;
    println!("bench words fourth selected={:?}", selected());
    let mut words = Vec::new();
    for (word, nth) in WORDS {
        // A second apart, so no press is counted as the third of a click before it.
        super::git::xtest(&format!("sleep 1; {}; down; up; down; up", at(word, nth))).await;
        words.push(selected());
    }

    // Ctrl+F over a word double-clicked; over two lines, which keep the query; and over a line
    // triple-clicked while the bar is up.
    let bar = app.pane().find.clone();
    let readout = || bar.readout().0;
    super::git::xtest(&format!("{}; down; up; down; up", at("delta", 1))).await;
    super::git::xtest("key ctrl+f").await;
    let _ = until("words", "readout", 5000, || readout().contains("of")).await;
    println!(
        "bench words find seeded query={:?} readout={:?}",
        bar.query_text(),
        readout()
    );
    let lines = format!(
        "{}; down; {}; {}; up",
        at("alpha", 0),
        at("delta", 0),
        at("line", 0)
    );
    super::git::xtest(&lines).await;
    super::git::xtest("key ctrl+f").await;
    println!(
        "bench words find lines selected_lines={} query={:?}",
        selected().lines().count(),
        bar.query_text()
    );
    super::git::xtest(&format!("{}; down; up; down; up; down; up", at("alpha", 1))).await;
    super::git::xtest("key ctrl+f").await;
    settled().await;
    println!("bench words find open query={:?}", bar.query_text());
    // Again from the bar's own box over a query typed there: the page's selection, which the find
    // never moves, does not put back what was typed over.
    bar.query_box().set_text("beta");
    settled().await;
    super::git::xtest("key ctrl+f").await;
    println!("bench words find typed query={:?}", bar.query_text());
    super::git::xtest("key Escape").await;
    let on_page = gtk::prelude::GtkWindowExt::focus(&app.window).is_some_and(|f| &f == focus);
    println!(
        "bench words escape open={} on_page={on_page}",
        bar.is_open()
    );
    if let Some([search, _]) = app.sidebar.get().and_then(|s| s.search_boxes()) {
        super::git::xtest(&format!("{}; down; up", at("alpha", 1))).await;
        super::git::xtest(&format!("{}; down; up; down; up; down; up", at("line", 1))).await;
        super::git::xtest("key ctrl+shift+f").await;
        println!("bench words search seeded {:?}", search.text());
    }
    rules(app, &pdf).await;
    colours(app, &pdf, &reader).await;
    words
}

/// The find bar over the page: its readout while the page is still to be searched, Match Whole
/// Word by the editor's `\b`, a match marked a line of the font high, as its glyph's box, and F3
/// and Shift+F3 stepping on with the bar put away.
async fn rules(app: &Rc<App>, pdf: &Rc<pdftab::PdfTab>) {
    use accent_core::search::Options;
    let bar = app.pane().find.clone();
    let readout = || bar.readout().0;
    let _ = WidgetExt::activate_action(&app.window, "win.find", None);
    // Asked here, so the readout is read before the render thread can answer.
    pdf.find("zzq", Options::default(), true);
    let first = readout();
    let _ = until("words", "searched", 5000, || readout() == "No results").await;
    println!("bench words searching first={first:?} then={:?}", readout());
    bar.toggles()[1].set_active(true);
    bar.query_box().set_text("x");
    let _ = until("words", "whole", 5000, || readout().contains("of")).await;
    println!("bench words whole x={:?}", readout());
    bar.toggles()[1].set_active(false);
    bar.query_box().set_text("done");
    let _ = until("words", "done", 5000, || readout() == "1 of 1").await;
    let doc = PdfDoc::open(app.root().join(NAME));
    let tight = (doc.as_ref().ok()).and_then(|d| d.search(0, "done", Options::default()).ok());
    let tight = tight.and_then(|hits| Some(hits.first()?.first()?.height()));
    let glyph = (doc.ok()).and_then(|d| d.page_text(0).ok()?.into_iter().find(|g| g.ch == 'd'));
    let mark = pdf.matches_found().first().map(|(_, r)| r.height());
    let line_high = mark
        .zip(glyph)
        .is_some_and(|(m, g)| (m - g.rect.height()).abs() < 0.01)
        && mark.zip(tight).is_some_and(|(m, t)| m > t + 1.0);
    println!("bench words mark line_high={line_high} mark={mark:?} tight={tight:?}");
    // Put away on the second of the page's matches, F3 and Shift+F3 step on from it.
    bar.query_box().set_text("e");
    let _ = until("words", "e", 5000, || readout() == "1 of 8").await;
    super::git::xtest("key Return; key Escape; key F3").await;
    let next = pdf.matches_label();
    super::git::xtest("key shift+F3").await;
    println!(
        "bench words closed open={} next={next:?} previous={:?} kept={}",
        bar.is_open(),
        pdf.matches_label(),
        pdf.matches_found().len()
    );
}

/// The matches of `o` on the page at 200 %, light and dark, as the window draws them while the
/// find bar has the keyboard: the middle of each letter's bowl, which is paper, in one beside the
/// current one and in the current one, against a note's match and current match as its editor
/// paints them, its scheme's `search-match` over its page and its selection over that, the note's
/// matches of `alpha` pictured beside the page's under `ACCENT_BENCH_SHOTS`.
async fn colours(app: &Rc<App>, pdf: &Rc<pdftab::PdfTab>, reader: &pdfview::PdfView) {
    use crate::theme::{over, rgb_of};
    use accent_core::config::Theme;
    let bar = app.pane().find.clone();
    // A click on bare paper lets go of the selection, which would lie over a match.
    if let Some(r) = reader.widget_rect(0, &Rect::from_corners((500.0, 200.0), (500.0, 200.0))) {
        let blank = aim_at(app, reader, (r.x() as f32, r.y() as f32));
        super::git::xtest(&format!("{blank}; down; up")).await;
    }
    // And of the match F3 left painted with the bar put away (`rules`), as a note's goes.
    println!(
        "bench words clicked painted={}",
        reader.current_mark().is_some()
    );
    pdf.set_zoom(pdfview::PdfZoom::Scale(2.0));
    let hex = |p: Option<[u8; 3]>| {
        p.map_or("-".to_string(), |[r, g, b]| {
            format!("#{r:02x}{g:02x}{b:02x}")
        })
    };
    // The page searched for `o` again, pictured as `name`: the middle of a match beside the
    // current one, then of the current one.
    let on_page = async |name: &str| {
        app.open_path(NAME);
        pdf.scroll_to(pdfview::Anchor {
            page: 0,
            u: 0.0,
            v: 0.0,
        });
        let _ = WidgetExt::activate_action(&app.window, "win.find", None);
        bar.query_box().set_text("o");
        let _ = until("words", "matches", 5000, || pdf.matches_found().len() > 1).await;
        glib::timeout_future(Duration::from_millis(800)).await;
        let middle = |at: usize| {
            let (page, r) = *pdf.matches_found().get(at)?;
            let (x, y) = ((r.left + r.right) / 2.0, (r.top + r.bottom) / 2.0);
            let r = reader.widget_rect(page, &Rect::from_corners((x, y), (x, y)))?;
            let p = graphene::Point::new(r.x() as f32, r.y() as f32);
            reader.compute_point(&app.window, &p)
        };
        let label = pdf.matches_label();
        let current = label
            .split(' ')
            .next()
            .and_then(|n| n.parse::<usize>().ok());
        let (current, total) = (current.unwrap_or(1) - 1, pdf.matches_found().len());
        let other = (current + 1) % total.max(1);
        pixels(
            app,
            &format!("pdf-{name}"),
            [middle(other), middle(current)],
        )
    };
    for (name, theme) in [("light", Theme::Light), ("dark", Theme::Dark)] {
        crate::theme::apply(theme);
        app.restyle_all();
        glib::timeout_future(Duration::from_millis(500)).await;
        let page = on_page(name).await;
        app.open_path(NOTE);
        let _ = WidgetExt::activate_action(&app.window, "win.find", None);
        bar.query_box().set_text("alpha");
        glib::timeout_future(Duration::from_millis(800)).await;
        pixels(app, &format!("editor-{name}"), [None, None]);
        let tab = app.open_tabs().into_iter().find(|tab| tab.rel() == NOTE);
        let Some(tab) = tab else {
            return println!("bench words colour {name} no_note");
        };
        let scheme = tab.buffer.style_scheme();
        let paper = (scheme.as_ref()).and_then(|s| s.style("text")?.background());
        let parse = |c: &str| gdk::RGBA::parse(c).ok();
        let found = (tab.match_colours().0.as_deref().and_then(parse))
            .zip(paper.as_deref().and_then(parse))
            .map(|(found, paper)| over(found, paper));
        // As GTK selects in the note while the bar has the keyboard.
        let focused = tab
            .view
            .state_flags()
            .contains(gtk::StateFlags::FOCUS_WITHIN);
        let selected =
            crate::multicaret::selection_colour(scheme.as_ref(), focused, tab.view.color());
        let note = [found.map(rgb_of), found.map(|f| rgb_of(over(selected, f)))];
        let same = |i: usize| {
            (page[i].zip(note[i]))
                .is_some_and(|(a, b)| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 4))
        };
        println!(
            "bench words colour {name} other={} current={} pdf={} note={} pdf_current={} note_current={}",
            same(0),
            same(1),
            hex(page[0]),
            hex(note[0]),
            hex(page[1]),
            hex(note[1])
        );
    }
    // A page left white under the dark theme, Invert putting it on the other half's paper: its
    // current match is dimmed by the page's ink, darker than the match beside it.
    pdf.toggle_invert();
    let [other, current] = on_page("plain").await;
    pdf.toggle_invert();
    let sum = |p: Option<[u8; 3]>| p.map_or(0, |p| p.iter().map(|&c| u32::from(c)).sum::<u32>());
    println!(
        "bench words colour plain dimmed={} pdf={} pdf_current={}",
        sum(current) + 30 < sum(other),
        hex(other),
        hex(current)
    );
}

/// The colour the window draws at each of `points`, and under `ACCENT_BENCH_SHOTS=<dir>` the
/// window as `words-<name>.png` there.
pub(super) fn pixels<const N: usize>(
    app: &Rc<App>,
    name: &str,
    points: [Option<graphene::Point>; N],
) -> [Option<[u8; 3]>; N] {
    let window = &app.window;
    let (w, h) = (window.width(), window.height());
    let snapshot = gtk::Snapshot::new();
    gtk::WidgetPaintable::new(Some(window)).snapshot(&snapshot, f64::from(w), f64::from(h));
    let (Some(node), Some(renderer)) = (snapshot.to_node(), window.renderer()) else {
        return [None; N];
    };
    let shown = graphene::Rect::new(0.0, 0.0, w as f32, h as f32);
    let texture = renderer.render_texture(&node, Some(&shown));
    if let Ok(dir) = std::env::var("ACCENT_BENCH_SHOTS") {
        let _ = texture.save_to_png(std::path::Path::new(&dir).join(format!("words-{name}.png")));
    }
    let mut downloader = gdk::TextureDownloader::new(&texture);
    downloader.set_format(gdk::MemoryFormat::R8g8b8);
    let (bytes, stride) = downloader.download_bytes();
    points.map(|p| {
        let p = p?;
        let at = p.y() as usize * stride + p.x() as usize * 3;
        Some([*bytes.get(at)?, *bytes.get(at + 1)?, *bytes.get(at + 2)?])
    })
}

/// The note's double clicks on [`WORDS`] against the page's, `pdf_words`. Then over a note
/// presented, through XTEST, a double click selects a word of the preview and of a table cell, and
/// Ctrl+F takes the preview's selection, not its editor's hidden one, and the cell's while that has
/// the keyboard, which Ctrl+Shift+F takes to Search too; over a diagram Ctrl+F takes the
/// selection in the label being edited, and over a notebook the one in an output with the
/// keyboard.
async fn surfaces(app: &Rc<App>, pdf_words: &[String]) {
    let bar = app.pane().find.clone();
    let offset = |buffer: &gtk::TextBuffer, word: &str| {
        let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false);
        text.find(word)
            .map_or(0, |b| text[..b].chars().count() as i32)
    };
    // Where XTEST aims at the `nth` character of `word` in `view`.
    let aim = |view: &gtk::TextView, word: &str, nth: i32| {
        let buffer = view.buffer();
        let r = view.iter_location(&buffer.iter_at_offset(offset(&buffer, word) + nth));
        let (x, y) = view.buffer_to_window_coords(gtk::TextWindowType::Widget, r.x(), r.y());
        let middle = ((x + r.width() / 2) as f32, (y + r.height() / 2) as f32);
        aim_at(app, view, middle)
    };
    let selected = |buffer: &gtk::TextBuffer| {
        let (start, end) = buffer.selection_bounds()?;
        Some(buffer.text(&start, &end, false).to_string())
    };
    app.open_path(NOTE);
    bar.close();
    glib::timeout_future(Duration::from_millis(500)).await;
    let tab = app.open_tabs().into_iter().find(|tab| tab.rel() == NOTE);
    if let Some(tab) = &tab {
        for ((word, nth), pdf) in WORDS.into_iter().zip(pdf_words) {
            let view: &gtk::TextView = tab.view.upcast_ref();
            super::git::xtest(&format!(
                "sleep 1; {}; down; up; down; up",
                aim(view, word, nth as i32)
            ))
            .await;
            let note = selected(tab.buffer.upcast_ref()).unwrap_or_default();
            println!(
                "bench words rule {word} same={} note={note:?} pdf={pdf:?}",
                &note == pdf
            );
        }
        let buffer: &gtk::TextBuffer = tab.buffer.upcast_ref();
        let at = offset(buffer, "beta ");
        buffer.select_range(&buffer.iter_at_offset(at), &buffer.iter_at_offset(at + 4));
    }
    app.set_presenting(true);
    glib::timeout_future(Duration::from_millis(1200)).await;
    let preview = (app.preview.borrow().as_ref()).map(|p| (p.buffer(), p.text_view()));
    if let Some((buffer, view)) = preview {
        super::git::xtest(&format!("{}; down; up; down; up", aim(&view, "gamma", 2))).await;
        println!(
            "bench words preview double selected={:?}",
            selected(&buffer)
        );
        super::git::xtest("key ctrl+f").await;
        println!("bench words preview seeded query={:?}", bar.query_text());
        let cell = find_widget(view.upcast_ref(), &|w| {
            w.downcast_ref::<gtk::Label>()
                .is_some_and(|l| l.text() == "omega psi")
        });
        if let Some(cell) = cell.and_downcast::<gtk::Label>() {
            // The middle of the label's `nth` character.
            let char_at = |nth: i32| {
                let (ox, oy) = cell.layout_offsets();
                let r = cell.layout().index_to_pos(nth);
                let scale = f64::from(gtk::pango::SCALE);
                let x = f64::from(ox) + f64::from(r.x() + r.width() / 2) / scale;
                let y = f64::from(oy) + f64::from(r.y() + r.height() / 2) / scale;
                aim_at(app, &cell, (x as f32, y as f32))
            };
            let label_selected = || {
                let (start, end) = cell.selection_bounds()?;
                let text = cell.text();
                Some(
                    text.chars()
                        .skip(start as usize)
                        .take((end - start) as usize)
                        .collect::<String>(),
                )
            };
            super::git::xtest(&format!("{}; down; up; down; up", char_at(7))).await;
            println!("bench words cell double selected={:?}", label_selected());
            super::git::xtest("key ctrl+f").await;
            println!("bench words cell seeded query={:?}", bar.query_text());
            super::git::xtest(&format!("{}; down; up; down; up", char_at(1))).await;
            super::git::xtest("key ctrl+shift+f").await;
            let search = app.sidebar.get().and_then(|s| s.search_boxes());
            println!(
                "bench words cell search {:?}",
                search.map(|[query, _]| query.text().to_string())
            );
        }
    }
    bar.close();
    app.set_presenting(false);
    glib::timeout_future(Duration::from_millis(800)).await;
    app.open_path(DIAGRAM);
    let tab = until("words", "diagram", 5000, || app.active_diagram()).await;
    let Some(tab) = tab else {
        return println!("bench words diagram no_tab");
    };
    tab.select(vec!["z".to_string()]);
    tab.edit_label();
    let view = until("words", "label", 3000, || {
        tab.label_view().filter(|v| v.has_focus())
    })
    .await;
    if let Some(view) = view {
        let buffer = view.buffer();
        let at = offset(&buffer, "eta");
        buffer.select_range(&buffer.iter_at_offset(at), &buffer.iter_at_offset(at + 3));
        super::git::xtest("key ctrl+f").await;
        println!("bench words diagram seeded query={:?}", bar.query_text());
    }
    // A notebook's Ctrl+F takes the selection in an output while that has the keyboard.
    app.open_path(NOTEBOOK);
    let output = until("words", "output", 5000, || {
        let page = app.active_notebook()?.page.child();
        let output = find_widget(page.upcast_ref(), &|w| {
            w.downcast_ref::<gtk::TextView>().is_some_and(|v| {
                let b = v.buffer();
                !v.is_editable() && b.text(&b.start_iter(), &b.end_iter(), false) == "kappa lambda"
            })
        });
        output.and_downcast::<gtk::TextView>()
    })
    .await;
    let Some(output) = output else {
        return println!("bench words notebook no_output");
    };
    output.grab_focus();
    let buffer = output.buffer();
    buffer.select_range(&buffer.iter_at_offset(6), &buffer.iter_at_offset(12));
    super::git::xtest("key ctrl+f").await;
    println!("bench words notebook seeded query={:?}", bar.query_text());
}

/// A double and a triple click on a link, at a hand's pace, follow it to the second page and
/// select nothing there, the press that followed it ending its click (user decision
/// 2026-12-16); a double click there afterwards selects the word under it.
async fn link_clicks(app: &Rc<App>) {
    let Some(pdf) = opened(app, LINK).await else {
        return println!("bench words link no_tab");
    };
    let view = pdf.views()[0].clone();
    let Some(reader) = view.downcast_ref::<pdfview::PdfView>().cloned() else {
        return;
    };
    pdf.set_zoom(pdfview::PdfZoom::Scale(1.0));
    let top = || {
        pdf.scroll_to(pdfview::Anchor {
            page: 0,
            u: 0.0,
            v: 0.0,
        })
    };
    top();
    glib::timeout_future(Duration::from_secs(1)).await;
    // The middle of the link's line, 700 points up the page.
    let Some(r) = reader.widget_rect(0, &Rect::from_corners((200.0, 137.0), (200.0, 137.0))) else {
        return println!("bench words link no_rect");
    };
    let aim = aim_at(app, &reader, (r.x() as f32, r.y() as f32));
    let focus = view.upcast_ref::<gtk::Widget>();
    let selected = || pdf.selection_in(focus).unwrap_or_default();
    let mut clicked = Vec::new();
    for presses in [2, 3] {
        top();
        glib::timeout_future(Duration::from_millis(600)).await;
        let click = vec!["down; up"; presses].join("; sleep 0.12; ");
        super::git::xtest(&format!("sleep 1; {aim}; focus; {click}")).await;
        glib::timeout_future(Duration::from_millis(600)).await;
        clicked.push(format!(
            "page={} selected={:?}",
            pdf.current_page() + 1,
            selected()
        ));
    }
    super::git::xtest(&format!("sleep 1; {aim}; down; up; sleep 0.12; down; up")).await;
    let _ = until("words", "link after", 3000, || !selected().is_empty()).await;
    println!(
        "bench words link double {} triple {} after={:?}",
        clicked[0],
        clicked[1],
        selected()
    );
}

/// The XTEST step that moves the pointer to `(x, y)` of `widget`.
fn aim_at(app: &Rc<App>, widget: &impl IsA<gtk::Widget>, (x, y): (f32, f32)) -> String {
    let (sx, sy) = app.window.surface_transform();
    let p = widget.compute_point(&app.window, &graphene::Point::new(x, y));
    let (x, y) = p.map_or((0.0, 0.0), |p| {
        (f64::from(p.x()) + sx, f64::from(p.y()) + sy)
    });
    format!("move {x:.0} {y:.0}")
}

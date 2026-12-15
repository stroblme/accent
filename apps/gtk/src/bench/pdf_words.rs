//! The PDF's text clicks and find drill, `ACCENT_BENCH_PDF=words`: on two lines of Helvetica,
//! through XTEST, a double click selects the word under it, a drag on from one grows by words, a
//! triple click selects the line and a fourth press starts over, as in GTK's text view. Then a
//! real Ctrl+F takes a word double-clicked as the find bar's query, leaves the query alone over a
//! selection of two lines and over one typed in the bar, takes a line triple-clicked over a bar
//! already open, and Escape gives the page the keyboard back; Ctrl+Shift+F takes a line to Search.
//! The find's matches as the window draws them at 300 %, light and dark, against the editor's
//! `search-match` colour, pictured under `ACCENT_BENCH_SHOTS=<dir>` beside a note's matches. Last
//! Ctrl+F over a note presented takes the preview's selection, a table cell's, which Ctrl+Shift+F
//! takes too, and a diagram label's being edited. Writes and removes `words-drill.pdf`,
//! `words-drill.md` and `words-drill.drawio`.

use super::pdf::opened;
use super::*;
use accent_core::pdf::{PdfDoc, Rect};

const NAME: &str = "words-drill.pdf";
const NOTE: &str = "words-drill.md";
const DIAGRAM: &str = "words-drill.drawio";
const FIRST: &str = "alpha beta_gamma delta, e.g. done";
const SECOND: &str = "second line here";

/// One A4 page of two lines of Helvetica 14, 20 points apart.
fn objects() -> Vec<String> {
    let content = format!("BT /F1 14 Tf 60 700 Td ({FIRST}) Tj 0 -20 Td ({SECOND}) Tj ET");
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

pub(super) fn run(app: &Rc<App>) {
    let paths = [NAME, NOTE, DIAGRAM].map(|name| app.root().join(name));
    let note = "alpha beta alpha gamma alpha\n\n| head |\n| --- |\n| omega psi |\n";
    let diagram = r#"<mxfile host="accent"><diagram name="Page-1" id="p"><mxGraphModel><root><mxCell id="0"/><mxCell id="1" parent="0"/><mxCell id="z" value="zeta eta" style="rounded=0;" parent="1" vertex="1"><mxGeometry x="40" y="40" width="160" height="60" as="geometry"/></mxCell></root></mxGraphModel></diagram></mxfile>"#;
    let written = std::fs::write(&paths[0], accent_pdf::fixtures::document_of(&objects()))
        .and_then(|()| std::fs::write(&paths[1], note))
        .and_then(|()| std::fs::write(&paths[2], diagram));
    if let Err(e) = written {
        println!("bench words wrote=false {e}");
        return bench_quit(app);
    }
    let app = app.clone();
    glib::spawn_future_local(async move {
        drill(&app).await;
        surfaces(&app).await;
        for path in paths {
            let _ = std::fs::remove_file(path);
        }
        bench_quit(&app);
    });
}

async fn drill(app: &Rc<App>) {
    let Some(pdf) = opened(app, NAME).await else {
        return println!("bench words no_tab");
    };
    let view = pdf.views()[0].clone();
    let Some(reader) = view.downcast_ref::<pdfview::PdfView>().cloned() else {
        return;
    };
    pdf.set_zoom(pdfview::PdfZoom::Scale(1.0));
    glib::timeout_future(Duration::from_secs(1)).await;
    let glyphs = PdfDoc::open(app.root().join(NAME)).and_then(|d| d.page_text(0));
    let Ok(glyphs) = glyphs else {
        return println!("bench words no_text");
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
    colours(app, &pdf, &reader).await;
}

/// The matches of `e` on the page at 300 %, light and dark, as the window draws them: the paper
/// in the corner of a match beside the current one against the editor's match colour laid over
/// its page, as GtkSourceView paints it in the note, and the current one's, pictured under
/// `ACCENT_BENCH_SHOTS` beside the note's matches of `alpha`.
async fn colours(app: &Rc<App>, pdf: &Rc<pdftab::PdfTab>, reader: &pdfview::PdfView) {
    use accent_core::config::Theme;
    let bar = app.pane().find.clone();
    pdf.set_zoom(pdfview::PdfZoom::Scale(3.0));
    for (name, theme) in [("light", Theme::Light), ("dark", Theme::Dark)] {
        crate::theme::apply(theme);
        app.restyle_all();
        glib::timeout_future(Duration::from_millis(500)).await;
        app.open_path(NAME);
        pdf.scroll_to(pdfview::Anchor {
            page: 0,
            u: 0.0,
            v: 0.0,
        });
        let _ = WidgetExt::activate_action(&app.window, "win.find", None);
        bar.query_box().set_text("e");
        let _ = until("words", "matches", 5000, || pdf.matches_found().len() > 1).await;
        glib::timeout_future(Duration::from_millis(800)).await;
        // In a match's top left corner, which a round `e` leaves paper.
        let page = |at: usize| {
            let (page, r) = *pdf.matches_found().get(at)?;
            let (x, y) = (r.left + r.width() * 0.15, r.top + r.height() * 0.15);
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
        let [on_page, current] = pixels(app, &format!("pdf-{name}"), [page(other), page(current)]);
        app.open_path(NOTE);
        let _ = WidgetExt::activate_action(&app.window, "win.find", None);
        bar.query_box().set_text("alpha");
        glib::timeout_future(Duration::from_millis(800)).await;
        pixels(app, &format!("editor-{name}"), [None, None]);
        let tab = app.open_tabs().into_iter().find(|tab| tab.rel() == NOTE);
        let found = tab.as_ref().and_then(|tab| tab.match_colours().0);
        let scheme = tab.and_then(|tab| tab.buffer.style_scheme());
        let page = scheme.and_then(|s| s.style("text")?.background());
        let parse = |c: &str| gdk::RGBA::parse(c).ok();
        let editor = (found.as_deref().and_then(parse))
            .zip(page.as_deref().and_then(parse))
            .map(|(found, page)| crate::theme::rgb_of(crate::theme::over(found, page)));
        let close = on_page
            .zip(editor)
            .is_some_and(|(a, b)| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 4));
        let hex = |p: Option<[u8; 3]>| {
            p.map_or("-".to_string(), |[r, g, b]| {
                format!("#{r:02x}{g:02x}{b:02x}")
            })
        };
        println!(
            "bench words colour {name} same={close} pdf={} editor={} pdf_current={}",
            hex(on_page),
            hex(editor),
            hex(current)
        );
    }
}

/// The colour the window draws at each of `points`, and under `ACCENT_BENCH_SHOTS=<dir>` the
/// window as `words-<name>.png` there.
fn pixels(app: &Rc<App>, name: &str, points: [Option<graphene::Point>; 2]) -> [Option<[u8; 3]>; 2] {
    let window = &app.window;
    let (w, h) = (window.width(), window.height());
    let snapshot = gtk::Snapshot::new();
    gtk::WidgetPaintable::new(Some(window)).snapshot(&snapshot, f64::from(w), f64::from(h));
    let (Some(node), Some(renderer)) = (snapshot.to_node(), window.renderer()) else {
        return [None, None];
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

/// Ctrl+F over a note presented takes the preview's selection, not its editor's hidden one, and a
/// table cell's while that has the keyboard, which Ctrl+Shift+F takes to Search too; and over a
/// diagram the selection in the label being edited.
async fn surfaces(app: &Rc<App>) {
    let bar = app.pane().find.clone();
    let select = |buffer: &gtk::TextBuffer, word: &str| {
        let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false);
        let at = text
            .find(word)
            .map_or(0, |b| text[..b].chars().count() as i32);
        let end = at + word.chars().count() as i32;
        buffer.select_range(&buffer.iter_at_offset(at), &buffer.iter_at_offset(end));
    };
    app.open_path(NOTE);
    bar.close();
    if let Some(tab) = app.open_tabs().into_iter().find(|tab| tab.rel() == NOTE) {
        select(tab.buffer.upcast_ref(), "beta");
    }
    app.set_presenting(true);
    glib::timeout_future(Duration::from_millis(1200)).await;
    let preview = app
        .preview
        .borrow()
        .as_ref()
        .map(|p| (p.buffer(), p.text_view()));
    if let Some((buffer, view)) = preview {
        select(&buffer, "gamma");
        app.open_find(crate::find::Mode::Find);
        glib::timeout_future(Duration::from_millis(300)).await;
        println!("bench words preview seeded query={:?}", bar.query_text());
        let cell = find_widget(view.upcast_ref(), &|w| {
            w.downcast_ref::<gtk::Label>()
                .is_some_and(|l| l.text() == "omega psi")
        });
        if let Some(cell) = cell.and_downcast::<gtk::Label>() {
            cell.grab_focus();
            cell.select_region(6, 9);
            app.open_find(crate::find::Mode::Find);
            glib::timeout_future(Duration::from_millis(300)).await;
            println!("bench words cell seeded query={:?}", bar.query_text());
            cell.grab_focus();
            cell.select_region(0, 5);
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
        select(&view.buffer(), "eta");
        super::git::xtest("key ctrl+f").await;
        println!("bench words diagram seeded query={:?}", bar.query_text());
    }
}

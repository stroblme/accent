//! SyncTeX both ways through the window's own commands (`ACCENT_BENCH_PDF=synctex:<rel_pdf>`,
//! or `synctex:<rel_pdf>,<word>,…` to go from the words instead of an article's points).

use super::*;

/// Points of an article's first two pages, as a page from 0 and PDF points from its top-left
/// corner: the first section's heading, the first and third lines of its first paragraph, a
/// line further down, the second page's first line of text, and the margin left of its second.
const POINTS: [(usize, f32, f32); 6] = [
    (0, 150.0, 130.0),
    (0, 300.0, 157.0),
    (0, 200.0, 181.0),
    (0, 180.0, 249.0),
    (1, 150.0, 155.0),
    (1, 40.0, 168.0),
];

/// How long a step may take, in ms: a toast waits for the one before it.
const WAIT: u64 = 12_000;

/// Probe Go to Source and Show in PDF at [`POINTS`], printing source caret positions
/// and reverse PDF highlights. Use a scratch LaTeX build with `-synctex=1`; external
/// `\input` targets produce a toast. [`without_synctex`] checks unavailable-command
/// labels when no SyncTeX file exists.
pub(super) fn bench_synctex(app: &Rc<App>, arg: &str) {
    let (rel, words) = arg.split_once(',').unwrap_or((arg, ""));
    let (app, rel, words) = (app.clone(), rel.to_string(), words.to_string());
    glib::spawn_future_local(async move {
        let Some(pdf) = super::pdf::opened(&app, &rel).await else {
            println!("bench synctex no_tab");
            return bench_quit(&app);
        };
        let menu = pdf.selection_menu(10.0, 10.0);
        let items = menu.menu_model().map(|m| fileops::labels(&m));
        menu.popdown();
        println!("bench synctex pdf {} menu={items:?}", offered(&app));
        if app.synctex_missing(app.active_doc().as_ref()).0 {
            without_synctex(&app, &rel).await;
            return bench_quit(&app);
        }
        if !words.is_empty() {
            from_words(&app, &rel, &words).await;
            return bench_quit(&app);
        }
        for (page, x, y) in POINTS {
            app.open_path(&rel);
            let Some(pdf) = until("synctex", "pdf", WAIT, || app.active_pdf()).await else {
                println!("bench synctex no_pdf");
                break;
            };
            let toasted = app.toasted.get();
            pdf.point_at(page, x, y);
            let _ = WidgetExt::activate_action(&app.window, "win.pdf-go-to-source", None);
            let landed = until("synctex", "source", WAIT, || {
                match app.toasted.get() == toasted {
                    true => app.active().map(Some),
                    false => Some(None),
                }
            });
            let at = format!("page={page} x={x} y={y}");
            let Some(Some(tab)) = landed.await else {
                // Queued behind the vault's "Indexed …" toast while that is up.
                let said = until("synctex", "toast", WAIT, || bench_said(&app)).await;
                println!("bench synctex edit {at} said={said:?}");
                continue;
            };
            let line = tab.cursor_line();
            // Marked as Go to Line marks it.
            let marked = until("synctex", "marked", WAIT, || {
                let (on, tag) = tab.reveal_highlight();
                let start = tab.buffer.iter_at_line(line as i32 - 1);
                on && start.is_some_and(|at| at.has_tag(&tag))
            });
            let marked = marked.await.is_some();
            println!(
                "bench synctex edit {at} -> {}:{line} marked={marked} {}",
                tab.rel(),
                offered(&app)
            );
            // Back from that line to the PDF: the same page, and a line of text near the point.
            let _ = WidgetExt::activate_action(&app.window, "win.show-in-pdf", None);
            let mark = || app.active_pdf().and_then(|pdf| pdf.marked());
            let marked = until("synctex", "view", WAIT, mark).await;
            let Some((back, rect)) = marked else {
                println!(
                    "bench synctex view {}:{line} said={:?}",
                    tab.rel(),
                    bench_said(&app)
                );
                continue;
            };
            println!(
                "bench synctex view {}:{line} -> page={back} top={:.1} bottom={:.1} near={}",
                tab.rel(),
                rect.top,
                rect.bottom,
                back == page && (rect.top - 12.0..=rect.bottom + 12.0).contains(&y),
            );
        }
        // Show in PDF with the PDF closed: it opens again, and the mark waits for its pages.
        if let Some(pdf) = app.doc_for(&rel).and_then(|doc| doc.pdf().cloned()) {
            app.close_page(&pdf.page);
        }
        let left = || app.active().filter(|_| app.doc_for(&rel).is_none());
        let tex = until("synctex", "reopened tex", WAIT, left).await;
        let _ = WidgetExt::activate_action(&app.window, "win.show-in-pdf", None);
        let mark = || app.active_pdf().and_then(|pdf| pdf.marked());
        let marked = until("synctex", "reopened view", WAIT, mark).await;
        println!(
            "bench synctex reopened from={:?} marked={marked:?} {:?}",
            tex.map(|tab| format!("{}:{}", tab.rel(), tab.cursor_line())),
            app.active_pdf().map(|pdf| pdf.geometry())
        );
        accent_writes(&app, &rel).await;
        bench_quit(&app);
    });
}

/// Go to Source from the middle of each of `words` (comma-separated) as Find finds it, and Show
/// in PDF back from the line it lands on: whether that line holds the word and whether the mark
/// covers it, which a page turned by `/Rotate` or cropped by a `/CropBox` must answer as any other.
async fn from_words(app: &Rc<App>, rel: &str, words: &str) {
    for word in words.split(',') {
        app.open_path(rel);
        let Some(pdf) = until("synctex", "pdf", WAIT, || app.active_pdf()).await else {
            return println!("bench synctex no_pdf");
        };
        pdf.find(word, Default::default(), false);
        let found = || pdf.matches_found().first().copied();
        let Some((page, at)) = until("synctex", "found", WAIT, found).await else {
            println!("bench synctex word {word} not_found");
            continue;
        };
        let middle = ((at.left + at.right) / 2.0, (at.top + at.bottom) / 2.0);
        let toasted = app.toasted.get();
        pdf.point_at(page, middle.0, middle.1);
        let _ = WidgetExt::activate_action(&app.window, "win.pdf-go-to-source", None);
        let landed = until("synctex", "source", WAIT, || {
            match app.toasted.get() == toasted {
                true => app.active().map(Some),
                false => Some(None),
            }
        });
        let Some(Some(tab)) = landed.await else {
            let said = until("synctex", "toast", WAIT, || bench_said(app)).await;
            println!("bench synctex word {word} page={page} said={said:?}");
            continue;
        };
        let line = tab.cursor_line();
        let start = tab.buffer.iter_at_line(line as i32 - 1);
        let holds = start.is_some_and(|start| {
            let mut end = start;
            if !end.ends_line() {
                end.forward_to_line_end();
            }
            tab.buffer.text(&start, &end, false).contains(word)
        });
        let _ = WidgetExt::activate_action(&app.window, "win.show-in-pdf", None);
        let mark = || app.active_pdf().and_then(|pdf| pdf.marked());
        let marked = until("synctex", "view", WAIT, mark).await;
        let covers = marked.is_some_and(|(back, rect)| back == page && rect.contains(middle));
        println!(
            "bench synctex word {word} page={page} -> {}:{line} holds={holds} covers={covers} \
             word={at:?} marked={marked:?}",
            tab.rel()
        );
        // The mark lasts a second and a half; the next word's must not be taken for it.
        let unmarked = || mark().is_none().then_some(());
        until("synctex", "unmarked", WAIT, unmarked).await;
    }
}

/// Ink edits must preserve SyncTeX trust across reopening. Page insertion and its
/// undo must invalidate it; print Go to Source availability after each change.
async fn accent_writes(app: &Rc<App>, rel: &str) {
    let saved = || glib::timeout_future(Duration::from_millis(1500));
    let offer = |step: &str| {
        app.sync_synctex(app.active_doc());
        println!("bench synctex {step} {}", offered(app));
    };
    let Some(pdf) = app.active_pdf() else {
        return println!("bench synctex no_pdf");
    };
    pdf.draw(0, vec![(60.0, 60.0), (90.0, 80.0)]);
    saved().await;
    offer("inked");
    app.close_page(&pdf.page);
    let Some(pdf) = super::pdf::opened(app, rel).await else {
        return println!("bench synctex no_pdf");
    };
    offer("inked_reopened");
    pdf.edit_pages([accent_core::pdf::PageEdit::insert(pdf.page_count())]);
    // Before the save lands, which is when the page is in the file.
    glib::timeout_future(Duration::from_millis(300)).await;
    offer("added");
    saved().await;
    offer("added_saved");
    let _ = WidgetExt::activate_action(&app.window, "win.pdf-undo", None);
    saved().await;
    offer("added_undone");
}

/// A LaTeX build without a SyncTeX file: the palette's rows for the two commands over the PDF and
/// over the `.tex` of its name beside it, then that tab's menu each second for eight, for a
/// secondary press on it through XTEST to change.
async fn without_synctex(app: &Rc<App>, rel: &str) {
    println!(
        "bench synctex no_synctex pdf palette={:?}",
        palette_rows(app).await
    );
    let tex = format!("{}.tex", rel.trim_end_matches(".pdf"));
    app.open_path(&tex);
    let opened = || app.active().filter(|tab| tab.rel() == tex);
    let Some(tab) = until("synctex", "tex", WAIT, opened).await else {
        return println!("bench synctex no_tex {tex}");
    };
    println!(
        "bench synctex no_synctex tex palette={:?}",
        palette_rows(app).await
    );
    for _ in 0..8 {
        let menu = tab.view.extra_menu().map(|m| fileops::labels(&m));
        println!("bench synctex no_synctex tex menu={menu:?}");
        glib::timeout_future(Duration::from_secs(1)).await;
    }
}

/// What the command palette's rows for Go to Source and Show in PDF say under their names, and
/// whether each takes a pick.
async fn palette_rows(app: &Rc<App>) -> Vec<(String, String, bool)> {
    let mut rows = Vec::new();
    for label in ["Go to Source", "Show in PDF"] {
        let _ = WidgetExt::activate_action(&app.window, "win.palette-commands", None);
        glib::timeout_future(Duration::from_millis(400)).await;
        let Some(dialog) = app.window.visible_dialog() else {
            continue;
        };
        let entry = find_widget(dialog.upcast_ref(), &|w| w.is::<gtk::SearchEntry>());
        if let Some(entry) = entry.and_downcast::<gtk::SearchEntry>() {
            entry.set_text(&format!(">{label}"));
        }
        glib::timeout_future(Duration::from_millis(400)).await;
        let named = |w: &gtk::Widget| {
            w.downcast_ref::<gtk::Label>()
                .is_some_and(|l| l.label() == label)
        };
        if let Some(name) = find_widget(dialog.upcast_ref(), &named) {
            let under = name.next_sibling().and_downcast::<gtk::Label>();
            let says = under.map(|l| l.label().to_string()).unwrap_or_default();
            let picks = name.parent().is_some_and(|row| row.is_sensitive());
            rows.push((label.to_string(), says, picks));
        }
        dialog.force_close();
        glib::timeout_future(Duration::from_millis(200)).await;
    }
    rows
}

/// Whether the two commands are enabled as the window stands.
fn offered(app: &Rc<App>) -> String {
    let on = |name| {
        app.window
            .lookup_action(name)
            .is_some_and(|a| a.is_enabled())
    };
    format!(
        "go_to_source={} show_in_pdf={}",
        on("pdf-go-to-source"),
        on("show-in-pdf")
    )
}

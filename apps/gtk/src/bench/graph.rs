//! The Graph tab: what it shows around the file in front, where a press on a node opens that
//! file and where the keyboard is left, and the tab coming back with the session.

use super::*;
use crate::graph::GraphTab;

/// `ACCENT_BENCH_GRAPH=check:<rel>` opens `rel`, then Show Graph, and prints whether it shows the
/// whole vault, the zoom, the nodes, a ghost's key ending in `?`, and the links once laid out
/// (`open`), and with Show Whole Vault unchecked the nodes and links round `rel` (`local`), and
/// with the graph in front of `rel` in its one pane the files Info and Outline speak for (`side`)
/// and the tab an Outline row brings to the front (`side jump`). It clicks `b.md` with the
/// pointer, which splits the window, and narrows the canvas from under it ([`split`]), then
/// presses two nodes in turn,each opening beside the graph as the other pane's preview, and prints where each
/// opened, where the keyboard is and the file Info speaks for (`click`), and the roots and nodes
/// the graph grew to (`grow`). With `rel` used since, a press on `b.md`, in front of the other pane
/// already, prints the file in front before and after and the file Info speaks for (`again`).
/// It writes a link to `d.md` into `c.md` and prints the node that adds and whether every node kept
/// its index (`update`), then renames `b.md` and prints whether its node kept its index and the
/// ghost the link to its old name leaves (`rename`). Through the menu's commands it shows tags and
/// images and prints the nodes each adds (`tags`, `images`), then toggles tags four times in a row
/// and prints how many questions went to the vault and whether the graph ended as it began
/// (`toggles`), then Show Arrows, printing its check, the questions it asked and whether its
/// picture holds more than the one before (`show_arrows`); a press on the ghost prints the name New File offers (`ghost`); it shows the whole
/// vault without its orphans and then with them (`all`, `orphans`), and prints what Reset Graph
/// shows (`reset`) and the roots once Show Whole Vault is unchecked again (`unchecked`). Behind
/// another tab of its pane it has `e.md` link its root and prints how many questions went while
/// it was hidden and once it was shown again, and the node that added
/// (`hidden`). It types `bee` over the canvas with real keys (XTEST), the first of which opens the
/// pane's find bar, and prints what the bar's query holds, the nodes it leaves shown, the readout,
/// whether `c.md`, hidden, kept its place and the zoom (`find`); presses Enter in the bar and
/// prints the node the keyboard went to and where the keyboard is (`find step`), again under Open
/// Found Files and prints the file opened beside the graph too (`find opens`), and once the bar
/// is closed where the keyboard is, the nodes shown and the zoom (`find closed`). It types `c` and
/// Enter at once and prints the node the keyboard went to (`find enter`), shows Reset Graph under
/// the query, then unchecks Show Whole Vault, and prints the roots, the nodes shown and the readout
/// after each (`find reset`, `find unchecked`), and prints the
/// nodes a query nothing answers shows and what the readout says of one that cannot be read
/// (`find none`); it
/// presses the four arrows and prints whether the keyboard moved (`arrows`), then Enter on `a.md`
/// and prints whether it opened (`enter`).
/// Then it leaves the keyboard on `a.md`, the graph alone in its pane, saves the session and quits.
/// `restored` prints whether the graph came back with the session, the file it is around and the
/// roots it grew to (`session`) and what its menu shows (`saved`), and with the graph brought to
/// the front of its pane the files Info and Outline speak for (`side`); opens `lone.md`, which it does not hold, and with
/// animations off shows the graph again, printing what it started again around and whether it
/// showed no places between where the nodes were placed and the settled layout (`still`); then
/// closes it and prints whether the layout's threads ended with it (`closed`), and shows it again,
/// printing whether it opened on the whole vault, the file in front and the zoom (`reopened`).
/// `drill_graph` writes the notes into a scratch vault. `time` is described at [`time`].
pub(super) fn bench_graph(app: &Rc<App>, arg: &str) {
    let app = app.clone();
    let arg = arg.to_string();
    glib::spawn_future_local(async move {
        until("graph", "reconciled", 60_000, || app.reconciled.get()).await;
        match arg.split_once(':') {
            Some(("check", rel)) => check(&app, rel).await,
            None if arg == "restored" => restored(&app).await,
            None if arg == "time" => time(&app).await,
            _ => eprintln!("ACCENT_BENCH_GRAPH=check:<rel>, restored or time"),
        }
        bench_quit(&app);
    });
}

async fn check(app: &Rc<App>, rel: &str) {
    app.open_path(rel);
    if until("graph", "opened", 10_000, || app.tab_for(rel).is_some())
        .await
        .is_none()
    {
        return;
    }
    let _ = WidgetExt::activate_action(&app.window, "win.graph", None);
    let Some(graph) = laid_out(app).await else {
        return;
    };
    println!(
        "bench graph open front={} all={} zoom={} nodes={:?} links={}",
        graph.front().unwrap_or_default(),
        graph.all(),
        graph.zoom_label(),
        graph.nodes(),
        graph.links()
    );
    // Show Whole Vault unchecked: the graph round `a.md`, which the clicks below grow.
    menu(app, &graph, "win.graph-all").await;
    until("graph", "local", 30_000, || graph.laid_out()).await;
    println!(
        "bench graph local all={} nodes={:?} links={}",
        graph.all(),
        graph.nodes(),
        graph.links()
    );
    // The graph in front of `a.md` in its one pane: Info and Outline speak for `a.md`.
    until("graph", "outline", 10_000, || {
        spoken_for(app).1.is_some_and(|key| key == rel)
    })
    .await;
    let (info, outline) = spoken_for(app);
    println!(
        "bench graph side one_pane info={info} outline={}",
        outline.unwrap_or_default()
    );
    // Its heading's row brings `a.md` to the front of the pane to show the heading, and the graph
    // comes back after.
    if let Some(sidebar) = app.sidebar.get() {
        sidebar.activate_outline(0);
    }
    println!(
        "bench graph side jump active={}",
        app.active_key().unwrap_or_default()
    );
    app.reveal_page(&graph.page);
    split(app, &graph).await;
    for key in ["c.md", "b.md"] {
        graph.press(key, false);
        if until("graph", key, 10_000, || app.tab_for(key).is_some())
            .await
            .is_none()
        {
            return;
        }
        // The keyboard is handed back from an idle.
        glib::timeout_future(Duration::from_millis(200)).await;
        let page = app.tab_for(key).map(|tab| tab.page.clone());
        let pane = page.as_ref().and_then(|page| app.pane_of(page));
        let n = (pane.as_ref())
            .and_then(|pane| app.panes.borrow().iter().position(|p| Rc::ptr_eq(p, pane)))
            .map_or(0, |n| n + 1);
        let preview = pane.as_ref().and_then(|pane| pane.preview()) == page;
        let keyboard = keyboard(app, &graph);
        let opened = (pane.as_ref())
            .and_then(|pane| app.doc_of(pane))
            .map(|doc| doc.key());
        let tabs = pane.map_or(0, |pane| pane.tabs.n_pages());
        println!(
            "bench graph click {key} opened={} pane={n} preview={preview} keyboard={keyboard} \
             tabs={tabs} info={}",
            opened.unwrap_or_default(),
            spoken_for(app).0
        );
        until("graph", "grown", 10_000, || graph.landed()).await;
        println!(
            "bench graph grow {key} roots={:?} nodes={:?} front={}",
            graph.roots(),
            graph.nodes(),
            graph.front().unwrap_or_default()
        );
    }
    // `a.md`, behind the graph in its pane, used since `b.md` came to the front of the other
    // pane: a press on `b.md`'s node makes it the file in front again, which picks nothing.
    let home = app.pane_of(&graph.page);
    let behind = app.tab_for(rel).map(|tab| tab.page.clone());
    if let (Some(home), Some(behind)) = (home, behind) {
        home.tabs.set_selected_page(&behind);
        home.tabs.set_selected_page(&graph.page);
    }
    let was = graph.front().unwrap_or_default();
    graph.press("b.md", false);
    glib::timeout_future(Duration::from_millis(200)).await;
    println!(
        "bench graph again b.md was={was} front={} info={}",
        graph.front().unwrap_or_default(),
        spoken_for(app).0
    );
    let root = app.root();
    let before: Vec<(String, Option<usize>)> = (graph.nodes().into_iter())
        .map(|key| (key.clone(), graph.index_of(&key)))
        .collect();
    if let Err(e) = std::fs::write(root.join("c.md"), "[[f]] [[d]]\n") {
        return println!("bench graph update failed {e}");
    }
    until("graph", "update", 10_000, || {
        graph.index_of("d.md").is_some() && graph.landed()
    })
    .await;
    let added: Vec<String> = (graph.nodes().into_iter())
        .filter(|n| !before.iter().any(|(k, _)| k == n))
        .collect();
    let kept = (before.iter()).all(|(key, at)| graph.index_of(key) == *at);
    println!("bench graph update c.md nodes+={added:?} kept={kept}");
    // `a.md`'s link to `b.md` dangles once it has gone: a ghost in its place.
    let (was, before) = (graph.index_of("b.md"), graph.nodes());
    if let Err(e) = std::fs::rename(root.join("b.md"), root.join("bee.md")) {
        return println!("bench graph rename failed {e}");
    }
    until("graph", "rename", 10_000, || {
        graph.nodes().iter().any(|n| n == "b.md?") && graph.landed()
    })
    .await;
    let added: Vec<String> = (graph.nodes().into_iter())
        .filter(|n| !before.contains(n))
        .collect();
    println!(
        "bench graph rename b.md bee.md index_kept={} roots={:?} nodes+={added:?}",
        was.is_some() && graph.index_of("bee.md") == was,
        graph.roots()
    );
    for (action, what) in [("win.graph-tags", "tags"), ("win.graph-images", "images")] {
        let before = graph.nodes();
        menu(app, &graph, action).await;
        let added: Vec<String> = (graph.nodes().into_iter())
            .filter(|n| !before.contains(n))
            .collect();
        println!("bench graph {what} nodes+={added:?}");
    }
    // Four toggles in a row, faster than an answer comes: one question goes, the newest of the
    // other three waits for it, and the graph ends as it began.
    let (before, asked) = (graph.nodes(), graph.questions());
    for _ in 0..4 {
        command(app, "win.graph-tags");
    }
    until("graph", "toggles", 10_000, || graph.landed()).await;
    println!(
        "bench graph toggles queries={} same={}",
        graph.questions() - asked,
        graph.nodes() == before
    );
    // Show Arrows asks the vault nothing, and its picture has the heads.
    let (inked, asked, serial) = (graph.inked(), graph.questions(), graph.serials().0);
    command(app, "win.graph-arrows");
    until("graph", "arrows drawn", 10_000, || {
        let (asked, shown) = graph.serials();
        asked > serial && shown == asked
    })
    .await;
    let checked = (app.window.lookup_action("graph-arrows"))
        .and_then(|action| action.state())
        .and_then(|state| state.get::<bool>());
    println!(
        "bench graph show_arrows checked={checked:?} queries={} heads={}",
        graph.questions() - asked,
        graph.inked() > inked
    );
    graph.press("gone.md", false);
    let dialog = until("graph", "new file", 10_000, || app.window.visible_dialog()).await;
    let offered = (dialog.as_ref())
        .and_then(|d| {
            find_widget(d.upcast_ref(), &|w| {
                w.downcast_ref::<gtk::Entry>()
                    .is_some_and(|e| e.placeholder_text().as_deref() == Some("File name"))
            })
        })
        .and_downcast::<gtk::Entry>()
        .map(|entry| entry.text().to_string());
    println!("bench graph ghost gone.md dialog={offered:?}");
    if let Some(dialog) = dialog {
        dialog.force_close();
    }
    menu(app, &graph, "win.graph-all").await;
    println!("bench graph all orphans=false nodes={:?}", graph.nodes());
    let before = graph.nodes();
    menu(app, &graph, "win.graph-orphans").await;
    let added: Vec<String> = (graph.nodes().into_iter())
        .filter(|n| !before.contains(n))
        .collect();
    println!("bench graph orphans nodes+={added:?}");
    menu(app, &graph, "win.graph-reset").await;
    println!(
        "bench graph reset all={} nodes={:?}",
        graph.saved().all,
        graph.nodes()
    );
    // Unchecked, the graph is round the file in front now, not the roots it had grown to.
    menu(app, &graph, "win.graph-all").await;
    println!(
        "bench graph unchecked all={} roots={:?} nodes={:?}",
        graph.saved().all,
        graph.roots(),
        graph.nodes()
    );
    let Some(pane) = app.pane_of(&graph.page) else {
        return;
    };
    // Behind another tab of its pane the graph asks nothing as the vault changes, and once shown
    // again it asks once: `e.md` now links `bee.md`, the root.
    let behind = (app.tab_for("a.md").map(|tab| tab.page.clone()))
        .filter(|page| app.pane_of(page).is_some_and(|p| Rc::ptr_eq(&p, &pane)));
    let Some(behind) = behind else {
        return println!("bench graph hidden no_tab_behind");
    };
    pane.tabs.set_selected_page(&behind);
    let (asked, before) = (graph.questions(), graph.nodes());
    if let Err(e) = std::fs::write(root.join("e.md"), "[[a]] [[bee]]\n") {
        return println!("bench graph hidden failed {e}");
    }
    // Past the watcher's delay and the graph's own.
    glib::timeout_future(Duration::from_millis(1500)).await;
    let hidden = graph.questions() - asked;
    pane.tabs.set_selected_page(&graph.page);
    until("graph", "shown again", 10_000, || {
        graph.index_of("e.md").is_some() && graph.landed()
    })
    .await;
    let added: Vec<String> = (graph.nodes().into_iter())
        .filter(|n| !before.contains(n))
        .collect();
    println!(
        "bench graph hidden queries={hidden} shown_again={} nodes+={added:?}",
        graph.questions() - asked - hidden
    );
    // Typed with real keys over the canvas, 30 ms apart: the first key opens the bar and lands in
    // its query, and the next comes while the bar is still sliding in. The query hides `c.md`,
    // which keeps its place, and the view fits the rest.
    until("graph", "settled", 10_000, || graph.laid_out()).await;
    let place = graph.place_of("c.md");
    let canvas = graph.key_target();
    canvas.grab_focus();
    let at = gtk::graphene::Point::new(canvas.width() as f32 / 2.0, 8.0);
    let at = canvas.compute_point(&app.window, &at).unwrap_or(at);
    let keys = format!("move {:.0} {:.0}; focus; type bee", at.x(), at.y());
    super::git::xtest(&keys).await;
    until("graph", "find", 10_000, || {
        pane.find.readout().0 == "2 matches" && graph.laid_out()
    })
    .await;
    println!(
        "bench graph find typed={:?} shown={:?} readout={:?} kept={} zoom={}",
        pane.find.query_box().text(),
        graph.shown(),
        pane.find.readout().0,
        place.is_some() && graph.place_of("c.md") == place,
        graph.zoom_label()
    );
    // Enter takes the best match, the keyboard staying in the bar.
    super::git::xtest("key Return").await;
    until("graph", "step", 10_000, || {
        graph.current().as_deref() == Some("bee.md")
    })
    .await;
    println!(
        "bench graph find step current={} readout={:?} keyboard={} zoom={}",
        graph.current().unwrap_or_default(),
        pane.find.readout().0,
        keyboard(app, &graph),
        graph.zoom_label()
    );
    // Under Open Found Files the next Enter opens the file it finds beside the graph too, and
    // the keyboard, handed back from an idle, stays in the bar.
    app.config.borrow_mut().graph_find_opens = true;
    super::git::xtest("key Return").await;
    until("graph", "opens", 10_000, || {
        graph.current().as_deref() == Some("e.md") && app.tab_for("e.md").is_some()
    })
    .await;
    glib::timeout_future(Duration::from_millis(200)).await;
    let opened = (app.tab_for("e.md"))
        .and_then(|tab| app.pane_of(&tab.page))
        .and_then(|pane| app.doc_of(&pane))
        .map(|doc| doc.key());
    println!(
        "bench graph find opens current={} readout={:?} opened={} keyboard={}",
        graph.current().unwrap_or_default(),
        pane.find.readout().0,
        opened.unwrap_or_default(),
        keyboard(app, &graph)
    );
    app.config.borrow_mut().graph_find_opens = false;
    // Closed, every node is back and the view from before the query.
    pane.find.close();
    until("graph", "find closed", 10_000, || graph.laid_out()).await;
    println!(
        "bench graph find closed keyboard={} current={} shown={:?} zoom={}",
        keyboard(app, &graph),
        graph.current().unwrap_or_default(),
        graph.shown(),
        graph.zoom_label()
    );
    // Put away, F3 and Shift+F3 step on through what the query found, the graph staying whole.
    let whole = graph.shown();
    let _ = WidgetExt::activate_action(&app.window, "win.find-next", None);
    let next = graph.current().unwrap_or_default();
    let _ = WidgetExt::activate_action(&app.window, "win.find-previous", None);
    println!(
        "bench graph find closed steps next={next} previous={} whole={}",
        graph.current().unwrap_or_default(),
        graph.shown() == whole
    );
    // Enter pressed right after a query is typed, before the entry says it changed, takes the
    // best match of what was typed.
    canvas.grab_focus();
    let keys = format!(
        "move {:.0} {:.0}; focus; type c; key Return",
        at.x(),
        at.y()
    );
    super::git::xtest(&keys).await;
    until("graph", "typed enter", 10_000, || {
        graph.current().as_deref() == Some("c.md")
    })
    .await;
    println!(
        "bench graph find enter typed={:?} current={}",
        pane.find.query_box().text(),
        graph.current().unwrap_or_default()
    );
    // Reset Graph under the query lays the whole vault out afresh, hiding what the query does
    // not answer once the layout has settled round every node, and the query is asked again of
    // the new nodes; unchecked again, so round the file in front.
    for (action, what) in [("win.graph-reset", "reset"), ("win.graph-all", "unchecked")] {
        menu(app, &graph, action).await;
        until("graph", "fresh under a query", 30_000, || {
            graph.find_landed() && graph.laid_out()
        })
        .await;
        println!(
            "bench graph find {what} all={} roots={:?} shown={:?} readout={:?}",
            graph.all(),
            graph.roots(),
            graph.shown(),
            pane.find.readout().0
        );
    }
    // A query nothing answers empties the canvas, and one that cannot be read says so, marked,
    // leaving the graph as the last one left it.
    pane.find.query_box().set_text("cx");
    until("graph", "no results", 10_000, || {
        pane.find.readout().0 == "No results" && graph.laid_out()
    })
    .await;
    let empty = graph.shown();
    pane.find.query_box().set_text("cx modified:x");
    until("graph", "invalid query", 10_000, || {
        pane.find.readout().0 == "Invalid query"
    })
    .await;
    println!(
        "bench graph find none shown={empty:?} invalid={:?} kept={}",
        pane.find.readout(),
        graph.shown() == empty
    );
    pane.find.close();
    until("graph", "closed again", 10_000, || graph.laid_out()).await;
    let from = graph.current();
    let mut moved = false;
    for key in [
        gdk::Key::Right,
        gdk::Key::Down,
        gdk::Key::Left,
        gdk::Key::Up,
    ] {
        graph.press_key(key);
        moved |= graph.current() != from;
    }
    println!("bench graph arrows moved={moved}");
    // Enter on `e.md`, which adds `a.md` beside it, then on `a.md`, which moves it from behind the
    // graph to the other pane and leaves the graph alone in its own: restored, it waits there for
    // the files to be back before it starts round the one in front.
    for key in ["e.md", "a.md"] {
        graph.put_keyboard(key);
        graph.press_key(gdk::Key::Return);
        let shown = || {
            (app.panes.borrow().iter())
                .any(|pane| app.doc_of(pane).is_some_and(|doc| doc.key() == key))
        };
        until("graph", key, 10_000, || shown() && graph.landed()).await;
    }
    let pane = app.tab_for("a.md").and_then(|tab| app.pane_of(&tab.page));
    let alone = app
        .pane_of(&graph.page)
        .is_some_and(|p| p.tabs.n_pages() == 1);
    println!(
        "bench graph enter a.md moved={} alone={alone}",
        pane.as_ref()
            .is_some_and(|p| app.pane_of(&graph.page).is_none_or(|g| !Rc::ptr_eq(p, &g)))
    );
    // The session is left on `a.md`.
    if let Some(pane) = pane {
        app.focus_document(&pane);
    }
    until("graph", "a.md", 10_000, || {
        app.active_key().as_deref() == Some("a.md")
    })
    .await;
    app.save_session();
}

/// A real click on `b.md` in a window of one pane, which splits it, on a graph the reader moved,
/// with the node where the narrower canvas leaves it off: once the split is laid out the canvas
/// has eased over to the node, the file in front now (`split`). Then, the pointer resting on the
/// node at the canvas's right edge, the divider moves left from under it, which GTK tells the
/// canvas nothing of: once laid out the node is lit no more (`narrowed`). Then a pan made while a
/// wheel notch eases over ends the ease, and the camera stays where the pan left it once the ease
/// would have ended (`ease`). Last the divider moves right, which keeps the world point in the
/// middle of the moved view there at its zoom, and after a Fit left again, which fits the view to
/// the narrower canvas (`resized`). There the names shown at rest reach past the nodes' margin,
/// so the fit differs from the fit of the nodes alone, and it keeps them all on the canvas
/// (`named`).
async fn split(app: &Rc<App>, graph: &GraphTab) {
    let canvas = graph.key_target();
    let (w, h) = (f64::from(canvas.width()), f64::from(canvas.height()));
    let point = |x: f64, y: f64| {
        let at = gtk::graphene::Point::new(x as f32, y as f32);
        let at = canvas.compute_point(&app.window, &at).unwrap_or(at);
        let (dx, dy) = app.window.surface_transform();
        format!(
            "{:.0} {:.0}",
            f64::from(at.x()) + dx,
            f64::from(at.y()) + dy
        )
    };
    graph.put("b.md", [0.8 * w, 0.5 * h]);
    let at = point(0.8 * w, 0.5 * h);
    super::git::xtest_now(&format!("move {at}; down; up")).await;
    until("graph", "b.md", 10_000, || app.tab_for("b.md").is_some()).await;
    until("graph", "split", 5_000, || {
        graph.front_shown() && !graph.easing()
    })
    .await;
    println!(
        "bench graph split b.md front={} shown={} panes={}",
        graph.front().unwrap_or_default(),
        graph.front_shown(),
        app.panes.borrow().len()
    );
    let paned = graph.page.child().ancestor(gtk::Paned::static_type());
    let Some(paned) = paned.and_downcast::<gtk::Paned>() else {
        return println!("bench graph narrowed no_split");
    };
    let (w, h) = (f64::from(canvas.width()), f64::from(canvas.height()));
    graph.put("b.md", [w - 40.0, 0.5 * h]);
    super::git::xtest_now(&format!("move {}", point(w - 40.0, 0.5 * h))).await;
    let lit = until("graph", "lit", 5_000, || graph.lit()).await;
    paned.set_position(paned.position() - 120);
    until("graph", "narrowed", 5_000, || {
        graph.lit().is_none() && f64::from(canvas.width()) < w
    })
    .await;
    println!(
        "bench graph narrowed lit_before={} lit={}",
        lit.as_deref().unwrap_or("none"),
        graph.lit().as_deref().unwrap_or("none")
    );
    graph.notch();
    let easing = graph.easing();
    let (w, h) = (f64::from(canvas.width()), f64::from(canvas.height()));
    graph.put("b.md", [0.5 * w, 0.5 * h]);
    let (ended, at) = (!graph.easing(), graph.offset());
    let ease = u64::from(crate::widgets::WHEEL_MS) + 100;
    glib::timeout_future(Duration::from_millis(ease)).await;
    println!(
        "bench graph ease easing={easing} ended={ended} kept={}",
        graph.offset() == at
    );
    let width = canvas.width();
    let (middle, zoom) = graph.middle();
    paned.set_position(paned.position() + 80);
    until("graph", "wider", 5_000, || canvas.width() > width).await;
    let (now, now_zoom) = graph.middle();
    let kept = (0..2).all(|i| (now[i] - middle[i]).abs() < 0.01) && now_zoom == zoom;
    graph.fit();
    let width = canvas.width();
    paned.set_position(paned.position() - 80);
    until("graph", "narrower", 5_000, || canvas.width() < width).await;
    println!(
        "bench graph resized kept={kept} fitted={} zoom={}",
        graph.at_fit(),
        graph.zoom_label()
    );
    // The names shown at rest reach past the nodes' margin on the right.
    until("graph", "named", 5_000, || {
        let (asked, shown) = graph.serials();
        asked == shown && graph.at_fit()
    })
    .await;
    let (moved, named) = graph.names_kept();
    println!("bench graph named moved={moved} kept={named}");
}

/// The file the Info pane speaks for and the one the Outline pane lists.
fn spoken_for(app: &App) -> (String, Option<String>) {
    (app.sidebar.get()).map_or((String::new(), None), |sidebar| sidebar.spoken_for())
}

/// Where the keyboard is: in the graph's pane's find bar, on the graph, elsewhere, or nowhere.
fn keyboard(app: &App, graph: &GraphTab) -> &'static str {
    let bar = app
        .pane_of(&graph.page)
        .map(|pane| pane.find.widget().clone());
    match app.focused() {
        Some(focus) if bar.is_some_and(|bar| focus.is_ancestor(&bar)) => "bar",
        Some(focus) if focus.is_ancestor(&graph.page.child()) => "graph",
        Some(_) => "elsewhere",
        None => "none",
    }
}

/// Run the graph's menu command `action` and wait for its answer to be laid out.
async fn menu(app: &Rc<App>, graph: &GraphTab, action: &str) {
    let _ = WidgetExt::activate_action(&app.window, action, None);
    until("graph", action, 10_000, || graph.landed()).await;
}

async fn restored(app: &Rc<App>) {
    let Some(graph) = laid_out(app).await else {
        return;
    };
    println!(
        "bench graph session restored=true front={} roots={:?}",
        graph.front().unwrap_or_default(),
        graph.roots()
    );
    let saved = graph.saved();
    println!(
        "bench graph saved all={} unresolved={} tags={} images={} orphans={} arrows={}",
        saved.all,
        saved.shown.unresolved,
        saved.shown.tags,
        saved.shown.images,
        saved.shown.orphans,
        saved.arrows
    );
    // The graph brought to the front of its own pane, `a.md` in front of the other: Info and
    // Outline speak for `a.md` still.
    app.reveal_page(&graph.page);
    until("graph", "graph in front", 10_000, || {
        matches!(app.active_doc(), Some(Doc::Graph(_)))
    })
    .await;
    let (info, outline) = spoken_for(app);
    println!(
        "bench graph side panes info={info} outline={}",
        outline.unwrap_or_default()
    );
    if let Some(settings) = gtk::Settings::default() {
        settings.set_gtk_enable_animations(false);
    }
    app.open_path("lone.md");
    until("graph", "lone.md", 10_000, || {
        app.tab_for("lone.md").is_some()
    })
    .await;
    let _ = WidgetExt::activate_action(&app.window, "win.graph", None);
    until("graph", "still", 10_000, || {
        graph.roots() == ["lone.md"] && graph.laid_out()
    })
    .await;
    println!(
        "bench graph still roots={:?} nodes={:?} settled_at_once={}",
        graph.roots(),
        graph.nodes(),
        graph.frames() <= 2
    );
    let life = graph.worker_life();
    app.close_page(&graph.page);
    until("graph", "closed", 10_000, || app.graphs().is_empty()).await;
    drop(graph);
    let ended = until("graph", "worker", 10_000, || {
        life.as_ref().is_none_or(|life| life.upgrade().is_none())
    })
    .await
    .is_some();
    println!("bench graph closed worker_ended={ended}");
    // Shown again, it opens on the whole vault, though the session kept it local.
    let _ = WidgetExt::activate_action(&app.window, "win.graph", None);
    let Some(graph) = laid_out(app).await else {
        return;
    };
    println!(
        "bench graph reopened all={} front={} zoom={}",
        graph.all(),
        graph.front().unwrap_or_default(),
        graph.zoom_label()
    );
}

/// The window's graph once it shows a laid-out answer.
async fn laid_out(app: &Rc<App>) -> Option<Rc<GraphTab>> {
    let graph = until("graph", "graph", 10_000, || app.graphs().into_iter().next()).await?;
    until("graph", "laid out", 30_000, || graph.laid_out()).await?;
    Some(graph)
}

/// A case's budget (plan, 2026-11-21, the whole vault's tightened from its first run): the first
/// paint and a window frame's median, the worst gap in the main loop, and how many of the
/// layout's frames it settles in, two at most with animations off (where the nodes were placed,
/// then settled).
struct Budget {
    first_ms: Option<f64>,
    frame_ms: Option<f64>,
    worst_ms: f64,
    frames: Frames,
}

enum Frames {
    AtLeast(usize),
    AtMost(usize),
    Any,
}

/// `v`'s median, 90th percentile and longest, as `median/p90/max`; `-` for none.
fn spread(mut v: Vec<f64>) -> String {
    v.sort_by(f64::total_cmp);
    match v.len() {
        0 => "-".to_string(),
        n => format!(
            "{:.1}/{:.1}/{:.1}",
            v[n / 2],
            v[(n * 9 / 10).min(n - 1)],
            v[n - 1]
        ),
    }
}

/// `v`'s median, or `-1` for none.
fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v.get(v.len() / 2).copied().unwrap_or(-1.0)
}

/// What tells two answers apart: a hash of all of `part`, its order included.
fn digest(part: &accent_core::graph::Part) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    format!("{part:?}").hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

/// `ACCENT_BENCH_GRAPH=time`, on the generated vault: Show Graph over its best-linked note, which
/// opens on the whole vault (`open`), then Show Whole Vault unchecked, the graph round the note
/// (`local`, the tab open already), grown by the neighbour that adds the most (as a click grows
/// it, without the file's open), the whole vault again, then its tags shown and hidden again (300
/// tag nodes and their edges added, then removed),
/// then the local graph and the whole vault again with animations off, [`input`] while the local
/// graph and the whole vault build, and [`reactions`] over each once settled. Run it again with
/// `GDK_SCALE=2` for a 2× display, which every line names as `scale`.
///
/// First it prints what the vault's three answers cost on their worker and a digest of each, to
/// tell two builds' answers apart, and what the find bar's query of the best note's name costs
/// over the whole vault's graph, kept to its files as the tab keeps it, and how many files it
/// found (`vault`), and [`concurrent`]. Each case prints its nodes before
/// (`was`) and after, links, the first paint from the command (the first window frame presented
/// after a picture of what it shows went into a snapshot, `first_paint_ms`, and that snapshot,
/// `first_snapshot_ms`) and the part of it until the answer landed (`query_ms`), the settle, the
/// layout's frames, the canvas's snapshots (`snapshot_ms`), each window frame (`frame_ms`, its
/// frame clock's before-paint to after-paint: the layout's frame taken, layout, snapshot and
/// render), the worker's draws, the answer's landing on the main loop and the diff part of it, the
/// questions that went to the vault, the main loop's worst gap and busy time (`native::Beat`), the
/// main thread's CPU time and its wait for a CPU (`native::schedstat`), the RSS, how many times
/// the tab put its loading page up (`loading`, none while the answer lands within the graph's
/// grace), and whether that kept to the case's [`Budget`]. A spread is `median/p90/max`.
///
/// On AMCOMP (2026-11-22, main ede76acc, Xvfb, cairo, `nice -n 19`, load 6–10, five runs, the
/// medians): the vault answers round the note in 11 ms, grown in 16 and with the whole vault in
/// 113, and a search, the file tree and backlinks wait for none of them (54, 0.2 and 0.3 ms
/// meanwhile). Round the note (668 nodes, 1889 links) the first frame shows it 101 ms after Show
/// Graph (query 39), a window frame takes 9 ms and a draw 16 ms, and the worst gap, 115 ms, is the
/// opened note's highlighting (NOTEPAD, PERF). Grown (926, 3457) it shows in 72 ms. The whole
/// vault (7711, 48889) shows in 283 ms, its answer landing on the main loop in 1.3 ms with a worst
/// gap of 29 ms, and its tags (8017, 81193) shown or hidden again land in 4 ms. With animations
/// off round the note it shows in 45 ms, and the whole vault in 226 ms. At 2× (`GDK_SCALE=2`,
/// three runs) a draw takes three times as long (51 ms round the note, 278 for the whole vault)
/// and a window frame up to 75–98 ms. RSS stays at 270–310 MB. Since a still layout's pictures
/// share their links (2026-11-24, one run each, load 2–3), the pointer over a node of the settled
/// graph has its picture on screen in 27 ms round the note and in 37 ms for the whole vault
/// (35 and 129 before), drawn in 8 and 15 ms, and at 2× in 35 and 43 ms (43 and 255 before). The
/// keyboard's ring and another file in front show in 23–33 ms at 1×, in 32–46 ms at 2×. Since
/// Show Graph opens on the whole vault (2026-11-24, three runs each, load 2–3), it shows the vault
/// 260 ms after the command (query 167), where it showed the note's graph in 84 ms (query 25)
/// before, and unchecking Show Whole Vault shows the note's graph in 62 ms.
/// Drawn with cairo under Xvfb, so a frame costs more than a GL renderer's.
async fn time(app: &Rc<App>) {
    let Some(vault) = app.vault().cloned() else {
        return println!("bench graph time no_vault");
    };
    let shown = accent_core::graph::Shown::default();
    let part = work::off_thread("graph", move || vault.graph_all(shown)).await;
    let Some(Ok(part)) = part else {
        return println!("bench graph time no_graph");
    };
    let mut degree = vec![0; part.nodes.len()];
    for e in &part.edges {
        degree[e.from as usize] += 1;
        degree[e.to as usize] += 1;
    }
    let note = accent_core::graph::NodeKind::File(Some(accent_core::query::Doc::Note));
    let best = (part.nodes.iter().enumerate())
        .filter(|(_, n)| n.kind == note)
        .max_by_key(|(i, _)| degree[*i])
        .map(|(_, n)| n.key.clone());
    let Some(best) = best else {
        return println!("bench graph time no_note");
    };
    // The neighbour whose own neighbours add the most to the graph round `best`.
    let mut near = vec![Vec::new(); part.nodes.len()];
    for e in &part.edges {
        near[e.from as usize].push(e.to as usize);
        near[e.to as usize].push(e.from as usize);
    }
    let at = part.nodes.iter().position(|n| n.key == best).unwrap_or(0);
    let shown: std::collections::HashSet<usize> = near[at].iter().copied().chain([at]).collect();
    let adds = |j: usize| near[j].iter().filter(|k| !shown.contains(k)).count();
    let grow_by = (near[at].iter().copied())
        .filter(|&j| part.nodes[j].kind == note)
        .max_by_key(|&j| adds(j))
        .map(|j| part.nodes[j].key.clone());
    // What the vault's answers cost on their worker, which each first paint waits for, five times
    // each.
    let Some(vault) = app.vault().cloned() else {
        return;
    };
    let roots = vec![best.clone()];
    let grown_roots: Vec<String> = roots.iter().cloned().chain(grow_by.clone()).collect();
    let shown = accent_core::graph::Shown::default();
    // The find bar's query over the whole vault's graph: the best note's name, kept to the
    // graph's files as the tab keeps it.
    let word = accent_core::path::basename(&best);
    let word = word.split('.').next().unwrap_or(word).to_string();
    let files = part.nodes.iter();
    let files = files.filter(|n| matches!(n.kind, accent_core::graph::NodeKind::File(_)));
    let within: Vec<String> = files.map(|n| n.key.clone()).collect();
    let timed = work::off_thread("graph", move || {
        let timed = |f: &dyn Fn() -> String| {
            let mut ms = Vec::new();
            let mut answer = String::new();
            for _ in 0..5 {
                let t = Instant::now();
                answer = f();
                ms.push(ms_since(t));
            }
            (spread(ms), answer)
        };
        let around = timed(&|| match vault.graph_around(&roots, shown) {
            Ok(part) => digest(&part),
            Err(e) => format!("error:{e}"),
        });
        let grown = timed(&|| match vault.graph_around(&grown_roots, shown) {
            Ok(part) => digest(&part),
            Err(e) => format!("error:{e}"),
        });
        let all = timed(&|| match vault.graph_all(shown) {
            Ok(part) => digest(&part),
            Err(e) => format!("error:{e}"),
        });
        let find = timed(&|| match vault.search_files(&word, Some(within.clone())) {
            Ok(files) => files.len().to_string(),
            Err(e) => format!("error:{e}"),
        });
        // And with tags and images shown, once.
        let every = accent_core::graph::Shown {
            tags: true,
            images: true,
            ..shown
        };
        let tagged = match vault.graph_around(&grown_roots, every) {
            Ok(part) => digest(&part),
            Err(e) => format!("error:{e}"),
        };
        ([around, grown, all, find], tagged)
    })
    .await;
    if let Some(([around, grown, all, find], tagged)) = timed {
        println!(
            "bench graph vault scale={} around_ms={} grown_ms={} all_ms={} find_ms={} around={} \
             grown={} all={} grown_tagged={tagged} found={}",
            app.window.scale_factor(),
            around.0,
            grown.0,
            all.0,
            find.0,
            around.1,
            grown.1,
            all.1,
            find.1
        );
    }
    concurrent(app, &best).await;
    app.open_path(&best);
    until("graph", "note", 30_000, || app.tab_for(&best).is_some()).await;
    // The note's text view lays out and highlights in idle callbacks at first, holding the loop
    // up to ~190 ms (NOTEPAD, PERF): the graph is timed once that is done.
    glib::timeout_future(Duration::from_secs(2)).await;
    let budget = |first_ms, frame_ms, worst_ms, frames| Budget {
        first_ms,
        frame_ms,
        worst_ms,
        frames,
    };
    let all = || budget(Some(500.0), Some(16.0), 50.0, Frames::Any);
    measure(app, "open", all(), || {
        let _ = WidgetExt::activate_action(&app.window, "win.graph", None);
    })
    .await;
    let Some(graph) = app.graphs().into_iter().next() else {
        return;
    };
    let local = budget(Some(100.0), Some(4.0), 16.0, Frames::AtLeast(30));
    measure(app, "local", local, || command(app, "win.graph-all")).await;
    let grow = budget(None, Some(4.0), 16.0, Frames::AtLeast(15));
    if let Some(next) = grow_by {
        measure(app, "grow", grow, || app.bench_grow(&graph, &next)).await;
    }
    // Round the note afresh: Reset Graph's whole vault, unchecked before it lands.
    input(app, "settling", || {
        command(app, "win.graph-reset");
        command(app, "win.graph-all");
    })
    .await;
    measure(app, "all", all(), || command(app, "win.graph-all")).await;
    input(app, "vault", || command(app, "win.graph-reset")).await;
    measure(app, "all_tags", all(), || command(app, "win.graph-tags")).await;
    measure(app, "all_untagged", all(), || {
        command(app, "win.graph-tags")
    })
    .await;
    if let Some(settings) = gtk::Settings::default() {
        settings.set_gtk_enable_animations(false);
    }
    let still = budget(Some(100.0), None, 16.0, Frames::AtMost(2));
    measure(app, "local_still", still, || command(app, "win.graph-all")).await;
    reactions(app, "local").await;
    let still = budget(Some(500.0), None, 50.0, Frames::AtMost(2));
    measure(app, "all_still", still, || command(app, "win.graph-all")).await;
    reactions(app, "all").await;
}

/// `concurrent`: what the Search pane, the file tree and the backlinks of `best` wait while the
/// graph's question is on its way, each alone and then started 2 ms after the graph round `best`
/// or the whole vault's, five times each, as `median/p90/max` in ms.
async fn concurrent(app: &Rc<App>, best: &str) {
    let Some(vault) = app.vault().cloned() else {
        return;
    };
    let best = best.to_string();
    let lines = work::off_thread("graph", move || {
        let word = accent_core::path::basename(&best);
        let word = word.split('.').next().unwrap_or(word).to_string();
        let shown = accent_core::graph::Shown::default();
        let roots = vec![best.clone()];
        let calls: [(&str, &(dyn Fn() + Sync)); 3] = [
            ("search", &|| {
                let _ = vault.search(&word, 50, false);
            }),
            ("list", &|| {
                let _ = vault.list_dir("");
            }),
            ("backlinks", &|| {
                let _ = vault.backlinks(&best);
            }),
        ];
        let mut lines = Vec::new();
        for during in ["alone", "around", "all"] {
            let mut line = format!("bench graph concurrent {during}");
            for (name, call) in calls {
                let mut ms = Vec::new();
                for _ in 0..5 {
                    std::thread::scope(|s| {
                        match during {
                            "around" => {
                                s.spawn(|| vault.graph_around(&roots, shown));
                            }
                            "all" => {
                                s.spawn(|| vault.graph_all(shown));
                            }
                            _ => {}
                        }
                        if during != "alone" {
                            std::thread::sleep(Duration::from_millis(2));
                        }
                        let t = Instant::now();
                        call();
                        ms.push(ms_since(t));
                    });
                }
                line += &format!(" {name}_ms={}", spread(ms));
            }
            lines.push(line);
        }
        lines
    })
    .await;
    for line in lines.unwrap_or_default() {
        println!("{line}");
    }
}

/// `input`: `act`, a cold layout round the file in front or the whole vault, then once its answer
/// landed a pan, a zoom or the pointer over a node every 50 ms while it settles and draws, 30 in
/// all, so the inputs meet the same layout however fast the vault answered. Prints the main
/// loop's worst gap meanwhile, how long each input took to show (`shown_ms`, the next frame,
/// with the last picture moved and scaled), and how long until the worker's picture of it was
/// on screen (`drawn_ms`).
async fn input(app: &Rc<App>, phase: &str, act: impl FnOnce()) {
    let Some(graph) = app.graphs().into_iter().next() else {
        return;
    };
    let Some(clock) = graph.frame_clock() else {
        return;
    };
    let frames = Rc::new(RefCell::new(Vec::<(Instant, u64, u64)>::new()));
    let hook = clock.connect_after_paint({
        let (frames, graph) = (frames.clone(), graph.clone());
        move |_| {
            let (asked, shown) = graph.serials();
            frames.borrow_mut().push((Instant::now(), asked, shown));
        }
    });
    let beat = super::native::Beat::start();
    act();
    until("graph", "input landed", 30_000, || graph.landed()).await;
    let mut inputs = Vec::new();
    for k in 0..30 {
        glib::timeout_future(Duration::from_millis(50)).await;
        inputs.push(Instant::now());
        graph.bench_input(k);
    }
    glib::timeout_future(Duration::from_millis(500)).await;
    let (worst, _) = beat.stop();
    clock.disconnect(hook);
    let frames = frames.take();
    let (mut shown, mut drawn) = (Vec::new(), Vec::new());
    for &t in &inputs {
        let Some(&(at, asked, _)) = frames.iter().find(|f| f.0 > t) else {
            continue;
        };
        shown.push((at - t).as_secs_f64() * 1e3);
        if let Some(&(done, ..)) = frames.iter().find(|f| f.0 >= at && f.2 >= asked) {
            drawn.push((done - t).as_secs_f64() * 1e3);
        }
    }
    println!(
        "bench graph input {phase} scale={} inputs={} worst_ms={worst:.0} shown={} shown_ms={} \
         drawn={} drawn_ms={} nodes={}",
        app.window.scale_factor(),
        inputs.len(),
        shown.len(),
        spread(shown.clone()),
        drawn.len(),
        spread(drawn.clone()),
        graph.node_count()
    );
}

/// `react`: `act(k)` on the settled graph, `count` times, each once the last one's picture was on
/// screen, act `k` being of kind `kinds[k % kinds.len()]`: `hover` the pointer over one node after
/// another, `keys` an arrow moving the keyboard's ring with no node under the pointer, so the file
/// in front, the best-linked note, is lit, `front` another node made the file in front, and `pan`
/// a pan of the canvas each followed by the pointer over a node there (`panned`). Prints a line a
/// kind: how long until the worker's picture of each act was on screen (`drawn_ms`), how long the
/// worker took to draw the pictures that landed meanwhile and how many there were (`draw_ms`,
/// `draws`), the canvas's snapshots meanwhile (`snapshot_ms`), and the main loop's worst gap over
/// them all; an act that asks for no new picture, a node the pointer finds lit already say, is
/// left out.
async fn react(
    app: &Rc<App>,
    case: &str,
    kinds: &[&str],
    count: usize,
    act: impl Fn(&GraphTab, usize),
) {
    let Some(graph) = app.graphs().into_iter().next() else {
        return;
    };
    let Some(clock) = graph.frame_clock() else {
        return;
    };
    let frames = Rc::new(RefCell::new(Vec::<(Instant, u64)>::new()));
    let hook = clock.connect_after_paint({
        let (frames, graph) = (frames.clone(), graph.clone());
        move |_| {
            frames
                .borrow_mut()
                .push((Instant::now(), graph.serials().1))
        }
    });
    graph.take_draws();
    graph.take_paints();
    let beat = super::native::Beat::start();
    let mut drawn = vec![Vec::new(); kinds.len()];
    let mut draws = vec![Vec::new(); kinds.len()];
    let mut snapshots = vec![Vec::new(); kinds.len()];
    for k in 0..count {
        let kind = k % kinds.len();
        let before = graph.serials().0;
        let t = Instant::now();
        act(&graph, k);
        // The view is asked of the worker as the next frame is drawn.
        let mut asked = None;
        while asked.is_none() && t.elapsed() < Duration::from_millis(500) {
            glib::timeout_future(Duration::from_millis(1)).await;
            asked = Some(graph.serials().0).filter(|&s| s > before);
        }
        if let Some(asked) = asked {
            let shown = until("graph", "picture drawn", 5_000, || {
                (frames.borrow().iter())
                    .find(|f| f.0 > t && f.1 >= asked)
                    .map(|f| f.0)
            })
            .await;
            if let Some(at) = shown {
                drawn[kind].push((at - t).as_secs_f64() * 1e3);
            }
        }
        draws[kind].extend(graph.take_draws());
        snapshots[kind].extend(graph.take_paints());
    }
    let (worst, _) = beat.stop();
    clock.disconnect(hook);
    for (i, what) in kinds.iter().enumerate() {
        println!(
            "bench graph {what} {case} scale={} inputs={} drawn_ms={} draw_ms={} draws={} \
             snapshot_ms={} worst_ms={worst:.0} nodes={}",
            app.window.scale_factor(),
            drawn[i].len(),
            spread(drawn[i].clone()),
            spread(draws[i].clone()),
            draws[i].len(),
            spread(snapshots[i].clone()),
            graph.node_count()
        );
    }
}

/// [`react`]'s cases over the settled graph: the pointer, the keyboard's ring, the file in front,
/// put back after, and a pan before each move of the pointer, the graph fitted again after.
async fn reactions(app: &Rc<App>, case: &str) {
    react(app, case, &["hover"], 20, |graph, k| {
        graph.bench_input(3 * k + 2)
    })
    .await;
    let Some(graph) = app.graphs().into_iter().next() else {
        return;
    };
    // The pointer gone, the file in front is lit once the hovered node's linger is over.
    graph.bench_unhover();
    glib::timeout_future(Duration::from_millis(400)).await;
    let arrows = [
        gdk::Key::Right,
        gdk::Key::Down,
        gdk::Key::Left,
        gdk::Key::Up,
    ];
    react(app, case, &["keys"], 12, |graph, k| {
        graph.press_key(arrows[k % 4])
    })
    .await;
    let front = graph.front();
    react(app, case, &["front"], 6, |graph, k| {
        graph.bench_front(7 * k + 1)
    })
    .await;
    graph.bench_set_front(front);
    // Input 3j pans, input 3j + 2 puts the pointer over node 3j + 2.
    react(app, case, &["pan", "panned"], 16, |graph, k| {
        graph.bench_input(3 * k + 2 * (k % 2))
    })
    .await;
    graph.fit();
}

fn command(app: &App, action: &str) {
    let _ = WidgetExt::activate_action(&app.window, action, None);
}

/// One case: `act` run, then the graph's answer waited for until it is laid out, and timed. Each
/// of the window's frames is timed too, from its frame clock's before-paint to its after-paint
/// (the layout's frame taken, layout, snapshot and render), the first three of the whole vault's
/// printed as they come, since one can take long.
async fn measure(app: &Rc<App>, case: &str, budget: Budget, act: impl FnOnce()) {
    let (was, asked) = match app.graphs().first() {
        Some(graph) => {
            graph.take_paints();
            graph.take_draws();
            graph.take_landing_ms();
            (graph.node_count(), graph.questions())
        }
        None => (0, 0),
    };
    println!("bench graph {case} start");
    let loading = crate::loading::SHOWN.load(std::sync::atomic::Ordering::Relaxed);
    let beat = super::native::Beat::start();
    let cpu = super::native::schedstat();
    let t = Instant::now();
    act();
    // The command itself, on the main loop: a new tab and the window's syncs for the first.
    let act_ms = ms_since(t);
    let frame_ms = Rc::new(RefCell::new(Vec::new()));
    // The first frame presented once a picture of what is shown went into a snapshot.
    let first = Rc::new(Cell::new(None::<f64>));
    let mut hooked = None;
    let settled = loop {
        let graph = app.graphs().into_iter().next();
        if let Some(graph) = &graph {
            if hooked.is_none()
                && let Some(clock) = graph.frame_clock()
            {
                let start = Rc::new(Cell::new(None::<Instant>));
                let before = clock.connect_before_paint({
                    let start = start.clone();
                    move |_| start.set(Some(Instant::now()))
                });
                let (frames, case) = (frame_ms.clone(), case.to_string());
                let (first, shown) = (first.clone(), Rc::downgrade(graph));
                let after = clock.connect_after_paint(move |_| {
                    let drawn = (shown.upgrade()).and_then(|g| g.shown_at());
                    if first.get().is_none() && drawn.is_some_and(|at| at > t) {
                        first.set(Some(ms_since(t)));
                    }
                    if let Some(t) = start.take() {
                        let mut frames = frames.borrow_mut();
                        frames.push(ms_since(t));
                        if matches!(case.as_str(), "open" | "all") && frames.len() <= 3 {
                            println!(
                                "bench graph {case} frame={} frame_ms={:.0}",
                                frames.len(),
                                ms_since(t)
                            );
                        }
                    }
                });
                hooked = Some((clock, before, after));
            }
            if graph.laid_out() && first.get().is_some() {
                break Some(ms_since(t));
            }
        }
        if t.elapsed() > Duration::from_secs(120) {
            break None;
        }
        glib::timeout_future(Duration::from_millis(1)).await;
    };
    let (worst, busy) = beat.stop();
    let used = super::native::schedstat();
    let (cpu, wait) = (used.0 - cpu.0, used.1 - cpu.1);
    if let Some((clock, before, after)) = hooked {
        clock.disconnect(before);
        clock.disconnect(after);
    }
    let Some(graph) = app.graphs().into_iter().next() else {
        return;
    };
    let snapshots = graph.take_paints();
    let draws = graph.take_draws();
    let frames_ms = frame_ms.take();
    let frame_median = median(frames_ms.clone());
    let since = |at: Option<Instant>| at.map_or(-1.0, |at| (at - t).as_secs_f64() * 1000.0);
    // The first paint split into the vault's answer landing and the rest, its first picture.
    let query_ms = since(graph.landed_at());
    let first_snapshot_ms = since(graph.shown_at().filter(|&at| at > t));
    let (landing_ms, diff_ms) = graph.take_landing_ms();
    let frames = graph.frames();
    let first = first.get();
    let ok = settled.is_some()
        && budget
            .first_ms
            .is_none_or(|ms| first.is_some_and(|f| f <= ms))
        && budget.frame_ms.is_none_or(|ms| frame_median <= ms)
        && worst <= budget.worst_ms
        && match budget.frames {
            Frames::AtLeast(n) => frames >= n,
            Frames::AtMost(n) => frames <= n,
            Frames::Any => true,
        };
    println!(
        "bench graph {case} scale={} was={was} nodes={} links={} first_paint_ms={:.0} \
         first_snapshot_ms={first_snapshot_ms:.0} query_ms={query_ms:.0} settle_ms={:.0} \
         frames={frames} snapshot_ms={} frame_ms={} draw_ms={} draws={} act_ms={act_ms:.0} \
         landing_ms={landing_ms:.1} diff_ms={diff_ms:.1} queries={} worst_ms={worst:.0} \
         busy_ms={busy:.0} cpu_ms={cpu:.0} wait_ms={wait:.0} rss_mb={} loading={} budget={}",
        app.window.scale_factor(),
        graph.node_count(),
        graph.links(),
        first.unwrap_or(-1.0),
        settled.unwrap_or(-1.0),
        spread(snapshots),
        spread(frames_ms),
        spread(draws.clone()),
        draws.len(),
        graph.questions() - asked,
        super::notebook::rss_mb(),
        crate::loading::SHOWN.load(std::sync::atomic::Ordering::Relaxed) - loading,
        if ok { "ok" } else { "over" }
    );
}

//! `ACCENT_BENCH_NOTEBOOK=<ipynb>,<marimo .py>,<long ipynb>`: the notebook tab on the generated
//! vault's `Notebooks/` (a copy under /tmp: it saves). It prints how the first notebook's outputs
//! show, an edit of each kind with its undo and the save that follows, the view kept still by a
//! click and following the arrows, the marimo notebook kept as written, the long notebook's open
//! time, memory and editors built, the view kept still as more are built above what shows, its
//! outputs built as they near the view in the place of placeholders as tall, what a zoom keeps
//! still, a presented notebook's read-only and rendered, its preview tab, an operator one cell
//! declares typeset in another and in a LaTeX output, and a notebook of its own written beside them
//! taking a text tab's editing chords, occurrences, heading markers, spelling and links in its
//! cells. All under Dark, which recolours the pictures.
//! `ACCENT_BENCH_NOTEBOOK_SHOT=<png>` adds a picture of the window with the first notebook open,
//! and of the long one presented and in its preview tab, for looking at rather than asserting on.

use super::*;
use crate::notebook::NotebookTab;
use accent_core::notebook::Edit;

pub(super) fn bench_notebook(app: &Rc<App>, arg: &str) {
    if let Some((rel, dir)) = arg.strip_prefix("look:").and_then(|a| a.split_once(':')) {
        let (app, rel, dir) = (app.clone(), rel.to_string(), PathBuf::from(dir));
        glib::spawn_future_local(async move {
            look_drill(&app, &rel, &dir).await;
            bench_quit(&app);
        });
        return;
    }
    scratch_only(app, "ACCENT_BENCH_NOTEBOOK");
    if let Some(rel) = arg.strip_prefix("focus:") {
        let (app, rel) = (app.clone(), rel.to_string());
        glib::spawn_future_local(async move {
            focus_drill(&app, &rel).await;
            bench_quit(&app);
        });
        return;
    }
    let rels: Vec<String> = arg.split(',').map(str::to_string).collect();
    let [ipynb, marimo, big] = &rels[..] else {
        eprintln!("ACCENT_BENCH_NOTEBOOK=<ipynb>,<marimo .py>,<long ipynb>");
        return bench_quit(app);
    };
    let (app, ipynb, marimo, big) = (app.clone(), ipynb.clone(), marimo.clone(), big.clone());
    glib::spawn_future_local(async move {
        crate::theme::apply(accent_core::config::Theme::Dark);
        app.restyle_all();
        open_drill(&app, &ipynb).await;
        edit_drill(&app, &ipynb).await;
        scroll_drill(&app).await;
        find_drill(&app, &ipynb).await;
        hit_drill(&app, &ipynb, &marimo).await;
        outline_drill(&app, &ipynb, &marimo).await;
        marimo_drill(&app, &marimo).await;
        big_drill(&app, &big).await;
        lazy_drill(&app, &big).await;
        zoom_drill(&app, &big).await;
        present_drill(&app).await;
        text_drill(&app, &ipynb, &marimo).await;
        parity_drill(&app, &marimo).await;
        bench_quit(&app);
    });
}

/// Open `rel`, the time until its tab is there.
async fn opened(app: &Rc<App>, rel: &str) -> Option<(Rc<NotebookTab>, f64)> {
    let (t, what) = (Instant::now(), format!("tab {rel}"));
    app.open_path(rel);
    let tab = || app.doc_for(rel).and_then(|d| d.notebook().cloned());
    let Some(tab) = until_every("notebook", &what, 1000, 5, First::Look, tab).await else {
        println!("bench notebook no_tab {rel}");
        return None;
    };
    Some((tab, ms_since(t)))
}

async fn open_drill(app: &Rc<App>, rel: &str) {
    let Some((tab, ms)) = opened(app, rel).await else {
        return;
    };
    // Outputs are built as their cells near the view: shown down to the end once laid out, so all
    // of them are.
    for n in [10_000, 0] {
        glib::timeout_future(Duration::from_millis(300)).await;
        tab.bench_scroll(n);
    }
    // The pictures decode on workers: given the time they take.
    until_every("notebook", "recoloured", 5000, 100, First::Sleep, || {
        let (_, _, _, c) = tab.counts();
        c.recoloured == c.pictures
    })
    .await;
    // A picture a screen at a time down the notebook: `<png>`, then `-1.png`, `-2.png`, ….
    if let Ok(path) = std::env::var("ACCENT_BENCH_NOTEBOOK_SHOT") {
        let mut shots = 0;
        for n in 0..8 {
            tab.bench_scroll(n);
            glib::timeout_future(Duration::from_millis(300)).await;
            pumped().await;
            let path = match n {
                0 => path.clone(),
                n => path.replace(".png", &format!("-{n}.png")),
            };
            shots += usize::from(super::diagram::shoot(
                app.window.upcast_ref(),
                std::path::Path::new(&path),
            ));
        }
        tab.bench_scroll(0);
        println!("bench notebook shot {shots}");
    }
    let (code, markdown, outputs, c) = tab.counts();
    println!(
        "bench notebook open cells={} code={code} markdown={markdown} outputs={outputs} \
         pictures={} recoloured={} tables={} latex={}/{} ansi={} placeholders={} ms={ms:.0}",
        tab.cell_count(),
        c.pictures,
        c.recoloured,
        c.tables,
        c.typeset,
        c.latex,
        c.ansi,
        c.placeholders,
    );
}

/// One edit of each kind on `rel`, one undone, then saved: every cell no edit touched is in the
/// file as it was.
async fn edit_drill(app: &Rc<App>, rel: &str) {
    let Some(tab) = app.active_notebook() else {
        return;
    };
    let before = std::fs::read_to_string(app.root().join(rel)).unwrap_or_default();
    let cells = tab.cell_count();
    let source = tab.bench_source(1);
    // Typed a key at a time, one word is one step back and one forward again.
    tab.bench_type(1, "\n#done");
    let typed = tab.bench_source(1) == format!("{source}\n#done");
    tab.undo();
    let typed = typed && tab.bench_source(1) == format!("{source}\n");
    tab.redo();
    let typed = typed && tab.bench_source(1) == format!("{source}\n#done");
    tab.bench_select(1);
    tab.insert(accent_core::notebook::Kind::Markdown, true);
    let inserted = tab.cell_count() == cells + 1;
    tab.bench_select(4);
    let moving = tab.bench_source(4);
    tab.move_cell(false);
    let moved = tab.bench_source(3) == moving;
    tab.bench_select(5);
    tab.delete();
    let deleted = tab.cell_count() == cells;
    tab.undo();
    let undone = tab.cell_count() == cells + 1;
    let dirty = tab.save.modified.get();
    // The arrows run on from one cell into the next, a markdown cell's and a code cell's alike.
    let steps = [
        tab.bench_step(0, true) == Some(1),
        tab.bench_step(1, true) == Some(2),
        tab.bench_step(2, false) == Some(1),
    ];
    println!(
        "bench notebook keys down={} up={}",
        u8::from(steps[0] && steps[1]),
        u8::from(steps[2])
    );
    let saved = app.flush_model(&tab).is_ok() && !tab.save.modified.get();
    let after = std::fs::read_to_string(app.root().join(rel)).unwrap_or_default();
    println!(
        "bench notebook edit typed={} inserted={} moved={} deleted={} undone={} dirty={} \
         saved={} untouched_equal={}",
        u8::from(typed),
        u8::from(inserted),
        u8::from(moved),
        u8::from(deleted),
        u8::from(undone),
        u8::from(dirty),
        u8::from(saved),
        // All but the one typed into: a move leaves a cell's bytes as they were.
        u8::from(untouched(&before, &after) == cells - 1),
    );
}

/// A click on a cell's line half under the view's bottom edge leaves the view where it is, and
/// Down from the last line in sight brings the next cell's caret in by the notebook's margin.
async fn scroll_drill(app: &Rc<App>) {
    let Some(tab) = app.active_notebook() else {
        return;
    };
    // Cell 7 built and laid out, the keyboard then in another cell.
    tab.bench_select(7);
    glib::timeout_future(Duration::from_millis(300)).await;
    tab.bench_select(2);
    glib::timeout_future(Duration::from_millis(300)).await;
    let before = tab.bench_click(7);
    // Longer than GtkViewport's scroll to a focused widget takes to play out.
    glib::timeout_future(Duration::from_millis(500)).await;
    let still = before.is_some_and(|b| (tab.bench_scrolled() - b).abs() < 0.5);
    tab.bench_down_at_edge(9);
    glib::timeout_future(Duration::from_millis(300)).await;
    let below = tab.bench_caret_above_edge().unwrap_or(-1.0);
    println!(
        "bench notebook scroll click_still={} down_margin={below:.0}",
        u8::from(still)
    );
}

/// The pane's find bar over the notebook: the readout as it steps, the count against core's over
/// the saved file, a regular expression anchored at each cell's start, a query that does not
/// compile, Replace and Replace All each undone in one step, and Go to Cell.
async fn find_drill(app: &Rc<App>, rel: &str) {
    use crate::find::Mode;
    let Some(tab) = app.active_notebook() else {
        return;
    };
    let text = std::fs::read_to_string(app.root().join(rel)).unwrap_or_default();
    let expected = |query: &str, regex: bool| -> usize {
        let options = accent_core::search::Options {
            regex,
            ..Default::default()
        };
        let re = accent_core::search::pattern(query, options);
        let (Ok(re), Ok(nb)) = (re, accent_core::notebook::read(rel, &text)) else {
            return 0;
        };
        nb.cells()
            .iter()
            .map(|c| re.find_iter(c.source()).count())
            .sum()
    };
    // The query box searches 150 ms after the last change.
    let settle = || glib::timeout_future(Duration::from_millis(300));
    let sources = |tab: &Rc<NotebookTab>| -> Vec<String> {
        (0..tab.cell_count()).map(|n| tab.bench_source(n)).collect()
    };
    let bar = app.pane().find.clone();
    // The caret at the top and the view at the bottom: the first match is scrolled to with the
    // keyboard in the bar.
    tab.goto_cell(0);
    settle().await;
    tab.bench_scroll(10_000);
    settle().await;
    bar.open(Mode::Find);
    bar.query_box().set_text("fidelity");
    settle().await;
    let count = tab.bench_found().0;
    let readout = bar.readout().0;
    let shown = tab.bench_caret_shown();
    bar.step(true);
    let next = bar.readout().0;
    let [_, _, regex] = bar.toggles();
    let regex_shown = regex.is_visible();
    regex.set_active(true);
    bar.query_box().set_text("^import");
    settle().await;
    let anchored = tab.bench_found().0;
    bar.query_box().set_text("(");
    settle().await;
    let invalid = bar.readout() == ("Invalid pattern".to_string(), true);
    regex.set_active(false);
    bar.query_box().set_text("fidelity");
    settle().await;
    let before = sources(&tab);
    tab.replace("kettle", false);
    let one = tab.bench_found().0 == count - 1;
    tab.undo();
    let one = one && sources(&tab) == before;
    bar.replace_box().set_text("kettle");
    bar.press_replace_all();
    let replaced: usize = sources(&tab)
        .iter()
        .map(|s| s.matches("kettle").count())
        .sum();
    let left = tab.bench_found().0;
    tab.undo();
    let undone = sources(&tab) == before;
    bar.open(Mode::Goto);
    let cells = bar.line_box().placeholder_text().unwrap_or_default();
    bar.line_box().set_text("5");
    bar.line_box().emit_activate();
    let goto = tab.bench_found().1;
    println!(
        "bench notebook find query=fidelity count={count} expected={} readout={readout:?} \
         shown={} next={next:?} regex={anchored}/{} regex_toggle={} invalid={} replace_one={} \
         replace_all={replaced} left={left} one_undo={} goto={cells}:{}",
        expected("fidelity", false),
        u8::from(shown),
        expected("^import", true),
        u8::from(regex_shown),
        u8::from(invalid),
        u8::from(one),
        u8::from(undone),
        goto.map_or(-1, |n| n as i64),
    );
}

/// A search hit in each kind of notebook lands on its cell with the match selected: the open
/// `.ipynb`'s and a closed copy's from the index, and the closed marimo notebook's from its file,
/// none with a toast (it used to say a notebook is no text file).
async fn hit_drill(app: &Rc<App>, ipynb: &str, marimo: &str) {
    let copy = "Notebooks/hit.ipynb";
    let toasted = app.toasted.get();
    let _ = std::fs::copy(app.root().join(ipynb), app.root().join(copy));
    until("notebook", "reconciled", super::files::WAIT, || {
        app.reconciled.get()
    })
    .await;
    let indexed = |rel: &str| {
        let hits = app.vault()?.search("binomial", 20, false).ok()?;
        hits.into_iter().find(|h| h.rel_path == rel)?.at
    };
    // The copy is the watcher's to index, a moment after the walk.
    until("notebook", "copy indexed", 5000, || indexed(copy).is_some()).await;
    let text = std::fs::read_to_string(app.root().join(marimo)).unwrap_or_default();
    let marimo_at = text
        .find("best_amplitude")
        .map(|at| at..at + "best_amplitude".len());
    let mut landed = Vec::new();
    for (rel, at) in [
        (ipynb, indexed(ipynb)),
        (copy, indexed(copy)),
        (marimo, marimo_at),
    ] {
        if rel == copy {
            if let Some(sidebar) = app.sidebar.get() {
                sidebar.show_pane("search");
                sidebar.set_search_text("binomial");
                until_every("notebook", "hit row", 2000, 20, First::Look, || {
                    sidebar
                        .search_state()
                        .1
                        .iter()
                        .any(|row| row == "hit.ipynb")
                })
                .await;
                if let (Some(view), Some(row)) = (
                    sidebar.search_view(),
                    sidebar
                        .search_state()
                        .1
                        .iter()
                        .position(|row| row == "hit.ipynb"),
                ) {
                    view.emit_by_name::<()>("activate", &[&(row as u32)]);
                }
            }
        } else if let Some(at) = at {
            app.open_note_at(rel, Some(sidebar::Target::Range(at, None)));
        }
        let what = format!("hit tab {rel}");
        let tab = until_every("notebook", &what, 2000, 20, First::Look, || {
            app.doc_for(rel).and_then(|d| d.notebook().cloned())
        })
        .await;
        glib::timeout_future(Duration::from_millis(300)).await;
        let (_, cell, selected) = tab.map(|tab| tab.bench_found()).unwrap_or_default();
        landed.push(format!("{}:{selected}", cell.map_or(-1, |n| n as i64)));
    }
    let quiet = app.toasted.get() == toasted;
    println!(
        "bench notebook hit ipynb={} closed={} marimo={} quiet={}",
        landed[0],
        landed[1],
        landed[2],
        u8::from(quiet)
    );
}

/// The Outline of each notebook, the heading the caret is under, and a row's jump back up to it.
async fn outline_drill(app: &Rc<App>, ipynb: &str, marimo: &str) {
    let Some(sidebar) = app.sidebar.get() else {
        return;
    };
    app.show_pane("outline");
    // The marimo notebook first, so the `.ipynb` is the one in front after.
    let mut first = Vec::new();
    for rel in [marimo, ipynb] {
        if let Some(doc) = app.doc_for(rel) {
            app.reveal_page(doc.page());
        }
        glib::timeout_future(Duration::from_millis(300)).await;
        first.push(
            sidebar
                .outline_lines(None)
                .first()
                .cloned()
                .unwrap_or_default(),
        );
    }
    let Some(tab) = app.active_notebook() else {
        return;
    };
    tab.bench_select(5);
    let (follow, _) = tab.outline_row();
    tab.bench_scroll(10_000);
    glib::timeout_future(Duration::from_millis(300)).await;
    let low = tab.bench_scrolled();
    sidebar.outline_lines(Some(0));
    glib::timeout_future(Duration::from_millis(300)).await;
    let jumped =
        tab.bench_found().1 == Some(0) && tab.bench_scrolled() < low && tab.bench_caret_shown();
    println!(
        "bench notebook outline ipynb={:?} marimo={:?} follow={} jumped={}",
        first[1],
        first[0],
        follow.map_or(-1, |n| n as i64),
        u8::from(jumped)
    );
}

/// How many of `before`'s cells are in `after` byte for byte.
fn untouched(before: &str, after: &str) -> usize {
    use serde_json::value::RawValue;
    let cells = |text| -> Option<Vec<&str>> {
        let doc: std::collections::HashMap<String, &RawValue> = serde_json::from_str(text).ok()?;
        let cells: Vec<&RawValue> = serde_json::from_str(doc.get("cells")?.get()).ok()?;
        Some(cells.into_iter().map(RawValue::get).collect())
    };
    let (Some(before), Some(after)) = (cells(before), cells(after)) else {
        return 0;
    };
    before.iter().filter(|c| after.contains(c)).count()
}

/// The marimo notebook: its cells, and its header written back as it was after an edit.
async fn marimo_drill(app: &Rc<App>, rel: &str) {
    let Some((tab, _)) = opened(app, rel).await else {
        return;
    };
    let before = std::fs::read_to_string(app.root().join(rel)).unwrap_or_default();
    let (_, markdown, _, _) = tab.counts();
    tab.bench_type(3, "\n");
    let _ = app.flush_model(&tab);
    let after = std::fs::read_to_string(app.root().join(rel)).unwrap_or_default();
    let header = before.split("\n\n\n").next().unwrap_or_default();
    println!(
        "bench notebook marimo cells={} markdown={markdown} header_kept={}",
        tab.cell_count(),
        u8::from(!header.is_empty() && after.starts_with(header) && after != before),
    );
}

/// The long notebook's open time, and what the process holds once it is open.
async fn big_drill(app: &Rc<App>, rel: &str) {
    let before = rss_mb();
    let t = Instant::now();
    let Some((tab, ms)) = opened(app, rel).await else {
        return;
    };
    // Laid out and drawn: the end of the first frame painted after the tab is there.
    let drawn = Rc::new(Cell::new(None));
    if let Some(clock) = app.window.frame_clock() {
        let (seen, handler) = (drawn.clone(), Rc::new(Cell::new(None)));
        let id = clock.connect_after_paint({
            let handler = handler.clone();
            move |clock| {
                if let Some(id) = handler.take() {
                    clock.disconnect(id);
                }
                seen.set(Some(ms_since(t)));
            }
        });
        handler.set(Some(id));
        clock.request_phase(gdk::FrameClockPhase::PAINT);
    }
    until_every("notebook", "big drawn", 2000, 5, First::Look, || {
        drawn.get().is_some()
    })
    .await;
    glib::timeout_future(Duration::from_millis(500)).await;
    let after = rss_mb();
    let built = tab.bench_built();
    // Scrolled to the end and back up half a screen at a time, the cell at the top of the view
    // moves with the scroll and no further, as the editors above it are built on the way.
    tab.bench_scroll(10_000);
    glib::timeout_future(Duration::from_millis(300)).await;
    let mut drift: f64 = 0.0;
    for _ in 0..12 {
        let Some((n, y)) = tab.bench_top_cell() else {
            break;
        };
        let up = tab.bench_scroll_by(-0.5);
        glib::timeout_future(Duration::from_millis(150)).await;
        if let Some(moved) = tab.bench_cell_y(n) {
            drift = drift.max((moved - y - up).abs());
        }
    }
    println!(
        "bench notebook big cells={} built={built} open_ms={ms:.0} drawn_ms={:.0} rss_mb={after} \
         grew_mb={}",
        tab.cell_count(),
        drawn.get().unwrap_or_default(),
        after.saturating_sub(before),
    );
    println!(
        "bench notebook anchor built={} drift_px={drift:.0}",
        tab.bench_built() - built
    );
}

/// How narrow the window is made, so the long notebook's text wraps.
const NARROW: i32 = 560;

/// The long notebook's outputs are built as their cells near the view, in the place of
/// placeholders as tall as their text will wrap and their pictures show: how far those were off,
/// and how still the scroll's range and what shows keep as they are built. Scrolled through a
/// screen at a time at the window's width and at a narrow one, jumped to the end and back,
/// narrowed and widened while scrolled, Find landing in a cell nothing was built for, and a cell
/// run far below the view and one far above it.
async fn lazy_drill(app: &Rc<App>, rel: &str) {
    let (width, height) = (app.window.default_width(), app.window.default_height());
    for w in [width, NARROW] {
        resized(app, w, height).await;
        let Some(tab) = reopened(app, rel).await else {
            return;
        };
        let (built, off, step, range, drift, (code, markdown)) = sweep(&tab).await;
        println!(
            "bench notebook lazy sweep width={} built={built} off_px={off} \
             code_off_px={code} markdown_off_px={markdown} \
             range_step_px={step:.0} range_px={range:.0} drift_px={drift:.0}",
            app.window.width()
        );
    }
    // Placeholders as tall as their outputs at another zoom too, pictures scaled with the text,
    // and their headings' marks wider than the room they hang in.
    app.set_zoom(2.0);
    for w in [width, NARROW] {
        resized(app, w, height).await;
        if let Some(tab) = reopened(app, rel).await {
            let (built, off, .., (code, markdown)) = sweep(&tab).await;
            println!(
                "bench notebook lazy sweep zoom=200 width={} built={built} off_px={off} \
                 code_off_px={code} markdown_off_px={markdown}",
                app.window.width()
            );
        }
    }
    resized(app, width, height).await;
    app.set_zoom(1.0);

    let Some(tab) = reopened(app, rel).await else {
        return;
    };
    let upper = tab.bench_range().0;
    tab.bench_scroll(10_000);
    glib::timeout_future(Duration::from_millis(300)).await;
    let (now, page) = tab.bench_range();
    let at_end = tab.bench_scrolled() + page >= now - 1.0;
    tab.bench_scroll(0);
    glib::timeout_future(Duration::from_millis(300)).await;
    let back = tab.bench_scrolled() == 0.0 && tab.bench_top_cell().is_some_and(|(n, _)| n == 0);
    println!(
        "bench notebook lazy far at_end={} range_px={:.0} back={}",
        u8::from(at_end),
        (now - upper).abs(),
        u8::from(back)
    );

    tab.bench_scroll(12);
    glib::timeout_future(Duration::from_millis(300)).await;
    let mut moved = Vec::new();
    for w in [NARROW, width] {
        let Some((n, y)) = tab.bench_top_cell() else {
            break;
        };
        resized(app, w, height).await;
        glib::timeout_future(Duration::from_millis(300)).await;
        moved.push(tab.bench_cell_y(n).map_or(-1.0, |now| (now - y).abs()));
    }
    println!(
        "bench notebook lazy resize narrowed_px={:.0} widened_px={:.0}",
        moved.first().unwrap_or(&-1.0),
        moved.get(1).unwrap_or(&-1.0)
    );

    // Cell 241 is a code cell with a picture, far below the top.
    let far = 241;
    let Some(tab) = reopened(app, rel).await else {
        return;
    };
    let bar = app.pane().find.clone();
    bar.open(crate::find::Mode::Find);
    bar.query_box().set_text(&format!("x{far} = {far}"));
    glib::timeout_future(Duration::from_millis(300)).await;
    let (shown, y) = (tab.bench_caret_shown(), tab.bench_caret_y());
    glib::timeout_future(Duration::from_millis(500)).await;
    let moved = match (y, tab.bench_caret_y()) {
        (Some(was), Some(now)) => (now - was).abs(),
        _ => -1.0,
    };
    let built = tab.bench_outputs().get(far).is_some_and(|(held, _)| !held);
    bar.close();
    println!(
        "bench notebook lazy find shown={} moved_px={moved:.0} built={}",
        u8::from(shown),
        u8::from(built)
    );

    let kernel = std::process::Command::new("python3")
        .args(["-c", "import ipykernel"])
        .output()
        .is_ok_and(|out| out.status.success());
    if !kernel {
        return println!("bench notebook lazy run skipped: no ipykernel");
    }
    let Some(tab) = reopened(app, rel).await else {
        return;
    };
    let run = |n: usize| {
        tab.bench_pick(n);
        let _ = WidgetExt::activate_action(&app.window, "win.notebook-run-cell", None);
    };
    run(far);
    if !super::kernel::done(app, &tab, "far run").await {
        return;
    }
    let still = tab.bench_scrolled() == 0.0 && tab.bench_top_cell().is_some_and(|(n, _)| n == 0);
    let held = tab.bench_outputs().get(far).is_some_and(|(held, _)| *held);
    tab.bench_select(far);
    glib::timeout_future(Duration::from_millis(500)).await;
    let (count, outputs, shown) = tab.bench_cell(far).unwrap_or_default();
    // Cell 1's picture goes with its run, far above what shows.
    let top = tab.bench_top_cell();
    run(1);
    if !super::kernel::done(app, &tab, "run above").await {
        return;
    }
    glib::timeout_future(Duration::from_millis(300)).await;
    let above = top
        .and_then(|(n, y)| Some((tab.bench_cell_y(n)? - y).abs()))
        .unwrap_or(-1.0);
    app.stop_kernel(&tab);
    println!(
        "bench notebook lazy run still={} held={} count={count} shown={shown}/{} \
         above_drift_px={above:.0}",
        u8::from(still),
        u8::from(held),
        outputs.len()
    );
}

/// What a zoom keeps where the reader was looking in the long notebook: a chord the text at the
/// top of the view and a wheel notch the text under the pointer, in and out, and a chord a picture
/// at the top. How far each moved in the view once the cells had taken their new heights.
async fn zoom_drill(app: &Rc<App>, rel: &str) {
    let Some(tab) = reopened(app, rel).await else {
        return;
    };
    let page = tab.bench_range().1;
    // Cell 31 is a code cell of two lines, its outputs a line of text and a picture: its second
    // line, which does not wrap.
    let second = tab
        .bench_source(31)
        .find('\n')
        .map_or(0, |at| at as i32 + 1);
    let text = || tab.bench_line(31, second);
    for (how, at) in [("chord", 0.0), ("wheel", page / 2.0)] {
        for out in [false, true] {
            let drift = kept(&tab, at, &text, || match how {
                "chord" => {
                    let name = if out { "win.zoom-out" } else { "win.zoom-in" };
                    let _ = WidgetExt::activate_action(&app.window, name, None);
                }
                _ => tab.bench_wheel_zoom(at, out),
            })
            .await;
            let way = if out { "out" } else { "in" };
            println!("bench notebook zoom {how} {way} text drift_px={drift:.1}");
        }
    }
    // Cell 31's second output is a picture.
    if let Some(picture) = tab.bench_output_widget(31, 1) {
        let part = || tab.bench_bounds(&picture);
        let drift = kept(&tab, 0.0, &part, || {
            let _ = WidgetExt::activate_action(&app.window, "win.zoom-in", None);
        })
        .await;
        println!("bench notebook zoom chord in picture drift_px={drift:.1}");
    }
    app.set_zoom(1.0);
}

/// How far the point `at` down the view was in what `place` reads moved once `zoom` has settled:
/// `place` reads the top and the height of a line or of a part of a cell in the view, and its
/// middle is brought to `at` first.
async fn kept(
    tab: &Rc<NotebookTab>,
    at: f64,
    place: &dyn Fn() -> Option<(f64, f64)>,
    zoom: impl FnOnce(),
) -> f64 {
    let page = tab.bench_range().1;
    // Twice: the cells built around it on the way take their heights.
    for _ in 0..2 {
        let Some((top, height)) = place() else {
            return f64::NAN;
        };
        tab.bench_scroll_by((top + height / 2.0 - at) / page);
        settled(tab, "zoom", place).await;
    }
    let Some((top, height)) = place() else {
        return f64::NAN;
    };
    let down = (at - top) / height;
    zoom();
    settled(tab, "zoom", place).await;
    place().map_or(f64::NAN, |(top, height)| top + down * height - at)
}

/// Until the notebook has taken the heights a change gave its cells: its height, its scroll and
/// what `place` reads the same over five looks 50 ms apart, for five seconds at most, past which
/// `bench notebook <what> unsettled` says so.
async fn settled(tab: &Rc<NotebookTab>, what: &str, place: &dyn Fn() -> Option<(f64, f64)>) {
    let look = || (tab.bench_range().0, tab.bench_scrolled(), place());
    let (mut last, mut same) = (look(), 0);
    for _ in 0..100 {
        glib::timeout_future(Duration::from_millis(50)).await;
        let now = look();
        same = if now == last { same + 1 } else { 0 };
        last = now;
        if same == 5 {
            return;
        }
    }
    println!("bench notebook {what} unsettled");
}

/// The window made `w` by `h`, once the X server has resized it.
async fn resized(app: &Rc<App>, w: i32, h: i32) {
    let before = app.window.width();
    app.window.set_default_size(w, h);
    for _ in 0..40 {
        glib::timeout_future(Duration::from_millis(50)).await;
        if app.window.width() != before {
            break;
        }
    }
}

/// `rel` closed and opened again, so nothing is built but what shows, and settled: a loaded
/// machine may still be laying its cells out at the window's new width after half a second.
async fn reopened(app: &Rc<App>, rel: &str) -> Option<Rc<NotebookTab>> {
    if let Some(doc) = app.doc_for(rel) {
        app.close_page(&doc.page().clone());
        glib::timeout_future(Duration::from_millis(200)).await;
    }
    let (tab, _) = opened(app, rel).await?;
    glib::timeout_future(Duration::from_millis(500)).await;
    settled(&tab, "reopened", &|| None).await;
    Some(tab)
}

/// Scrolled from the top to the end a screen at a time: how many cells' outputs were built on the
/// way, how far the most mistaken of their placeholders was, the most the scroll's range changed
/// in a step and all told, how far a cell in view moved other than with the scroll, and how far
/// the most mistaken source placeholder of a code cell and of a markdown cell was.
async fn sweep(tab: &Rc<NotebookTab>) -> (usize, i32, f64, f64, f64, (i32, i32)) {
    let (mut built, mut off, mut step, mut drift) = (0, 0, 0.0f64, 0.0f64);
    let mut sources = (0, 0);
    let first = tab.bench_range().0;
    for _ in 0..500 {
        let (held, upper, top) = (
            tab.bench_outputs(),
            tab.bench_range().0,
            tab.bench_top_cell(),
        );
        let placed = tab.bench_sources();
        let went = -tab.bench_scroll_by(1.0);
        if went < 1.0 {
            break;
        }
        glib::timeout_future(Duration::from_millis(300)).await;
        for ((was, before), (now, after)) in held.iter().zip(tab.bench_outputs()) {
            if *was && !now {
                built += 1;
                off = off.max((after - before).abs());
            }
        }
        for ((kind, was, before), (_, now, after)) in placed.iter().zip(tab.bench_sources()) {
            let worst = match kind {
                accent_core::notebook::Kind::Markdown => &mut sources.1,
                _ => &mut sources.0,
            };
            if !was && now {
                *worst = (*worst).max((after - before).abs());
            }
        }
        step = step.max((tab.bench_range().0 - upper).abs());
        if let Some((n, y)) = top
            && let Some(now) = tab.bench_cell_y(n)
        {
            drift = drift.max((now - (y - went)).abs());
        }
    }
    let range = (tab.bench_range().0 - first).abs();
    (built, off, step, range, drift, sources)
}

/// The process's resident size in MB.
pub(super) fn rss_mb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find_map(|l| l.strip_prefix("VmRSS:"))
                .and_then(|v| v.trim().trim_end_matches("kB").trim().parse::<u64>().ok())
        })
        .unwrap_or(0)
        / 1024
}

/// A notebook that does not read as one opens as text, saying why; Open as Text shows any
/// notebook's file, and Open as Notebook shows it as one again, the marimo notebook's too.
async fn text_drill(app: &Rc<App>, ipynb: &str, marimo: &str) {
    let broken = "Notebooks/broken.ipynb";
    let _ = std::fs::write(app.root().join(broken), "{\"cells\": [");
    glib::timeout_future(Duration::from_millis(1500)).await;
    app.open_path(broken);
    let mut unread = false;
    for _ in 0..100 {
        glib::timeout_future(Duration::from_millis(20)).await;
        if let Some(tab) = app.doc_for(broken).and_then(|d| d.tab().cloned()) {
            unread = tab.alert() == Some(crate::editor::Alert::Unread);
            break;
        }
    }
    if let Some(doc) = app.doc_for(ipynb) {
        app.reveal_page(doc.page());
    }
    let _ = WidgetExt::activate_action(&app.window, "win.open-as-text", None);
    let mut as_text = false;
    for _ in 0..100 {
        glib::timeout_future(Duration::from_millis(20)).await;
        if app.doc_for(ipynb).is_some_and(|d| d.tab().is_some()) {
            as_text = true;
            break;
        }
    }
    let at = app.vault().and_then(|vault| {
        vault
            .search("binomial", 20, false)
            .ok()?
            .into_iter()
            .find(|hit| hit.rel_path == ipynb)?
            .at
    });
    if let Some(at) = at {
        app.open_note_at(ipynb, Some(sidebar::Target::Range(at, None)));
    }
    let selected = app
        .doc_for(ipynb)
        .and_then(|doc| doc.tab().cloned())
        .and_then(|tab| {
            let (start, end) = tab.buffer.selection_bounds()?;
            Some(tab.buffer.text(&start, &end, false) == "binomial")
        })
        .unwrap_or(false);
    println!(
        "bench notebook text unread={} open_as_text={} json_hit={}",
        u8::from(unread),
        u8::from(as_text),
        u8::from(selected)
    );
    let ipynb = there_and_back(app, ipynb).await;
    let marimo = there_and_back(app, marimo).await;
    println!("bench notebook back ipynb={ipynb:?} marimo={marimo:?}");
}

/// `rel` shown as text, if it is not already, and as a notebook again by Open as Notebook:
/// whether the session kept it as text, and whether it is a notebook again the session forgot.
async fn there_and_back(app: &Rc<App>, rel: &str) -> (bool, bool) {
    let shows = |text: bool| match app.doc_for(rel) {
        Some(Doc::Text(_)) => text,
        Some(Doc::Notebook(_)) => !text,
        _ => false,
    };
    let kept = || app.current_session().as_text.iter().any(|key| key == rel);
    app.open_path(rel);
    until("notebook", "there", 5000, || shows(true) || shows(false)).await;
    if shows(false) {
        let _ = WidgetExt::activate_action(&app.window, "win.open-as-text", None);
        until("notebook", "as text", 5000, || shows(true)).await;
    }
    let was = kept();
    let _ = WidgetExt::activate_action(&app.window, "win.open-as-notebook", None);
    until("notebook", "back", 5000, || shows(false)).await;
    (was, shows(false) && !kept())
}

/// A picture of the window under `ACCENT_BENCH_NOTEBOOK_SHOT`, named after it with `-<what>`.
async fn shot(app: &Rc<App>, what: &str) {
    if let Ok(path) = std::env::var("ACCENT_BENCH_NOTEBOOK_SHOT") {
        glib::timeout_future(Duration::from_millis(300)).await;
        pumped().await;
        let path = path.replace(".png", &format!("-{what}.png"));
        super::diagram::shoot(app.window.upcast_ref(), std::path::Path::new(&path));
    }
}

/// A presented notebook: read only, its markdown cells rendered, and their sources back after.
async fn present_drill(app: &Rc<App>) {
    let Some(tab) = app.active_notebook() else {
        return;
    };
    app.set_presenting(true);
    let rendered = until("notebook", "presented rendered", 5000, || {
        tab.bench_rendered() > 0
    });
    let rendered = rendered.await.is_some();
    let read_only = tab.bench_read_only();
    shot(app, "present").await;
    app.set_presenting(false);
    println!(
        "bench notebook present read_only={} rendered={} after={}",
        u8::from(read_only),
        u8::from(rendered),
        tab.bench_rendered()
    );
    preview_drill(app, &tab).await;
    md_output_drill(app).await;
    declare_drill(app).await;
    declare_big_drill(app).await;
}

/// The notebook's preview tab (Toggle Preview): read only, its markdown cells rendered, the
/// keyboard on its column, find matching what it shows (a heading's `## ` in the source and
/// nowhere on the page), and an edit of the notebook followed.
async fn preview_drill(app: &Rc<App>, tab: &Rc<NotebookTab>) {
    app.toggle_preview();
    let viewer = until("notebook", "preview tab", 5000, || {
        app.notebook_of(&app.pane()).filter(|v| !Rc::ptr_eq(v, tab))
    });
    let Some(viewer) = viewer.await else {
        return;
    };
    let rendered = until("notebook", "preview rendered", 5000, || {
        viewer.bench_rendered() > 0
    });
    let rendered = rendered.await.is_some();
    glib::timeout_future(Duration::from_millis(200)).await;
    shot(app, "preview").await;
    let keys = app.focused().is_some_and(|f| f == viewer.key_target());
    // Every markdown cell is rendered for a find, the count following as each page settles.
    viewer.find("## ", Default::default());
    let t = Instant::now();
    until("notebook", "preview find", 10_000, || {
        viewer.bench_found().0 == 0
    })
    .await;
    let (page, ..) = viewer.bench_found();
    let find_ms = ms_since(t);
    viewer.find_clear();
    tab.find("## ", Default::default());
    let (source, ..) = tab.bench_found();
    tab.find_clear();
    let read_only = viewer.bench_read_only();
    // The Code pane's kernel strip is put away over the preview, its commands greyed in the
    // palette, and back over the notebook.
    let strip = || {
        let shown = app.sidebar.get().and_then(|s| s.kernel_line()).is_some();
        let run_all = app.window.lookup_action("notebook-run-all");
        shown && run_all.is_some_and(|a| a.is_enabled())
    };
    let away = !strip();
    app.toggle_preview();
    let back = strip();
    tab.bench_type(0, " followed");
    app.toggle_preview();
    let followed = until("notebook", "preview followed", 5000, || {
        viewer.bench_source(0).ends_with(" followed")
    });
    let followed = followed.await.is_some();
    // A cell the notebook's kernel has yet to finish counts `[*]` in the preview too.
    let code =
        (0..tab.cell_count()).find(|n| tab.bench_cell(*n).is_some_and(|c| c.0.starts_with('[')));
    let running = code.is_some_and(|n| {
        viewer.follow(tab.snapshot(), &[tab.bench_id(n)]);
        viewer.bench_cell(n).is_some_and(|c| c.0 == "[*]")
    });
    viewer.follow(tab.snapshot(), &[]);
    app.toggle_preview();
    tab.undo();
    println!(
        "bench notebook preview read_only={} rendered={} keys={} find_page={page} find_source={source} followed={} running={} kernel_away={} find_ms={find_ms:.0}",
        u8::from(read_only),
        u8::from(rendered),
        u8::from(keys),
        u8::from(followed),
        u8::from(running),
        u8::from(away && back)
    );
}

/// A notebook of one code cell whose output is markdown (`display(Markdown(…))`), rendered in
/// its preview tab as a markdown cell is: its text without the `**`.
async fn md_output_drill(app: &Rc<App>) {
    let rel = "Notebooks/md-output.ipynb";
    let output = r#"{"output_type": "display_data", "metadata": {}, "data": {"text/markdown": ["**Bold** result"], "text/plain": ["<Markdown>"]}}"#;
    let notebook = format!(
        r#"{{"cells": [{{"cell_type": "code", "execution_count": 1, "id": "a", "metadata": {{}}, "outputs": [{output}], "source": ["display(Markdown('**Bold** result'))"]}}], "metadata": {{"language_info": {{"name": "python"}}}}, "nbformat": 4, "nbformat_minor": 5}}"#
    );
    if std::fs::write(app.root().join(rel), notebook).is_err() {
        return println!("bench notebook md_output unwritten");
    }
    let Some((tab, _)) = opened(app, rel).await else {
        return;
    };
    app.toggle_preview();
    let viewer = until("notebook", "md_output preview", 5000, || {
        app.notebook_of(&app.pane())
            .filter(|v| !Rc::ptr_eq(v, &tab))
    });
    let Some(viewer) = viewer.await else {
        return;
    };
    let page = until("notebook", "md_output rendered", 5000, || {
        viewer.bench_output_pages().into_iter().next()
    });
    let rendered = page
        .await
        .is_some_and(|text| text.starts_with("Bold result"));
    app.toggle_preview();
    println!("bench notebook md_output rendered={}", u8::from(rendered));
}

/// `cells`, a list of cells' JSON, as an `.ipynb` in Python.
fn ipynb(cells: serde_json::Value) -> String {
    let metadata = serde_json::json!({"language_info": {"name": "python"}});
    serde_json::json!({"cells": cells, "metadata": metadata, "nbformat": 4, "nbformat_minor": 5})
        .to_string()
}

/// A notebook whose second markdown cell and LaTeX output use the operator its first cell comes
/// to declare: typed into the first cell, the output is typeset in the notebook and the second
/// cell in its preview tab; the typing undone, both show their source again.
async fn declare_drill(app: &Rc<App>) {
    let rel = "Notebooks/declare.ipynb";
    let latex = serde_json::json!({"output_type": "display_data", "metadata": {},
        "data": {"text/latex": ["$\\rank B$"], "text/plain": ["<Math>"]}});
    let notebook = ipynb(serde_json::json!([
        {"cell_type": "markdown", "id": "a", "metadata": {}, "source": ["Ranks"]},
        {"cell_type": "markdown", "id": "b", "metadata": {}, "source": ["$\\rank A$"]},
        {"cell_type": "code", "execution_count": 1, "id": "c", "metadata": {},
            "outputs": [latex], "source": ["display(Math(r'\\rank B'))"]},
    ]));
    if std::fs::write(app.root().join(rel), notebook).is_err() {
        return println!("bench notebook declare unwritten");
    }
    let Some((tab, _)) = opened(app, rel).await else {
        return;
    };
    // How many LaTeX outputs are typeset, once the one there is is built.
    let typeset = |tab: &NotebookTab| {
        let c = tab.counts().3;
        (c.latex == 1).then_some(c.typeset)
    };
    let output = |n: usize, what: &'static str| {
        let tab = tab.clone();
        async move {
            let typeset = until("notebook", what, 5000, || typeset(&tab).filter(|t| *t == n));
            typeset.await.unwrap_or(1 - n)
        }
    };
    let before = output(0, "declare output").await;
    tab.bench_type(0, " $\\DeclareMathOperator{\\rank}{rank}$");
    let declared = output(1, "declare typed").await;
    // The second cell's formulas typeset in the preview tab, once there are some if `want`, else
    // once there are none; `None` if that does not come.
    let second = |want: bool, what: &'static str| {
        let (app, tab) = (app.clone(), tab.clone());
        async move {
            app.toggle_preview();
            let viewer = until("notebook", what, 5000, || {
                app.notebook_of(&app.pane())
                    .filter(|v| !Rc::ptr_eq(v, &tab))
            });
            let typeset = match viewer.await {
                Some(viewer) => {
                    let cell = until("notebook", what, 5000, || {
                        viewer.bench_typeset(1).filter(|t| t.is_empty() != want)
                    });
                    cell.await
                }
                None => None,
            };
            app.toggle_preview();
            typeset
        }
    };
    let cell = second(true, "declare cell").await;
    // Typing is undone a word at a time.
    for _ in 0..20 {
        if tab.bench_source(0) == "Ranks" {
            break;
        }
        tab.undo();
    }
    let undone = output(0, "declare undone").await;
    let undone_cell = second(false, "declare undone cell").await;
    println!(
        "bench notebook declare output={before}>{declared}>{undone} cell={cell:?} \
         undone_cell={undone_cell:?}"
    );
}

/// What a changed declaration costs in the preview tab of a notebook of 200 cells, every markdown
/// cell rendered: the pages rendered again and those of them that changed, the follow's own time,
/// the time until every page has settled and the longest the main loop was held meanwhile, and
/// how long reading the notebook's declarations takes.
async fn declare_big_drill(app: &Rc<App>) {
    let rel = "Notebooks/declare-big.ipynb";
    let cells: Vec<serde_json::Value> = (0..200)
        .map(|i| {
            let id = format!("{i:08x}");
            if i % 2 == 1 {
                let output = serde_json::json!({"name": "stdout", "output_type": "stream",
                    "text": [format!("{i}\n")]});
                return serde_json::json!({"cell_type": "code", "execution_count": i, "id": id,
                    "metadata": {}, "outputs": [output], "source": [format!("print({i})")]});
            }
            let mut text = format!("## Part {i}\n\nCell {i}: $x_{{{i}}}^2$, $\\frac{{a}}{{b}}$");
            if i == 0 {
                text.push_str(", $\\DeclareMathOperator{\\rank}{rank}$");
            }
            if i % 20 == 0 {
                text.push_str(" and $\\nul N$");
            }
            serde_json::json!({"cell_type": "markdown", "id": id, "metadata": {}, "source": [text]})
        })
        .collect();
    if std::fs::write(app.root().join(rel), ipynb(cells.into())).is_err() {
        return println!("bench notebook declare big unwritten");
    }
    let Some((tab, _)) = opened(app, rel).await else {
        return;
    };
    app.toggle_preview();
    let viewer = until("notebook", "declare big preview", 5000, || {
        app.notebook_of(&app.pane())
            .filter(|v| !Rc::ptr_eq(v, &tab))
    });
    let Some(viewer) = viewer.await else {
        return;
    };
    // A find renders every markdown cell.
    viewer.find("Cell", Default::default());
    let all = until("notebook", "declare big rendered", 30_000, || {
        viewer.bench_rendered() == 100 && viewer.bench_pages_busy().0 == 0
    });
    all.await;
    viewer.find_clear();
    let rendered = viewer.bench_rendered();
    let mut notebook = tab.snapshot();
    let t = Instant::now();
    for _ in 0..100 {
        std::hint::black_box(notebook.declarations());
    }
    let read_us = ms_since(t) * 10.0;
    let text = format!(
        "{}$\\DeclareMathOperator{{\\nul}}{{null}}$",
        tab.bench_source(0)
    );
    let id = tab.bench_id(0);
    notebook.apply(Edit::Source { id, text });
    let t = Instant::now();
    viewer.follow(notebook, &[]);
    let follow_ms = ms_since(t);
    let relaid = viewer.bench_pages_busy().0;
    let (mut held_ms, mut last) = (0.0f64, Instant::now());
    while viewer.bench_pages_busy().0 > 0 && t.elapsed() < Duration::from_secs(30) {
        glib::timeout_future(Duration::from_millis(2)).await;
        held_ms = held_ms.max(ms_since(last));
        last = Instant::now();
    }
    let settled_ms = ms_since(t);
    let written = viewer.bench_pages_busy().1;
    let typeset = viewer.bench_typeset(20).map_or(0, |t| t.len());
    app.toggle_preview();
    println!(
        "bench notebook declare big rendered={rendered} relaid={relaid} written={written} \
         typeset={typeset} follow_ms={follow_ms:.1} settled_ms={settled_ms:.0} \
         held_ms={held_ms:.0} read_us={read_us:.0}"
    );
}

/// The notebook the parity step writes: a markdown cell whose heading markers hang and whose link
/// goes to the marimo notebook, and two code cells sharing a name.
fn parity_notebook(marimo: &str) -> String {
    let name = std::path::Path::new(marimo)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let mut nb = accent_core::notebook::read("parity.ipynb", accent_core::notebook::EMPTY_IPYNB)
        .expect("the empty notebook reads");
    let id = nb.cells()[0].id();
    nb.apply(accent_core::notebook::Edit::Source {
        id,
        text: "import numpy as np\nx = np.zeros(3)".into(),
    });
    for (at, kind, source) in [
        (
            0,
            accent_core::notebook::Kind::Markdown,
            format!("# Title\nsee [[{name}]]\nprose"),
        ),
        // Tall enough to scroll.
        (
            2,
            accent_core::notebook::Kind::Code,
            format!("y = np.ones(3){}", "\npass".repeat(80)),
        ),
    ] {
        if let Some(cell) = nb.new_cell(kind, &source) {
            nb.apply(accent_core::notebook::Edit::Insert { at, cell });
        }
    }
    nb.to_text()
}

/// A text tab's editing in the cells: the chords on the selected cell, a column of carets typing
/// in a markdown cell, the selection's other occurrences painted in every cell, the heading
/// markers hung left of text aligned with the code's, Scroll Viewport, spelling, Paste as Plain
/// Text and a link followed.
async fn parity_drill(app: &Rc<App>, marimo: &str) {
    let rel = format!("{}/parity.ipynb", accent_core::path::parent_dir(marimo));
    if std::fs::write(app.root().join(&rel), parity_notebook(marimo)).is_err() {
        return println!("bench notebook parity unwritten");
    }
    let Some((tab, _)) = opened(app, &rel).await else {
        return;
    };
    glib::timeout_future(Duration::from_millis(500)).await;
    let act = |action: &str| {
        let _ = WidgetExt::activate_action(&app.window, action, None);
    };
    let at_start = |n: usize| {
        tab.bench_select(n);
        if let Some(view) = tab.bench_view(n) {
            view.buffer().place_cursor(&view.buffer().start_iter());
        }
    };
    let source = tab.bench_source(1);
    at_start(1);
    act("win.duplicate-line");
    let duplicate = tab
        .bench_source(1)
        .starts_with("import numpy as np\nimport numpy as np\n");
    tab.undo();
    act("win.toggle-comment");
    let comment = tab.bench_source(1).starts_with("# import numpy");
    tab.undo();
    // A markdown cell's line goes in an HTML comment, as a note's does.
    at_start(0);
    act("win.toggle-comment");
    let md_comment = tab.bench_source(0).starts_with("<!-- # Title -->\n");
    tab.undo();
    at_start(1);
    act("win.delete-line");
    let delete = tab.bench_source(1) == "x = np.zeros(3)";
    tab.undo();
    let undo = tab.bench_source(1) == source;
    // Two carets in the markdown cell, one character typed at both.
    at_start(0);
    act("win.caret-below");
    let carets = tab.bench_view(0).is_some_and(|view| {
        crate::editor::typed_keys(
            &view,
            editor::Flavour::Note(accent_core::note::Syntax::Markdown),
            gdk::Key::z,
            gdk::ModifierType::empty(),
        );
        let typed = tab.bench_source(0);
        typed.starts_with("z# Title\nzsee")
    });
    tab.undo();
    println!(
        "bench notebook parity keys duplicate={} comment={} md_comment={} delete={} undo={} \
         carets={}",
        u8::from(duplicate),
        u8::from(comment),
        u8::from(md_comment),
        u8::from(delete),
        u8::from(undo),
        u8::from(carets),
    );

    // `np` selected in the first code cell: the second paints it too, the selection itself not.
    tab.bench_select(1);
    if let Some(view) = tab.bench_view(1) {
        let buffer = view.buffer();
        if let (Some(from), Some(to)) = (
            buffer.iter_at_line_offset(0, 16),
            buffer.iter_at_line_offset(0, 18),
        ) {
            buffer.select_range(&from, &to);
        }
    }
    let (painted, own) = tab.bench_occurrences();
    println!(
        "bench notebook parity occurrences cells={painted} selection_painted={}",
        u8::from(own)
    );

    glib::timeout_future(Duration::from_millis(300)).await;
    let x = |n, line, column| tab.bench_char_x(n, line, column).unwrap_or(-100.0);
    let (marker, heading, prose, code) = (x(0, 0, 0), x(0, 0, 2), x(0, 2, 0), x(1, 0, 0));
    println!(
        "bench notebook parity hang marker_left={} heading_aligned={} prose_aligned={}",
        u8::from(marker < heading - 4.0),
        u8::from((heading - code).abs() <= 1.0),
        u8::from((prose - code).abs() <= 1.0),
    );

    let before = tab.bench_scrolled();
    tab.bench_select(1);
    act("win.scroll-down");
    let scrolled = tab.bench_scrolled() > before;
    tab.set_spellcheck(true);
    let spelled = tab.bench_spelled(0);
    at_start(2);
    app.window.clipboard().set_text("pasted");
    act("win.paste-plain");
    glib::timeout_future(Duration::from_millis(300)).await;
    let pasted = tab.bench_source(2).starts_with("pasted");
    // The link's target opens, as a note's Ctrl+click opens it: closed first, an earlier step
    // having opened it.
    if let Some(doc) = app.doc_for(marimo) {
        app.close_page(&doc.page().clone());
        glib::timeout_future(Duration::from_millis(200)).await;
    }
    tab.bench_select(0);
    if let Some(view) = tab.bench_view(0) {
        let buffer = view.buffer();
        if let Some(inside) = buffer.iter_at_line_offset(1, 7) {
            buffer.place_cursor(&inside);
        }
    }
    app.go_to_definition();
    let mut followed = false;
    for _ in 0..40 {
        glib::timeout_future(Duration::from_millis(50)).await;
        if app.doc_for(marimo).is_some() {
            followed = true;
            break;
        }
    }
    println!(
        "bench notebook parity scroll={} spell={} paste_plain={} link={}",
        u8::from(scrolled),
        u8::from(spelled),
        u8::from(pasted),
        u8::from(followed),
    );
}

/// The cell buttons go with the pointer onto a cell, and stay as it goes on into the cell's rail
/// and down the bar past the cell's end: real input, through XTEST.
async fn hover_probe(app: &Rc<App>, tab: &Rc<NotebookTab>) {
    tab.bench_scroll(0);
    tab.bench_pick(0);
    glib::timeout_future(Duration::from_millis(500)).await;
    let Some([card, rail, past]) = tab.bench_rail_points(1, app.window.upcast_ref(), 175.0) else {
        return println!("bench notebook look hover unplaced");
    };
    let mut on = Vec::new();
    for (x, y) in [card, rail, past] {
        super::git::xtest(&format!("move {x:.0} {y:.0}")).await;
        on.push(tab.bench_tools_cell().map_or(-1, |n| n as i64));
    }
    println!(
        "bench notebook look hover card={} rail={} past={} card_px={}",
        on[0],
        on[1],
        on[2],
        tab.bench_card_height(1)
    );
    // Off the notebook, so the pictures show the selected cell's buttons.
    super::git::xtest("move 5 890").await;
}

/// `look:<ipynb>:<dir>`: pictures of the window for looking at rather than asserting on, under
/// Light and Dark at 100 % and 200 %, a screen at a time down as far as three screens at 100 %
/// reach, the add strip in the gap under its first cell and the cell buttons beside its second;
/// then narrow, its top and its end, the buttons beside its last cell. Nothing is written but
/// the pictures.
/// A markdown cell, then a code cell of five lines, as scene 7's sweep is.
const FOCUS: &str = r##"{"cells": [
 {"cell_type": "markdown", "id": "m", "metadata": {}, "source": ["# Sweep"]},
 {"cell_type": "code", "execution_count": null, "id": "c", "metadata": {}, "outputs": [],
  "source": ["import numpy as np\n", "x = np.linspace(0, 1, 50)\n", "y = np.sin(x)\n",
   "for a, b in zip(x, y):\n", "    print(a, b)"]}
], "metadata": {}, "nbformat": 4, "nbformat_minor": 5}"##;

/// `ACCENT_BENCH_NOTEBOOK=focus:<rel>`: [`FOCUS`] written at `<rel>`, opened, and its code cell given
/// the keyboard before the notebook's first layout, as scene 7 does. Prints the heights the cell's
/// editor was allocated at over the window's layouts until it kept still, and the most layouts a
/// frame took: GDK gives up on a frame after four (`notebook::near::LAYOUTS`).
async fn focus_drill(app: &Rc<App>, rel: &str) {
    let _ = std::fs::write(app.root().join(rel), FOCUS);
    let Some((tab, _)) = opened(app, rel).await else {
        return;
    };
    let Some(clock) = app.window.frame_clock() else {
        return println!("bench notebook focus no_clock");
    };
    tab.bench_select(1);
    // Each height the editor is allocated, and the layouts of each frame.
    let (heights, layouts) = (
        Rc::new(RefCell::new(Vec::new())),
        Rc::new(RefCell::new(Vec::new())),
    );
    let id = clock.connect_layout({
        let (tab, heights, layouts) = (tab.clone(), heights.clone(), layouts.clone());
        move |clock| {
            let height = tab.bench_source_height(1);
            let mut heights = heights.borrow_mut();
            if heights.last() != Some(&height) {
                heights.push(height);
            }
            let mut layouts = layouts.borrow_mut();
            match layouts.last_mut() {
                Some((frame, n)) if *frame == clock.frame_counter() => *n += 1,
                _ => layouts.push((clock.frame_counter(), 1)),
            }
        }
    });
    glib::timeout_future(Duration::from_millis(1500)).await;
    clock.disconnect(id);
    let heights: Vec<String> = heights.borrow().iter().map(i32::to_string).collect();
    let most = layouts.borrow().iter().map(|&(_, n)| n).max().unwrap_or(0);
    println!(
        "bench notebook focus heights={} most_layouts={most}",
        heights.join(",")
    );
}

async fn look_drill(app: &Rc<App>, rel: &str, dir: &Path) {
    let Some((tab, _)) = opened(app, rel).await else {
        return;
    };
    let _ = std::fs::create_dir_all(dir);
    hover_probe(app, &tab).await;
    let (width, height) = (app.window.default_width(), app.window.default_height());
    let shoot = |shot: String| async move {
        pumped().await;
        super::diagram::shoot(app.window.upcast_ref(), &dir.join(shot));
    };
    for (theme, name) in [
        (accent_core::config::Theme::Light, "light"),
        (accent_core::config::Theme::Dark, "dark"),
    ] {
        crate::theme::apply(theme);
        app.restyle_all();
        for zoom in [1.0, 2.0] {
            app.set_zoom(zoom);
            for screen in 0..(3.0 * zoom) as usize {
                tab.bench_scroll(screen);
                tab.bench_gap(0);
                tab.bench_pick(1);
                // The outputs coming into view are built, and their pictures decoded on workers.
                glib::timeout_future(Duration::from_millis(800)).await;
                shoot(format!("{name}-{:.0}-{screen}.png", zoom * 100.0)).await;
            }
            println!(
                "bench notebook look {name} zoom={:.0} pictures={:?}",
                zoom * 100.0,
                tab.bench_pictures()
            );
        }
        app.set_zoom(1.0);
        resized(app, NARROW, height).await;
        tab.bench_scroll(0);
        glib::timeout_future(Duration::from_millis(800)).await;
        shoot(format!("{name}-narrow-top.png")).await;
        tab.bench_pick(tab.cell_count() - 1);
        tab.bench_scroll(1000);
        glib::timeout_future(Duration::from_millis(800)).await;
        shoot(format!("{name}-narrow-end.png")).await;
        resized(app, width, height).await;
    }
}

//! The Search pane drill: whether its rows follow the vault under a query that is already up.

use super::*;

/// The files the drill writes and takes away again, so it rewrites nothing of the reader's.
const NOTE: &str = "accent-bench-search";
/// One watcher debounce (300 ms), the index batch behind it and the pane's own settle, with room
/// for a large vault's worker to get to it.
const SETTLE: Duration = Duration::from_millis(2500);
/// How long to wait for a cold vault's first walk before giving up on it. `testvault` is 40k
/// files and takes about half a minute.
const INDEXED: Duration = Duration::from_secs(120);
/// One keystroke of the `type:` and `walk:` drills: faster than the pane's wait, as typing is.
const TYPING: Duration = Duration::from_millis(100);
/// How often those drills look at the rows, to time each change from the last keystroke.
const LOOK: Duration = Duration::from_millis(2);
/// How long after the last keystroke they wait, at most, for the queries still running to land.
const DRAIN: Duration = Duration::from_secs(30);

/// `ACCENT_BENCH_SEARCH=<query>[:<n>]` writes then removes `n` marker files, alternating notes
/// and `.txt`, each with two matches. Repeat ranked, exact-with-replace and hidden-pane
/// catch-up. Expected `before=removed` and `added` has `2n` more rows. For a unique term: 0, 2n,
/// 0; exact Replace All counts match, while ranked remains disabled at 0.
///
/// `type:<query>` types faster than debounce and reports each change of the rows,
/// `last_key running`, drained timings and the frames since the last key that took a millisecond
/// or more of the main thread. `walk:<query>` enables All, appends `Not Indexed` and
/// reports `all_off` afterward. `RUST_LOG=accent=debug` shows per-query timing and one `sidebar
/// pass` per full-query pass.
pub(super) fn bench_search(app: &Rc<App>, arg: &str) {
    if arg == "hit" {
        return bench_first_hit(app.clone());
    }
    if arg == "stale" {
        return bench_stale_rows(app.clone());
    }
    if let Some(rel) = arg.strip_prefix("seed:") {
        return bench_seed(app, rel);
    }
    if let Some(queries) = arg.strip_prefix("filter:") {
        let queries: Vec<String> = match queries.is_empty() {
            true => FILTERS.iter().map(|q| q.to_string()).collect(),
            false => queries.split(';').map(str::to_string).collect(),
        };
        return bench_search_indexed(app.clone(), Instant::now(), move |app| {
            bench_filter(app, queries)
        });
    }
    if let Some(word) = arg.strip_prefix("pdf:") {
        let word = word.to_string();
        return bench_search_indexed(app.clone(), Instant::now(), move |app| bench_pdf(app, word));
    }
    if let Some(query) = arg.strip_prefix("label:") {
        // `:xml` saves the diagram as a plain `.xml`, known for one by its first element alone.
        let (query, ext) = match query.strip_suffix(":xml") {
            Some(query) => (query.to_string(), "xml"),
            None => (query.to_string(), "drawio"),
        };
        return bench_search_indexed(app.clone(), Instant::now(), move |app| {
            bench_label(app, query, ext)
        });
    }
    let more = (arg.strip_prefix("more:").map(|rest| (rest, false)))
        .or_else(|| arg.strip_prefix("click:").map(|rest| (rest, true)));
    if let Some((rest, click)) = more {
        let (query, lines) = match rest.rsplit_once(':') {
            Some((query, n)) if n.parse::<usize>().is_ok() => (query, n.parse().unwrap_or(12)),
            _ => (rest, 12),
        };
        let query = query.to_string();
        return bench_search_indexed(app.clone(), Instant::now(), move |app| {
            bench_more(app, query, lines, click)
        });
    }
    if let Some(queries) = arg.strip_prefix("answers:") {
        let queries: Vec<String> = queries.split(';').map(str::to_string).collect();
        return bench_search_indexed(app.clone(), Instant::now(), move |app| {
            if let Some(sidebar) = app.sidebar.get() {
                sidebar.show_pane("search");
            }
            glib::spawn_future_local(bench_answers(app, queries));
        });
    }
    let typed = arg
        .strip_prefix("type:")
        .map(|query| (query, false))
        .or_else(|| arg.strip_prefix("walk:").map(|query| (query, true)));
    if let Some((query, all)) = typed {
        let typed: Vec<String> = (1..=query.chars().count())
            .map(|n| query.chars().take(n).collect())
            .collect();
        return bench_search_indexed(app.clone(), Instant::now(), move |app| {
            if let Some(sidebar) = app.sidebar.get() {
                sidebar.show_pane("search");
                if all {
                    sidebar.toggle_search_all();
                }
            }
            // Typed once the window's first git refreshes are in: each one that lands asks the
            // question again, which would put a second answer into what is being timed.
            glib::timeout_add_local_once(SETTLE, move || bench_type(app, typed, 0, all));
        });
    }
    // A `:<n>` tail stages a batch of several files, which is what a sync pull looks like; a
    // query with no such tail is the one note an autosave writes.
    let (query, count) = match arg
        .rsplit_once(':')
        .and_then(|(q, n)| Some((q, n.parse::<usize>().ok()?)))
    {
        Some((query, count)) => (query.to_string(), count.max(1)),
        None => (arg.to_string(), 1),
    };
    bench_search_indexed(app.clone(), Instant::now(), move |app| {
        bench_search_run(app, query, count)
    });
}

/// Activate a Search row into a new, long note and inspect the first and second landing.
fn bench_first_hit(app: Rc<App>) {
    scratch_only(&app, "ACCENT_BENCH_SEARCH");
    const REL: &str = "accent-bench-first-hit.md";
    const QUERY: &str = "accentjumpneedle";
    bench_search_indexed(app.clone(), Instant::now(), move |app| {
        let Some(sidebar) = app.sidebar.get() else {
            return bench_quit(&app);
        };
        let path = app.root().join(REL);
        let mut body = "filler line for the first search hit\n".repeat(12_000);
        body.push_str(QUERY);
        body.push('\n');
        if std::fs::write(&path, body).is_err() {
            return bench_quit(&app);
        }
        sidebar.show_pane("search");
        sidebar.set_search_text(QUERY);
        glib::spawn_future_local(async move {
            let mut row = None;
            for _ in 0..200 {
                row = app.sidebar.get().and_then(|sidebar| {
                    sidebar.search_state().1.iter().position(|name| name == REL)
                });
                if row.is_some() {
                    break;
                }
                glib::timeout_future(Duration::from_millis(25)).await;
            }
            let Some((view, row)) = app
                .sidebar
                .get()
                .and_then(|sidebar| sidebar.search_view())
                .zip(row)
            else {
                println!("bench search hit row=none");
                let _ = std::fs::remove_file(path);
                return bench_quit(&app);
            };
            for attempt in 1..=2 {
                view.emit_by_name::<()>("activate", &[&(row as u32)]);
                for _ in 0..100 {
                    if app
                        .doc_for(REL)
                        .and_then(|doc| doc.tab().cloned())
                        .is_some()
                    {
                        break;
                    }
                    glib::timeout_future(Duration::from_millis(20)).await;
                }
                glib::timeout_future(Duration::from_millis(500)).await;
                let Some(tab) = app.doc_for(REL).and_then(|doc| doc.tab().cloned()) else {
                    println!("bench search hit attempt={attempt} tab=none");
                    continue;
                };
                let selected = tab
                    .buffer
                    .selection_bounds()
                    .is_some_and(|(start, end)| tab.buffer.text(&start, &end, false) == QUERY);
                let line = tab.buffer.iter_at_mark(&tab.buffer.get_insert()).line();
                let scroll = tab.view.vadjustment().map_or(0.0, |a| a.value());
                println!(
                    "bench search hit attempt={attempt} selected={} line={line} scrolled={}",
                    u8::from(selected),
                    u8::from(scroll > 100.0)
                );
            }
            let _ = std::fs::remove_file(path);
            bench_quit(&app);
        });
    });
}

/// A changed query removes the old row before its debounced replacement can arrive.
fn bench_stale_rows(app: Rc<App>) {
    scratch_only(&app, "ACCENT_BENCH_SEARCH");
    const REL: &str = "accent-bench-stale.md";
    bench_search_indexed(app.clone(), Instant::now(), move |app| {
        let Some(sidebar) = app.sidebar.get() else {
            return bench_quit(&app);
        };
        let path = app.root().join(REL);
        if std::fs::write(&path, "accentstaleneedle\n").is_err() {
            return bench_quit(&app);
        }
        sidebar.show_pane("search");
        sidebar.set_search_text("accentstaleneedle");
        glib::spawn_future_local(async move {
            let mut row = None;
            for _ in 0..200 {
                row = app.sidebar.get().and_then(|sidebar| {
                    sidebar.search_state().1.iter().position(|name| name == REL)
                });
                if row.is_some() {
                    break;
                }
                glib::timeout_future(Duration::from_millis(25)).await;
            }
            let Some((view, row)) = app
                .sidebar
                .get()
                .and_then(|sidebar| sidebar.search_view())
                .zip(row)
            else {
                println!("bench search stale row=none");
                let _ = std::fs::remove_file(path);
                return bench_quit(&app);
            };
            let sidebar = app.sidebar.get().unwrap();
            let before = sidebar.search_state();
            let entry = sidebar.search_boxes().unwrap()[0].clone();
            let mut at = entry.text().chars().count() as i32;
            entry.insert_text("x", &mut at);
            let after = sidebar.search_state();
            let cleared = after.1.is_empty();
            view.emit_by_name::<()>("activate", &[&(row as u32)]);
            glib::timeout_future(Duration::from_millis(500)).await;
            let opened = app.doc_for(REL).is_some();
            println!(
                "bench search stale before={:?} after={:?} cleared={} opened={}",
                before.1,
                after.1,
                u8::from(cleared),
                u8::from(opened)
            );
            let _ = std::fs::remove_file(path);
            assert!(cleared && !opened, "old Search row remained activatable");
            bench_quit(&app);
        });
    });
}

/// Ctrl+Shift+F and Ctrl+Shift+H against what the find bar's Ctrl+F and Ctrl+H do: the box that
/// takes the keyboard holds the editor's selection where there is one, and has all it holds
/// selected, so what is typed next replaces it. Fired as the chords' actions over the note at
/// `rel`, each printing which box has the keyboard and what it has selected, at once and again
/// once the query's delayed search has run. Last, `bench seed focus_window` and then
/// `bench seed_ready <steps>` for `build-aux/xtest.py :N` to run, the real chord and two letters,
/// and what the box then holds. `Tab::set_text` leaves the tab clean and the note's own text goes
/// back at the end, so nothing is written.
fn bench_seed(app: &Rc<App>, rel: &str) {
    app.open_path(rel);
    let app = app.clone();
    glib::spawn_future_local(async move {
        glib::timeout_future(Duration::from_millis(600)).await;
        let (Some(tab), Some(boxes)) = (
            app.active(),
            app.sidebar.get().and_then(|s| s.search_boxes()),
        ) else {
            println!("bench seed no_tab");
            return bench_quit(&app);
        };
        let show = |step: &str| {
            let focus = gtk::prelude::GtkWindowExt::focus(&app.window);
            let has = |entry: &gtk::Editable| {
                focus
                    .as_ref()
                    .is_some_and(|f| f == entry.upcast_ref::<gtk::Widget>() || f.is_ancestor(entry))
            };
            let at = match boxes.iter().position(has) {
                Some(0) => "query",
                Some(_) => "replace",
                None => "elsewhere",
            };
            let selected = boxes
                .iter()
                .find(|entry| has(entry))
                .map(|entry| (entry.text().to_string(), entry.selection_bounds()));
            println!("bench seed {step} focus={at} {selected:?}");
        };
        let press = |action: &str| {
            let _ = WidgetExt::activate_action(&app.window, action, None);
        };
        let settle = || glib::timeout_future(Duration::from_millis(500));
        // A query left in the box and nothing selected in the note: the box keeps it, selected.
        if let Some(sidebar) = app.sidebar.get() {
            sidebar.set_search_text("old query");
        }
        tab.view.grab_focus();
        tab.buffer.place_cursor(&tab.buffer.start_iter());
        press("win.pane-search");
        show("f");
        settle().await;
        show("f_settled");
        // Again with the box already holding the keyboard, its caret at the end of the text.
        // Pressed a moment later, as a hand would: a deselect and a select in one turn of the
        // main loop hand the X primary selection over twice, and GTK takes the box's selection
        // away when the first handover lands.
        boxes[0].select_region(-1, -1);
        settle().await;
        press("win.pane-search");
        settle().await;
        show("f_again");
        // A selection in the note is the query, selected.
        let own = tab.text();
        tab.set_text("alpha beta gamma\n");
        tab.view.grab_focus();
        let (start, end) = (tab.buffer.iter_at_offset(6), tab.buffer.iter_at_offset(10));
        tab.buffer.select_range(&start, &end);
        press("win.pane-search");
        settle().await;
        show("f_selection");
        // Ctrl+H with a query: the replacement box, all it holds selected.
        boxes[1].set_text("new");
        tab.view.grab_focus();
        press("win.replace-in-files");
        settle().await;
        show("h");
        // The real chord and the real keys after it, once the window has the X input focus
        // (`build-aux/xtest.py :N "move 700 400; focus"`): what is typed replaces the query.
        println!("bench seed focus_window");
        until("seed", "focus", 5000, || app.window.is_active()).await;
        tab.view.grab_focus();
        tab.buffer.place_cursor(&tab.buffer.start_iter());
        settle().await;
        println!("bench seed_ready key ctrl+shift+f; type zz");
        glib::timeout_future(Duration::from_millis(1500)).await;
        println!("bench seed typed {:?}", boxes[0].text());
        tab.set_text(&own);
        bench_quit(&app);
    });
}

/// The queries `filter:` asks with nothing after it: the generated vault's tags (`gen-vault`'s
/// `area/word`) and its notes' highlights of its PDFs, a kind misspelt, and the note the drill
/// writes, found by its tag in the last hour and not before it.
const FILTERS: [&str; 6] = [
    "#reading kind:note",
    "kind:pdf has:highlights",
    "kind:pfd",
    "#accentbenchfilter modified:>1h",
    "#accentbenchfilter modified:<1h",
    "zorblatfilter -#accentbenchfilter",
];

/// The note `filter:` writes and takes away again.
const FILTER_NOTE: &str = "accent-bench-filter.md";

/// `ACCENT_BENCH_SEARCH=filter:[<query>;<query>…]` writes [`FILTER_NOTE`], tagged
/// `#accentbenchfilter` and holding `zorblatfilter`, asks each query in the Search pane and prints
/// `bench search filter query=… state=<page> rows=<n> count=… first=…`, `state` the page the pane
/// shows (`results`, `empty`, `invalid-search`, its reason after it), then removes the note. With
/// no queries it asks [`FILTERS`].
fn bench_filter(app: Rc<App>, queries: Vec<String>) {
    let path = app.root().join(FILTER_NOTE);
    let note = "# Filter\n#accentbenchfilter zorblatfilter\n";
    if std::fs::write(&path, note).is_err() {
        println!("bench search filter unwritten");
        return bench_quit(&app);
    }
    glib::spawn_future_local(async move {
        // The watcher's debounce and the index batch behind it.
        glib::timeout_future(SETTLE).await;
        if let Some(sidebar) = app.sidebar.get() {
            sidebar.show_pane("search");
        }
        for query in queries {
            let Some(sidebar) = app.sidebar.get() else {
                break;
            };
            sidebar.set_search_text(&query);
            glib::timeout_future(Duration::from_millis(200)).await;
            let what = format!("filter {query:?}");
            until_every("search", &what, 5000, 25, First::Look, || {
                sidebar.search_running() == 0
            })
            .await;
            let (page, rows, count) = sidebar.search_state();
            // The page saying why, found from the rows' list: both are on the body's stack.
            let why = (page == "invalid-search")
                .then(|| sidebar.search_view())
                .flatten()
                .and_then(|view| view.ancestor(gtk::Stack::static_type()))
                .and_downcast::<gtk::Stack>()
                .and_then(|body| body.child_by_name("invalid-search"))
                .and_downcast::<adw::StatusPage>()
                .and_then(|unread| unread.description())
                .map_or(String::new(), |why| format!(" why={why:?}"));
            println!(
                "bench search filter query={query:?} state={page} rows={} count={count:?} \
                 first={:?}{why}",
                rows.len(),
                rows.first().map(String::as_str).unwrap_or(""),
            );
        }
        let _ = std::fs::remove_file(&path);
        bench_quit(&app);
    });
}

/// Nothing can be searched for until the first walk is over, and on a large vault that is not
/// the 400 ms every other drill starts after.
fn bench_search_indexed(app: Rc<App>, since: Instant, then: impl FnOnce(Rc<App>) + 'static) {
    if !app.reconciled.get() {
        if since.elapsed() > INDEXED {
            println!("bench search indexed=false");
            return bench_quit(&app);
        }
        glib::timeout_add_local_once(Duration::from_millis(200), move || {
            bench_search_indexed(app, since, then)
        });
        return;
    }
    then(app);
}

fn bench_search_run(app: Rc<App>, query: String, count: usize) {
    let Some(sidebar) = app.sidebar.get() else {
        return bench_quit(&app);
    };
    sidebar.show_pane("search");
    sidebar.set_search_text(&query);
    glib::timeout_add_local_once(SETTLE, move || {
        bench_search_print(&app, "before");
        bench_search_cycle(app, query, count, "", |app, query, count| {
            // The exact scan, for the half of the cost that is not an FTS lookup — and then the
            // same batch again under it, which is the requery the reader did not ask for.
            if let Some(sidebar) = app.sidebar.get() {
                sidebar.show_replace();
            }
            glib::timeout_add_local_once(SETTLE, move || {
                bench_search_print(&app, "grep");
                bench_search_cycle(app, query, count, "grep_", |app, query, count| {
                    // And last, the same batch again with another pane in front of this one.
                    let paths = bench_search_paths(&app, count);
                    let gone = paths.clone();
                    bench_search_away(
                        app,
                        "away_added",
                        move || bench_search_write(&paths, &query),
                        move |app| {
                            bench_search_away(
                                app,
                                "away_removed",
                                move || bench_search_remove(&gone),
                                |app| bench_quit(&app),
                            )
                        },
                    );
                });
            });
        });
    });
}

/// Write the marker files behind the pane's back — which is what an edit in another editor is, the
/// vault's own watcher being what has to carry it — then take them away again, printing the rows
/// after each. `mode` names which mode the pane was in, and `then` is what the run does next.
fn bench_search_cycle(
    app: Rc<App>,
    query: String,
    count: usize,
    mode: &'static str,
    then: impl FnOnce(Rc<App>, String, usize) + 'static,
) {
    let paths = bench_search_paths(&app, count);
    bench_search_write(&paths, &query);
    glib::timeout_add_local_once(SETTLE, move || {
        bench_search_print(&app, &format!("{mode}added"));
        bench_search_remove(&paths);
        glib::timeout_add_local_once(SETTLE, move || {
            bench_search_print(&app, &format!("{mode}removed"));
            then(app, query, count);
        });
    });
}

/// One half of the catch-up: leave the Search pane for the Files pane, move the vault under it
/// with `act`, come back, and print what the rows say once it has answered for the change it
/// never saw. Without the pane's dirty flag these are the rows it had when it was left.
fn bench_search_away(
    app: Rc<App>,
    step: &'static str,
    act: impl FnOnce() + 'static,
    then: impl FnOnce(Rc<App>) + 'static,
) {
    let Some(sidebar) = app.sidebar.get() else {
        return bench_quit(&app);
    };
    sidebar.show_pane("files");
    act();
    glib::timeout_add_local_once(SETTLE, move || {
        if let Some(sidebar) = app.sidebar.get() {
            sidebar.show_pane("search");
        }
        // The query the switch starts runs on a worker thread like any other, so the rows are
        // read a moment later rather than in the same turn of the main loop.
        glib::timeout_add_local_once(SETTLE, move || {
            bench_search_print(&app, step);
            then(app);
        });
    });
}

/// Where the marker files go: one per file of the batch the drill stages, every second one a
/// `.txt`, which the exact scan and Replace All reach just as they reach a note.
fn bench_search_paths(app: &Rc<App>, count: usize) -> Vec<PathBuf> {
    (0..count)
        .map(|i| {
            let ext = if i % 2 == 1 { "txt" } else { "md" };
            app.root().join(format!("{NOTE}-{i}.{ext}"))
        })
        .collect()
}

fn bench_search_write(paths: &[PathBuf], query: &str) {
    for path in paths {
        // Twice, on two lines: a row is a match and not a file, so each file written here is two
        // rows in both modes.
        let body = format!("a line holding {query} once\nand a second line holding {query}\n");
        if let Err(e) = std::fs::write(path, body) {
            println!("bench search wrote=false {e}");
        }
    }
}

fn bench_search_remove(paths: &[PathBuf]) {
    for path in paths {
        let _ = std::fs::remove_file(path);
    }
}

/// One keystroke of the `walk:` drill, and once the query is typed out, its three steps.
fn bench_type(app: Rc<App>, typed: Vec<String>, i: usize, all: bool) {
    let (Some(sidebar), Some(text)) = (app.sidebar.get(), typed.get(i)) else {
        return bench_quit(&app);
    };
    sidebar.set_search_text(text);
    if i + 1 < typed.len() {
        glib::timeout_add_local_once(TYPING, move || bench_type(app, typed, i + 1, all));
        return;
    }
    let typed_at = Instant::now();
    // Queries for prefixes the box has moved past that are still on a worker thread.
    println!("bench search last_key running={}", sidebar.search_running());
    let frames = frames(&app.window);
    let hold = holds();
    let seen = RefCell::new(sidebar.search_state());
    // When the rows last changed, and since when nothing has been running.
    let (changed, drained) = (Cell::new(0), Cell::new(None));
    glib::timeout_add_local(LOOK, move || {
        let state = app.sidebar.get().map(|s| s.search_state());
        if let Some(state) = state.filter(|state| *state != *seen.borrow()) {
            changed.set(typed_at.elapsed().as_millis());
            bench_type_print(changed.get(), &state);
            seen.replace(state);
        }
        let running = app.sidebar.get().map_or(0, |s| s.search_running());
        if running > 0 {
            drained.set(None);
        } else if drained.get().is_none() {
            drained.set(Some(typed_at.elapsed().as_millis()));
        }
        if typed_at.elapsed() < SETTLE || (running > 0 && typed_at.elapsed() < DRAIN) {
            return glib::ControlFlow::Continue;
        }
        println!(
            "bench search settled final_ms={} drained_ms={:?} running={running}",
            changed.get(),
            drained.get()
        );
        print_frames(&app, typed_at, &frames);
        println!("bench search hold_ms={:.1}", hold.get());
        let Some(sidebar) = app.sidebar.get().filter(|_| all) else {
            bench_quit(&app);
            return glib::ControlFlow::Break;
        };
        sidebar.toggle_search_all();
        let app = app.clone();
        glib::timeout_add_local_once(SETTLE, move || {
            if let Some(sidebar) = app.sidebar.get() {
                let (page, rows, count) = sidebar.search_state();
                println!("bench search step=all_off page={page} count={count:?} rows={rows:?}");
            }
            bench_quit(&app);
        });
        glib::ControlFlow::Break
    });
}

/// `answers:<query>;<query>;…` puts each query in the box whole, after the window's first git
/// refreshes are in, and once its answer has settled says how many rows it drew and the main
/// thread's CPU time over the wait and in each frame that took a millisecond or more: the first
/// query's rows are made, the next ones' drawn into the rows already listed.
async fn bench_answers(app: Rc<App>, queries: Vec<String>) {
    glib::timeout_future(SETTLE).await;
    for query in queries {
        let Some(sidebar) = app.sidebar.get() else {
            break;
        };
        let frames = frames(&app.window);
        let asked = cpu();
        sidebar.set_search_text(&query);
        glib::timeout_future(SETTLE).await;
        let (_, rows, _) = sidebar.search_state();
        let costs = frame_costs(&frames.borrow());
        let worst = costs.iter().map(|(_, cpu)| *cpu).fold(0.0, f64::max);
        let shown: Vec<String> = costs.iter().map(|(_, cpu)| format!("{cpu:.0}")).collect();
        println!(
            "bench search answer query={query:?} rows={} frames_cpu_ms={shown:?} \
             worst_cpu_ms={worst:.1} cpu_ms={:.0}",
            rows.len(),
            (cpu() - asked) as f64 / 1e6,
        );
    }
    bench_quit(&app);
}

/// A frame phase's end: its first letter, when, and the main thread's CPU time then.
pub(super) type Mark = (char, Instant, u64);

/// The window's frame phases from now on: connected after GTK's own handlers, a before-paint's
/// mark is where a frame starts its animations, styling and layout (the toplevel's compute-size
/// among them), a layout's where they end and painting starts, and a paint's where that ends.
/// Every frame has the first, which a frame with no animation to step has no update for.
pub(super) fn frames(window: &impl IsA<gtk::Widget>) -> Rc<RefCell<Vec<Mark>>> {
    let marks = Rc::new(RefCell::new(Vec::new()));
    if let Some(clock) = window.frame_clock() {
        let mark = |phase: char| {
            let marks = marks.clone();
            move |_: &gdk::FrameClock| marks.borrow_mut().push((phase, Instant::now(), cpu()))
        };
        clock.connect_before_paint(mark('b'));
        clock.connect_layout(mark('l'));
        clock.connect_paint(mark('p'));
    }
    marks
}

/// The longest the main thread has been held from now on, in milliseconds of its CPU time between
/// two turns of its loop a millisecond apart: a frame, or work between frames that delays the
/// next one. Kept up for as long as the cell is held.
pub(super) fn holds() -> Rc<Cell<f64>> {
    let longest = Rc::new(Cell::new(0.0));
    let (held, mut last) = (longest.clone(), cpu());
    glib::timeout_add_local(Duration::from_millis(1), move || {
        if Rc::strong_count(&held) == 1 {
            return glib::ControlFlow::Break;
        }
        let now = cpu();
        held.set(f64::max(held.get(), (now - last) as f64 / 1e6));
        last = now;
        glib::ControlFlow::Continue
    });
    longest
}

/// Each frame that took a millisecond or more of the main thread's CPU time: when it started,
/// and that time in milliseconds.
pub(super) fn frame_costs(marks: &[Mark]) -> Vec<(Instant, f64)> {
    (marks.windows(3))
        .filter_map(|w| match w {
            [('b', at, b), ('l', ..), ('p', _, p)] => Some((*at, (p - b) as f64 / 1e6)),
            _ => None,
        })
        .filter(|(_, cpu)| *cpu >= 1.0)
        .collect()
}

/// Each frame since the last keystroke that took a millisecond or more of the main thread, and
/// how many widgets the list held for its rows at the end.
fn print_frames(app: &Rc<App>, typed_at: Instant, frames: &RefCell<Vec<Mark>>) {
    for (at, cpu) in frame_costs(&frames.borrow()) {
        let at = (at - typed_at).as_secs_f64() * 1000.0;
        println!("bench search frame at_ms={at:.0} cpu_ms={cpu:.1}");
    }
    let view = app.sidebar.get().and_then(|s| s.search_view());
    let widgets = view.map_or(0, |view| view.observe_children().n_items());
    println!("bench search list_widgets={widgets}");
}

/// One change of the rows: every name while they fit on a line, the first and last few past that.
fn bench_type_print(ms: u128, (page, rows, count): &(String, Vec<String>, String)) {
    let names = match rows.len() {
        0..=12 => format!("{rows:?}"),
        n => format!("{:?} … {:?}", &rows[..6], &rows[n - 4..]),
    };
    println!(
        "bench search ms={ms} page={page} count={count:?} rows={} {names}",
        rows.len()
    );
}

fn bench_search_print(app: &Rc<App>, step: &str) {
    let Some(sidebar) = app.sidebar.get() else {
        return println!("bench search step={step} pane=none");
    };
    let (page, rows, count) = sidebar.search_state();
    let rows = rows.len();
    let (button, sensitive) = sidebar.replace_all_state();
    println!(
        "bench search step={step} page={page} rows={rows} count={count:?} button=\"{button}\" \
         sensitive={sensitive}"
    );
}

/// Files beside the one `=more:` opens, each holding the query twice, so the list scrolls.
const MORE_BESIDE: usize = 30;
/// How long `=click:` waits for the press.
const CLICK_WAIT: Duration = Duration::from_secs(20);

/// The note `=more:` opens: named to sort among the others, so the exact scan, which lists in
/// path order, puts it in the middle of the list.
/// `ACCENT_BENCH_SEARCH=label:<query>` writes a two-page diagram holding `<query>` in a bold
/// label on its second page, searches for it and prints each row as its name and dim line, which
/// must name the page (`Second`), not a line; then opens the first row as a click does and prints
/// the page the diagram shows and what is selected, which must be `page=1` and `["found"]`. Once
/// ranked, then with the replace row open. `=label:<query>:xml` saves it as a plain `.xml`.
fn bench_label(app: Rc<App>, query: String, ext: &'static str) {
    let rel = format!("{NOTE}.{ext}");
    let path = app.root().join(&rel);
    let cell = |id: &str, label: &str| {
        format!(
            r#"<mxCell id="{id}" value="{label}" style="html=1;" vertex="1" parent="1"><mxGeometry x="40" y="40" width="160" height="60" as="geometry"/></mxCell>"#
        )
    };
    let page = |name: &str, cells: &str| {
        format!(
            r#"<diagram name="{name}" id="{name}"><mxGraphModel><root><mxCell id="0"/><mxCell id="1" parent="0"/>{cells}</root></mxGraphModel></diagram>"#
        )
    };
    let xml = format!(
        "<mxfile>{}{}</mxfile>",
        page("First", &cell("other", "nothing here")),
        page(
            "Second",
            &cell("found", &format!("&lt;b&gt;{query}&lt;/b&gt; label"))
        )
    );
    if let Err(e) = std::fs::write(&path, xml) {
        println!("bench search label wrote=false {e}");
        return bench_quit(&app);
    }
    let Some(sidebar) = app.sidebar.get() else {
        return bench_quit(&app);
    };
    sidebar.show_pane("search");
    sidebar.set_search_text(&query);
    glib::timeout_add_local_once(SETTLE, move || {
        bench_label_open(&app, "ranked");
        let app2 = app.clone();
        glib::timeout_add_local_once(SETTLE, move || {
            bench_label_opened(&app2, "ranked");
            if let Some(sidebar) = app2.sidebar.get() {
                sidebar.show_replace();
            }
            glib::timeout_add_local_once(SETTLE, move || {
                bench_label_open(&app2, "exact");
                glib::timeout_add_local_once(SETTLE, move || {
                    bench_label_opened(&app2, "exact");
                    bench_search_remove(&[path]);
                    bench_quit(&app2);
                });
            });
        });
    });
}

/// `ACCENT_BENCH_SEARCH=pdf:<word>` writes a three-page PDF that says `word` on its third page
/// alone, waits for the PDF text pass to read it, searches for `word`, prints the rows, opens the
/// first and prints the page the PDF shows and its find's count — expected `page=3 matches=1 of 1`
/// — and, under `ACCENT_BENCH_SHOTS=<dir>`, saves the window as `pdf-hit.png` there. Then the real
/// Ctrl+Shift+F, through XTEST, over a selection on the page (`pdf seeded "The third"`), over one
/// in the find bar's box (`find seeded "names"`) and over that box with nothing selected,
/// which leaves Search's query as it was though the page keeps its selection (`find kept "old
/// query"`). Writes a file into the vault and takes it away.
fn bench_pdf(app: Rc<App>, word: String) {
    let path = app.root().join(format!("{NOTE}.pdf"));
    let pages = [
        "The first page",
        "The second page",
        &format!("The third page names {word}"),
    ];
    // A4, so the page the view says it is on is the one at its top.
    let written = cairo::PdfSurface::new(595.0, 842.0, &path).and_then(|surface| {
        let cr = cairo::Context::new(&surface)?;
        cr.set_font_size(14.0);
        for text in pages {
            cr.move_to(60.0, 120.0);
            cr.show_text(text)?;
            cr.show_page()?;
        }
        drop(cr);
        surface.finish();
        Ok(())
    });
    if let Err(e) = written {
        println!("bench search pdf wrote=false {e}");
        return bench_quit(&app);
    }
    let rel = format!("{NOTE}.pdf");
    let since = Instant::now();
    glib::spawn_future_local(async move {
        // Read once its row says a page: the pass may have a vault's worth before it.
        let read = loop {
            let vault = app.vault().cloned();
            let (word, rel) = (word.clone(), rel.clone());
            let hit = crate::work::off_thread("search", move || {
                let hits = vault?.search(&word, 10, false).ok()?;
                hits.into_iter()
                    .find(|h| h.rel_path == rel && h.page.is_some())
            })
            .await
            .flatten();
            if hit.is_some() || since.elapsed() > INDEXED {
                break hit.is_some();
            }
            glib::timeout_future(Duration::from_millis(200)).await;
        };
        println!(
            "bench search pdf read={read} after_ms={}",
            since.elapsed().as_millis()
        );
        let Some(sidebar) = app.sidebar.get().filter(|_| read) else {
            bench_search_remove(&[path]);
            return bench_quit(&app);
        };
        sidebar.show_pane("search");
        sidebar.set_search_text(&word);
        glib::timeout_future(SETTLE).await;
        bench_label_open(&app, "pdf");
        glib::timeout_future(SETTLE).await;
        match app.active_pdf() {
            Some(tab) => println!(
                "bench search pdf opened page={} matches={}",
                tab.current_page() + 1,
                tab.matches_label()
            ),
            None => println!("bench search pdf opened=none"),
        }
        if let Ok(dir) = std::env::var("ACCENT_BENCH_SHOTS") {
            let shot = Path::new(&dir).join("pdf-hit.png");
            println!(
                "bench search pdf shot={}",
                super::minimap::window_png(&app.window, &shot)
            );
        }
        if let (Some(tab), Some([query, _])) = (app.active_pdf(), sidebar.search_boxes()) {
            super::git::xtest("move 700 400; focus").await;
            let search = || super::git::xtest("key ctrl+shift+f");
            let pause = || glib::timeout_future(Duration::from_millis(300));
            tab.show_link(2, Some([0, 0, 0, 9]));
            pause().await;
            tab.views()[0].grab_focus();
            search().await;
            println!("bench search pdf seeded {:?}", query.text());
            let _ = WidgetExt::activate_action(&app.window, "win.find", None);
            let find = app.pane().find.query_box().clone();
            find.set_text("names zebrafish");
            pause().await;
            find.select_region(0, 5);
            pause().await;
            search().await;
            println!("bench search find seeded {:?}", query.text());
            sidebar.set_search_text("old query");
            find.grab_focus();
            pause().await;
            find.set_position(-1);
            pause().await;
            search().await;
            println!("bench search find kept {:?}", query.text());
        }
        glib::timeout_future(SETTLE).await;
        bench_search_remove(&[path]);
        bench_quit(&app);
    });
}

/// Print the rows as they are drawn, name and dim line, and open the first as a click does.
fn bench_label_open(app: &Rc<App>, mode: &str) {
    let Some(view) = app.sidebar.get().and_then(|s| s.search_view()) else {
        return;
    };
    let label = |w: Option<gtk::Widget>| w.and_downcast::<gtk::Label>().map(|l| l.text());
    let mut rows = Vec::new();
    let mut child = view.first_child();
    while let Some(item) = child {
        if let Some(head) = item.first_child().and_then(|row| row.first_child()) {
            let name = label(head.first_child().and_then(|i| i.next_sibling()));
            rows.push(format!(
                "{} | {}",
                name.unwrap_or_default(),
                label(head.last_child()).unwrap_or_default()
            ));
        }
        child = item.next_sibling();
    }
    println!("bench search label={mode} rows={rows:?}");
    view.emit_by_name::<()>("activate", &[&0u32]);
}

/// What the diagram the row opened shows.
fn bench_label_opened(app: &Rc<App>, mode: &str) {
    match app.active_diagram() {
        Some(tab) => println!(
            "bench search label={mode} opened page={} selection={:?}",
            tab.page_index(),
            tab.selection()
        ),
        None => println!("bench search label={mode} opened=none"),
    }
}

fn more_note() -> String {
    format!("{NOTE}-15more.md")
}

/// `ACCENT_BENCH_SEARCH=more:<query>[:<n>]` opens a capped file's tail among thirty two-hit
/// files, ranked then exact. Default `n` is 12. Expected row count grows by N−1, capped at 100
/// additional matches with another tail if needed; counts, tabs, scroll, row position and
/// selection stay stable. Requery retains expansion; a capitalised new query resets it.
///
/// `=click:` prints `aim <x> <y>` and waits 20 s for `build-aux/xtest.py <display> "move <x>
/// <y>; down; up"`.
fn bench_more(app: Rc<App>, query: String, lines: usize, click: bool) {
    let Some(sidebar) = app.sidebar.get() else {
        return bench_quit(&app);
    };
    let paths = bench_search_paths(&app, MORE_BESIDE);
    bench_search_write(&paths, &query);
    let more = app.root().join(more_note());
    let body: String = (1..=lines)
        .map(|i| format!("line {i} holds {query}\n"))
        .collect();
    if let Err(e) = std::fs::write(&more, body) {
        println!("bench search wrote=false {e}");
    }
    sidebar.show_pane("search");
    sidebar.set_search_text(&query);
    glib::timeout_add_local_once(SETTLE, move || {
        bench_more_open(app, query, "ranked", click, move |app, query| {
            if let Some(sidebar) = app.sidebar.get() {
                sidebar.set_search_text(&query);
                sidebar.show_replace();
            }
            glib::timeout_add_local_once(SETTLE, move || {
                bench_more_open(app, query, "exact", click, move |app, _| {
                    bench_search_remove(&paths);
                    bench_search_remove(&[more]);
                    bench_quit(&app);
                })
            });
        })
    });
}

/// One mode of `=more:`: centre the tail row, open it, and print what the list did.
fn bench_more_open(
    app: Rc<App>,
    query: String,
    mode: &'static str,
    click: bool,
    then: impl FnOnce(Rc<App>, String) + 'static,
) {
    let (Some(sidebar), Some(view)) = (
        app.sidebar.get(),
        app.sidebar.get().and_then(|s| s.search_view()),
    ) else {
        return bench_quit(&app);
    };
    let (_, rows, _) = sidebar.search_state();
    let Some(tail) = rows.iter().position(|r| r.starts_with('+')) else {
        println!("bench search more={mode} tail=none rows={}", rows.len());
        return then(app, query);
    };
    let tail_label = rows[tail].clone();
    view.scroll_to(tail as u32, gtk::ListScrollFlags::NONE, None);
    // A frame or two for the list to lay itself out at each new scroll.
    glib::timeout_add_local_once(Duration::from_millis(300), move || {
        if let (Some(adj), Some(y)) = (view.vadjustment(), bench_row_y(&view, "", &tail_label)) {
            let top = (adj.value() + y - adj.page_size() / 2.0).max(0.0);
            adj.set_value(top.min(adj.upper() - adj.page_size()));
        }
        if let Some(selection) = view.model().and_downcast::<gtk::SingleSelection>() {
            selection.set_selected(tail as u32);
        }
        glib::timeout_add_local_once(Duration::from_millis(300), move || {
            bench_more_activate(app, view, query, mode, tail, click, then)
        });
    });
}

/// `=more:`'s tail row, centred: print the list, open the row, and print it again.
fn bench_more_activate(
    app: Rc<App>,
    view: gtk::ListView,
    query: String,
    mode: &'static str,
    tail: usize,
    click: bool,
    then: impl FnOnce(Rc<App>, String) + 'static,
) {
    let Some(sidebar) = app.sidebar.get() else {
        return bench_quit(&app);
    };
    let (_, rows, _) = sidebar.search_state();
    let (seen, tail_label) = (rows.len(), rows[tail].clone());
    let file = more_note();
    bench_more_print(&app, &view, mode, "before", ("", &tail_label));
    let tabs = app.open_tabs().len();
    let frames = frames(&app.window);
    let hold = holds();
    let asked = Instant::now();
    let wait = match click {
        true => {
            match bench_row_aim(&view, &tail_label) {
                Some((x, y)) => println!("bench search more={mode} aim {x:.0} {y:.0}"),
                None => println!("bench search more={mode} aim=none"),
            }
            CLICK_WAIT
        }
        false => {
            view.emit_by_name::<()>("activate", &[&(tail as u32)]);
            SETTLE
        }
    };
    // Taken once, by the look that sees the rows change.
    let mut next = Some((then, tail_label));
    glib::timeout_add_local(LOOK, move || {
        let now = app.sidebar.get().map_or(seen, |s| s.search_state().1.len());
        if now == seen && asked.elapsed() < wait {
            return glib::ControlFlow::Continue;
        }
        let Some((then, tail_label)) = next.take() else {
            return glib::ControlFlow::Break;
        };
        println!(
            "bench search more={mode} opened_ms={} tabs_opened={}",
            asked.elapsed().as_millis(),
            app.open_tabs().len() - tabs
        );
        let (app, view, query, file) = (app.clone(), view.clone(), query.clone(), file.clone());
        let (frames, hold) = (frames.clone(), hold.clone());
        // Printed a moment later, once the list has laid the new rows out.
        glib::timeout_add_local_once(Duration::from_millis(300), move || {
            let costs = frame_costs(&frames.borrow());
            let shown: Vec<String> = costs.iter().map(|(_, cpu)| format!("{cpu:.0}")).collect();
            let worst = costs.iter().map(|(_, cpu)| *cpu).fold(0.0, f64::max);
            println!(
                "bench search more={mode} frames_cpu_ms={shown:?} worst_cpu_ms={worst:.1} \
                 hold_ms={:.1}",
                hold.get()
            );
            bench_more_print(&app, &view, mode, "after", (&file, "line 6"));
            if let Some(sidebar) = app.sidebar.get() {
                sidebar.requery_search();
            }
            glib::timeout_add_local_once(SETTLE, move || {
                bench_more_print(&app, &view, mode, "requery", (&file, "line 6"));
                if let Some(sidebar) = app.sidebar.get() {
                    sidebar.set_search_text(&query.to_uppercase());
                }
                glib::timeout_add_local_once(SETTLE, move || {
                    bench_more_print(&app, &view, mode, "reset", ("", &tail_label));
                    then(app, query);
                });
            });
        });
        glib::ControlFlow::Break
    });
}

/// What `=more:` reads at each step; `at` names the row whose place on the list is printed, by
/// its name and its dim line.
fn bench_more_print(app: &Rc<App>, view: &gtk::ListView, mode: &str, step: &str, at: (&str, &str)) {
    let Some(sidebar) = app.sidebar.get() else {
        return;
    };
    let (page, rows, count) = sidebar.search_state();
    let tails: Vec<&String> = rows.iter().filter(|r| r.starts_with('+')).collect();
    let selected = view
        .model()
        .and_downcast::<gtk::SingleSelection>()
        .map(|s| s.selected());
    let scroll = view.vadjustment().map(|a| a.value());
    println!(
        "bench search more={mode} step={step} page={page} rows={} count={count:?} tabs={} \
         scroll={scroll:?} y={:?} {:?} selected={selected:?} tails={tails:?}",
        rows.len(),
        app.open_tabs().len(),
        bench_row_y(view, at.0, at.1),
        at.1,
    );
}

/// Where on the screen the middle of the tail row with the dim line `dir` is. With no window
/// manager under Xvfb the window's surface sits at the screen's corner, so that is the widget's
/// place in the surface.
fn bench_row_aim(view: &gtk::ListView, dir: &str) -> Option<(f64, f64)> {
    let y = bench_row_y(view, "", dir)?;
    let root = view.root()?;
    let native = view.native()?;
    let (sx, sy) = native.surface_transform();
    let at = view.compute_point(&root, &gtk::graphene::Point::new(40.0, y as f32 + 12.0))?;
    Some((f64::from(at.x()) + sx, f64::from(at.y()) + sy))
}

/// How far down the list's visible part the row named `name` with the dim line `dir` sits, or
/// `None` while it is not laid out. Each list child holds one row: the head box of icon, name and
/// dim line, above the snippet.
fn bench_row_y(view: &gtk::ListView, name: &str, dir: &str) -> Option<f64> {
    let label = |w: Option<gtk::Widget>| w.and_downcast::<gtk::Label>().map(|l| l.text());
    let mut child = view.first_child();
    while let Some(item) = child {
        let head = item.first_child().and_then(|row| row.first_child());
        if let Some(head) = head {
            let icon = head.first_child();
            let found = label(icon.and_then(|i| i.next_sibling())).as_deref() == Some(name)
                && label(head.last_child()).as_deref() == Some(dir);
            if found && item.is_child_visible() {
                return item.compute_bounds(view).map(|b| f64::from(b.y()));
            }
        }
        child = item.next_sibling();
    }
    None
}

//! Drill a diagram's comparison from a Git row: its drawing, the changes stepped through and
//! flipped between the versions by the palette and by the canvas's keys, Show Changes and Show
//! Drawing.

use super::*;
use crate::diagram::compare::Facts;

/// Open `d.drawio`'s comparison of HEAD with HEAD~1, or with `worktree:<rel>` its working tree's
/// with the index and then with the file deleted, from a scratch repository (`diagram_repo` in
/// `build-aux/drills.sh`), and print what the drawing shows as it opens, as Show Old Version
/// flips it, as `o`, `n` and `p` typed on the canvas (XTEST) and Next Change step through it, and
/// as Show Changes and Show Drawing are let go and pressed again.
pub(in crate::bench) fn bench_compare_drawing(app: &Rc<App>, rel: &str) {
    app.show_pane("git");
    if let Some(rels) = rel.strip_prefix("kept:") {
        return kept(app, rels, true);
    }
    if let Some(rels) = rel.strip_prefix("back:") {
        return kept(app, rels, false);
    }
    if let Some(rel) = rel.strip_prefix("retry:") {
        return retry(app, rel);
    }
    let (worktree, rel) = match rel.strip_prefix("worktree:") {
        Some(rel) => (true, rel.to_string()),
        None => (false, rel.to_string()),
    };
    let app = app.clone();
    glib::spawn_future_local(async move {
        let wait = |ms| glib::timeout_future(Duration::from_millis(ms));
        let root = app.root();
        let git_cmd = move |args: &[&str]| {
            std::process::Command::new("git")
                .args(args)
                .current_dir(&root)
                .output()
                .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
                .unwrap_or_default()
        };
        wait(2500).await;
        for _ in 0..120 {
            if app.git.get().is_some_and(|git| git.has_repos()) {
                break;
            }
            wait(250).await;
        }
        let Some(git) = app.git.get().filter(|git| git.has_repos()).cloned() else {
            println!("bench compare_drawing no_repo");
            return bench_quit(&app);
        };
        let said = app.toasted.get();
        // The longest the main loop went without turning while the comparison opened.
        let (worst, last) = (Rc::new(Cell::new(0.0)), Rc::new(Cell::new(Instant::now())));
        let beat = glib::timeout_add_local(Duration::from_millis(1), {
            let (worst, last) = (worst.clone(), last.clone());
            move || {
                let now = Instant::now();
                worst.set(f64::max(worst.get(), ms_since(last.replace(now))));
                glib::ControlFlow::Continue
            }
        });
        let started = Instant::now();
        let key = match worktree {
            true => {
                git.compare_worktree(&rel);
                format!("diff:worktree:{rel}")
            }
            false => {
                let oid = git_cmd(&["rev-parse", "--short=7", "HEAD"]);
                let parent = git_cmd(&["rev-parse", "--short=7", "HEAD~1"]);
                git.compare_commit(&rel, &oid, &parent);
                format!("diff:commit:{oid}:{rel}")
            }
        };
        let diff = || match app.doc_for(&key) {
            Some(Doc::Diff(diff)) => Some(diff),
            _ => None,
        };
        let facts = || diff()?.drawing()?.facts();
        for _ in 0..200 {
            if facts().is_some() || app.toasted.get() > said {
                break;
            }
            wait(50).await;
        }
        let opened = started.elapsed().as_millis();
        beat.remove();
        let Some(diff) = diff() else {
            println!(
                "bench compare_drawing none doc={:?} toasts={}",
                app.doc_for(&key).map(|d| d.key()),
                app.toasted.get() - said
            );
            return bench_quit(&app);
        };
        wait(300).await;
        let Some(f) = facts() else {
            println!(
                "bench compare_drawing undrawn shown={:?}",
                diff.drawing_shown()
            );
            return bench_quit(&app);
        };
        if worktree {
            println!(
                "bench compare_drawing worktree doc=diff toasts={} {}",
                app.toasted.get() - said,
                counts(&f)
            );
            // Deleted, the file is the old version alone, shown red whatever the flip said.
            let _ = std::fs::remove_file(app.root().join(&rel));
            git.compare_worktree(&rel);
            for _ in 0..100 {
                wait(100).await;
                if facts().is_some_and(|f| f.old) {
                    break;
                }
            }
            if let Some(f) = facts() {
                println!("bench compare_drawing deleted {}", line(&f));
            }
            return bench_quit(&app);
        }
        println!("bench compare_drawing opened {}", line(&f));
        println!("bench compare_drawing pages {:?}", f.pages);
        println!(
            "bench compare_drawing ms opened={opened} held={:.1}",
            worst.get()
        );
        println!("bench compare_drawing text built={}", diff.text_built());
        let run = |action: &str| WidgetExt::activate_action(&app.window, action, None).is_ok();
        // Show Old Version keeps the zoom and the page point in the middle of the view.
        app.sync_applicable();
        let listed = (app.listed())("win.diff-show-old");
        run("win.diff-show-old");
        wait(300).await;
        if let Some(old) = facts() {
            let kept = old.scale == f.scale
                && (old.middle.x - f.middle.x).abs() < 1.0
                && (old.middle.y - f.middle.y).abs() < 1.0;
            println!(
                "bench compare_drawing old listed={listed} {} kept={kept}",
                line(&old)
            );
        }
        run("win.diff-show-old");
        wait(300).await;
        // The canvas's own keys, typed: `o` flips and flips back, `n` goes to the first change and
        // `p` from there round to the last page's last.
        let canvas = diff.key_target();
        if let Some(at) = crate::bench::diagram::middle_on_screen(&app, &canvas) {
            super::super::git::xtest(&format!("move {at}; focus; down; up")).await;
            for key in ["o", "o", "n", "p"] {
                super::super::git::xtest(&format!("key {key}")).await;
                if let Some(f) = facts() {
                    println!("bench compare_drawing key {key} {}", line(&f));
                }
            }
        }
        // Next Change round from the last page to the first and through it, flipping to the
        // version holding each change, then on to the next page with changes, and round again.
        for _ in 0..6 {
            run("win.diff-next-change");
            wait(400).await;
            if let Some(f) = facts() {
                println!("bench compare_drawing next {}", line(&f));
            }
        }
        // Show Changes let go: the commit's version alone and unmarked, and back.
        diff.toggle_changes();
        wait(300).await;
        if let Some(f) = facts() {
            println!("bench compare_drawing alone {}", line(&f));
        }
        diff.toggle_changes();
        wait(300).await;
        if let Some(f) = facts() {
            println!("bench compare_drawing again {}", line(&f));
        }
        // Show Drawing let go: the XML comparison, with the find bar's columns, and back.
        app.sync_applicable();
        let listed = (app.listed())("win.diff-show-drawing");
        run("win.diff-show-drawing");
        wait(300).await;
        println!("bench compare_drawing text built={}", diff.text_built());
        app.sync_applicable();
        println!(
            "bench compare_drawing xml listed={listed} drawing={:?} finder={} next={}",
            diff.drawing_shown(),
            diff.finder(None).is_some(),
            (app.listed())("win.diff-next-change"),
        );
        run("win.diff-show-drawing");
        wait(300).await;
        println!(
            "bench compare_drawing drawing again={:?} finder={}",
            diff.drawing_shown(),
            diff.finder(None).is_some()
        );
        bench_quit(&app);
    });
}

/// `kept:<rel>,…` compares each file's working tree, keeps its tab and saves the session, and
/// `back:<rel>,…`, the next launch, waits for the session restore: each prints whether the
/// comparison's tab of its own is there, drawn.
fn kept(app: &Rc<App>, rels: &str, save: bool) {
    let (app, rels) = (app.clone(), rels.to_string());
    glib::spawn_future_local(async move {
        let wait = |ms| glib::timeout_future(Duration::from_millis(ms));
        let Some(git) = repos(&app).await else {
            println!("bench compare_drawing no_repo");
            return bench_quit(&app);
        };
        if !save {
            for _ in 0..100 {
                if app.restored.get() && app.pending.waiting().is_empty() {
                    break;
                }
                wait(100).await;
            }
        }
        let filled = |key: &str| matches!(app.doc_for(key), Some(Doc::Diff(d)) if d.filled());
        for rel in rels.split(',') {
            let key = format!("diff:worktree:{rel}");
            if save {
                git.compare_worktree(rel);
            }
            for _ in 0..100 {
                if filled(&key) {
                    break;
                }
                wait(50).await;
            }
            let drawn = match app.doc_for(&key) {
                Some(Doc::Diff(diff)) => Some(diff.drawing().is_some()),
                _ => None,
            };
            if let Some(doc) = app.doc_for(&key).filter(|_| save) {
                app.pane().keep(doc.page());
            }
            let said = if save { "kept" } else { "back" };
            println!("bench compare_drawing {said} {key} drawn={drawn:?}");
        }
        if save {
            app.save_session();
        }
        bench_quit(&app);
    });
}

/// `retry:<rel>`, under `ACCENT_BENCH_FAIL_GIT_READ`, compares `rel`'s working tree, whose first
/// read fails, keeps the tab that says so, as a double click on its title would, presses its
/// Retry, and prints what is open once the comparison is in: its tab of its own, drawn, and the
/// file's tab, no longer saying it failed.
fn retry(app: &Rc<App>, rel: &str) {
    let (app, rel) = (app.clone(), rel.to_string());
    glib::spawn_future_local(async move {
        let wait = |ms| glib::timeout_future(Duration::from_millis(ms));
        let Some(git) = repos(&app).await else {
            println!("bench compare_drawing no_repo");
            return bench_quit(&app);
        };
        let key = format!("diff:worktree:{rel}");
        let kind = |key: &str| match app.doc_for(key)? {
            Doc::Loading(_) => Some("loading"),
            Doc::Diff(_) => Some("diff"),
            Doc::Diagram(_) => Some("diagram"),
            _ => Some("other"),
        };
        // Whether the tab's stack shows its failure page.
        let failed = |key: &str| {
            let stack = app.doc_for(key).map(|doc| doc.page().child());
            let stack = stack.and_then(|child| child.downcast::<gtk::Stack>().ok());
            let page = stack.and_then(|stack| stack.visible_child_name());
            page.is_some_and(|page| page == "failed")
        };
        let said = app.toasted.get();
        git.compare_worktree(&rel);
        for _ in 0..100 {
            if failed(&rel) || failed(&key) {
                break;
            }
            wait(50).await;
        }
        let page = [&rel, &key].into_iter().find(|key| failed(key));
        let button = page.and_then(|key| app.doc_for(key)).and_then(|doc| {
            find_widget(&doc.page().child(), &|w| {
                w.downcast_ref::<gtk::Button>()
                    .is_some_and(|b| b.label().as_deref() == Some("Retry"))
            })
        });
        println!("bench compare_drawing failed in={page:?}");
        if let Some(doc) = page.and_then(|key| app.doc_for(key)) {
            app.pane().keep(doc.page());
        }
        if let Some(button) = button.and_downcast::<gtk::Button>() {
            button.emit_clicked();
        }
        for _ in 0..100 {
            wait(50).await;
            if matches!(app.doc_for(&key), Some(Doc::Diff(d)) if d.filled()) {
                break;
            }
        }
        wait(500).await;
        let drawn = match app.doc_for(&key) {
            Some(Doc::Diff(diff)) => Some(diff.drawing().is_some()),
            _ => None,
        };
        println!(
            "bench compare_drawing retried drawn={drawn:?} file={:?} failed={} toasts={}",
            kind(&rel),
            failed(&rel),
            app.toasted.get() - said
        );
        bench_quit(&app);
    });
}

/// The Git pane once it has found the vault's repository, `None` if it never does.
async fn repos(app: &Rc<App>) -> Option<Rc<crate::git::Panel>> {
    glib::timeout_future(Duration::from_millis(2500)).await;
    for _ in 0..120 {
        if app.git.get().is_some_and(|git| git.has_repos()) {
            break;
        }
        glib::timeout_future(Duration::from_millis(250)).await;
    }
    app.git.get().filter(|git| git.has_repos()).cloned()
}

/// The counts of the pair shown, as `+added-removed~changed`.
fn counts(f: &Facts) -> String {
    let (added, removed, changed) = f.counts;
    format!("counts=+{added}-{removed}~{changed}")
}

/// What the drawing shows, on one line.
fn line(f: &Facts) -> String {
    format!(
        "page={} {} side={} marks={} current={} flip={} note={:?}",
        f.pair,
        counts(f),
        if f.old { "old" } else { "new" },
        f.marks,
        f.current.as_deref().unwrap_or("-"),
        f.flip,
        f.note.as_deref().unwrap_or(""),
    )
}

//! Drills over the Git pane: its lists, the fetch on opening, and Stage clicks.

use super::*;

/// Show the Git pane, print how many rows its two lists hold, flip the changes list between the
/// tree and the flat view, and activate the history's last row — the Load More row — printing the
/// counts again. The headless image has no pointer, so this is the only way "Load More is the end
/// of the list and paging it in works" and "the tree adds a row per folder" are provable.
pub(super) fn bench_git(app: &Rc<App>) {
    app.show_pane("git");
    let app = app.clone();
    // Long enough for the debounced refresh and its `git status` and `git log` to land.
    glib::timeout_add_local_once(Duration::from_millis(2500), move || {
        let Some(git) = app.git.get() else {
            return bench_quit(&app);
        };
        // Again: the session restore runs in the post-present idle and deliberately puts Files
        // back, so the pane this hook is about is not the one on screen by the time it reads it.
        app.show_pane("git");
        println!(
            "bench git_changes tree={} {}",
            git.tree(),
            git.changes_rows()
        );
        git.set_tree(!git.tree());
        println!(
            "bench git_changes tree={} {}",
            git.tree(),
            git.changes_rows()
        );
        println!("bench git_rows {}", git.log_rows());
        // What the fetch on opening the vault bought: the branch readout the status bar shows —
        // the dot in front of it means uncommitted work — and how many history rows are drawn as
        // not pulled yet, which only a fetch can have found.
        println!(
            "bench git_branch {}",
            git.branch_label(None).unwrap_or_default()
        );
        // `false` on a cold vault: the pane answered while the walk was still going.
        println!("bench git_indexed {}", app.reconciled.get());
        let (local, remote) = git.branch_counts();
        println!("bench git_branches local={local} remote={remote}");
        println!("bench git_not_pulled {}", git.not_pulled_rows());
        println!("bench git_sync {}", git.sync_hint().unwrap_or_default());
        let (live, tip) = git.commit_hint();
        println!("bench git_commit live={live} {}", tip.unwrap_or_default());
        git.activate_last_log_row();
        let app = app.clone();
        glib::timeout_add_local_once(Duration::from_millis(1500), move || {
            if let Some(git) = app.git.get() {
                println!("bench git_rows {}", git.log_rows());
            }
            bench_git_stage(&app);
        });
    });
}

/// Check Git pane visibility before and after `git init`: watcher discovery must reveal the pane
/// when the first repository appears. With `command` (`init:command`), Initialize Git Repository
/// makes it instead, on a remote vault's host too, and a second run is refused. Creates a
/// repository; use a throwaway vault with no existing repository.
pub(super) fn bench_git_init(app: &Rc<App>, command: bool) {
    let app = app.clone();
    glib::spawn_future_local(async move {
        // The first refresh has to have landed, or the pane would be hidden for not having been
        // asked yet rather than for having no repository; a remote vault connects first.
        until("git", "init reconciled", 60000, || app.reconciled.get()).await;
        glib::timeout_future(Duration::from_millis(2500)).await;
        println!("bench git_pane {}", has_git_pane(&app));
        if command {
            let t = Instant::now();
            let _ = WidgetExt::activate_action(&app.window, "win.git-init", None);
            until("git", "init pane", 10000, || has_git_pane(&app)).await;
            let said = find_widget(app.window.upcast_ref(), &|w| {
                w.downcast_ref::<gtk::Label>()
                    .is_some_and(|l| l.label() == "Initialized a Git repository")
            });
            println!(
                "bench git_init pane={} ms={} said={}",
                has_git_pane(&app),
                t.elapsed().as_millis(),
                said.is_some()
            );
            let greyed = app.git.get().is_some_and(|git| git.vault_in_repository());
            let _ = WidgetExt::activate_action(&app.window, "win.git-init", None);
            glib::timeout_future(Duration::from_millis(1500)).await;
            println!(
                "bench git_init again greyed={greyed} said={:?}",
                bench_said(&app)
            );
            return bench_quit(&app);
        }
        let status = std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(app.root())
            .status();
        println!("bench git_init {}", status.is_ok_and(|s| s.success()));
        // The watcher's own debounce, the pane's, and a discovery that runs git per directory.
        glib::timeout_future(Duration::from_millis(4000)).await;
        println!("bench git_pane {}", has_git_pane(&app));
        bench_quit(&app);
    });
}

/// Click a commit immediately after selecting another repository, before refresh; old rows must
/// not be queried against it. Use two repositories with commits.
///
/// Select every repository twice and report immediate cached rows/branch, display delay,
/// `pick_ms`, `stall_ms` and first-row toasts. Cached rows must belong to the selected
/// repository.
pub(super) fn bench_git_switch(app: &Rc<App>) {
    let app = app.clone();
    glib::spawn_future_local(async move {
        let rows = || app.git.get().is_some_and(|git| git.log_rows() > 0);
        until("git", "switch rows", 30000, rows).await;
        let Some(git) = app.git.get().cloned() else {
            return bench_quit(&app);
        };
        println!("bench git_switch before rows={}", git.log_rows());
        let said = app.toasted.get();
        if let Some(name) = git.repo_names().get(1) {
            git.select_repo(name);
        }
        let rows = git.log_rows();
        git.activate_log_row(0);
        glib::timeout_future(Duration::from_millis(1500)).await;
        println!(
            "bench git_switch clicked rows={rows} toasts={} said={:?} after={}",
            app.toasted.get() - said,
            bench_said(&app),
            git.log_rows()
        );
        app.show_pane("git");
        // Every repository twice, starting after the selected one, which the chooser lists first
        // once its pick has landed: each pick a switch.
        let names = git.repo_names();
        for name in names.iter().cycle().skip(1).take(2 * names.len()) {
            // The longest the main loop went without turning, from the pick until its lists are
            // full: a tick asked for every millisecond, and the widest gap between two of them.
            let (worst, last) = (Rc::new(Cell::new(0.0)), Rc::new(Cell::new(Instant::now())));
            let beat = glib::timeout_add_local(Duration::from_millis(1), {
                let (worst, last) = (worst.clone(), last.clone());
                move || {
                    let now = Instant::now();
                    let gap = (now - last.replace(now)).as_secs_f64() * 1000.0;
                    worst.set(f64::max(worst.get(), gap));
                    glib::ControlFlow::Continue
                }
            });
            let (t, said) = (Instant::now(), app.toasted.get());
            git.select_repo(name);
            let pick = t.elapsed().as_secs_f64() * 1000.0;
            let (rows, branch) = (git.log_rows(), git.shown_branch());
            git.activate_log_row(0);
            until("git", "switch log", 10000, || git.log_rows() > 0).await;
            let shown = t.elapsed().as_millis();
            glib::timeout_future(Duration::from_millis(1500)).await;
            beat.remove();
            println!(
                "bench git_switch repo={name} rows={rows} branch={branch} shown_ms={shown} \
                 pick_ms={pick:.1} stall_ms={:.1} toasts={}",
                worst.get(),
                app.toasted.get() - said
            );
        }
        bench_quit(&app);
    });
}

/// Time the Git pane's refreshes around each thing it is asked to do on the selected repository,
/// `rel` being a tracked file of it: an edit on disk, Stage, Unstage, Commit, a Stage while a
/// refresh is on its way, a Commit pressed as soon as a Stage lets go, the background fetch,
/// Sync, a branch switch there and back, a commit expanded, Load More, and a pick of a repository
/// never picked. Each step prints when the pane first showed its outcome, every state it showed
/// on the way, how many of those the pane showed let go of with the outcome still missing, and
/// how many showed an empty history with no bar on its way over it.
/// `rels` is `<rel>,<other>`, two tracked files of the repository, which needs an upstream one
/// commit ahead, a branch `other` and more than a page of history, and the vault a second
/// repository, for the pick.
pub(super) fn bench_git_refresh(app: &Rc<App>, rels: &str) {
    app.show_pane("git");
    let (rel, other) = rels.split_once(',').unwrap_or((rels, ""));
    let (app, rel, other) = (app.clone(), rel.to_string(), other.to_string());
    glib::spawn_future_local(async move {
        let t = Instant::now();
        let rows = || app.git.get().is_some_and(|git| git.log_rows() > 0);
        until("git", "refresh rows", 60000, rows).await;
        println!("bench git_refresh open ms={}", t.elapsed().as_millis());
        let Some(git) = app.git.get().cloned() else {
            return bench_quit(&app);
        };
        app.show_pane("git");
        // The opening's fetch and the walk's looks for repositories, out of the way.
        glib::timeout_future(Duration::from_millis(6000)).await;
        // The branch first on the status bar, and the counts only the opening's fetch can have
        // found: the upstream's commit the peer pushed.
        println!(
            "bench git_bar opened {} counts={}",
            app.statusbar.branch_state(),
            field(&git.shown(), "counts")
        );
        let path = app.root().join(&rel);
        let dir = path.parent().unwrap_or(&path).to_path_buf();
        let run = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(args)
                .current_dir(&dir)
                .output();
            out.map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
                .unwrap_or_default()
        };
        let head = || run(&["rev-parse", "--short=7", "HEAD"]);
        let lists = |shown: &str, list: &str, name: &str| {
            shown
                .split_once(&format!("{list}=["))
                .and_then(|(_, rest)| rest.split_once(']'))
                .is_some_and(|(paths, _)| paths.split(',').any(|p| p.ends_with(name)))
        };
        let name = rel.rsplit('/').next().unwrap_or(&rel).to_string();
        let (staged, changed) = (
            |s: &str| lists(s, "staged", &name) && !lists(s, "changes", &name),
            |s: &str| lists(s, "changes", &name) && !lists(s, "staged", &name),
        );
        let edit = |path: &Path| {
            let text = std::fs::read_to_string(path).unwrap_or_default();
            let _ = std::fs::write(path, format!("{text}edited\n"));
        };
        edit(&path);
        timed_step(&git, "edit", &changed).await;
        git.bench_stage(&rel, true);
        timed_step(&git, "stage", &staged).await;
        git.bench_stage(&rel, false);
        timed_step(&git, "unstage", &changed).await;
        git.bench_stage(&rel, true);
        timed_step(&git, "stage", &staged).await;
        let before = head();
        git.bench_commit("bench git_refresh");
        let done = |s: &str| {
            !lists(s, "staged", &name)
                && field(s, "head") != before
                && field(s, "log") == field(s, "head")
        };
        timed_step(&git, "commit", &done).await;

        // A Stage pressed while a refresh asked before it is still on its way.
        let other_name = other.rsplit('/').next().unwrap_or(&other).to_string();
        edit(&path);
        edit(&app.root().join(&other));
        let both = |s: &str| changed(s) && lists(s, "changes", &other_name);
        timed_step(&git, "edit2", &both).await;
        git.schedule_refresh(crate::git::Depth::Everything);
        glib::timeout_future(Duration::from_millis(700)).await;
        git.bench_stage(&rel, true);
        timed_step(&git, "race_stage", &staged).await;
        git.bench_stage(&rel, false);
        timed_step(&git, "unstage", &changed).await;
        // A Commit pressed the moment a Stage lets go of the pane commits what was staged.
        git.bench_stage(&rel, true);
        let let_go = Instant::now();
        while field(&git.shown(), "held") == "true" && let_go.elapsed() < Duration::from_secs(30) {
            glib::timeout_future(Duration::from_millis(5)).await;
        }
        let before = head();
        git.bench_commit("stage then commit");
        timed_step(&git, "stage_commit", &|s| field(s, "head") != before).await;
        println!(
            "bench git_refresh stage_commit committed={}",
            run(&["show", "--name-only", "--format=", "HEAD"]).replace('\n', ",")
        );
        run(&["commit", "-qam", "the rest"]);
        let clean = |s: &str| !lists(s, "changes", &other_name) && !lists(s, "changes", &name);
        timed_step(&git, "settle", &clean).await;

        // One more commit upstream, pushed by its URL so the remote-tracking branch stays where
        // it was until the fetch.
        let url = run(&["remote", "get-url", "origin"]);
        let ahead = run(&[
            "commit-tree",
            "origin/main^{tree}",
            "-p",
            "origin/main",
            "-m",
            "up",
        ]);
        run(&["push", "-q", &url, &format!("{ahead}:refs/heads/main")]);
        let behind = field(&git.shown(), "counts");
        git.bench_fetch();
        // The status bar's branch says a fetch runs, from the moment it starts until it ends.
        println!("bench git_bar fetch {}", app.statusbar.branch_state());
        let fetched = |s: &str| !field(s, "counts").is_empty() && field(s, "counts") != behind;
        timed_step(&git, "fetch", &fetched).await;
        println!("bench git_bar fetched {}", app.statusbar.branch_state());
        git.sync(None);
        timed_step(&git, "sync", &|s| field(s, "counts").is_empty()).await;
        let main = field(&git.shown(), "branch");
        git.bench_checkout("other");
        let on = |branch: &str, s: &str| field(s, "branch") == branch && field(s, "head") == head();
        timed_step(&git, "switch", &|s| on("other", s)).await;
        git.bench_checkout(&main);
        timed_step(&git, "switch_back", &|s| on(&main, s)).await;

        let rows: u32 = field(&git.shown(), "rows").parse().unwrap_or(0);
        git.activate_log_row(0);
        let more = |s: &str| field(s, "rows").parse().unwrap_or(0) > rows;
        timed_step(&git, "expand", &more).await;
        git.activate_log_row(0);
        timed_step(&git, "collapse", &|s| field(s, "rows").parse() == Ok(rows)).await;
        git.activate_last_log_row();
        timed_step(&git, "load_more", &more).await;
        if let Some(name) = git.repo_names().get(1) {
            git.select_repo(name);
            timed_step(&git, "pick", &|s| field(s, "rows") != "0").await;
        }
        bench_quit(&app);
    });
}

/// A history whose first `git log` fails (`ACCENT_BENCH_FAIL_GIT_LOG`): what stands in its place
/// and whether a toast said it too, then what its Retry brings.
pub(super) fn bench_git_log_failed(app: &Rc<App>) {
    app.show_pane("git");
    let app = app.clone();
    glib::spawn_future_local(async move {
        let git = || app.git.get().cloned();
        let failed = || git().and_then(|git| git.history_failure());
        let Some(why) = until("git", "history failed", 30000, failed).await else {
            return bench_quit(&app);
        };
        // The opening's own toasts, an index's count, come and go meanwhile.
        let toasted = app
            .toasts
            .shown()
            .iter()
            .any(|t| t.contains("did not answer"));
        let rows = git().map_or(0, |git| git.log_rows());
        println!("bench git_log_failed why={why:?} rows={rows} toasted={toasted}");
        if let Some(git) = git() {
            git.bench_retry_history();
            until("git", "history rows", 30000, || git.log_rows() > 0).await;
            println!(
                "bench git_log_failed retried failure={:?} rows={}",
                git.history_failure(),
                git.log_rows() > 0
            );
        }
        bench_quit(&app);
    });
}

/// The value of `key` in a [`crate::git::Panel::shown`] line.
fn field(shown: &str, key: &str) -> String {
    shown
        .split(' ')
        .find_map(|kv| kv.strip_prefix(&format!("{key}=")))
        .unwrap_or_default()
        .to_string()
}

/// Watch the pane after one step of [`bench_git_refresh`] until `done` holds of what it shows,
/// then for 2 s more, which the refreshes a step's `.git` writes schedule land in. Prints the
/// time it took, how many rows the history was spliced, how many states the pane showed let go
/// of with the step's outcome missing once it had been held, how many an empty history without
/// its bar, and each state on the way, from the step itself on.
async fn timed_step(git: &Rc<crate::git::Panel>, step: &str, done: &dyn Fn(&str) -> bool) {
    let t = Instant::now();
    let spliced = Rc::new(Cell::new(0));
    let counting = git.log_store().connect_items_changed({
        let spliced = spliced.clone();
        move |_, _, _, added| spliced.set(spliced.get() + added)
    });
    let mut states = vec![(0, git.shown())];
    let mut at = None;
    while t.elapsed() < Duration::from_secs(30) {
        let shown = git.shown();
        if states.last().is_none_or(|(_, last)| *last != shown) {
            states.push((t.elapsed().as_millis(), shown.clone()));
        }
        if at.is_none() && done(&shown) {
            at = Some(t.elapsed().as_millis());
        }
        if at.is_some_and(|at| t.elapsed().as_millis() > at + 2000) {
            break;
        }
        glib::timeout_future(Duration::from_millis(5)).await;
    }
    let held = states.iter().position(|(_, s)| field(s, "held") == "true");
    let stale = held.map_or(0, |from| {
        let after = &states[from..];
        let let_go = after.iter().skip_while(|(_, s)| field(s, "held") == "true");
        let_go.take_while(|(_, s)| !done(s)).count()
    });
    let bare = states
        .iter()
        .filter(|(_, s)| field(s, "rows") == "0" && !field(s, "bars").ends_with("/true"))
        .count();
    git.log_store().disconnect(counting);
    let at = at.map_or("timeout".to_string(), |ms| ms.to_string());
    println!(
        "bench git_refresh {step} ms={at} states={} spliced={} stale={stale} bare={bare}",
        states.len(),
        spliced.get()
    );
    for (ms, shown) in states {
        println!("bench git_refresh_state {step} +{ms} {shown}");
    }
}

/// Whether the sidebar is showing a Git pane at all, which is the whole readout above: the pane
/// appearing is a switcher icon, and the headless image has no pointer to find it with.
fn has_git_pane(app: &Rc<App>) -> bool {
    app.sidebar.get().is_some_and(|s| s.has_pane("git"))
}

/// The changes list's splices, printed as they happen, across a refresh that changes nothing and
/// two Stage clicks, and whether a row below the staged one kept its widget. A row that is spliced
/// out from under a press loses its release, so this is the headless half of "rapid Stage clicks
/// all land". Point it at a repository with `b.md` and `c.md` modified and `new.md` untracked at
/// its root, and nothing staged; elsewhere it prints the splices and the clicks it could not make.
fn bench_git_stage(app: &Rc<App>) {
    let app = app.clone();
    glib::spawn_future_local(async move {
        let Some(git) = app.git.get() else {
            return bench_quit(&app);
        };
        git.set_tree(true);
        let list = git.divider().start_child();
        let view = list
            .as_ref()
            .and_then(|w| find_widget(w, &|w| w.is::<gtk::ListView>()))
            .and_downcast::<gtk::ListView>();
        if let Some(model) = view.as_ref().and_then(|v| v.model()) {
            model.connect_items_changed(|_, at, removed, added| {
                println!("bench git_splice at={at} removed={removed} added={added}");
            });
        }
        let row = |path: &str| list.as_ref().and_then(|list| change_row(list, path));
        let click = |path: &str, tooltip: &str| {
            let button = row(path).and_then(|r| row_button(&r, tooltip));
            println!("bench git_click {path} {tooltip} {}", button.is_some());
            if let Some(button) = button {
                button.emit_clicked();
            }
        };
        if let Some(list) = list.as_ref() {
            bench_git_hover(list, "src").await;
        }
        bench_git_commit(&app, git.divider().end_child()).await;
        // The command's own refresh and the one its `.git` write schedules both land in this.
        let settle = || glib::timeout_future(Duration::from_millis(1500));

        println!("bench git_step refresh_unchanged");
        git.schedule_refresh(crate::git::Depth::Everything);
        settle().await;

        for (staged, below) in [("b.md", "c.md"), ("c.md", "new.md")] {
            println!("bench git_step stage {staged}");
            let before = row(below);
            click(staged, "Stage");
            // At once, before git has answered: the press is what the pane shows.
            println!("bench git_held {}", git.held_hint());
            if staged == "b.md" {
                git.sync(None);
                println!("bench git_refused {:?}", bench_said(&app));
            }
            settle().await;
            println!("bench git_held {}", git.held_hint());
            let kept = before.is_some() && before == row(below);
            println!("bench git_kept {below} {kept}");
        }
        println!("bench git_changes_rows {}", git.changes_rows());
        if let Some(view) = &view {
            bench_git_headers(view);
        }

        // A folder's own buttons: all of `src` into the index and out again, then its Discard,
        // whose question is printed and answered — and the permanent delete's too, where the
        // scratch directory has no trash.
        for tooltip in ["Stage", "Unstage"] {
            println!("bench git_step folder {tooltip}");
            click("src", tooltip);
            settle().await;
            println!("bench git_changes_rows {}", git.changes_rows());
        }
        println!("bench git_step folder Discard");
        click("src", "Discard");
        // Discard, and the Delete Permanently the untracked half may raise behind it: both are
        // `dialogs::confirm` questions, so both answer to the one id.
        for _ in 0..2 {
            glib::timeout_future(Duration::from_millis(500)).await;
            let Some(dialog) = app
                .window
                .visible_dialog()
                .and_downcast::<adw::AlertDialog>()
            else {
                continue;
            };
            print_dialog(&dialog);
            dialog.emit_by_name::<()>("response", &[&crate::dialogs::CONFIRM]);
            dialog.close();
            settle().await;
        }
        println!("bench git_changes_rows {}", git.changes_rows());

        // The Changes header's Discard All: a staged file changed again and a file made that git
        // does not track, its one question printed and answered, and what is left of either.
        let (changed, made) = (app.root().join("b.md"), app.root().join("all-new.md"));
        let _ = std::fs::write(&changed, "discarded\n");
        let _ = std::fs::write(&made, "untracked\n");
        git.schedule_refresh(crate::git::Depth::Status);
        settle().await;
        let header = list.as_ref().and_then(|list| {
            find_widget(list, &|w| {
                w.is_mapped()
                    && w.downcast_ref::<gtk::Stack>().is_some_and(|s| {
                        s.visible_child_name().as_deref() == Some("header")
                            && s.visible_child()
                                .and_then(|h| h.first_child())
                                .and_downcast::<gtk::Label>()
                                .is_some_and(|l| l.text() == "Changes")
                    })
            })
        });
        let button = header.and_then(|h| row_button(&h, "Discard All"));
        println!(
            "bench git_step discard_all button={} rows={}",
            button.is_some(),
            git.changes_rows()
        );
        if let Some(button) = button {
            button.emit_clicked();
        }
        for _ in 0..2 {
            glib::timeout_future(Duration::from_millis(500)).await;
            let Some(dialog) = app
                .window
                .visible_dialog()
                .and_downcast::<adw::AlertDialog>()
            else {
                continue;
            };
            print_dialog(&dialog);
            dialog.emit_by_name::<()>("response", &[&crate::dialogs::CONFIRM]);
            dialog.close();
            settle().await;
        }
        println!(
            "bench git_discard_all rows={} reverted={} untracked_gone={}",
            git.changes_rows(),
            std::fs::read_to_string(&changed).is_ok_and(|t| t != "discarded\n"),
            !made.exists()
        );
        bench_quit(&app);
    });
}

/// A question's heading and body, and the response that goes ahead: its label and whether it
/// is drawn destructive.
fn print_dialog(dialog: &adw::AlertDialog) {
    let go = crate::dialogs::CONFIRM;
    println!(
        "bench git_dialog {:?} {:?} {:?} {:?}",
        dialog.heading().unwrap_or_default(),
        dialog.body(),
        dialog.response_label(go),
        dialog.response_appearance(go)
    );
}

/// The section headers on screen: their title, their bulk button's icon and tooltip, the Discard
/// All beside it where the header offers one, and whether their row is `.activatable`, the class
/// Adwaita's hover and press highlight is written for. The file and folder rows are counted beside
/// them, and every one of those is to keep it.
fn bench_git_headers(view: &gtk::ListView) {
    let (mut rows, mut lit) = (0, 0);
    let mut row = view.first_child();
    while let Some(r) = row {
        row = r.next_sibling();
        // Only a mapped row: the list keeps the widgets it has no item for, with their old names.
        let stack = r.first_child().and_downcast::<gtk::Stack>();
        let Some(stack) = stack.filter(|_| r.is_mapped()) else {
            continue;
        };
        let activatable = r.has_css_class("activatable");
        if stack.visible_child_name().as_deref() != Some("header") {
            rows += 1;
            lit += usize::from(activatable);
            continue;
        }
        let header = stack.visible_child();
        let title = header.as_ref().and_then(|h| h.first_child());
        let button = title
            .as_ref()
            .and_then(|t| t.next_sibling())
            .and_downcast::<gtk::Button>();
        let discard = header
            .as_ref()
            .and_then(|h| h.last_child())
            .and_downcast::<gtk::Button>()
            .filter(|b| b.is_visible())
            .map(|b| (b.icon_name(), b.tooltip_text()));
        println!(
            "bench git_header {:?} activatable={activatable} icon={:?} tip={:?} discard={discard:?}",
            title.and_downcast::<gtk::Label>().map(|l| l.text()),
            button.as_ref().and_then(|b| b.icon_name()),
            button.as_ref().and_then(|b| b.tooltip_text()),
        );
    }
    println!("bench git_header_rows activatable={lit}/{rows}");
}

/// Measure name width before and after action reveal. Set PRELIGHT manually under Xvfb; hidden
/// controls reserve no width, and truncation begins only when they appear.
async fn bench_git_hover(list: &gtk::Widget, path: &str) {
    let stack = change_row(list, path).and_downcast::<gtk::Stack>();
    let shown = stack.as_ref().and_then(|stack| stack.visible_child());
    let label = shown
        .as_ref()
        .and_then(|shown| {
            find_widget(shown, &|w| {
                w.downcast_ref::<gtk::Label>()
                    .is_some_and(WidgetExt::hexpands)
            })
        })
        .and_downcast::<gtk::Label>();
    let buttons = shown
        .as_ref()
        .and_then(|shown| shown.last_child())
        .and_downcast::<gtk::Revealer>();
    let (Some(label), Some(buttons), Some(row)) =
        (label, buttons, stack.and_then(|stack| stack.parent()))
    else {
        return println!("bench git_hover {path} none");
    };
    for on in [false, true, false] {
        match on {
            true => row.set_state_flags(gtk::StateFlags::PRELIGHT, false),
            false => row.unset_state_flags(gtk::StateFlags::PRELIGHT),
        }
        // A tenth of a second into the slide, whether the buttons are still painted: they leave
        // at full opacity as they came, rather than vanishing before the gap closes.
        glib::timeout_future(Duration::from_millis(100)).await;
        let sliding = buttons.child().is_some_and(|b| painted(&b));
        // Past the reveal's own slide, which is what the label's width waits on.
        glib::timeout_future(Duration::from_millis(500)).await;
        println!(
            "bench git_hover {path} pointer={on} name={} buttons={} revealed={} \
             painted_mid_slide={sliding}",
            label.width(),
            buttons.width(),
            buttons.reveals_child()
        );
    }
}

/// Whether `widget` draws anything. One at CSS opacity 0, or not drawn at all, has no render
/// node, so its paintable is empty.
fn painted(widget: &gtk::Widget) -> bool {
    let snapshot = gtk::Snapshot::new();
    let (w, h) = (f64::from(widget.width()), f64::from(widget.height()));
    gtk::WidgetPaintable::new(Some(widget)).snapshot(&snapshot, w, h);
    snapshot.to_node().is_some()
}

/// A commit row's own two buttons, which used to be a secondary-click menu.
///
/// The same surface a changed file's actions have: what the row offers, held in a revealer that
/// measures nothing until the pointer or the keyboard is on the row. PRELIGHT is set by hand for
/// the reason [`bench_git_hover`] gives, and Copy Commit ID is then pressed, which is one toast.
async fn bench_git_commit(app: &Rc<App>, list: Option<gtk::Widget>) {
    let row = list.as_ref().and_then(|list| {
        find_widget(list, &|w| {
            w.downcast_ref::<gtk::Stack>()
                .is_some_and(|s| s.visible_child_name().as_deref() == Some("commit"))
        })
    });
    let revealer = row
        .as_ref()
        .and_then(|row| row.downcast_ref::<gtk::Stack>()?.visible_child())
        .and_then(|shown| shown.last_child())
        .and_downcast::<gtk::Revealer>();
    let (Some(row), Some(revealer)) = (row, revealer) else {
        return println!("bench git_commit_row none");
    };
    let Some(list_row) = row.parent() else {
        return println!("bench git_commit_row unparented");
    };
    make_buttons(&row);
    let mut tooltips = Vec::new();
    let mut child = revealer.child().and_then(|box_| box_.first_child());
    while let Some(button) = child {
        tooltips.push(button.tooltip_text().map(|t| t.to_string()));
        child = button.next_sibling();
    }
    println!("bench git_commit_row buttons={tooltips:?}");
    for on in [false, true] {
        match on {
            true => list_row.set_state_flags(gtk::StateFlags::PRELIGHT, false),
            false => list_row.unset_state_flags(gtk::StateFlags::PRELIGHT),
        }
        glib::timeout_future(Duration::from_millis(600)).await;
        println!(
            "bench git_commit_row pointer={on} width={} revealed={}",
            revealer.width(),
            revealer.reveals_child()
        );
    }
    let said = app.toasted.get();
    match row_button(&row, "Copy Commit ID") {
        Some(button) => button.emit_clicked(),
        None => println!("bench git_commit_row no_copy_button"),
    }
    glib::timeout_future(Duration::from_millis(300)).await;
    println!(
        "bench git_commit_row copied toasts={}",
        app.toasted.get() - said
    );
}

/// Hold a real press on the Stage button of `path`'s row while the list changes under it. Prints
/// where the button is on screen (`bench git_press x y`, window coordinates) and stays up for ten
/// seconds, so that a script can press there through XTEST, change the repository and release; the
/// repository's `git status` afterwards says whether the click landed. `emit_clicked` cannot show
/// this, having no press and no release to take apart.
pub(super) fn bench_git_press(app: &Rc<App>, path: &str) {
    app.show_pane("git");
    let (app, path) = (app.clone(), path.to_string());
    glib::spawn_future_local(async move {
        glib::timeout_future(Duration::from_millis(2500)).await;
        let Some(git) = app.git.get() else {
            return bench_quit(&app);
        };
        app.show_pane("git");
        git.set_tree(true);
        glib::timeout_future(Duration::from_millis(300)).await;
        let list = git.divider().start_child();
        let button = list
            .as_ref()
            .and_then(|list| change_row(list, &path))
            .and_then(|row| row_button(&row, "Stage"));
        let at = button.and_then(|b| {
            let middle = graphene::Point::new(b.width() as f32 / 2.0, b.height() as f32 / 2.0);
            b.compute_point(&app.window, &middle)
        });
        match at {
            Some(at) => println!("bench git_press {} {}", at.x() as i32, at.y() as i32),
            None => println!("bench git_press none"),
        }
        glib::timeout_future(Duration::from_secs(10)).await;
        bench_quit(&app);
    });
}

/// Use XTEST to compare pointer and keyboard action reveal on commits and the `src` folder.
/// Include open/close clicks, focus traversal, Tab into controls and Copy Commit ID. Pointer
/// steps ending off-row expect `commit=false folder=false`; keyboard focus keeps that row's
/// buttons shown. Use the default drill repository.
pub(super) fn bench_git_focus(app: &Rc<App>) {
    app.show_pane("git");
    let app = app.clone();
    glib::spawn_future_local(async move {
        glib::timeout_future(Duration::from_millis(2500)).await;
        let Some(git) = app.git.get() else {
            return bench_quit(&app);
        };
        app.show_pane("git");
        git.set_tree(true);
        glib::timeout_future(Duration::from_millis(300)).await;
        // Looked for afresh each time: a folder that collapses rebuilds the rows it is drawn in.
        let (history, changes) = (git.divider().end_child(), git.divider().start_child());
        // Only a mapped row: the list keeps the widgets it has no item for, with their old names.
        let find = |list: &Option<gtk::Widget>, name: &str, tooltip: Option<&str>| {
            list.as_ref().and_then(|list| {
                find_widget(list, &|w| {
                    w.is_mapped()
                        && w.downcast_ref::<gtk::Stack>()
                            .is_some_and(|s| s.visible_child_name().as_deref() == Some(name))
                        && tooltip.is_none_or(|t| w.tooltip_text().as_deref() == Some(t))
                })
            })
        };
        let commit = || find(&history, "commit", None);
        let folder = || find(&changes, "folder", Some("src"));
        if commit().is_none() || folder().is_none() {
            println!("bench git_focus none");
            return bench_quit(&app);
        }
        // Screen coordinates, left of the row's name: no window manager places the window.
        let (dx, dy) = app.window.surface_transform();
        let spot = |w: Option<gtk::Widget>| {
            let at = w.and_then(|w| {
                let at = graphene::Point::new(20.0, w.height() as f32 / 2.0);
                w.compute_point(&app.window, &at)
            });
            at.map(|p| format!("{} {}", p.x() as f64 + dx, p.y() as f64 + dy))
                .unwrap_or_default()
        };
        let off = format!("{} {}", app.window.width() - 40, app.window.height() / 2);
        let revealed = |stack: Option<gtk::Widget>| {
            stack
                .and_downcast::<gtk::Stack>()
                .and_then(|s| s.visible_child()?.last_child())
                .and_downcast::<gtk::Revealer>()
                .is_some_and(|r| r.reveals_child())
        };
        // Whether the `src` row's chevron says it is open, and how many rows the list holds.
        let chevron = |stack: Option<gtk::Widget>| {
            let chevron = stack
                .and_downcast::<gtk::Stack>()
                .and_then(|s| s.visible_child()?.first_child())
                .and_downcast::<gtk::Image>();
            let open = chevron.and_then(|c| c.icon_name()).as_deref() == Some("pan-down-symbolic");
            format!(
                "{}/{}",
                if open { "open" } else { "shut" },
                git.changes_rows()
            )
        };
        let say = |step: &str| {
            let focus = gtk::prelude::GtkWindowExt::focus(&app.window);
            let within = |row: Option<gtk::Widget>| {
                let row = row.and_then(|stack| stack.parent());
                focus
                    .as_ref()
                    .zip(row)
                    .is_some_and(|(f, row)| f == &row || f.is_ancestor(&row))
            };
            let on = match (within(commit()), within(folder())) {
                (true, _) => "commit",
                (_, true) => "folder",
                _ => "other",
            };
            // The buttons of whichever row holds the keyboard, which after a rebuild can be one
            // bound to another item since.
            let row = focus.as_ref().and_then(|f| {
                std::iter::successors(Some(f.clone()), |w| w.parent())
                    .find(|w| w.first_child().is_some_and(|c| c.is::<gtk::Stack>()))
            });
            println!(
                "bench git_focus {step} commit={} folder={} focus={} on={on} focused_row={} \
                 visible={} toasts={} history_rows={} src={}",
                revealed(commit()),
                revealed(folder()),
                focus.as_ref().map_or("none", |f| f.type_().name()),
                revealed(row.and_then(|r| r.first_child())),
                app.window.gets_focus_visible(),
                app.toasted.get(),
                git.log_rows(),
                chevron(folder())
            );
        };
        let click = |w| format!("move {}; down; up; sleep 0.3; move {off}", spot(w));
        xtest(&format!("move {}; focus", spot(commit()))).await;
        say("commit_hover");
        xtest(&click(commit())).await;
        say("commit_click_open");
        xtest(&click(commit())).await;
        say("commit_click_shut");
        xtest("key Down").await;
        say("key_down");
        xtest("key Up").await;
        say("key_up");
        // GTK's visible focus outlasts a key by three seconds; the buttons stay out past it.
        let keys_shown = || app.window.gets_focus_visible();
        until("git", "focus keys idle", 5000, || !keys_shown()).await;
        say("key_idle");
        xtest("key Tab").await;
        say("key_tab");
        xtest("key shift+Tab").await;
        say("key_back");
        // The pointer pressing one of those buttons while the keyboard is on the row.
        let copy = commit().and_then(|row| row_button(&row, "Copy Commit ID"));
        xtest(&click(copy.map(|b| b.upcast()))).await;
        say("commit_button_click");
        xtest(&click(commit())).await;
        say("commit_click_after_keys");
        // A press let go of off the row, which focuses it without folding it until the release.
        // The release folds it in place, so the row keeps the focus and the mark the press left,
        // and its buttons go with the pointer. Past the keys' visible focus first, which the
        // folder steps would otherwise read set or not by how long the steps above took.
        until("git", "focus keys idle before folder", 5000, || {
            !keys_shown()
        })
        .await;
        xtest(&format!("move {}; down", spot(folder()))).await;
        say("folder_down");
        xtest(&format!("move {off}; up")).await;
        say("folder_press");
        xtest("key Down").await;
        say("folder_key");
        // Back to it and Return, which unfolds it as a click does and leaves the keyboard on it.
        xtest("key Up; key Return").await;
        say("folder_enter");
        xtest(&click(folder())).await;
        say("folder_click");
        bench_quit(&app);
    });
}

/// Stage midway down a scrolled list through XTEST, then commit while history is also scrolled.
/// Expected `moved=0` for both retained rows and focus on the staged row's replacement. Commits
/// changes; use a scratch repository with enough changes/history to scroll.
pub(super) fn bench_git_scroll(app: &Rc<App>) {
    app.show_pane("git");
    let app = app.clone();
    glib::spawn_future_local(async move {
        glib::timeout_future(Duration::from_millis(2500)).await;
        let Some(git) = app.git.get() else {
            return bench_quit(&app);
        };
        app.show_pane("git");
        git.set_tree(true);
        glib::timeout_future(Duration::from_millis(1500)).await;
        let lists = [git.divider().start_child(), git.divider().end_child()].map(|list| {
            let scroller = list
                .as_ref()
                .and_then(|w| find_widget(w, &|w| w.is::<gtk::ScrolledWindow>()))
                .and_downcast::<gtk::ScrolledWindow>();
            list.zip(scroller)
        });
        let [Some((changes, scroller)), Some(history)] = lists else {
            println!("bench git_scroll none");
            return bench_quit(&app);
        };
        let shown = scrolled_rows(&changes, &scroller, "entry").await;
        let middle = scroller.height() as f32 / 2.0;
        let Some(i) = shown
            .iter()
            .position(|(y, _)| *y > middle)
            .filter(|&i| i > 0)
        else {
            println!("bench git_scroll no_row");
            return bench_quit(&app);
        };
        let (above, path) = (shown[i - 1].clone(), shown[i].1.clone());
        let row = change_row(&changes, &path);
        let (dx, dy) = app.window.surface_transform();
        let screen = |w: &gtk::Widget, x: f32| {
            let at = graphene::Point::new(x, w.height() as f32 / 2.0);
            w.compute_point(&app.window, &at)
                .map(|p| format!("{} {}", p.x() as f64 + dx, p.y() as f64 + dy))
                .unwrap_or_default()
        };
        // The pointer on the row first, which brings its buttons out where they are pressed.
        if let Some(row) = &row {
            xtest(&format!("move {}; focus", screen(row, 20.0))).await;
        }
        let Some(button) = row.and_then(|row| row_button(&row, "Stage")) else {
            println!("bench git_scroll no_button");
            return bench_quit(&app);
        };
        xtest(&format!(
            "move {}; down; up",
            screen(button.upcast_ref(), 8.0)
        ))
        .await;
        glib::timeout_future(Duration::from_millis(2000)).await;
        let focus = gtk::prelude::GtkWindowExt::focus(&app.window)
            .and_then(|f| f.first_child())
            .and_then(|row| row.tooltip_text())
            .unwrap_or_default();
        println!(
            "bench git_scroll staged={path} moved={} focus={focus}",
            moved(&above, &rows_on_screen(&changes, &scroller, "entry"))
        );

        let (history, scroller) = history;
        let shown = scrolled_rows(&history, &scroller, "commit").await;
        let Some(row) = shown.get(shown.len() / 2).cloned() else {
            println!("bench git_scroll_history no_row");
            return bench_quit(&app);
        };
        let committed = std::process::Command::new("git")
            .args(["commit", "-qm", "bench git_scroll"])
            .current_dir(app.root())
            .status()
            .is_ok_and(|s| s.success());
        glib::timeout_future(Duration::from_millis(3000)).await;
        println!(
            "bench git_scroll_history committed={committed} moved={}",
            moved(&row, &rows_on_screen(&history, &scroller, "commit"))
        );
        bench_quit(&app);
    });
}

/// Where the keyboard goes when a Commit leaves nothing to commit and its button goes with the
/// box: a message typed into the box and Commit clicked through XTEST. Point it at a repository
/// with one change and nothing else, and a history long enough to scroll; it commits there.
/// Prints whether the box is still shown, and whether the keyboard is on the row of the commit
/// HEAD is now on (`on_head=true`), which the history scrolled to (`shown=true`).
pub(super) fn bench_git_commit_focus(app: &Rc<App>) {
    app.show_pane("git");
    let app = app.clone();
    glib::spawn_future_local(async move {
        glib::timeout_future(Duration::from_millis(2500)).await;
        let Some(git) = app.git.get() else {
            return bench_quit(&app);
        };
        app.show_pane("git");
        let history = git.divider().end_child();
        let scroller = history
            .as_ref()
            .and_then(|w| find_widget(w, &|w| w.is::<gtk::ScrolledWindow>()))
            .and_downcast::<gtk::ScrolledWindow>();
        let pane = git.divider().clone().upcast::<gtk::Widget>();
        let pane = pane.parent().unwrap_or(pane);
        let message = find_widget(&pane, &|w| {
            w.is::<gtk::TextView>() && w.has_css_class("card")
        });
        // Its words are a label of its own, which a spinner takes the place of while it commits.
        let button = find_widget(&pane, &|w| {
            w.downcast_ref::<gtk::Button>().is_some_and(|b| {
                b.child()
                    .and_downcast::<gtk::Label>()
                    .is_some_and(|l| l.label() == "Commit")
            })
        });
        let (Some(history), Some(scroller), Some(message), Some(button)) = (
            history,
            scroller,
            message.and_downcast::<gtk::TextView>(),
            button,
        ) else {
            println!("bench git_commit_focus none");
            return bench_quit(&app);
        };
        scrolled_rows(&history, &scroller, "commit").await;
        message.buffer().set_text("bench git_commit_focus");
        glib::timeout_future(Duration::from_millis(300)).await;
        let (dx, dy) = app.window.surface_transform();
        let at = button
            .compute_point(&app.window, &graphene::Point::new(10.0, 10.0))
            .map(|p| format!("{} {}", p.x() as f64 + dx, p.y() as f64 + dy))
            .unwrap_or_default();
        xtest(&format!("move {at}; focus; down; up")).await;
        glib::timeout_future(Duration::from_millis(2500)).await;
        let head = std::process::Command::new("git")
            .args(["rev-parse", "--short=7", "HEAD"])
            .current_dir(app.root())
            .output()
            .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
            .unwrap_or_default();
        let row = gtk::prelude::GtkWindowExt::focus(&app.window)
            .filter(|f| f.is_ancestor(&history))
            .and_then(|f| f.first_child());
        let tip = row
            .as_ref()
            .and_then(|r| r.tooltip_text())
            .unwrap_or_default();
        let shown = row.is_some_and(|r| {
            r.compute_point(&scroller, &graphene::Point::new(0.0, 0.0))
                .is_some_and(|p| p.y() >= 0.0 && p.y() < scroller.height() as f32)
        });
        println!(
            "bench git_commit_focus box={} on_head={} shown={shown}",
            button.is_visible(),
            !head.is_empty() && tip.contains(&head)
        );
        bench_quit(&app);
    });
}

/// Scroll `list` half way down, and the rows of `kind` it then shows ([`rows_on_screen`]).
async fn scrolled_rows(
    list: &gtk::Widget,
    scroller: &gtk::ScrolledWindow,
    kind: &str,
) -> Vec<(f32, String)> {
    let adj = scroller.vadjustment();
    adj.set_value((adj.upper() - adj.page_size()) / 2.0);
    glib::timeout_future(Duration::from_millis(500)).await;
    rows_on_screen(list, scroller, kind)
}

/// The rows of `list` showing their `kind` layout, top to bottom: where each is in `scroller` and
/// its tooltip, which names it.
fn rows_on_screen(
    list: &gtk::Widget,
    scroller: &gtk::ScrolledWindow,
    kind: &str,
) -> Vec<(f32, String)> {
    let mut rows = Vec::new();
    let mut todo = vec![list.clone()];
    while let Some(w) = todo.pop() {
        let row = w.is_mapped()
            && w.downcast_ref::<gtk::Stack>()
                .is_some_and(|s| s.visible_child_name().as_deref() == Some(kind));
        match (
            row,
            w.compute_point(scroller, &graphene::Point::new(0.0, 0.0)),
        ) {
            (true, Some(y)) => rows.push((y.y(), w.tooltip_text().unwrap_or_default().into())),
            _ => todo.extend(std::iter::successors(w.first_child(), |c| c.next_sibling())),
        }
    }
    rows.sort_by(|a, b| a.0.total_cmp(&b.0));
    rows
}

/// How far `row` moved on screen to where it is in `now`, or `gone` where it is not on it.
fn moved(row: &(f32, String), now: &[(f32, String)]) -> String {
    now.iter()
        .find(|(_, name)| *name == row.1)
        .map_or("gone".to_string(), |(y, _)| (y - row.0).to_string())
}

/// Run `build-aux/xtest.py` on this display, then wait out the buttons' 250 ms slide.
pub(super) async fn xtest(steps: &str) {
    xtest_now(steps).await;
    glib::timeout_future(Duration::from_millis(600)).await;
}

/// Run `build-aux/xtest.py` on this display, back as soon as its last step is done.
pub(super) async fn xtest_now(steps: &str) {
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/../../build-aux/xtest.py");
    let display = std::env::var("DISPLAY").unwrap_or_default();
    let argv = ["python3", script, &display, steps].map(std::ffi::OsStr::new);
    if let Ok(run) = gio::Subprocess::newv(&argv, gio::SubprocessFlags::NONE) {
        let _ = run.wait_future().await;
    }
}

/// The changes list's row for `path`, a file or a folder. A header row keeps whatever tooltip its
/// widget last had, so the layout it shows is asked as well.
pub(super) fn change_row(list: &gtk::Widget, path: &str) -> Option<gtk::Widget> {
    find_widget(list, &|w| {
        w.downcast_ref::<gtk::Stack>().is_some_and(|s| {
            matches!(s.visible_child_name().as_deref(), Some("entry" | "folder"))
                && s.tooltip_text().as_deref() == Some(path)
        })
    })
}

/// The button of `row` that `tooltip` names, where the row shows it, its buttons made first.
pub(super) fn row_button(row: &gtk::Widget, tooltip: &str) -> Option<gtk::Button> {
    make_buttons(row);
    find_widget(row, &|w| {
        w.is::<gtk::Button>() && w.is_visible() && w.tooltip_text().as_deref() == Some(tooltip)
    })
    .and_downcast::<gtk::Button>()
}

/// A row of the Git pane's lists makes its buttons the first time it reveals them, so every
/// revealer under `row` that has none yet is revealed and put back, as a pointer passing over the
/// row would.
fn make_buttons(row: &gtk::Widget) {
    let mut todo = vec![row.clone()];
    while let Some(widget) = todo.pop() {
        if let Some(revealer) = widget.downcast_ref::<gtk::Revealer>()
            && revealer.child().is_none()
        {
            let shown = revealer.reveals_child();
            revealer.set_reveal_child(true);
            revealer.set_reveal_child(shown);
        }
        let mut child = widget.first_child();
        while let Some(c) = child {
            child = c.next_sibling();
            todo.push(c);
        }
    }
}

/// Close while git runs (DESIGN.md, States). Pull asks Close When Finished and waits for sync;
/// push/fetch stop and close immediately. Expect no remaining working processes.
///
/// Use a scratch clone with `remote.origin.uploadpack` set to `sleep 3; git-upload-pack`, a 3 s
/// sleeping pre-receive hook and a commit to push. Launch outside the clone's parent for process
/// counting. Remote pull/push use pane phase state; fetch is local-only.
pub(super) fn bench_git_close(app: &Rc<App>, phase: &str) {
    let Some(gtk_app) = app.window.application() else {
        return bench_quit(app);
    };
    let (app, phase) = (app.clone(), phase.to_string());
    glib::spawn_future_local(async move {
        // The printing goes on after the window has gone.
        let _hold = gtk_app.hold();
        // A remote vault's pane and its repository come with the host's answers, which on a slow
        // link take their time: waited for, not timed.
        until("git", "close repos", REPOS, || {
            app.git.get().is_some_and(|git| git.has_repos())
        })
        .await;
        let Some(git) = app.git.get().cloned() else {
            return bench_quit(&app);
        };
        let root = app.root().canonicalize().unwrap_or_else(|_| app.root());
        let running = |what: &str| accent_api::git::running(&root, what);
        // Polled rather than a `destroy` handler: this drill holds the window, so a closed one is
        // hidden and kept, and hiding it notifies nothing.
        let open = || app.window.is_visible();
        until("git", "close fetch", 3000, || running("fetch")).await;
        if phase != "fetch" {
            until("git", "close fetch done", 10000, || !running("fetch")).await;
            git.sync(None);
            match phase.as_str() {
                // The pane's flag goes up just before git starts, and a local push is waited for
                // until git has it, so what is stopped is a push already running.
                "push" => {
                    let remote = app.vault().is_some_and(|v| v.is_remote());
                    let pushing = || git.pushing() && (remote || running("push"));
                    until("git", "close push", 20000, pushing).await;
                }
                _ => glib::timeout_future(Duration::from_millis(800)).await,
            }
        }
        let dir = root.parent().unwrap_or(&root).to_path_buf();
        println!(
            "bench git_close phase={phase} fetch={} push={} pushing={} busy={} working={}",
            running("fetch"),
            running("push"),
            git.pushing(),
            git.busy(),
            working_in(&dir)
        );
        let asked = Instant::now();
        app.window.close();
        println!("bench git_close_now open={}", open());
        glib::timeout_future(Duration::from_millis(300)).await;
        let dialog = app
            .window
            .visible_dialog()
            .and_downcast::<adw::AlertDialog>()
            .filter(|_| open());
        println!(
            "bench git_close_dialog {:?}",
            dialog.as_ref().and_then(|d| d.heading())
        );
        if let Some(dialog) = dialog {
            dialog.emit_by_name::<()>("response", &[&"wait"]);
            dialog.close();
            glib::timeout_future(Duration::from_millis(1000)).await;
            println!("bench git_close_waiting open={}", open());
        }
        until("git", "close window", 20000, || !open()).await;
        let said = app
            .window
            .visible_dialog()
            .and_downcast::<adw::AlertDialog>();
        println!(
            "bench git_close_closed {} after_ms={:.0} dialog={:?}",
            !open(),
            ms_since(asked),
            said.and_then(|d| d.heading())
        );
        let t = Instant::now();
        until("git", "close left", 5000, || working_in(&dir) == 0).await;
        println!(
            "bench git_close_left {} after_ms={:.0}",
            working_in(&dir),
            ms_since(t)
        );
        std::process::exit(0);
    });
}

/// A Sync asked for while the fetch on opening the vault still runs, which must wait for that
/// fetch rather than race it for the remote-tracking refs (git's `cannot lock ref`). Point it at
/// the slow scratch clone `close:` uses. It prints whether the fetch was running when the Sync was
/// asked, whether a `git pull` was seen before the fetch had ended, and what the Sync left.
pub(super) fn bench_git_sync_over_fetch(app: &Rc<App>) {
    let app = app.clone();
    glib::spawn_future_local(async move {
        until("git", "sync_over_fetch repos", REPOS, || {
            app.git.get().is_some_and(|git| git.has_repos())
        })
        .await;
        let Some(git) = app.git.get().cloned() else {
            return bench_quit(&app);
        };
        let root = app.root().canonicalize().unwrap_or_else(|_| app.root());
        let fetching = || accent_api::git::running(&root, "fetch");
        until("git", "sync_over_fetch fetch", 3000, fetching).await;
        let asked_while = fetching();
        git.sync(None);
        let mut pulled_early = false;
        while fetching() {
            pulled_early |= pulling(&root);
            glib::timeout_future(Duration::from_millis(20)).await;
        }
        // The whole Sync, push included: `busy` leaves a push out, a close not waiting for one.
        until("git", "sync_over_fetch done", 20000, || {
            !git.busy() && !git.pushing()
        })
        .await;
        glib::timeout_future(Duration::from_millis(300)).await;
        // A toast may be queued behind another, so what the Sync did is read off the repository:
        // nothing left to pull is a pull that went through, and a refusal of several lines is a
        // dialog.
        let behind = std::process::Command::new("git")
            .arg("-C")
            .arg(&root)
            .args(["rev-list", "--count", "HEAD..@{u}"])
            .output()
            .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string());
        let dialog = app
            .window
            .visible_dialog()
            .and_downcast::<adw::AlertDialog>()
            .map(|d| (d.heading(), d.body()));
        println!(
            "bench git_sync_over_fetch asked_while_fetching={asked_while} \
             pulled_early={pulled_early} behind_after={behind:?} toasts={} dialog={dialog:?}",
            app.toasted.get()
        );
        bench_quit(&app);
    });
}

/// Whether a `git pull` is running in `dir`, read off `/proc` as [`working_in`] reads the
/// processes there: a pull is not one of the transfers `git::running` can name.
fn pulling(dir: &Path) -> bool {
    std::fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| {
            let cmdline = std::fs::read(entry.path().join("cmdline")).unwrap_or_default();
            cmdline.split(|b| *b == 0).any(|arg| arg == b"pull")
                && std::fs::read_link(entry.path().join("cwd"))
                    .is_ok_and(|cwd| cwd.starts_with(dir))
        })
}

/// The banner a stopped rebase raises, and Continue pressed through it twice. Point it at a scratch
/// repository whose rebase stopped on the first of two commits that conflict on `f.md`, with that
/// conflict resolved and staged: the first press stops on the second commit's conflict with the
/// banner still up, the drill resolves and stages it as a user would, and the second press
/// finishes. Abort asks first, and a dialog takes no answer under Xvfb, so it is not pressed.
pub(super) fn bench_git_rebase(app: &Rc<App>) {
    let app = app.clone();
    glib::spawn_future_local(async move {
        until("git", "rebase repos", REPOS, || {
            app.git.get().is_some_and(|git| git.has_repos())
        })
        .await;
        let Some(git) = app.git.get().cloned() else {
            return bench_quit(&app);
        };
        // The first refresh, which is what raises the banner.
        glib::timeout_future(Duration::from_millis(2500)).await;
        let root = app.root();
        let say = |when: &str| {
            let ((banner, button), (live, _)) = (git.banner_hint(), git.commit_hint());
            let rows = git.changes_rows();
            println!(
                "bench git_rebase {when} banner={banner:?} button={button} live={live} rows={rows}"
            );
        };
        for press in ["first", "second"] {
            say(press);
            git.press_commit();
            until("git", "rebase commit", 20000, || !git.busy()).await;
            // The refresh the command brings, and a toast's worth of the watcher's after it.
            glib::timeout_future(Duration::from_millis(1500)).await;
            if press == "first" {
                say("stopped");
                let _ = std::fs::write(root.join("f.md"), "both two\n");
                let _ = std::process::Command::new("git")
                    .arg("-C")
                    .arg(&root)
                    .args(["add", "f.md"])
                    .status();
                glib::timeout_future(Duration::from_millis(2500)).await;
            }
        }
        say("done");
        bench_quit(&app);
    });
}

/// How long a drill waits for the pane to find a repository, in ms: a host on a slow link has
/// been seen to take past 30 s over its first index, and the wait ends as soon as it has.
const REPOS: u64 = 120_000;

/// How many processes other than this one are working in `dir` or below it: git, its hooks, and
/// what they started. A zombie has no working directory left to read, so it does not count.
fn working_in(dir: &Path) -> usize {
    let me = std::process::id().to_string();
    std::fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_name().to_str() != Some(me.as_str()))
        .filter_map(|entry| std::fs::read_link(entry.path().join("cwd")).ok())
        .filter(|cwd| cwd.starts_with(dir))
        .count()
}

/// `=markers:<rel>` checks conflict styling and controls on at least three real merge blocks.
/// Report tags and button geometry, hold 6 s for a screenshot, then navigate conflicts and
/// accept Current, Incoming and Both through buttons/palette. Three undos restore text;
/// delete/restore `=======` and inspect controls during and after comparison.
pub(super) fn bench_git_markers(app: &Rc<App>, rel: &str) {
    app.open_path(rel);
    let (app, rel) = (app.clone(), rel.to_string());
    glib::spawn_future_local(async move {
        let wait = |ms| glib::timeout_future(Duration::from_millis(ms));
        wait(1500).await;
        let Some(tab) = app.tab_for(&rel) else {
            println!("bench git_markers no_tab");
            return bench_quit(&app);
        };
        let original = tab.text();
        for n in 0..tab.buffer.line_count() {
            let Some(at) = tab.buffer.iter_at_line(n) else {
                continue;
            };
            let tags: Vec<String> = at
                .tags()
                .iter()
                .filter_map(|tag| tag.name())
                .filter(|name| {
                    name.starts_with("conflict") || highlight::HEADING_TAGS.contains(&name.as_str())
                })
                .map(String::from)
                .collect();
            let line = original.lines().nth(n as usize).unwrap_or_default();
            println!("bench git_markers line={} {line:?} {tags:?}", n + 1);
        }
        let conflicts = tab.conflicts();
        let rows = |when: &str| {
            let laid = conflicts.laid();
            let in_band = laid
                .iter()
                .flatten()
                .all(|[line, top, bottom, text]| line <= top && bottom <= text);
            println!("bench git_markers {when} rows={laid:?} in_band={in_band}");
        };
        rows("opened");
        println!("bench git_markers hold");
        wait(6000).await;

        let caret_line = || tab.buffer.iter_at_mark(&tab.buffer.get_insert()).line() + 1;
        tab.buffer.place_cursor(&tab.buffer.start_iter());
        for action in ["conflict-next", "conflict-next", "conflict-previous"] {
            let _ = WidgetExt::activate_action(&app.window, &format!("win.{action}"), None);
            println!("bench git_markers {action} caret_line={}", caret_line());
        }

        let press = |label: &str| {
            let button = conflicts.row(0).and_then(|row| {
                find_widget(&row, &|w| {
                    w.downcast_ref::<gtk::Button>()
                        .is_some_and(|b| b.label().as_deref() == Some(label))
                })
            });
            if let Some(button) = button.and_downcast::<gtk::Button>() {
                button.emit_clicked();
            }
        };
        let say = |what: &str| println!("bench git_markers {what} text={:?}", tab.text());
        press("Accept Current");
        wait(300).await;
        say("current");
        let text = tab.text();
        if let Some(block) = accent_core::conflict::blocks(&text).first() {
            let at = text[..block.ours.start].chars().count() as i32;
            tab.buffer.place_cursor(&tab.buffer.iter_at_offset(at));
        }
        let _ = WidgetExt::activate_action(&app.window, "win.conflict-incoming", None);
        wait(300).await;
        say("incoming");
        press("Accept Both");
        wait(300).await;
        say("both");
        rows("resolved");
        for _ in 0..3 {
            tab.buffer.undo();
        }
        wait(300).await;
        println!("bench git_markers undone back={}", tab.text() == original);
        rows("undone");

        let text = tab.text();
        if let Some(block) = accent_core::conflict::blocks(&text).first() {
            let split = &block.markers()[1];
            let chars = |byte: usize| text[..byte].chars().count() as i32;
            let (mut from, mut to) = (
                tab.buffer.iter_at_offset(chars(split.start)),
                tab.buffer.iter_at_offset(chars(split.end)),
            );
            tab.buffer.delete(&mut from, &mut to);
        }
        wait(300).await;
        rows("split_deleted");
        tab.buffer.undo();
        wait(300).await;
        rows("split_back");

        tab.compare(
            "Mine",
            ("Disk", &original),
            diff::Side::New,
            false,
            None,
            "bench",
        );
        wait(500).await;
        rows("comparing");
        tab.leave_compare();
        wait(500).await;
        rows("compared");
        bench_quit(&app);
    });
}

/// The branch popover first ([`bench_branch_popover`]), then Create Branch… with names git would
/// refuse typed in (`=branch`): for each, what the line under the field says, whether it shows,
/// and whether Create is live. Then `my new branch` is created by answering the dialog, a second
/// after it was typed in (for a screenshot), and the branch HEAD ends up on is printed:
/// `my-new-branch` is the claim.
pub(super) fn bench_git_branch(app: &Rc<App>) {
    let app = app.clone();
    glib::spawn_future_local(async move {
        until("git", "branch repos", REPOS, || {
            app.git.get().is_some_and(|git| git.has_repos())
        })
        .await;
        let Some(git) = app.git.get().cloned() else {
            return bench_quit(&app);
        };
        bench_branch_popover(&app, &git).await;
        git.create_branch();
        glib::timeout_future(Duration::from_millis(500)).await;
        let Some(dialog) = app
            .window
            .visible_dialog()
            .and_downcast::<adw::AlertDialog>()
        else {
            println!("bench git_branch no_dialog");
            return bench_quit(&app);
        };
        let root = dialog.clone().upcast::<gtk::Widget>();
        let entry = find_widget(&root, &|w| w.is::<gtk::Entry>()).and_downcast::<gtk::Entry>();
        let label = find_widget(&root, &|w| {
            w.downcast_ref::<gtk::Label>()
                .is_some_and(|l| l.has_css_class("dimmed"))
        })
        .and_downcast::<gtk::Label>();
        let (Some(entry), Some(label)) = (entry, label) else {
            println!("bench git_branch no_field");
            return bench_quit(&app);
        };
        for typed in ["", "topic", "my new branch", "fix: ~bug^ ?", "?*"] {
            entry.set_text(typed);
            println!(
                "bench git_branch typed={typed:?} shown={} says={:?} create={}",
                label.is_visible(),
                label.label(),
                dialog.is_response_enabled(crate::dialogs::CONFIRM)
            );
        }
        entry.set_text("my new branch");
        // A second for a screenshot of the dialog as it stands.
        glib::timeout_future(Duration::from_millis(1000)).await;
        dialog.emit_by_name::<()>("response", &[&crate::dialogs::CONFIRM]);
        dialog.close();
        until("git", "branch switch", 20000, || !git.busy()).await;
        let head = std::process::Command::new("git")
            .arg("-C")
            .arg(app.root())
            .args(["branch", "--show-current"])
            .output()
            .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
            .unwrap_or_default();
        println!("bench git_branch head={head:?}");
        bench_quit(&app);
    });
}

/// The branch popover opened by a click on its button, then by Return on it, then Down: the rows
/// whose trash shows (`:hover` or `:focus-within` on a row that has one), and which row has the
/// keyboard; none shows before Down. Then the trash of `beta`, a branch whose commits HEAD lacks:
/// the question git's refusal asks, answered Cancel. Point it at a repository whose HEAD is not
/// its first local branch, with such a `beta`.
async fn bench_branch_popover(app: &Rc<App>, git: &Rc<crate::git::Panel>) {
    app.show_pane("git");
    glib::timeout_future(Duration::from_millis(300)).await;
    let popover = git.branch_popover();
    let Some(button) = popover.parent() else {
        return println!("bench git_branch_popover none");
    };
    // Each branch row by the name it shows, with its trash where it has one.
    let rows = || {
        let mut found = Vec::new();
        let mut todo = vec![popover.clone().upcast::<gtk::Widget>()];
        while let Some(w) = todo.pop() {
            if let Some(row) = w.downcast_ref::<gtk::ListBoxRow>() {
                let name = find_widget(row.upcast_ref(), &|w| w.is::<gtk::Label>())
                    .and_downcast::<gtk::Label>()
                    .map(|l| l.label().to_string())
                    .unwrap_or_default();
                let trash = row_button(row.upcast_ref(), "Delete Branch");
                found.push((name, row.clone(), trash));
            }
            let mut child = w.first_child();
            while let Some(c) = child {
                child = c.next_sibling();
                todo.push(c);
            }
        }
        found
    };
    let say = |how: &str| {
        let (mut shown, mut focused) = (Vec::new(), String::new());
        for (name, row, trash) in rows() {
            let flags = row.state_flags();
            let within = flags.contains(gtk::StateFlags::FOCUS_WITHIN);
            if within {
                focused = name.clone();
            }
            if trash.is_some() && (within || flags.contains(gtk::StateFlags::PRELIGHT)) {
                shown.push(name);
            }
        }
        println!(
            "bench git_branch_popover {how} open={} focus={focused:?} trash_shown={shown:?}",
            popover.is_visible()
        );
    };
    let (dx, dy) = app.window.surface_transform();
    let at = button
        .compute_point(
            &app.window,
            &graphene::Point::new(10.0, button.height() as f32 / 2.0),
        )
        .map(|p| format!("{} {}", p.x() as f64 + dx, p.y() as f64 + dy))
        .unwrap_or_default();
    xtest(&format!("move {at}; focus; down; up")).await;
    say("click");
    xtest("key Escape").await;
    xtest("key Return").await;
    say("return");
    xtest("key Down").await;
    say("down");
    let beta = rows()
        .into_iter()
        .find_map(|(name, _, trash)| trash.filter(|_| name == "beta"));
    let Some(beta) = beta else {
        return println!("bench git_branch_delete no_beta");
    };
    beta.emit_clicked();
    until("git", "branch popover switch", 20000, || !git.busy()).await;
    glib::timeout_future(Duration::from_millis(300)).await;
    let dialog = app
        .window
        .visible_dialog()
        .and_downcast::<adw::AlertDialog>();
    println!(
        "bench git_branch_delete asks={:?} says={:?}",
        dialog.as_ref().and_then(|d| d.heading()),
        dialog.as_ref().map(|d| d.body())
    );
    if let Some(dialog) = dialog {
        dialog.emit_by_name::<()>("response", &[&"cancel"]);
        dialog.close();
    }
}

/// Sync All (`=syncall`): whether its button is on screen beside the repository chooser, then a
/// click on it, the spinner in it while it runs, and the one toast it ends with.
/// Point it at a vault of several repositories — one whose push goes through, one whose remote is
/// unreachable and one stopped in a merge — and read each repository's `git status -sb` after it.
pub(super) fn bench_git_sync_all(app: &Rc<App>) {
    app.show_pane("git");
    let app = app.clone();
    glib::spawn_future_local(async move {
        until("git", "sync_all repos", REPOS, || {
            app.git.get().is_some_and(|git| git.has_repos())
        })
        .await;
        // The first refresh finds the vault root's repository; discovery adds the nested ones.
        glib::timeout_future(Duration::from_millis(3000)).await;
        app.show_pane("git");
        glib::timeout_future(Duration::from_millis(300)).await;
        let Some(git) = app.git.get().cloned() else {
            return bench_quit(&app);
        };
        let button = row_button(app.window.upcast_ref(), "Sync All Repositories");
        println!(
            "bench git_sync_all shown={}",
            button.as_ref().is_some_and(|b| b.is_mapped())
        );
        let Some(button) = button else {
            return bench_quit(&app);
        };
        // The first index's toast would hold the one this ends with back in the queue.
        until("git", "sync_all toast gone", 10000, || {
            super::compare::bench_toast(&app).is_none()
        })
        .await;
        let said = app.toasted.get();
        button.emit_clicked();
        glib::timeout_future(Duration::from_millis(50)).await;
        println!("bench git_sync_all {} busy={}", git.held_hint(), git.busy());
        until("git", "sync_all done", 60000, || !git.busy()).await;
        until("git", "sync_all toast", 5000, || app.toasted.get() > said).await;
        println!(
            "bench git_sync_all said={:?}",
            super::compare::bench_toast(&app)
        );
        // A second and a half for a screenshot of the toast.
        glib::timeout_future(Duration::from_millis(1500)).await;
        println!("bench git_sync_all back {}", git.held_hint());
        let root = app.root();
        for dir in ["", "lib", "docs"] {
            let status = std::process::Command::new("git")
                .arg("-C")
                .arg(root.join(dir))
                .args(["status", "-sb", "--untracked-files=no"])
                .output()
                .map(|out| {
                    String::from_utf8_lossy(&out.stdout)
                        .lines()
                        .next()
                        .unwrap_or("")
                        .to_string()
                })
                .unwrap_or_default();
            println!("bench git_sync_all repo={dir:?} {status}");
        }
        bench_quit(&app);
    });
}

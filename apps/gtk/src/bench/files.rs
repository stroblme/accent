//! File drills for rows, clipboard, templates, path fields, Save As and window close.
//! Tree-specific drills live in [`super::folders`].

use super::folders::{drawn_rows, drawn_tints};
use super::*;

/// What New from Template would list: every template, and the destination each one names today.
/// `=open` then makes each one's note as Create does, and prints whether its caret is on screen;
/// `=insert:<rel_note>` puts them into a note instead ([`bench_template_insert`]),
/// `=walk:<rel_note>` stays up for its stops to be typed into ([`bench_template_walk`]), and
/// `=commands` runs each one's command of its own ([`bench_template_commands`]).
///
/// The dialog itself cannot be driven under Xvfb, so this is what proves `templates()`, the
/// `accent-target:` directive and the rendered target end to end without a widget.
pub(super) fn bench_templates(app: &Rc<App>) {
    let Some(vault) = app.vault() else {
        return bench_quit(app);
    };
    let templates = vault.templates().unwrap_or_default();
    println!("bench templates {}", templates.len());
    for rel in &templates {
        if let Ok(Some(target)) = vault.template_target(rel) {
            println!("bench template_target {rel} {target}");
        }
    }
    let arg = std::env::var("ACCENT_BENCH_TEMPLATE").unwrap_or_default();
    if let Some(rel) = arg.strip_prefix("insert:") {
        return bench_template_insert(app, rel);
    }
    if let Some(rel) = arg.strip_prefix("walk:") {
        return bench_template_walk(app, rel);
    }
    if arg == "commands" {
        return bench_template_commands(app);
    }
    if arg != "open" {
        return bench_quit(app);
    }
    let (app, vault) = (app.clone(), vault.clone());
    glib::spawn_future_local(async move {
        for template in templates {
            let Ok(Some((rel, stops))) = vault.note_from_template(&template) else {
                continue;
            };
            app.with_tab(&rel, Opened::Kept, "open", move |_, tab| {
                tab.place_stops(&stops)
            });
            glib::timeout_future(Duration::from_secs(1)).await;
            let Some(tab) = app.tab_for(&rel) else {
                continue;
            };
            let caret = tab
                .view
                .iter_location(&tab.buffer.iter_at_mark(&tab.buffer.get_insert()));
            let seen = tab.view.visible_rect();
            let on =
                seen.y() <= caret.y() && caret.y() + caret.height() <= seen.y() + seen.height();
            println!("bench template_caret {rel} on_screen={on}");
        }
        bench_quit(&app);
    });
}

/// `=commands`: each template that names a target is a Run Command row, New and its name, whose
/// action makes its note, run outside the palette and so no recent command; a chord given another
/// through the palette's rebind runs it through XTEST; with that template deleted its row and
/// action go and the chord stays stored, opening nothing; and Restore Default takes the chord out
/// of the application's table. Deletes a template, so a scratch vault under `/tmp`.
fn bench_template_commands(app: &Rc<App>) {
    scratch_only(app, "ACCENT_BENCH_TEMPLATE=commands");
    let app = app.clone();
    glib::spawn_future_local(async move {
        until("template_commands", "listed", 30_000, || {
            app.corpus.borrow().templates.len() == 2
        })
        .await;
        let rows = template_rows(&app).await;
        println!("bench template_commands rows={rows:?}");
        let front = |rel: &str| app.active_key().as_deref() == Some(rel);

        let meta = crate::templates::action("Templates/Meta.md");
        let _ = WidgetExt::activate_action(&app.window, &meta, None);
        let made = until("template_commands", "run", 5000, || front("Meta.md")).await;
        println!(
            "bench template_commands run made={} used={:?}",
            made.is_some(),
            app.recents.snapshot().1.first()
        );

        let (inbox, note) = (
            crate::templates::action("Templates/Inbox Note.md"),
            "Inbox/Inbox Note.md",
        );
        app.rebind(&inbox, Some(vec!["<Control><Shift>y".to_string()]));
        super::git::xtest("move 700 450; focus; key ctrl+shift+y").await;
        let opened = until("template_commands", "chord", 5000, || front(note)).await;
        println!(
            "bench template_commands chord opened={} made={}",
            opened.is_some(),
            app.root().join(note).exists()
        );

        let _ = std::fs::remove_file(app.root().join("Templates/Inbox Note.md"));
        let name = &inbox["win.".len()..];
        let gone = until("template_commands", "gone", 10_000, || {
            app.window.lookup_action(name).is_none()
        })
        .await;
        app.open_path("Meta.md");
        until("template_commands", "back", 5000, || front("Meta.md")).await;
        super::git::xtest("key ctrl+shift+y").await;
        let stored = app.config.borrow().shortcuts.contains_key(&inbox);
        println!(
            "bench template_commands deleted gone={} rows={:?} stored={stored} front={:?}",
            gone.is_some(),
            template_rows(&app).await,
            app.active_key()
        );

        app.rebind(&inbox, None);
        let left = app
            .window
            .application()
            .map(|a| a.accels_for_action(&inbox));
        println!("bench template_commands restored accels={left:?}");
        bench_quit(&app);
    });
}

/// The templates' rows of Run Command with "New" typed, by label.
async fn template_rows(app: &Rc<App>) -> Vec<(String, String)> {
    let mut rows = super::listed::rows(app, "New").await;
    rows.retain(|(_, action)| crate::templates::template(action).is_some());
    rows.sort();
    rows
}

/// `=insert:<rel_note>` puts each template that has a stop at the caret of that note, as Insert
/// Template does: at its end, half way down, at its end with every block folded, and at its end
/// followed by a Backspace, which ends the snippet through GtkSourceView's own scroll. Prints the
/// view's vertical adjustment and top line before, after, and after a scroll back to the top; the
/// folded case has to come out with the template on screen. Before them, a Go to Line and its
/// preview into the note with every block folded, which have to come out on their line, a Find
/// Next into a shut block and a Replace All over the folded note, and text typed next to a shut
/// block, which has to stay in sight through the analysis.
fn bench_template_insert(app: &Rc<App>, rel: &str) {
    app.open_path(rel);
    let (app, rel) = (app.clone(), rel.to_string());
    glib::spawn_future_local(async move {
        glib::timeout_future(Duration::from_millis(800)).await;
        let (Some(vault), Some(tab)) = (app.vault(), app.tab_for(&rel)) else {
            return bench_quit(&app);
        };
        let adj = tab.view.vadjustment().expect("bench adjustment");
        let original = tab.text();
        let say = |template: &str, case: &str, when: &str| {
            let seen = tab.view.visible_rect();
            let (top, _) = tab.view.line_at_y(seen.y());
            let caret = tab.view.iter_location(&editor::caret(&tab.buffer));
            let on =
                seen.y() <= caret.y() && caret.y() + caret.height() <= seen.y() + seen.height();
            println!(
                "bench template_insert {template} {case} {when} value={:.0} upper={:.0} page={:.0} top_line={} caret_line={} caret_on_screen={on}",
                adj.value(),
                adj.upper(),
                adj.page_size(),
                top.line(),
                tab.cursor_line(),
            );
        };
        // First the jump an insertion's reveal copies: Go to Line into a note with every block
        // folded, which has to land on the line once the fold it opens is measured.
        tab.fold_all();
        let line = tab.buffer.line_count() * 9 / 10;
        tab.goto_line(line, 1);
        measured().await;
        glib::timeout_future(Duration::from_millis(600)).await;
        say("goto", &format!("line_{line}"), "folded");
        tab.unfold_all();
        // The go-to entry's preview of the same line, from the top of the note.
        tab.fold_all();
        adj.set_value(0.0);
        tab.show_line(line);
        measured().await;
        glib::timeout_future(Duration::from_millis(600)).await;
        say("show_line", &format!("line_{line}"), "folded");
        tab.unfold_all();
        let hides = tab
            .buffer
            .tag_table()
            .lookup(crate::fold::TAG)
            .expect("fold tag");
        let runs = || {
            let (mut at, mut n) = (tab.buffer.start_iter(), 0);
            while at.forward_to_tag_toggle(Some(&hides)) {
                n += usize::from(at.starts_tag(Some(&hides)));
            }
            n
        };
        // Find Next with every block folded, to the first hidden line with text on it from the
        // same line down: it has to open that block and land on the match. Then Replace All over
        // the note folded again, which has to rewrite the hidden occurrence and leave its block
        // shut. A line a hidden run begins with (`run_start`) is the case GTK gets wrong, since
        // text inserted there lands outside the run; and the replacement holds the query, so
        // Replace All has to stop where it wraps rather than go round again.
        tab.fold_all();
        let text_of = |at: &gtk::TextIter| {
            let mut end = *at;
            if !end.ends_line() {
                end.forward_to_line_end();
            }
            tab.buffer.text(at, &end, true).trim().to_string()
        };
        let mut at = tab.buffer.iter_at_line(line - 1).expect("bench line");
        while (!at.has_tag(&hides) || text_of(&at).is_empty()) && at.forward_line() {}
        let (query, want) = (text_of(&at), at.line() + 1);
        let (was_hidden, run_start) = (at.has_tag(&hides), at.starts_tag(Some(&hides)));
        tab.buffer.place_cursor(&tab.buffer.start_iter());
        tab.find.set_query(&query);
        tab.find.step(true, false);
        measured().await;
        glib::timeout_future(Duration::from_millis(600)).await;
        say("find", &format!("line_{want}"), "folded");
        println!(
            "bench template_insert find folded was_hidden={was_hidden} run_start={run_start} hidden={} label={:?}",
            editor::caret(&tab.buffer).has_tag(&hides),
            tab.find.label()
        );
        tab.set_text(&original);
        glib::timeout_future(Duration::from_millis(1500)).await;
        tab.fold_all();
        let (shut, with) = (runs(), format!("{query} (replaced)"));
        tab.find.set_query(&query);
        tab.find.replace_all(&with);
        let text = tab.text();
        let hidden = tab
            .buffer
            .start_iter()
            .forward_search(&with, gtk::TextSearchFlags::empty(), None)
            .is_some_and(|(start, _)| start.has_tag(&hides));
        println!(
            "bench template_insert replace_all folded replaced={} of={} hidden={hidden} shut={shut} after={}",
            text.matches(&with).count(),
            original
                .to_lowercase()
                .matches(&query.to_lowercase())
                .count(),
            runs()
        );
        // Text typed next to a folded block, left through the analysis that folded it away: at
        // the note's end, which the last block's fold reaches, where it has to stay in sight with
        // every fold still shut; and on a new line under the first folded header, which opens
        // that one fold instead.
        for (case, typed) in [
            ("end", "23 characters typed now"),
            ("header", "\n23 characters"),
        ] {
            tab.set_text(&original);
            glib::timeout_future(Duration::from_millis(500)).await;
            tab.fold_all();
            let shut = runs();
            let mut at = tab.buffer.end_iter();
            if case == "header" {
                at = tab.buffer.start_iter();
                at.forward_to_tag_toggle(Some(&hides));
                at.backward_char();
            }
            let from = at.offset();
            tab.buffer.place_cursor(&at);
            tab.buffer.insert_interactive_at_cursor(typed, true);
            measured().await;
            glib::timeout_future(Duration::from_millis(1500)).await;
            let hidden = (from..from + typed.chars().count() as i32)
                .filter(|at| tab.buffer.iter_at_offset(*at).has_tag(&hides))
                .count();
            println!(
                "bench template_insert typed {case} hidden={hidden} of={} shut={shut} after={}",
                typed.chars().count(),
                runs()
            );
        }
        for template in vault.templates().unwrap_or_default() {
            let Ok((text, stops)) = vault.render_template(&template, "Bench") else {
                continue;
            };
            if stops.is_empty() {
                continue;
            }
            for case in ["end", "middle", "folded", "backspace"] {
                tab.set_text(&original);
                tab.unfold_all();
                // The analysis debounce is what knows the note's folds: a whole refresh, since an
                // answer landing after the next edit is dropped, and a debug build is slow at it.
                glib::timeout_future(Duration::from_millis(1500)).await;
                if case == "folded" {
                    tab.fold_all();
                }
                let at = match case {
                    "middle" => tab.buffer.iter_at_offset(tab.buffer.char_count() / 2),
                    _ => tab.buffer.end_iter(),
                };
                tab.buffer.place_cursor(&at);
                tab.scroll_to_caret(0.5, false);
                glib::timeout_future(Duration::from_millis(500)).await;
                say(&template, case, "before");
                tab.insert_stops(&text, &stops);
                if case == "backspace" {
                    let mut at = editor::caret(&tab.buffer);
                    tab.buffer.backspace(&mut at, true, true);
                }
                measured().await;
                glib::timeout_future(Duration::from_millis(600)).await;
                say(&template, case, "after");
                adj.set_value(0.0);
                glib::timeout_future(Duration::from_millis(600)).await;
                say(&template, case, "top");
            }
        }
        bench_quit(&app);
    });
}

/// Until GTK has measured every line of the views: its measuring idle outranks a default idle, so
/// one of those running is the sign. A fold the insertion opened can take seconds in a debug build.
async fn measured() {
    let done = Rc::new(Cell::new(false));
    let flag = done.clone();
    glib::idle_add_local_once(move || flag.set(true));
    while !done.get() {
        glib::timeout_future(Duration::from_millis(50)).await;
    }
}

/// `=walk:<rel_note>` puts the first template with two stops or more at the end of that note,
/// gives the view the keyboard and stays up for XTEST to type into its stops, which only a real
/// key press can walk: `build-aux/xtest.py :<display> "move 700 450; focus; type abc; key Tab;
/// type def; key Tab; type ghi; key Tab"`. Prints how many folders GtkSourceView looks for snippet
/// files in, then what the template became and whether its stops are still being walked, eight
/// seconds after `template_walk ready`.
fn bench_template_walk(app: &Rc<App>, rel: &str) {
    app.open_path(rel);
    let (app, rel) = (app.clone(), rel.to_string());
    glib::spawn_future_local(async move {
        glib::timeout_future(Duration::from_millis(800)).await;
        let (Some(vault), Some(tab)) = (app.vault(), app.tab_for(&rel)) else {
            return bench_quit(&app);
        };
        let walkable = vault
            .templates()
            .unwrap_or_default()
            .into_iter()
            .find_map(|t| {
                vault
                    .render_template(&t, "Bench")
                    .ok()
                    .filter(|(_, stops)| stops.len() > 1)
            });
        let Some((text, stops)) = walkable else {
            println!("bench template_walk no template with two stops");
            return bench_quit(&app);
        };
        let from = tab.buffer.char_count();
        tab.buffer.place_cursor(&tab.buffer.end_iter());
        tab.view.grab_focus();
        tab.insert_stops(&text, &stops);
        // Nowhere for GtkSourceView to find snippets of its own, so only the template's react.
        let dirs = sourceview5::SnippetManager::default().search_path().len();
        println!("bench template_walk ready snippet_dirs={dirs}");
        glib::timeout_future(Duration::from_secs(8)).await;
        let (start, end) = (tab.buffer.iter_at_offset(from), tab.buffer.end_iter());
        println!(
            "bench template_walk {:?} walking={}",
            tab.buffer.text(&start, &end, true),
            tab.snippet_active()
        );
        bench_quit(&app);
    });
}

/// Cancel two dialogs and say whether either outlived its close, then quit with a note open, the
/// way Ctrl+Q does, and count the vault's references once the window is gone. The application is
/// held so the process outlives its last window, and the main loop gets up to three seconds to let
/// go of whatever was still in flight. Every reference left is a closed window keeping its vault
/// open — on a remote one, its `serve` session and its forwards.
pub(super) fn bench_close(app: &Rc<App>) {
    let (Some(vault), Some(gtk_app)) = (app.vault(), app.window.application()) else {
        return bench_quit(app);
    };
    // A tab open, so that a tab holding the window's state is caught as well as the sidebar.
    let note = vault
        .list_dir("")
        .unwrap_or_default()
        .into_iter()
        .find(|row| row.kind == accent_core::walk::FileKind::Markdown);
    if let Some(note) = note {
        app.open_path(&note.rel_path);
    }
    // Nothing below holds the `App`: the close has to be what lets it go.
    let (app, vault) = (Rc::downgrade(app), Arc::downgrade(vault));
    glib::spawn_future_local(async move {
        glib::timeout_future(Duration::from_millis(400)).await;
        let dialogs = match app.upgrade() {
            Some(app) => bench_dialogs(&app).await,
            None => Vec::new(),
        };
        // Past the close animation, so a dialog still alive is one its close did not let go of.
        glib::timeout_future(Duration::from_millis(600)).await;
        let mut kept = 0;
        for (heading, dialog) in dialogs {
            let alive = dialog.upgrade().is_some();
            println!(
                "bench dialog_kept_after_cancel {heading:?} {}",
                u8::from(alive)
            );
            kept += usize::from(alive);
        }
        println!("bench vault_refs_open {}", vault.strong_count());
        let _hold = gtk_app.hold();
        gtk_app.activate_action("quit", None);
        for _ in 0..30 {
            if vault.strong_count() == 0 {
                break;
            }
            glib::timeout_future(Duration::from_millis(100)).await;
        }
        let held = vault.strong_count();
        println!("bench vault_refs_after_close {held}");
        std::process::exit(i32::from(held > 0 || kept > 0));
    });
}

/// Cancel a New File dialog and, over the open note, an Unsaved Changes one: a dialog that
/// outlives its close keeps whatever its handlers hold, and New File's path field completes from
/// the vault.
async fn bench_dialogs(app: &Rc<App>) -> Vec<(glib::GString, glib::WeakRef<adw::AlertDialog>)> {
    let _ = WidgetExt::activate_action(&app.window, "win.new-file", None);
    // The dialog is built once a worker has the templates.
    for _ in 0..40 {
        if app.window.visible_dialog().is_some() {
            break;
        }
        glib::timeout_future(Duration::from_millis(50)).await;
    }
    let mut dialogs = vec![bench_cancel(app)];
    if let Some(tab) = app.open_tabs().into_iter().next() {
        app.ask_unsaved(
            &tab,
            &accent_api::Error::Offline("not connected".to_string()),
            |_, _| {},
        );
        dialogs.push(bench_cancel(app));
    }
    dialogs.into_iter().flatten().collect()
}

/// Close the window's topmost dialog the way Escape does, printing the response that answers,
/// and keep its heading and a weak reference to it.
fn bench_cancel(app: &App) -> Option<(glib::GString, glib::WeakRef<adw::AlertDialog>)> {
    let dialog = app
        .window
        .visible_dialog()?
        .downcast::<adw::AlertDialog>()
        .ok()?;
    let heading = dialog.heading()?;
    dialog.connect_response(None, {
        let heading = heading.clone();
        move |_, response| println!("bench dialog_response {heading:?} {response}")
    });
    dialog.close();
    Some((heading, dialog.downgrade()))
}

/// Print the tree's rows as drawn, then fire Show Hidden Files twice, the way its menu item and
/// the palette do, and print them after each. The headless image has no pointer, so this is how
/// "dot-named rows are dimmed, `.git` is never there, and the toggle takes them away and brings
/// them back" is seen rather than claimed.
///
/// Then the git tints: the rows tinted once git has answered, with the colour each resolved to and
/// what the editor's gutter would draw in its place, then again with Colour Changed Files turned
/// off and on the way every surface that writes a preference does ([`App::config_changed`]).
pub(super) fn bench_hidden(app: &Rc<App>) {
    let app = app.clone();
    glib::spawn_future_local(async move {
        // The first git answer, which is what the tints and the ignored dims come from.
        until("show_hidden", "git", 10_000, || {
            app.excluded.borrow().is_some()
        })
        .await;
        for step in 0..3 {
            if step > 0 {
                let _ = WidgetExt::activate_action(&app.window, "win.show-hidden-files", None);
                // The listing is asked for again and lands from a worker thread.
                glib::timeout_future(Duration::from_millis(500)).await;
            }
            let state = app
                .window
                .lookup_action("show-hidden-files")
                .and_then(|a| a.state())
                .and_then(|s| s.get::<bool>());
            println!("bench show_hidden {state:?}");
            if let Some(tree) = app.tree.get() {
                for (rel, dim) in drawn_rows(tree.view()) {
                    println!("bench tree_row {rel} dim={}", u8::from(dim));
                }
            }
        }
        let Some(tree) = app.tree.get() else {
            return bench_quit(&app);
        };
        let fg = tree.view().color();
        let gutter = crate::diff::tint(crate::diff::ADDED_HUE, fg, 1.0);
        let accent = adw::StyleManager::default().accent_color_rgba();
        println!("bench tint_gutter added={gutter} modified={accent}");
        for on in [true, false, true] {
            app.config.borrow_mut().git_tint = on;
            app.config_changed();
            glib::timeout_future(Duration::from_millis(200)).await;
            println!("bench git_tint {on}");
            for (rel, class, rgba) in drawn_tints(tree.view()) {
                println!("bench tree_tint {rel} {class} {rgba}");
            }
        }
        bench_quit(&app);
    });
}

/// Copy a file beside itself, then Cut the copy to vault root through the real clipboard and
/// worker path. Check `(copy)` naming, dimmed Cut rows and movement. Use direct `exists` stats
/// because index listings lag watcher updates. Wait up to 1 min for reconcile; use a small
/// scratch vault, and `clip_reconciled 0` reports timeout.
pub(super) fn bench_clip(app: &Rc<App>, rel: &str) {
    let (Some(ops), Some(vault)) = (app.ops().cloned(), app.vault().cloned()) else {
        return bench_quit(app);
    };
    let (app, rel) = (app.clone(), rel.to_string());
    glib::spawn_future_local(async move {
        // A move goes through `plan_moves`, which reads the backlinks out of the index and is
        // refused while the first reconcile is still running — on the generated vault that is
        // half a minute of walking.
        for _ in 0..300 {
            if app.reconciled.get() {
                break;
            }
            glib::timeout_future(Duration::from_millis(200)).await;
        }
        println!("bench clip_reconciled {}", u8::from(app.reconciled.get()));
        let dir = accent_core::path::parent_dir(&rel).to_string();
        // The name a paste beside its source has to land under, spelled out here rather than
        // asked of `free_path`, so the drill checks the rule instead of repeating it.
        let copied = match rel.rsplit_once('.') {
            Some((stem, ext)) => format!("{stem} (copy).{ext}"),
            None => format!("{rel} (copy)"),
        };
        fileops::clipboard::copy(&ops, &rel, false);
        fileops::clipboard::paste(&ops, &dir);
        until("clip", "copy", WAIT, || vault.exists(&copied)).await;
        println!(
            "bench clip_copied {copied} there={} source_kept={}",
            u8::from(vault.exists(&copied)),
            u8::from(vault.exists(&rel))
        );

        // The row has to be on screen before anything can be said about how it is drawn, and a
        // file this new is inside a folder the reader never opened.
        let tree = app.tree.get().expect("a tree");
        tree.reveal(&copied);
        glib::timeout_future(Duration::from_millis(500)).await;
        fileops::clipboard::cut(&ops, &copied, false);
        // The dim is a re-bind of the rows already on screen, which happens on the spot.
        glib::timeout_future(Duration::from_millis(200)).await;
        let dim = drawn_rows(tree.view())
            .into_iter()
            .find(|(row, _)| *row == copied)
            .map(|(_, dim)| dim);
        println!("bench clip_dim {copied} dim={dim:?}");

        let moved = accent_core::path::basename(&copied).to_string();
        fileops::clipboard::paste(&ops, "");
        until("clip", "move", WAIT, || {
            vault.exists(&moved) && !vault.exists(&copied)
        })
        .await;
        println!(
            "bench clip_moved to={moved} there={} source_gone={}",
            u8::from(vault.exists(&moved)),
            u8::from(!vault.exists(&copied))
        );
        // Two files on the clipboard at once, which is what a Ctrl+click set puts there: the
        // real GDK clipboard carries a list in both of its formats, and the paste reads them
        // back and lands both beside each other in the vault root.
        let second = vault
            .list_dir(&dir)
            .unwrap_or_default()
            .into_iter()
            .find(|row| row.kind != accent_core::walk::FileKind::Dir && row.rel_path != rel)
            .map(|row| row.rel_path);
        if let Some(second) = second {
            // One toast for the two, once both have landed: a toast still up from the steps
            // before would hold it back in the queue, where nothing can read it.
            until("clip", "no toast", 15_000, || {
                compare::bench_toast(&app).is_none()
            })
            .await;
            let said = app.toasted.get();
            let both = [(rel.clone(), false), (second, false)];
            fileops::clipboard::copy_all(&ops, &both);
            fileops::clipboard::paste(&ops, "");
            let names: Vec<&str> = both
                .iter()
                .map(|(rel, _)| accent_core::path::basename(rel))
                .collect();
            until("clip", "copy many", WAIT, || {
                names.iter().all(|name| vault.exists(name))
            })
            .await;
            // The one toast comes once both have landed, a moment after the second does; a
            // second toast, which would be wrong, is given half a second to show itself.
            until("clip", "copy many toast", WAIT, || app.toasted.get() > said).await;
            glib::timeout_future(Duration::from_millis(500)).await;
            let landed: Vec<(String, bool)> = both
                .iter()
                .map(|(rel, _)| accent_core::path::basename(rel).to_string())
                .map(|name| (name.clone(), vault.exists(&name)))
                .collect();
            println!(
                "bench clip_copied_many {landed:?} toasts={} said={:?}",
                app.toasted.get() - said,
                compare::bench_toast(&app)
            );
            for (name, _) in &landed {
                let _ = vault.delete(name);
            }
        }

        bench_cut_many(&app, &ops, &vault, &dir).await;
        // The drill writes into the vault, so it takes its own leavings back out again.
        let _ = vault.delete(&moved);
        let _ = vault.delete(&copied);
        bench_quit(&app);
    });
}

/// How long a step waits, in ms: a minute, long enough for a paste over a slow link, where every
/// name a copy tries is a `stat` on the host, and the drill then prints what did not happen.
pub(super) const WAIT: u64 = 60_000;

/// A folder and a file from this machine pasted into `dir` of the vault ("" is the root), put on
/// the clipboard in GNOME Files' own format: the folder is walked and made again file by file,
/// its link out of itself left out, and one toast says so. Both are made under `$TMPDIR`, which a
/// drill's launch makes its own. Prints every line the status bar gave the paste — a count of
/// the 33 files, where the paste lasts long enough for one tick — then what landed and the
/// toast, and takes both out again.
pub(super) fn bench_clip_outside(app: &Rc<App>, dir: &str) {
    let (Some(ops), Some(vault)) = (app.ops().cloned(), app.vault().cloned()) else {
        return bench_quit(app);
    };
    let src = std::env::temp_dir().join(format!("clip-outside-{}", std::process::id()));
    let (folder, lone) = (src.join("Carried"), src.join("lone.md"));
    for (rel, text) in [("Carried/a.md", "# a\n"), ("Carried/sub/b.md", "# b\n")] {
        let _ = std::fs::create_dir_all(src.join(rel).parent().unwrap_or(&src));
        let _ = std::fs::write(src.join(rel), text);
    }
    let _ = std::fs::create_dir_all(folder.join("empty"));
    let _ = std::fs::create_dir_all(folder.join("many"));
    for n in 0..30 {
        let _ = std::fs::write(folder.join(format!("many/{n:02}.md")), "many\n");
    }
    let _ = std::fs::write(&lone, "lone\n");
    let _ = std::fs::write(src.join("outside.md"), "out\n");
    let _ = std::os::unix::fs::symlink(src.join("outside.md"), folder.join("out.md"));
    let at = |name: &str| match dir {
        "" => name.to_string(),
        dir => format!("{dir}/{name}"),
    };
    let (carried, one, dir) = (at("Carried"), at("lone.md"), dir.to_string());
    let app = app.clone();
    glib::spawn_future_local(async move {
        // Connected as well as indexed: a remote vault refuses a call while it is still
        // connecting, and the paste's folders are made by one.
        let listed = || app.reconciled.get() && vault.list_dir("").is_ok();
        until("clip_outside", "reconciled", 120_000, listed).await;
        // What GNOME Files writes for a Copy, spelled out rather than taken from our own Copy, so
        // what is checked is the reading of Files' format.
        let uris: Vec<String> = [&folder, &lone]
            .iter()
            .map(|p| gio::File::for_path(p).uri().to_string())
            .collect();
        let text = format!("copy\n{}", uris.join("\n"));
        let provider = gdk::ContentProvider::for_bytes(
            "x-special/gnome-copied-files",
            &glib::Bytes::from(text.as_bytes()),
        );
        let _ = app.window.clipboard().set_content(Some(&provider));
        let t = Instant::now();
        fileops::clipboard::paste(&ops, &dir);
        let deepest = format!("{carried}/sub/b.md");
        // The paste's line from start to end, read off the bar: over once it has been and gone,
        // or once the files are there without it having been seen at all.
        let mut lines: Vec<(u128, String)> = Vec::new();
        for n in 0.. {
            let line = app.statusbar.progress_text();
            match line.starts_with("Copying") {
                true if lines.last().map(|(_, l)| l) != Some(&line) => {
                    lines.push((t.elapsed().as_millis(), line))
                }
                true => {}
                false if !lines.is_empty() => break,
                false if n % 20 == 19 && vault.exists(&deepest) && vault.exists(&one) => break,
                false => {}
            }
            if t.elapsed() > Duration::from_secs(120) {
                break;
            }
            glib::timeout_future(Duration::from_millis(50)).await;
        }
        println!("bench clip_outside_lines {lines:?}");
        let landed = || vault.exists(&deepest) && vault.exists(&one);
        until("clip_outside", "landed", WAIT, landed).await;
        let landed_ms = ms_since(t);
        let mut said = None;
        for _ in 0..300 {
            said = compare::bench_toast(&app).filter(|s| s.starts_with("Copied"));
            if said.is_some() {
                break;
            }
            glib::timeout_future(Duration::from_millis(100)).await;
        }
        let there: Vec<(&str, bool)> = ["a.md", "sub/b.md", "many/29.md", "empty", "out.md"]
            .into_iter()
            .map(|rel| (rel, vault.exists(&format!("{carried}/{rel}"))))
            .collect();
        println!(
            "bench clip_outside {there:?} lone={} after_ms={landed_ms:.0} said={said:?} \
             sources_kept={}",
            vault.exists(&one),
            folder.exists() && lone.exists()
        );
        let _ = vault.delete(&carried);
        let _ = vault.delete(&one);
        let _ = std::fs::remove_dir_all(&src);
        bench_quit(&app);
    });
}

/// A folder of 20 000 files from this machine pasted into `dir` of the vault ("" is the root) and
/// stopped by the status bar's Stop once its count has moved. Prints the line Stop was pressed
/// beside and whether it hid at once, then the toast, whether some but not all files landed,
/// whether the sources stayed and whether the line went. The folder is made under `$TMPDIR` and
/// taken out of the vault again.
pub(super) fn bench_clip_stop(app: &Rc<App>, dir: &str) {
    const FILES: usize = 20000;
    let (Some(ops), Some(vault)) = (app.ops().cloned(), app.vault().cloned()) else {
        return bench_quit(app);
    };
    let src = std::env::temp_dir().join(format!("clip-stop-{}", std::process::id()));
    let folder = src.join("Many");
    let _ = std::fs::create_dir_all(&folder);
    for n in 0..FILES {
        let _ = std::fs::write(folder.join(format!("{n:04}.md")), "many\n");
    }
    let carried = match dir {
        "" => "Many".to_string(),
        dir => format!("{dir}/Many"),
    };
    let (app, dir) = (app.clone(), dir.to_string());
    glib::spawn_future_local(async move {
        until("clip_stop", "reconciled", WAIT, || app.reconciled.get()).await;
        fileops::import(&ops, &dir, vec![folder.clone()], false);
        let stop = app.statusbar.transfer_stop().clone();
        // "Copying Many… 12/20000 files": some have landed and the rest have not.
        let moved = |line: &str| {
            let count = line.split_once("… ").and_then(|(_, c)| c.split_once('/'));
            count.is_some_and(|(done, _)| done.parse::<usize>().is_ok_and(|n| n > 0))
        };
        let t = Instant::now();
        let mut line = app.statusbar.progress_text();
        while !(moved(&line) && stop.is_visible()) && t.elapsed() < Duration::from_secs(60) {
            glib::timeout_future(Duration::from_millis(20)).await;
            line = app.statusbar.progress_text();
        }
        stop.emit_clicked();
        println!(
            "bench clip_stop pressed_beside_count={} hidden_after_press={}",
            moved(&line),
            !stop.is_visible()
        );
        // Among the others standing, the first index's included.
        let copied = || {
            app.toasts
                .shown()
                .into_iter()
                .find(|t| t.starts_with("Cop"))
        };
        until("clip_stop", "toast", WAIT, || copied().is_some()).await;
        let toast = copied().unwrap_or_default();
        let landed = vault
            .resolve(&carried)
            .ok()
            .and_then(|at| std::fs::read_dir(at).ok())
            .map_or(0, |dir| dir.count());
        println!(
            "bench clip_stop said_stopped={} landed_some={} landed_fewer={} sources_kept={} \
             line_gone={} button_gone={}",
            toast.starts_with("Copy stopped after "),
            landed > 0,
            landed < FILES,
            std::fs::read_dir(&folder).map_or(0, |d| d.count()) == FILES,
            !app.statusbar.progress_text().starts_with("Copying"),
            !stop.is_visible()
        );
        println!("bench clip_stop toast {toast:?} landed={landed}/{FILES}");
        let _ = vault.delete(&carried);
        let _ = std::fs::remove_dir_all(&src);
        bench_quit(&app);
    });
}

/// A remote vault's bytes counted on the status bar three ways: `rel`, a PDF, opened in a tab and
/// fetched into the ssh cache; the same file through Download… to `$TMPDIR`; and a 16 MB file
/// of this machine's pasted into the vault root. Prints each one's lines with when they came and
/// the sizes that landed, and takes the download and the pasted file back out. First the tab is
/// closed a second into its download, and how long the transfer took to end and whether anything
/// was left cached is printed. Point it at a large PDF with a fresh `XDG_CACHE_HOME`, or its copy
/// is current and nothing moves.
pub(super) fn bench_transfer(app: &Rc<App>, rel: &str) {
    let (Some(ops), Some(vault)) = (app.ops().cloned(), app.vault().cloned()) else {
        return bench_quit(app);
    };
    let (app, rel) = (app.clone(), rel.to_string());
    glib::spawn_future_local(async move {
        let listed = || app.reconciled.get() && vault.list_dir("").is_ok();
        until("transfer", "reconciled", WAIT, listed).await;
        let size = |path: &std::path::Path| std::fs::metadata(path).map_or(0, |m| m.len());
        let host = vault.stat(&rel).ok().flatten().map_or(0, |etag| etag.size);

        // Closed a second into its download, which on a link slower than the file a second ends
        // the transfer at once and leaves nothing cached.
        let cached = vault
            .remote()
            .and_then(|r| accent_api::ssh::cache_path(r.url(), &rel));
        app.open_path(&rel);
        glib::timeout_future(Duration::from_secs(1)).await;
        if let Some(pdf) = app.active_pdf() {
            let (t, fetching) = (Instant::now(), || app.fetching.borrow().contains_key(&rel));
            app.close_page(&pdf.page);
            until("transfer", "closed", WAIT, || !fetching()).await;
            println!(
                "bench transfer_closed stopped_ms={} cached={}",
                t.elapsed().as_millis(),
                cached.as_ref().is_some_and(|c| c.exists())
            );
        }

        app.open_path(&rel);
        let lines = lines_until(&app, || app.active_pdf().is_some_and(|p| !p.opening())).await;
        say_lines("open", &lines);

        let dest = std::env::temp_dir().join("downloaded.pdf");
        let said = app.toasted.get();
        fileops::download_to(&ops, &rel, dest.clone());
        let lines = lines_until(&app, || app.toasted.get() > said).await;
        say_lines("download", &lines);
        println!("bench transfer_download host={host} here={}", size(&dest));

        let big = std::env::temp_dir().join("big.bin");
        let _ = std::fs::write(&big, vec![7u8; 16 * 1024 * 1024]);
        let said = app.toasted.get();
        fileops::import(&ops, "", vec![big.clone()], false);
        let lines = lines_until(&app, || app.toasted.get() > said).await;
        say_lines("upload", &lines);
        let landed = vault
            .stat("big.bin")
            .ok()
            .flatten()
            .map_or(0, |etag| etag.size);
        println!("bench transfer_upload here={} host={landed}", size(&big));

        let _ = vault.delete("big.bin");
        let _ = std::fs::remove_file(&big);
        let _ = std::fs::remove_file(&dest);
        bench_quit(&app);
    });
}

/// The host folder `rel` downloaded three times into `$TMPDIR/downloaded` past its chooser
/// (`fileops::download_into`): whole, then beside itself as "(2)", then stopped once the host's
/// count is on the status line, which must leave nothing. Prints each one's lines and toasts, what
/// the folder holds after each, and every entry of the first download (its kind, then its size or
/// its link's target), which a caller holds against the host's own listing; the downloads stay.
pub(super) fn bench_download_folder(app: &Rc<App>, rel: &str) {
    let Some(ops) = app.ops().cloned() else {
        return bench_quit(app);
    };
    let into = std::env::temp_dir().join("downloaded");
    let _ = std::fs::remove_dir_all(&into);
    let _ = std::fs::create_dir_all(&into);
    let (app, rel) = (app.clone(), rel.to_string());
    let held = {
        let into = into.clone();
        move || {
            let mut names: Vec<String> = std::fs::read_dir(&into)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        }
    };
    let toasts = |app: &App| -> Vec<String> {
        let shown = app.toasts.shown().into_iter();
        shown.filter(|t| t.starts_with("Download")).collect()
    };
    glib::spawn_future_local(async move {
        until("download", "reconciled", WAIT, || app.reconciled.get()).await;
        for round in ["whole", "again", "stopped"] {
            // Each round's toast is its own, and other toasts come and go meanwhile.
            let before = toasts(&app);
            fileops::download_into(&ops, vec![(rel.clone(), true)], into.clone());
            if round == "stopped" {
                // "Downloading notes… 0/3010 files": the host has begun to send.
                let stop = app.statusbar.transfer_stop().clone();
                let counting = |line: &str| line.ends_with(" files") && stop.is_visible();
                let t = Instant::now();
                let mut line = app.statusbar.progress_text();
                while !counting(&line) && t.elapsed() < Duration::from_millis(WAIT) {
                    glib::timeout_future(Duration::from_millis(5)).await;
                    line = app.statusbar.progress_text();
                }
                stop.emit_clicked();
                println!(
                    "bench transfer_folder_pressed line={line:?} held={:?}",
                    held()
                );
            }
            let toasted = || toasts(&app).iter().any(|t| !before.contains(t));
            let lines = lines_until(&app, toasted).await;
            say_lines(&format!("folder_{round}"), &lines);
            println!(
                "bench transfer_folder_{round} toasts={:?} held={:?}",
                toasts(&app),
                held()
            );
        }
        let first = into.join(accent_core::path::basename(&rel));
        let mut entries = Vec::new();
        let mut dirs = vec![first.clone()];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                let (path, kind) = (entry.path(), entry.file_type().ok());
                let at = path
                    .strip_prefix(&first)
                    .unwrap_or(&path)
                    .display()
                    .to_string();
                entries.push(match kind {
                    Some(k) if k.is_symlink() => {
                        let to = std::fs::read_link(&path).unwrap_or_default();
                        format!("l {at} {}", to.display())
                    }
                    Some(k) if k.is_dir() => {
                        dirs.push(path);
                        format!("d {at}")
                    }
                    _ => format!("f {at} {}", entry.metadata().map_or(0, |m| m.len())),
                });
            }
        }
        entries.sort();
        for entry in entries {
            println!("bench transfer_folder_entry {entry}");
        }
        bench_quit(&app);
    });
}

/// `ACCENT_BENCH_CARRY=<local vault>`, launched on a remote vault: rows carried between this window
/// and one opened on the local vault (`fileops::carry_in`), as a drop from the other window's tree
/// hands them over — down and up, a second time onto the names now taken (Cancel, then Replace),
/// and with Shift, the source going to the trash here and on the host behind Delete Permanently?;
/// last, a folder whose walk takes a page per level, stopped from the line the walk puts up.
/// Writes `carry/`, `back/`, `walk/` and `two.md` on the host and `carry/`, `one.bin` in the local
/// vault.
/// A real pointer drag between two windows needs a window manager: what the drag source and the
/// drop targets answer is a real-session check.
pub(super) fn bench_carry(app: &Rc<App>, local: &str) {
    let (Some(vault), Some(ops)) = (app.vault().cloned(), app.ops().cloned()) else {
        return bench_quit(app);
    };
    // Driven from the remote window: the local one it opens runs these hooks too, and waits.
    if !vault.is_remote() {
        return;
    }
    let shell = app.shell.upgrade().expect("a shell");
    let gtk_app = app.window.application().and_downcast::<adw::Application>();
    let (app, root) = (app.clone(), PathBuf::from(local));
    glib::spawn_future_local(async move {
        let listed = || app.reconciled.get() && vault.list_dir("").is_ok();
        until("carry", "reconciled", WAIT, listed).await;
        shell.open_vault(
            gtk_app.as_ref().expect("an application"),
            root.clone(),
            None,
        );
        until("carry", "local window", WAIT, || {
            shell
                .app_for(&root)
                .is_some_and(|here| here.reconciled.get())
        })
        .await;
        let here = shell.app_for(&root).expect("the local window");
        let (here_ops, here_vault) = (here.ops().cloned().unwrap(), here.vault().cloned().unwrap());

        for rel in ["carry", "back", "walk", "two.md"] {
            let _ = vault.delete(rel);
        }
        let big: Vec<u8> = (0..4 * 1024 * 1024).map(|i| (i % 251) as u8).collect();
        vault.create_dir("carry/sub", true).unwrap();
        vault.write_file("carry/one.bin", &big).unwrap();
        vault.write_file("carry/sub/two.md", b"two\n").unwrap();
        let here_size =
            |rel: &str| std::fs::metadata(here_vault.root().join(rel)).map_or(0, |m| m.len());
        let host_size = |rel: &str| vault.stat(rel).ok().flatten().map_or(0, |e| e.size);

        // A drag out of this window's tree: every window's sheets go up, the other window's
        // panes refuse the row, and its tree's vault label copies it in, down from the host.
        let up = |a: &Rc<App>| {
            a.panes
                .borrow()
                .iter()
                .all(|p| p.drop.widget().is_some_and(|w| w.can_target()))
        };
        // A tab in the local window, for its bar to refuse the row over.
        let note = here_vault.file_paths(false).unwrap_or_default();
        let note = note
            .iter()
            .find(|rel| rel.ends_with(".md"))
            .expect("a note");
        here.open_path(note);
        let pane = here.pane();
        until("carry", "note tab", WAIT, || {
            pane.tabs.selected_page().is_some()
        })
        .await;
        let page = pane.tabs.selected_page().expect("the note's tab");
        let path = || boxed(&"carry".to_value());
        shell.tree_drag(&app, true);
        let refused = (
            pane.drop
                .emit_by_name::<gdk::DragAction>("motion", &[&10.0f64, &10.0f64]),
            pane.drop
                .emit_by_name::<bool>("drop", &[&path(), &10.0f64, &10.0f64]),
            pane.bar
                .emit_by_name::<gdk::DragAction>("extra-drag-value", &[&page, &path()]),
            pane.bar
                .emit_by_name::<bool>("extra-drag-drop", &[&page, &path()]),
        );
        println!(
            "bench carry_sheets up remote={} local={} foreign_local={} foreign_remote={} \
             refused={refused:?} tabs={}",
            up(&app),
            up(&here),
            here.dragged_from().is_some(),
            app.dragged_from().is_some(),
            pane.tabs.n_pages(),
        );
        let said = here.toasted.get();
        let label = root_move_target(&here).expect("the vault label's drop target");
        let row = boxed(&gtk::StringObject::new("carry").to_value());
        let took = label.emit_by_name::<bool>("drop", &[&row, &1.0f64, &1.0f64]);
        shell.tree_drag(&app, false);
        println!(
            "bench carry_sheets down remote={} local={} foreign_local={} label_took={took}",
            up(&app),
            up(&here),
            here.dragged_from().is_some()
        );
        let lines = lines_until(&here, || here.toasted.get() > said).await;
        say_lines("carry_down", &lines);
        println!(
            "bench carry_down toast={:?} one={} two={}",
            here.toasts.shown().first(),
            here_size("carry/one.bin"),
            here_size("carry/sub/two.md")
        );

        // Again onto the names now taken, as the drop hands them over: one question for the
        // batch, Cancel copying nothing.
        let carry =
            |to: &Rc<fileops::Ops>, from: &Rc<fileops::Ops>, rel: &str, dir: &str, moving| {
                fileops::carry_in(to, from, vec![rel.to_string()], dir, moving)
            };
        for answer in ["cancel", crate::dialogs::CONFIRM] {
            let said = here.toasted.get();
            let _ = std::fs::write(here_vault.root().join("carry/sub/two.md"), "edited\n");
            carry(&here_ops, &ops, "carry", "", false);
            let Some(dialog) = alert_on(&here).await else {
                println!("bench carry_taken {answer} no question");
                return bench_quit(&app);
            };
            println!(
                "bench carry_taken {answer} {:?} {:?}",
                dialog.heading().unwrap_or_default(),
                dialog.body()
            );
            dialog.emit_by_name::<()>("response", &[&answer]);
            dialog.close();
            let lines =
                lines_until(&here, || answer == "cancel" || here.toasted.get() > said).await;
            glib::timeout_future(Duration::from_millis(500)).await;
            println!(
                "bench carry_taken {answer} toasts={} lines={} two={:?}",
                here.toasted.get() - said,
                lines.len(),
                std::fs::read_to_string(here_vault.root().join("carry/sub/two.md")).ok()
            );
        }

        // Up, from the local vault into a folder on the host.
        vault.create_dir("back", true).unwrap();
        let said = app.toasted.get();
        carry(&ops, &here_ops, "carry", "back", false);
        let lines = lines_until(&app, || app.toasted.get() > said).await;
        say_lines("carry_up", &lines);
        println!(
            "bench carry_up toast={:?} one={} two={}",
            app.toasts.shown().first(),
            host_size("back/carry/one.bin"),
            host_size("back/carry/sub/two.md")
        );

        // Shift from here: the local file goes to the trash once it is on the host.
        let said = app.toasted.get();
        carry(&ops, &here_ops, "carry/sub/two.md", "", true);
        let moved =
            || app.toasted.get() > said && !here_vault.root().join("carry/sub/two.md").exists();
        until("carry", "move up", WAIT, moved).await;
        println!(
            "bench carry_move_up toast={:?} host={} here_left={} here_toast={:?}",
            app.toasts.shown().first(),
            host_size("two.md"),
            here_vault.root().join("carry/sub/two.md").exists(),
            here.toasts.shown().first()
        );

        // Shift from the host: its file goes for good, behind the question the host's Delete asks.
        let said = here.toasted.get();
        carry(&here_ops, &ops, "carry/one.bin", "", true);
        let Some(dialog) = alert_on(&app).await else {
            println!("bench carry_move_down no question");
            return bench_quit(&app);
        };
        println!(
            "bench carry_move_down here_toast={} {:?} {:?}",
            here.toasted.get() > said,
            dialog.heading().unwrap_or_default(),
            dialog.body()
        );
        dialog.emit_by_name::<()>("response", &[&crate::dialogs::CONFIRM]);
        dialog.close();
        until("carry", "move down", WAIT, || {
            !vault.exists("carry/one.bin")
        })
        .await;
        println!(
            "bench carry_move_down here={} host_left={}",
            here_size("one.bin"),
            vault.exists("carry/one.bin")
        );

        // A walk of 60 levels, one page round trip each: its line and Stop are up from the start,
        // and a Stop there ends the walk and copies nothing.
        vault
            .create_dir(&format!("walk{}", "/d".repeat(60)), true)
            .unwrap();
        let said = here.toasted.get();
        let (t, stop) = (Instant::now(), here.statusbar.transfer_stop().clone());
        carry(&here_ops, &ops, "walk", "", false);
        until("carry", "walk stop", WAIT, || stop.is_visible()).await;
        let (line, pressed_ms) = (here.statusbar.progress_text(), t.elapsed().as_millis());
        stop.emit_clicked();
        until("carry", "walk stop toast", WAIT, || {
            here.toasted.get() > said
        })
        .await;
        println!(
            "bench carry_walk_stop line={line:?} pressed_ms={pressed_ms} toast_ms={} toast={:?} \
             landed={}",
            t.elapsed().as_millis(),
            here.toasts.shown().first(),
            here_vault.root().join("walk").exists()
        );

        for rel in ["carry", "back", "walk", "two.md"] {
            let _ = vault.delete(rel);
        }
        let _ = std::fs::remove_dir_all(here_vault.root().join("walk"));
        let _ = std::fs::remove_dir_all(here_vault.root().join("carry"));
        let _ = std::fs::remove_file(here_vault.root().join("one.bin"));
        bench_quit(&app);
    });
}

/// `inner` as a drop target's `drop` signal takes a dropped value: boxed in a `GValue` of its own.
fn boxed(inner: &glib::Value) -> glib::Value {
    use glib::translate::{FromGlib, ToGlibPtr, ToGlibPtrMut};
    // SAFETY: `outer` is made of the boxed type `G_TYPE_VALUE`, which copies `inner` in.
    unsafe {
        let mut outer =
            glib::Value::from_type(glib::Type::from_glib(glib::gobject_ffi::g_value_get_type()));
        let from: *const glib::gobject_ffi::GValue = inner.to_glib_none().0;
        glib::gobject_ffi::g_value_set_boxed(
            outer.to_glib_none_mut().0,
            from as glib::ffi::gconstpointer,
        );
        outer
    }
}

/// The drop target on the vault label of `app`'s tree that takes rows rather than files from
/// another application.
fn root_move_target(app: &Rc<App>) -> Option<gtk::DropTarget> {
    let label = app.tree.get()?.widget().first_child()?;
    label
        .observe_controllers()
        .into_iter()
        .flatten()
        .filter_map(|c| c.downcast::<gtk::DropTarget>().ok())
        .find(|t| {
            t.formats()
                .is_some_and(|f| f.contains_type(gtk::StringObject::static_type()))
        })
}

/// The alert `app`'s window puts up within a minute.
async fn alert_on(app: &Rc<App>) -> Option<adw::AlertDialog> {
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(60) {
        let dialog = app
            .window
            .visible_dialog()
            .and_downcast::<adw::AlertDialog>();
        if dialog.is_some() {
            return dialog;
        }
        glib::timeout_future(Duration::from_millis(100)).await;
    }
    None
}

/// Every line the status bar's busy slot showed until `done`, four minutes at most, with
/// when each came in ms.
async fn lines_until(app: &Rc<App>, done: impl Fn() -> bool) -> Vec<(u128, String)> {
    let (t, mut lines) = (Instant::now(), Vec::<(u128, String)>::new());
    while !done() && t.elapsed() < Duration::from_secs(240) {
        let line = app.statusbar.progress_text();
        if lines.last().map(|(_, last)| last) != Some(&line) {
            lines.push((t.elapsed().as_millis(), line));
        }
        glib::timeout_future(Duration::from_millis(50)).await;
    }
    lines
}

/// The first three and the last three of `lines`, and how many there were.
fn say_lines(what: &str, lines: &[(u128, String)]) {
    let tail = lines.len().saturating_sub(3).max(3.min(lines.len()));
    println!(
        "bench transfer_{what} lines={} first={:?} last={:?}",
        lines.len(),
        &lines[..3.min(lines.len())],
        &lines[tail..]
    );
}

/// A Cut of two notes pasted into `dir`: one plan for both, so one Update Links? question, and
/// every note rewritten once — the one linking both from the root, and the moved note whose own
/// relative link now has a folder to climb out of. Prints each dialog as it comes, the number of
/// them, and the three texts afterwards.
async fn bench_cut_many(app: &Rc<App>, ops: &Rc<fileops::Ops>, vault: &Arc<Vault>, dir: &str) {
    if dir.is_empty() {
        return println!("bench clip_cut_many none");
    }
    let notes = [
        ("clip-a.md", "[r](clip-ref.md) [b](clip-b.md)\n"),
        ("clip-b.md", "[a](clip-a.md)\n"),
        ("clip-ref.md", "[a](clip-a.md) [b](clip-b.md) [[clip-a]]\n"),
    ];
    for (rel, text) in notes {
        let _ = vault.save(rel, text, None);
    }
    // Saved through the vault, so the index has them within a worker batch.
    until("clip_cut_many", "backlinks", 5000, || {
        vault.backlinks("clip-b.md").is_ok_and(|b| b.len() >= 2)
    })
    .await;
    let both = [
        ("clip-a.md".to_string(), false),
        ("clip-b.md".to_string(), false),
    ];
    fileops::clipboard::cut_all(ops, &both);
    fileops::clipboard::paste(ops, dir);
    // Counted by identity: a dialog closing is still the visible one for its animation.
    let mut seen: Vec<adw::AlertDialog> = Vec::new();
    for _ in 0..40 {
        glib::timeout_future(Duration::from_millis(100)).await;
        let Some(dialog) = app
            .window
            .visible_dialog()
            .and_downcast::<adw::AlertDialog>()
            .filter(|dialog| !seen.contains(dialog))
        else {
            continue;
        };
        seen.push(dialog.clone());
        println!(
            "bench clip_cut_many_dialog {:?} {:?}",
            dialog.heading().unwrap_or_default(),
            dialog.body()
        );
        dialog.emit_by_name::<()>("response", &[&"update"]);
        dialog.close();
    }
    println!("bench clip_cut_many dialogs={}", seen.len());
    let moved = |rel: &str| format!("{dir}/{rel}");
    for rel in [
        moved("clip-a.md"),
        moved("clip-b.md"),
        "clip-ref.md".to_string(),
    ] {
        let text = vault.read(&rel).map(|(text, _)| text);
        println!("bench clip_cut_many_text {rel} {:?}", text.ok());
        let _ = vault.delete(&rel);
    }
}

/// Check path-completion key handling and allocated dialog width before/after suggestions. Xvfb
/// provides real allocation; emitting controller signals verifies handler state but bypasses
/// propagation, so Return precedence over GtkText needs a real-session check.
pub(super) fn bench_paths(app: &Rc<App>) {
    let entry = gtk::Entry::new();
    let field = crate::pathfield::path_field(&entry, "bench", |_| {
        ["Archive/", "Attachments/", "Notes/"]
            .iter()
            .map(|name| (*name).to_string())
            .collect()
    });
    let window = gtk::Window::builder()
        .default_width(600)
        .child(&field)
        .build();
    window.present();
    // Fills the list. The toplevel never goes active under Xvfb, so `show_completions` leaves it
    // put away and the first Down is what opens it.
    entry.set_text("A");
    let app = app.clone();
    glib::timeout_add_local_once(Duration::from_millis(400), move || {
        print_width("shut", &entry);
        // Nothing has been aimed at, so Return belongs to the dialog and the text stays as typed.
        press_key(&entry, gdk::Key::Return);
        println!("bench path_applied none {:?}", entry.text());
        press_key(&entry, gdk::Key::Down);
        println!("bench path_selected {:?}", selected_offer(&field));
        // A second frame, because the row the list just grew is what widens the dialog.
        glib::timeout_add_local_once(Duration::from_millis(400), move || {
            print_width("open", &entry);
            press_key(&entry, gdk::Key::Down);
            println!("bench path_selected {:?}", selected_offer(&field));
            press_key(&entry, gdk::Key::Return);
            println!("bench path_applied selected {:?}", entry.text());
            // The pointer's way in, which applies from an idle rather than on the spot.
            if let Some(list) = completion_list(&field)
                && let Some(row) = list.row_at_index(2)
            {
                list.emit_by_name::<()>("row-activated", &[&row]);
            }
            glib::idle_add_local_once(move || {
                println!("bench path_activated {:?}", entry.text());
                window.close();
                bench_quit(&app);
            });
        });
    });
}

/// The entry's allocated width against the `.linked` row it sits in, whose surplus is the folder
/// button. `state` says whether the completion list was showing.
fn print_width(state: &str, entry: &gtk::Entry) {
    let row = entry.parent().map_or(0, |row| row.width());
    println!("bench path_entry_width {state} {} {row}", entry.width());
}

/// A path field's completion list: the revealer's, and the scroller hands back the viewport it
/// wrapped a `GtkListBox` in rather than the list itself.
fn completion_list(field: &gtk::Widget) -> Option<gtk::ListBox> {
    field
        .last_child()
        .and_downcast::<gtk::Revealer>()
        .and_then(|revealer| revealer.child())
        .and_downcast::<gtk::ScrolledWindow>()
        .and_then(|scroller| scroller.child())
        .and_then(|viewport| viewport.first_child())
        .and_downcast::<gtk::ListBox>()
}

/// The completion that list has highlighted, by the text it stands for.
fn selected_offer(field: &gtk::Widget) -> Option<String> {
    completion_list(field)
        .and_then(|list| list.selected_row())
        .and_then(|row| row.child().and_downcast::<gtk::Label>())
        .map(|label| label.label().into())
}

/// `ACCENT_BENCH_SAVE_AS=<rel>` writes into new `Saved As/` and reports tab key and file
/// content. Notes include unsaved edits and self-relative links; only the copy receives edits
/// and its links must still target the original. Repeat for diagrams, PDFs with unsaved page
/// changes and images. Also test folder refusal, confirmed overwrite of an open name, and `.txt`
/// reopening as text.
pub(super) fn bench_save_as(app: &Rc<App>, rel: &str) {
    app.open_path(rel);
    let (app, rel) = (app.clone(), rel.to_string());
    glib::spawn_future_local(async move {
        let wait = |ms| glib::timeout_future(Duration::from_millis(ms));
        let disk = |rel: &str| std::fs::read(app.root().join(rel)).ok();
        wait(800).await;
        let Some(doc) = app.doc_for(&rel) else {
            println!("bench save_as none");
            return bench_quit(&app);
        };
        let tab = doc.tab().cloned();
        if let Some(tab) = &tab {
            let own = accent_core::markdown::percent_encode(doc::file_name(&rel));
            tab.set_text(&format!("saved [s]({own})\n"));
            let _ = app.write_tab(tab, None);
            let typed = format!("typed <img src=\"{own}\">\n");
            tab.buffer.insert(&mut tab.buffer.end_iter(), &typed);
        }
        // A page not written out yet, which Save As writes before it copies.
        if let Some(pdf) = doc.pdf() {
            pdf.add_page(true);
        }
        // A diagram's edit not saved yet, which only the copy may hold.
        if let Some(diagram) = doc.diagram() {
            diagram.rename_page("Renamed Unsaved");
        }
        let copy = format!("Saved As/{}", doc::file_name(&rel));
        app.save_as_to(doc.clone(), copy.clone());
        wait(800).await;
        // One more page afterwards, which only the copy may get.
        if let Some(pdf) = doc.pdf() {
            let sizes = |rel: &str| disk(rel).map(|b| b.len());
            println!(
                "bench save_as_pdf original={:?} copy={:?}",
                sizes(&rel),
                sizes(&copy)
            );
            pdf.add_page(true);
            wait(2000).await;
            println!(
                "bench save_as_pdf_after original={:?} copy={:?} pages={}",
                sizes(&rel),
                sizes(&copy),
                pdf.page_count()
            );
        }
        let text = |bytes: Option<Vec<u8>>| bytes.map(|b| String::from_utf8_lossy(&b).into_owned());
        println!(
            "bench save_as key={:?} modified={:?} original={:?} copy={:?} same_bytes={}",
            doc.key(),
            tab.as_ref().map(|tab| tab.save.modified.get()),
            tab.as_ref().and(text(disk(&rel))),
            tab.as_ref().and(text(disk(&copy))),
            disk(&rel) == disk(&copy),
        );
        if let (Some(tab), Some(held)) = (&tab, text(disk(&copy))) {
            println!(
                "bench save_as_links copy={:?} tab_same={}",
                accent_core::markdown::path_link_keys(&held, &copy),
                tab.text() == held
            );
        }
        // An image has nothing unsaved, so the copy and the tab's new title are the whole of it.
        if let Doc::Image(viewer) = &doc {
            println!("bench save_as_image title={:?}", viewer.page.title());
        }
        if let Some(diagram) = doc.diagram() {
            let renamed = |rel: &str| text(disk(rel)).map(|t| t.contains("Renamed Unsaved"));
            println!(
                "bench save_as_diagram modified={} original={:?} copy={:?}",
                diagram.save.modified.get(),
                renamed(&rel),
                renamed(&copy)
            );
        }
        let Some(tab) = tab else {
            return bench_quit(&app);
        };
        let toasted = app.toasted.get();
        app.save_as_to(doc.clone(), accent_core::path::parent_dir(&rel).to_string());
        wait(500).await;
        println!(
            "bench save_as_folder key={:?} toasted={}",
            tab.rel(),
            app.toasted.get() - toasted
        );
        app.open_path(&rel);
        wait(600).await;
        tab.buffer.insert(&mut tab.buffer.end_iter(), "again\n");
        app.save_as_to(doc.clone(), rel.clone());
        wait(500).await;
        let dialog = app
            .window
            .visible_dialog()
            .and_downcast::<adw::AlertDialog>();
        println!(
            "bench save_as_replace heading={:?} body={:?}",
            dialog.as_ref().and_then(|d| d.heading()),
            dialog.as_ref().map(|d| d.body()),
        );
        if let Some(dialog) = dialog {
            dialog.emit_by_name::<()>("response", &[&dialogs::CONFIRM]);
            dialog.close();
        }
        wait(800).await;
        println!(
            "bench save_as_replaced key={:?} tabs_on_it={} original={:?}",
            tab.rel(),
            app.docs().iter().filter(|d| d.key() == rel).count(),
            text(disk(&rel)),
        );
        let txt = format!("{}.txt", copy.trim_end_matches(".md"));
        app.save_as_to(doc.clone(), txt.clone());
        wait(1000).await;
        println!(
            "bench save_as_reopened flavour={:?} old_open={}",
            app.doc_for(&txt).and_then(|d| d.tab().map(|t| t.flavour())),
            app.open_tabs().iter().any(|t| Rc::ptr_eq(t, &tab)),
        );
        bench_quit(&app);
    });
}

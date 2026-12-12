//! A folder outside the vault in the Files pane: listed under its heading, kept fresh, opened
//! from, searched and taken out again by its ×.

use super::git::xtest;
use super::*;

/// `ACCENT_BENCH_OUTSIDE=<dir>` shows the folder `<dir>`, outside the vault, as a shell's link
/// would, and prints the rows under its heading once listed, each as its name below `<dir>`, its
/// kind, `i` where search reaches it and `-dim` where it is drawn dimmed (`listed`), and the row
/// `Down` selects from the vault's last, `notes`, through XTEST (`down`). Then it
/// writes `<dir>/fresh.md` and prints whether its row came within a second (`relisted`), opens
/// `<dir>/a.md` from its row and prints the tab's key (`opened`), searches for `zorblatoutside`
/// and prints the Search pane's rows (`search`), follows a shell's link to `<dir>/sub`, which is
/// revealed in the folder listed (`nested`), shows the vault's `notes` and the folder holding
/// the vault, which reveals the one and refuses the other (`vault`), reveals `<dir>/a.md` from its
/// tab (`reveal`), follows a note's link to `<dir>/sub` in the preview (`preview`) and the same link
/// in a notebook's markdown cell (`cell`), and last clicks the folder's × through XTEST and prints
/// whether the heading and the folder are gone (`removed`).
pub(super) fn bench_outside(app: &Rc<App>, dir: &str) {
    let app = app.clone();
    let dir = std::fs::canonicalize(dir).map_or(dir.to_string(), |d| d.display().to_string());
    glib::spawn_future_local(async move {
        let Some(tree) = app.tree.get() else {
            println!("bench outside no_tree");
            return bench_quit(&app);
        };
        until("outside", "reconciled", 60_000, || app.reconciled.get()).await;
        app.open_outside_folder(&dir);
        let model = tree.model();
        let listed = || tree::find_row(model, &format!("{dir}/a.md")).is_some();
        if until("outside", "listed", 10_000, listed).await.is_none() {
            return bench_quit(&app);
        }
        glib::timeout_future(Duration::from_millis(300)).await;
        let rows = || {
            let drawn = super::folders::drawn_rows(tree.view());
            (0..model.n_items())
                .filter_map(|i| model.item(i).and_downcast::<gtk::TreeListRow>())
                .filter_map(|row| row.item().as_ref().and_then(tree::decode))
                .filter(|row| row.outside && row.kind != tree::HEADER)
                .map(|row| {
                    let dim = drawn.iter().any(|(rel, dim)| *rel == row.rel && *dim);
                    let name = match row.rel.strip_prefix(&dir) {
                        Some(below) => format!("~{below}"),
                        None => row.rel.clone(),
                    };
                    format!(
                        "{name}:{}{}{}",
                        row.kind,
                        if row.indexed { "i" } else { "" },
                        if dim { "-dim" } else { "" }
                    )
                })
                .collect::<Vec<_>>()
        };
        println!("bench outside listed rows={:?}", rows());

        // Down from the vault's last row, through the keyboard.
        let selected = || tree.selected().map(|r| r.rel.replace(&dir, "~"));
        // The window takes the keyboard first, then the row.
        xtest("move 700 450; focus").await;
        tree.reveal("notes");
        glib::timeout_future(Duration::from_millis(300)).await;
        // Its own widget, as a click would give it the keyboard.
        let row = tree::expanders(tree.view()).into_iter().find(|e| {
            let bound = e.list_row().and_then(|r| r.item());
            bound
                .as_ref()
                .and_then(tree::decode)
                .is_some_and(|r| r.rel == "notes")
        });
        if let Some(item) = row.and_then(|e| e.parent()) {
            item.grab_focus();
        }
        let from = selected().unwrap_or_default();
        xtest("key Down").await;
        println!("bench outside down from={from} to={:?}", selected());

        let _ = std::fs::write(format!("{dir}/fresh.md"), "fresh\n");
        let fresh = || tree::find_row(model, &format!("{dir}/fresh.md")).is_some();
        let came = until("outside", "relisted", 1_000, fresh).await.is_some();
        println!("bench outside relisted fresh.md={came}");

        let a = format!("{dir}/a.md");
        if let Some(row) = tree::find_row(model, &a) {
            let _ = tree
                .view()
                .activate_action("list.activate-item", Some(&row.position().to_variant()));
        }
        until("outside", "opened", 5_000, || {
            app.active_key().filter(|k| *k == a)
        })
        .await;
        let key = app.active_key().map(|k| k.replace(&dir, "~"));
        println!("bench outside opened key={key:?}");

        app.show_search("zorblatoutside");
        let found = || {
            let (_, rows, _) = app.sidebar.get()?.search_state();
            rows.iter().any(|r| r == "a.md").then_some(rows)
        };
        let rows_found = until("outside", "search", 5_000, found).await;
        println!("bench outside search rows={rows_found:?}");

        app.open_terminal_link(crate::terminal::FileLink {
            path: format!("{dir}/sub").into(),
            line: None,
            column: None,
            host: false,
            dir: true,
        });
        let sub = format!("{dir}/sub");
        let nested =
            || tree::find_row(model, &format!("{sub}/c.md")).filter(|_| tree.selected().is_some());
        until("outside", "nested", 5_000, nested).await;
        let roots = tree.outside_roots().lock().map_or(0, |r| r.len());
        println!(
            "bench outside nested selected={:?} roots={roots}",
            tree.selected().map(|r| r.rel.replace(&dir, "~"))
        );

        let root = app.root();
        app.open_outside_folder(&root.join("notes").display().to_string());
        let notes = || tree::find_row(model, "notes/n.md");
        until("outside", "vault", 5_000, notes).await;
        let holding = root
            .parent()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        app.open_outside_folder(&holding);
        glib::timeout_future(Duration::from_millis(800)).await;
        let roots = tree.outside_roots().lock().map_or(0, |r| r.len());
        println!(
            "bench outside vault selected={:?} roots={roots}",
            tree.selected().map(|r| r.rel)
        );

        // Reveal in Sidebar on the tab of a file from the folder.
        app.open_path(&a);
        until("outside", "front", 5_000, || {
            app.active_key().filter(|k| *k == a)
        })
        .await;
        let _ = WidgetExt::activate_action(&app.window, "win.reveal-in-sidebar", None);
        let revealed = || tree.selected().filter(|r| r.rel == a);
        until("outside", "reveal", 5_000, revealed).await;
        println!(
            "bench outside reveal selected={:?}",
            tree.selected().map(|r| r.rel.replace(&dir, "~"))
        );

        // A note's link climbing out of the vault, clicked in its preview.
        let _ = std::fs::write(root.join("notes/link.md"), "[sub](../../out/sub)\n");
        app.open_path("notes/link.md");
        super::preview::beside(&app).await;
        let followed = match super::native::settled(&app).await {
            Some(rendered) => {
                (rendered.preview().as_ref()).is_some_and(|p| p.follow_url("../../out/sub"))
            }
            None => false,
        };
        let sub_row = || tree.selected().filter(|r| r.rel == sub);
        until("outside", "preview", 5_000, sub_row).await;
        println!(
            "bench outside preview followed={followed} selected={:?}",
            tree.selected().map(|r| r.rel.replace(&dir, "~"))
        );

        // The same link in a notebook's markdown cell, followed from its caret once the tree has
        // moved off the folder.
        app.open_outside_folder(&root.join("notes").display().to_string());
        until("outside", "off sub", 5_000, || {
            tree.selected().filter(|r| r.rel == "notes")
        })
        .await;
        let book = "notes/link.ipynb";
        let cells = concat!(
            r#"{"cells": [{"cell_type": "markdown", "id": "a", "metadata": {}, "#,
            r#""source": ["[sub](../../out/sub)"]}], "metadata": {}, "nbformat": 4, "nbformat_minor": 5}"#
        );
        let _ = std::fs::write(root.join(book), cells);
        app.open_path(book);
        let opened = || app.doc_for(book).and_then(|d| d.notebook().cloned());
        if let Some(tab) = until("outside", "notebook", 5_000, opened).await {
            tab.bench_select(0);
            if let Some(view) = tab.bench_view(0) {
                let buffer = view.buffer();
                buffer.place_cursor(&buffer.iter_at_offset(3));
            }
        }
        app.go_to_definition();
        until("outside", "cell", 5_000, sub_row).await;
        println!(
            "bench outside cell selected={:?}",
            tree.selected().map(|r| r.rel.replace(&dir, "~"))
        );

        // The ×, at the end of the folder's row, clicked as a pointer would.
        app.show_pane("files");
        if let Some(scroller) = tree.view().parent().and_downcast::<gtk::ScrolledWindow>() {
            scroller
                .vadjustment()
                .set_value(scroller.vadjustment().upper());
        }
        glib::timeout_future(Duration::from_millis(500)).await;
        let unlist = tree::expanders(tree.view()).into_iter().find_map(|e| {
            let bound = e.list_row().and_then(|r| r.item());
            let row = bound.as_ref().and_then(tree::decode)?;
            let button = e.child()?.last_child().filter(|b| b.is_visible())?;
            (row.rel == dir).then_some(button)
        });
        let (sx, sy) = app.window.surface_transform();
        let at = unlist.and_then(|b| {
            let middle = graphene::Point::new(b.width() as f32 / 2.0, b.height() as f32 / 2.0);
            b.compute_point(&app.window, &middle)
        });
        match at {
            Some(p) => {
                let (x, y) = (f64::from(p.x()) + sx, f64::from(p.y()) + sy);
                xtest(&format!("move {x} {y}; down; up")).await;
            }
            None => println!("bench outside no_button"),
        }
        let gone = || (!rows().iter().any(|r| r.starts_with('~'))).then_some(());
        until("outside", "removed", 3_000, gone).await;
        let heading = (0..model.n_items())
            .filter_map(|i| model.item(i).and_downcast::<gtk::TreeListRow>())
            .filter_map(|row| row.item().as_ref().and_then(tree::decode))
            .any(|row| row.kind == tree::HEADER);
        let roots = tree.outside_roots().lock().map_or(0, |r| r.len());
        println!("bench outside removed heading={heading} roots={roots}");
        bench_quit(&app);
    });
}

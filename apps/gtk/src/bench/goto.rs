//! Go to File: where the keyboard is once the picked note is in front.

use super::*;

/// `ACCENT_BENCH_SWITCHER=goto:<relA>,<relB>` picks notes, each named by a stem of letters,
/// digits and spaces, in Go to File with real XTEST keys (`Ctrl+E`, the stem, Return): `<relA>`
/// from the Files tree with no tab open, as on a fresh start, `<relB>` from `<relA>`'s text, and
/// `<relA>`, open behind it, from the tree again. Prints `bench goto_focus <case> <in_note>
/// <focused widget>` once each is in front and exits 1 where the note has not the keyboard.
/// Then [`sizes`], which exits 1 where the `Ctrl+Tab` card is not Go to File's size.
pub(super) fn bench_goto(app: &Rc<App>, rels: &str) {
    let Some((a, b)) = rels.split_once(',') else {
        return bench_quit(app);
    };
    let (app, a, b) = (app.clone(), a.to_string(), b.to_string());
    glib::spawn_future_local(async move {
        until("goto", "reconciled", 120_000, || app.reconciled.get()).await;
        // For the palette's list, which the reconcile asked for, to land.
        glib::timeout_future(Duration::from_millis(1000)).await;
        // No window manager gives the window the keyboard.
        super::git::xtest("move 400 300; focus").await;
        let mut taken = true;
        for (case, rel) in [("tree", &a), ("editor", &b), ("tree_open", &a)] {
            let origin: Option<gtk::Widget> = match case {
                "editor" => app.tab_for(&a).map(|tab| tab.view.clone().upcast()),
                _ => app.tree.get().map(|tree| tree.view().clone().upcast()),
            };
            let Some(origin) = origin else {
                println!("bench goto_focus {case} no_origin");
                std::process::exit(1);
            };
            origin.grab_focus();
            let stem = Path::new(rel.as_str())
                .file_stem()
                .map_or(String::new(), |s| s.to_string_lossy().to_string());
            super::git::xtest(&format!(
                "key ctrl+e; sleep 0.5; type {stem}; sleep 0.8; key Return"
            ))
            .await;
            until("goto", &format!("{case} {rel}"), 5000, || {
                app.active_key().as_deref() == Some(rel.as_str())
            })
            .await;
            // The palette's closing, and the idles that follow a landing.
            glib::timeout_future(Duration::from_millis(800)).await;
            let focus = app.focused();
            let page = app.doc_for(rel).map(|doc| doc.page().child());
            let in_note = focus
                .as_ref()
                .zip(page.as_ref())
                .is_some_and(|(focus, page)| focus == page || focus.is_ancestor(page));
            let name = focus.as_ref().map(|w| w.type_().name());
            println!("bench goto_focus {case} {in_note} {name:?}");
            taken &= in_note;
        }
        if !taken || !sizes(&app).await {
            std::process::exit(1);
        }
        bench_quit(&app);
    });
}

/// Go to File, Open Recent and the card a held `Ctrl+Tab` shows, each as large as the window draws
/// it, at its own size and at one where a floating dialog is narrowed: `bench goto_size <window>
/// files=<w>x<h> recent=<w>x<h> card=<w>x<h>`. False where the card's is not Go to File's.
async fn sizes(app: &Rc<App>) -> bool {
    let mut same = true;
    for size in [None, Some((600, 440))] {
        if let Some((w, h)) = size {
            app.window.set_default_size(w, h);
            until("goto", "resize", 5000, || {
                drawn_size(app.window.upcast_ref()) == Some((w, h))
            })
            .await;
        }
        let files = dialog_size(app, "win.palette-files").await;
        let recent = dialog_size(app, "win.open-recent").await;
        app.cycle_tab(true);
        until("goto", "card", 5000, || app.switcher.shown()).await;
        // Its layout, which the last round's size stands in for until then.
        glib::timeout_future(Duration::from_millis(500)).await;
        let card = drawn_size(app.switcher.widget());
        app.cancel_cycle();
        let shown = |s: Option<(i32, i32)>| s.map_or("none".into(), |(w, h)| format!("{w}x{h}"));
        println!(
            "bench goto_size {} files={} recent={} card={}",
            shown(drawn_size(app.window.upcast_ref())),
            shown(files),
            shown(recent),
            shown(card),
        );
        same &= files.is_some() && files == card;
    }
    same
}

/// The size the dialog `action` presents draws its content at, the dialog closed again.
async fn dialog_size(app: &Rc<App>, action: &str) -> Option<(i32, i32)> {
    let _ = WidgetExt::activate_action(&app.window, action, None);
    let content = until("goto", action, 5000, || {
        app.window
            .visible_dialog()
            .and_then(|dialog| dialog.child())
            .filter(|content| content.width() > 0)
    })
    .await;
    let size = content.as_ref().and_then(drawn_size);
    if let Some(dialog) = app.window.visible_dialog() {
        dialog.force_close();
    }
    until("goto", "closed", 5000, || {
        app.window.visible_dialog().is_none()
    })
    .await;
    size
}

/// `widget`'s size with its padding and border, as it is allocated: its bounds in its own
/// coordinates, which no transform of an ancestor's, a dialog's opening scale, reaches.
fn drawn_size(widget: &gtk::Widget) -> Option<(i32, i32)> {
    let bounds = widget.compute_bounds(widget)?;
    Some((
        bounds.width().round() as i32,
        bounds.height().round() as i32,
    ))
}

//! The Files tree's sorts (`win.sort-files`) and Sort Folders Among Files, and where the
//! keyboard goes round the Sort Files button.

use super::git::xtest;
use super::*;
use accent_core::order::Sort;

/// `ACCENT_BENCH_SORT=1` opens the folder `beta`, then picks each sort through the Sort Files
/// menu's action and prints the root's rows, `bench sort <sort> <rows> open=<beta still open>`;
/// then `modified-new` with folders among the files, and the sort the session keeps.
/// `shot:<dir>` instead writes `<dir>/sort-light.png` and `-dark.png`, the menu open.
/// `focus` and then `startup` print where the keyboard is ([`focus`]).
pub(super) fn bench_sort(app: &Rc<App>, arg: &str) {
    let (app, arg) = (app.clone(), arg.to_string());
    glib::spawn_future_local(async move {
        let Some(tree) = app.tree.get() else {
            println!("bench sort no_tree");
            return bench_quit(&app);
        };
        if arg == "focus" || arg == "startup" {
            focus(&app, tree, arg == "startup").await;
            return bench_quit(&app);
        }
        let model = tree.model();
        if until("sort", "beta", 10_000, || tree::find_row(model, "beta"))
            .await
            .map(|row| row.set_expanded(true))
            .is_none()
        {
            return bench_quit(&app);
        }
        until("sort", "beta/inner.md", 10_000, || {
            tree::find_row(model, "beta/inner.md").is_some()
        })
        .await;
        let pick = |sort: Sort| {
            let target = sort.name().to_variant();
            let _ = WidgetExt::activate_action(&app.window, "win.sort-files", Some(&target));
        };
        if let Some(dir) = arg.strip_prefix("shot:") {
            pick(Sort::ModifiedNew);
            glib::timeout_future(Duration::from_millis(600)).await;
            for dark in [false, true] {
                app.config.borrow_mut().theme = match dark {
                    true => accent_core::config::Theme::Dark,
                    false => accent_core::config::Theme::Light,
                };
                app.config_changed();
                app.toasts.dismiss_all();
                tree.show_sort_menu();
                glib::timeout_future(Duration::from_millis(800)).await;
                shot(
                    &app,
                    &format!("{dir}/sort-{}.png", ["light", "dark"][dark as usize]),
                )
                .await;
            }
            return bench_quit(&app);
        }
        let open = || tree::find_row(model, "beta").is_some_and(|row| row.is_expanded());
        for sort in Sort::ALL {
            pick(sort);
            // Listed again on a worker.
            glib::timeout_future(Duration::from_millis(600)).await;
            println!(
                "bench sort {} {:?} open={}",
                sort.name(),
                rows(tree),
                open()
            );
        }
        pick(Sort::ModifiedNew);
        app.config.borrow_mut().folders_among_files = true;
        app.config_changed();
        glib::timeout_future(Duration::from_millis(600)).await;
        println!("bench sort among {:?} open={}", rows(tree), open());
        println!(
            "bench sort session {}",
            app.current_session().file_order.name()
        );
        bench_quit(&app);
    });
}

/// `bench sort focus <step> <where>` after each way Sort Files used to keep the keyboard: the
/// window coming up with no session, the Search box then `Ctrl+Shift+E`, the Sort menu opened by a
/// click with the keyboard in `note.md` and closed by `Escape` and by its second item, opened by
/// `win.sort-files-menu` and closed by `Escape`, and the Git pane hidden while it is in front and
/// has the keyboard. With `startup`, the window coming up on the session that left, once its note
/// is back. XTEST, `xtest.py`'s `focus` giving the window the keyboard.
async fn focus(app: &Rc<App>, tree: &tree::Tree, startup: bool) {
    let print = |step: &str, more: String| {
        println!("bench sort focus {step} {}{more}", keyboard(app, tree));
    };
    if startup {
        let landed = || {
            app.doc_for("note.md")
                .is_some_and(|doc| !matches!(doc, Doc::Loading(_)))
        };
        until("sort", "restored", 10_000, landed).await;
        until("sort", "keyboard", 5_000, || app.focused().is_some()).await;
        return print("restored", String::new());
    }
    xtest("move 700 400; focus").await;
    until("sort", "active", 10_000, || app.window.is_active()).await;
    print("startup", String::new());
    let _ = WidgetExt::activate_action(&app.window, "win.pane-search", None);
    glib::timeout_future(Duration::from_millis(300)).await;
    print("search", String::new());
    xtest("key ctrl+shift+e").await;
    let files = app.sidebar.get().is_some_and(|s| s.is_showing("files"));
    print("pane-files", format!(" files={files}"));

    app.open_path("note.md");
    let landed = || app.active().is_some_and(|tab| tab.rel() == "note.md");
    until("sort", "note", 10_000, landed).await;
    app.focus_document(&app.pane());
    glib::timeout_future(Duration::from_millis(300)).await;
    let sort = tree.sort_button();
    let centre = graphene::Point::new(sort.width() as f32 / 2.0, sort.height() as f32 / 2.0);
    let at = sort.compute_point(&app.window, &centre).unwrap_or(centre);
    let (sx, sy) = app.window.surface_transform();
    let click = format!(
        "move {:.0} {:.0}; sleep 0.2; down; up",
        at.x() as f64 + sx,
        at.y() as f64 + sy
    );
    xtest(&click).await;
    print("opened", String::new());
    xtest("key Escape").await;
    print("escape", String::new());
    xtest(&click).await;
    xtest("key Down; key Return").await;
    print("item", format!(" sort={}", tree.order().sort.name()));
    let _ = WidgetExt::activate_action(&app.window, "win.sort-files-menu", None);
    glib::timeout_future(Duration::from_millis(600)).await;
    print("action", String::new());
    xtest("key Escape").await;
    print("action-escape", String::new());

    let (Some(sidebar), Some(git)) = (app.sidebar.get(), app.git.get()) else {
        return println!("bench sort focus no_git");
    };
    until("sort", "git", 10_000, || sidebar.has_pane("git")).await;
    app.show_pane("git");
    glib::timeout_future(Duration::from_millis(300)).await;
    git.widget().child_focus(gtk::DirectionType::TabForward);
    print("git", String::new());
    sidebar.set_git_visible(false);
    glib::timeout_future(Duration::from_millis(600)).await;
    let files = sidebar.is_showing("files");
    print("git-hidden", format!(" files={files}"));
}

/// Where the keyboard is: `none`, `menu` (in a popover), `sort`, `tree`, `document`, a widget of
/// the sidebar by its type, or another by its type.
fn keyboard(app: &App, tree: &tree::Tree) -> String {
    let Some(focus) = app.focused() else {
        return "none".to_string();
    };
    let within = |w: &gtk::Widget| focus == *w || focus.is_ancestor(w);
    let name = focus.type_().name();
    match () {
        _ if focus.ancestor(gtk::Popover::static_type()).is_some() => "menu".to_string(),
        _ if within(tree.sort_button().upcast_ref()) => "sort".to_string(),
        _ if within(tree.view().upcast_ref()) => "tree".to_string(),
        _ if within(app.content.upcast_ref()) => "document".to_string(),
        _ if within(app.sidebar_column.upcast_ref()) => format!("sidebar:{name}"),
        _ => name.to_string(),
    }
}

/// The root's rows, top to bottom.
fn rows(tree: &tree::Tree) -> Vec<String> {
    let model = tree.model();
    (0..model.n_items())
        .filter_map(|i| model.item(i).and_downcast::<gtk::TreeListRow>())
        .filter(|row| row.depth() == 0)
        .filter_map(|row| row.item().as_ref().and_then(tree::decode))
        .map(|row| row.rel)
        .collect()
}

/// The window as the X server shows it, popovers included, into `path`.
async fn shot(app: &Rc<App>, path: &str) {
    let display = std::env::var("DISPLAY").unwrap_or_default();
    let size = format!("{}x{}+0+0", app.window.width(), app.window.height());
    let argv = [
        "magick", "import", "-display", &display, "-window", "root", "-crop", &size, "+repage",
        path,
    ];
    let run = gio::Subprocess::newv(&argv.map(std::ffi::OsStr::new), gio::SubprocessFlags::NONE);
    match run {
        Ok(run) => match run.wait_check_future().await {
            Ok(()) => println!("bench sort shot {path}"),
            Err(e) => println!("bench sort shot_failed {e}"),
        },
        Err(e) => println!("bench sort shot_failed {e}"),
    }
}

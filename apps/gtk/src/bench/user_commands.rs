//! `ACCENT_BENCH_COMMANDS`: the user's own commands (`[[commands]]`), run from Run Command and by
//! their shortcuts through XTEST, and their tabs put back after a restart only while they run.
//! The lines are harmless (`true`, `false`, `pwd`, `sleep`), under a scratch `HOME`.

use super::*;
use accent_core::config::CustomCommand;
use vte4::TerminalExt as _;

/// `=run`: Pass (`true`) picked in Run Command and by its chord from a shell closes its tab; Fail
/// (`pwd; false`) by its chord keeps its tab at the vault root, saying how it ended. `=open`
/// then `=back`, on one scratch state: Nap (`sleep 60`) and Quick (`sleep 3`) run, the app quits,
/// and once Quick has ended the restart puts back Nap alone. `=prefs`: Run Command shows a
/// command's chord, marking one New Terminal holds, and a rebind there is written to the command;
/// Preferences → Commands lists them without a shortcut, adds, renames and removes one, runs one
/// sandboxed in a vault that does not limit agents, which a toast refuses, switches Run Sandboxed
/// on, shows, adds and takes out the vault's Agent Folders, the page staying where it was with the
/// keyboard on the row clicked or the one in its place, and turns Limit Agents to Folders off;
/// `ACCENT_BENCH_COMMANDS_SHOT=<png>` pictures the group, and `<png>` with `.agent.png` for its
/// extension the Agent Folders opened.
pub(super) fn bench_commands(app: &Rc<App>, step: &str) {
    let (app, step) = (app.clone(), step.to_string());
    glib::spawn_future_local(async move {
        match step.as_str() {
            "open" => open(&app).await,
            "back" => back(&app).await,
            "prefs" => prefs(&app).await,
            _ => run(&app).await,
        }
    });
}

fn command(name: &str, run: &str, shortcut: Option<&str>) -> CustomCommand {
    CustomCommand {
        name: name.into(),
        run: run.into(),
        shortcut: shortcut.map(str::to_string),
        sandbox: false,
    }
}

/// Put `commands` in the config, as Preferences or a hand edit would.
fn set(app: &Rc<App>, commands: Vec<CustomCommand>) {
    app.config.borrow_mut().commands = commands;
    app.config_changed();
}

fn text(term: &crate::terminal::Term) -> String {
    term.view
        .text_format(vte4::Format::Text)
        .map(|t| t.to_string())
        .unwrap_or_default()
}

async fn run(app: &Rc<App>) {
    set(
        app,
        vec![
            command("Pass", "true", Some("<Control><Shift>k")),
            command("Fail", "pwd; false", Some("<Control><Shift>y")),
        ],
    );
    // Every tab the pane takes, by title once the opener has named it.
    let opened: Rc<RefCell<Vec<adw::TabPage>>> = Rc::default();
    app.pane().tabs.connect_page_attached({
        let opened = opened.clone();
        move |_, page, _| opened.borrow_mut().push(page.clone())
    });
    let titles = |opened: &Rc<RefCell<Vec<adw::TabPage>>>| -> Vec<String> {
        let titles = opened
            .borrow()
            .iter()
            .map(|p| p.title().to_string())
            .collect();
        opened.borrow_mut().clear();
        titles
    };
    let left = || app.terminals().len();

    super::git::xtest("move 700 450; focus; key ctrl+p").await;
    super::git::xtest("type Pass; sleep 0.3; key Return").await;
    let closed = until("commands", "palette", 5000, || left() == 0)
        .await
        .is_some();
    println!(
        "bench commands palette opened={:?} closed={closed} used={:?}",
        titles(&opened),
        app.recent_commands.borrow().first()
    );

    super::git::xtest("key ctrl+shift+y").await;
    let exited = || {
        app.terminals()
            .first()
            .is_some_and(|t| text(t).contains("[Exited"))
    };
    let fail = until("commands", "shortcut", 5000, exited).await.is_some();
    let root = app.vault().map(|v| v.root().display().to_string());
    let (said, at_root) = match app.terminals().first() {
        Some(term) => {
            let text = text(term);
            let said = text
                .lines()
                .rfind(|l| l.starts_with('['))
                .map(str::to_string);
            (said, root.is_some_and(|root| text.contains(&root)))
        }
        None => (None, false),
    };
    // Run by its chord, it is no recent command: those are the palette's picks.
    println!(
        "bench commands shortcut opened={:?} ended={fail} said={said:?} at_root={at_root} used={:?}",
        titles(&opened),
        app.recent_commands.borrow().first()
    );

    // From the shell that has the keyboard: a Ctrl+Shift chord is the window's there.
    super::git::xtest("key ctrl+shift+k").await;
    let closed = until("commands", "from_shell", 5000, || left() == 1)
        .await
        .is_some();
    println!(
        "bench commands from_shell opened={:?} closed={closed} left={}",
        titles(&opened),
        left()
    );
    folder_terminal(app).await;
    let _ = WidgetExt::activate_action(&app.window, "win.close-tab", None);
    glib::timeout_future(Duration::from_millis(500)).await;
    println!("bench commands held={}", super::shells::bench_held());
    // Quit as Ctrl+Q does, through the window's close, which writes the session `open` starts
    // from: `bench_quit` ends the process with the closes' debounced save still pending, and the
    // session as last written puts back a closed shell's tab with a new shell in it.
    if let Some(gtk_app) = app.window.application() {
        gtk_app.activate_action("quit", None);
    }
}

/// Open in Terminal, first on a folder row's menu and run through the menu's own action: a shell
/// of its own that starts in that folder and takes the keyboard. Its tab is closed again.
async fn folder_terminal(app: &Rc<App>) {
    let (Some(ops), Some(tree)) = (app.ops().cloned(), app.tree.get()) else {
        return println!("bench commands folder no tree");
    };
    let dir = "Some folder";
    std::fs::create_dir_all(app.root().join(dir)).unwrap();
    let at = gdk::Rectangle::new(0, 0, 1, 1);
    let menu = fileops::context_menu(&ops, tree.widget(), Some((dir, true)), &[], at);
    let first = menu
        .menu_model()
        .and_then(|m| fileops::labels(&m).into_iter().next());
    menu.popdown();
    let before: Vec<String> = app.terminals().iter().map(|t| t.key()).collect();
    let _ = WidgetExt::activate_action(tree.widget(), "fileops.terminal", Some(&dir.to_variant()));
    let new = || (app.terminals().into_iter()).find(|t| !before.contains(&t.key()));
    let opened = until("commands", "folder", 5000, || new().is_some())
        .await
        .is_some();
    let term = new();
    let mut pwd = false;
    if let Some(term) = &term {
        until("commands", "folder prompt", 5000, || {
            !text(term).trim().is_empty()
        })
        .await;
        term.view.feed_child(b"pwd\n");
        let path = app.root().join(dir).display().to_string();
        let said = || text(term).lines().any(|l| l.trim_end() == path);
        pwd = until("commands", "folder pwd", 5000, said).await.is_some();
    }
    let focused = term.as_ref().is_some_and(|t| t.view.has_focus());
    println!("bench commands folder first={first:?} opened={opened} pwd={pwd} focused={focused}");
    let _ = WidgetExt::activate_action(&app.window, "win.close-tab", None);
    until("commands", "folder closed", 5000, || new().is_none()).await;
}

async fn open(app: &Rc<App>) {
    set(
        app,
        vec![
            command("Nap", "sleep 60", None),
            command("Quick", "sleep 3", None),
        ],
    );
    for action in ["win.command-0", "win.command-1"] {
        let _ = WidgetExt::activate_action(&app.window, action, None);
    }
    glib::timeout_future(Duration::from_millis(1500)).await;
    println!(
        "bench commands open terminals={} held={}",
        app.terminals().len(),
        super::shells::bench_held()
    );
    if let Some(gtk_app) = app.window.application() {
        gtk_app.activate_action("quit", None);
    }
}

async fn back(app: &Rc<App>) {
    // The restored tabs settle: Quick finds nothing to take up and goes.
    until("commands", "back", 5000, || app.terminals().len() == 1).await;
    glib::timeout_future(Duration::from_millis(500)).await;
    let titles: Vec<String> = app
        .terminals()
        .iter()
        .map(|t| t.page.title().to_string())
        .collect();
    println!(
        "bench commands back titles={titles:?} held={}",
        super::shells::bench_held()
    );
    let _ = WidgetExt::activate_action(&app.window, "win.close-tab", None);
    glib::timeout_future(Duration::from_millis(1500)).await;
    println!(
        "bench commands back closed held={}",
        super::shells::bench_held()
    );
    bench_quit(app);
}

/// Every widget under `root` of type `T`, in order.
fn all<T: IsA<gtk::Widget>>(root: &gtk::Widget) -> Vec<T> {
    let mut found: Vec<T> = root.clone().downcast::<T>().into_iter().collect();
    let mut child = root.first_child();
    while let Some(widget) = child {
        found.extend(all::<T>(&widget));
        child = widget.next_sibling();
    }
    found
}

/// The page's vertical adjustment: the dialog's tallest scrolled window.
fn page(dialog: &gtk::Widget) -> Option<gtk::Adjustment> {
    all::<gtk::ScrolledWindow>(dialog)
        .iter()
        .map(|s| s.vadjustment())
        .max_by(|a, b| a.upper().total_cmp(&b.upper()))
}

/// Whether the page is where it was at `before`, or as near as a shorter page lets it be.
fn kept(page: &Option<gtk::Adjustment>, before: f64) -> bool {
    page.as_ref()
        .is_some_and(|a| (a.value() - before.min(a.upper() - a.page_size())).abs() < 1.0)
}

/// The title of the Preferences row holding the keyboard.
fn focused(app: &Rc<App>) -> Option<String> {
    let focus = gtk::prelude::GtkWindowExt::focus(&app.window)?;
    let row = match focus.is::<adw::PreferencesRow>() {
        true => focus,
        false => focus.ancestor(adw::PreferencesRow::static_type())?,
    };
    Some(
        row.downcast::<adw::PreferencesRow>()
            .ok()?
            .title()
            .to_string(),
    )
}

async fn prefs(app: &Rc<App>) {
    set(
        app,
        vec![
            command("Claude", "claude", Some("<Primary>j")),
            command("Build", "make -j8", None),
        ],
    );
    // Run Command's row shows the chord on the button that rebinds it, whose answer the palette
    // hands `App::rebind`.
    let _ = WidgetExt::activate_action(&app.window, "win.palette-commands", None);
    glib::timeout_future(Duration::from_millis(800)).await;
    let mut keys = None;
    if let Some(palette) = app.window.visible_dialog() {
        if let Some(entry) = find_search_entry(palette.upcast_ref()) {
            entry.set_text("Claude");
        }
        glib::timeout_future(Duration::from_millis(500)).await;
        keys = all::<gtk::Label>(palette.upcast_ref())
            .into_iter()
            .find(|l| l.text() == "Claude")
            .and_then(|l| l.parent()?.last_child())
            .and_then(|slot| {
                all::<gtk::Button>(&slot)
                    .into_iter()
                    .find(|b| b.is_visible())
            })
            .and_then(|b| {
                let label = b.child().and_downcast::<adw::ShortcutLabel>()?;
                Some((label.accelerator().to_string(), b.has_css_class("error")))
            });
        palette.close();
    }
    glib::timeout_future(Duration::from_millis(500)).await;
    let rebound = app.rebind(
        &crate::commands::action(1),
        Some(vec!["<Control><Shift>l".into()]),
    );
    println!(
        "bench commands prefs palette keys={keys:?} rebound={rebound:?} stored={:?}",
        app.config.borrow().commands[1].shortcut
    );
    let _ = WidgetExt::activate_action(&app.window, "win.preferences", None);
    glib::timeout_future(Duration::from_millis(800)).await;
    let Some(dialog) = app.window.visible_dialog() else {
        println!("bench commands prefs dialog=none");
        return bench_quit(app);
    };
    let dialog: gtk::Widget = dialog.upcast();
    let rows = || {
        let mut rows = all::<adw::ExpanderRow>(&dialog);
        rows.retain(|r| r.title() != "Agent Folders");
        rows
    };
    let shown: Vec<(String, String)> = rows()
        .iter()
        .map(|r| (r.title().to_string(), r.subtitle().to_string()))
        .collect();
    let shortcut = all::<adw::ActionRow>(&dialog)
        .iter()
        .any(|r| r.title() == "Shortcut");
    println!("bench commands prefs rows={shown:?} shortcut_row={shortcut}");
    if let Some(row) = rows().first() {
        row.set_expanded(true);
    }
    glib::timeout_future(Duration::from_millis(300)).await;
    // The group is near the end of the page.
    for scroller in all::<gtk::ScrolledWindow>(&dialog) {
        let at = scroller.vadjustment();
        at.set_value(at.upper() - at.page_size());
    }
    glib::timeout_future(Duration::from_millis(300)).await;
    if let Ok(png) = std::env::var("ACCENT_BENCH_COMMANDS_SHOT") {
        let shot = super::minimap::window_png(&app.window, Path::new(&png));
        println!("bench commands prefs shot={shot}");
    }

    let button = |root: &gtk::Widget, title: &str| {
        all::<adw::ButtonRow>(root)
            .into_iter()
            .find(|b| b.title() == title)
    };
    // Clicked, a row takes the keyboard, which GTK gives the dialog's first row once that row is
    // drawn again, scrolling the page to its top.
    let at = page(&dialog);
    let mut before = 0.0;
    if let Some(add) = button(&dialog, "Add Command") {
        add.grab_focus();
        glib::timeout_future(Duration::from_millis(300)).await;
        before = at.as_ref().map_or(0.0, |a| a.value());
        add.emit_by_name::<()>("activated", &[]);
    }
    glib::timeout_future(Duration::from_millis(800)).await;
    let names = || -> Vec<String> {
        let commands = app.config.borrow().commands.clone();
        commands.into_iter().map(|c| c.name).collect()
    };
    let opened: Vec<bool> = rows().iter().map(|r| r.is_expanded()).collect();
    println!(
        "bench commands prefs added={:?} opened={opened:?} kept={} focus={:?}",
        names(),
        kept(&at, before),
        focused(app)
    );
    if let Some(row) = rows().get(2) {
        let entry = all::<adw::EntryRow>(row.upcast_ref())
            .into_iter()
            .find(|e| e.title() == "Name");
        if let Some(entry) = entry {
            entry.set_text("Lint");
        }
        println!(
            "bench commands prefs renamed={:?} title={}",
            names(),
            row.title()
        );
        if let Some(remove) = button(row.upcast_ref(), "Remove Command") {
            remove.grab_focus();
            glib::timeout_future(Duration::from_millis(300)).await;
            before = at.as_ref().map_or(0.0, |a| a.value());
            remove.emit_by_name::<()>("activated", &[]);
        }
    }
    glib::timeout_future(Duration::from_millis(800)).await;
    println!(
        "bench commands prefs removed={:?} rows={} kept={} focus={:?}",
        names(),
        rows().len(),
        kept(&at, before),
        focused(app)
    );

    // Sandboxed where the vault lists no agent folders: refused in a toast, no tab opened.
    let sandboxed = rows().first().and_then(|row| {
        all::<adw::SwitchRow>(row.upcast_ref())
            .into_iter()
            .find(|s| s.title() == "Run Sandboxed")
    });
    if let Some(switch) = sandboxed {
        switch.set_active(true);
    }
    let sandbox: Vec<bool> = app
        .config
        .borrow()
        .commands
        .iter()
        .map(|c| c.sandbox)
        .collect();
    let _ = WidgetExt::activate_action(&app.window, &crate::commands::action(0), None);
    let said = super::export::toast(app, "Cannot run Claude").await;
    println!(
        "bench commands prefs sandbox={sandbox:?} toast={said:?} tabs={}",
        app.terminals().len()
    );

    // The vault's Agent Folders follow the config, and taking out the last unscopes the vault.
    let root = app.root();
    let mut vault = app.config.borrow().vault(&root);
    vault.agent_dirs = Some(vec!["Daily".into(), "Projects".into()]);
    app.config.borrow_mut().set_vault(&root, vault);
    let _ = WidgetExt::activate_action(&dialog, "preferences.reload", None);
    let agent = || {
        all::<adw::ExpanderRow>(&dialog)
            .into_iter()
            .find(|r| r.title() == "Agent Folders")
    };
    let folders = || -> Vec<String> {
        let Some(row) = agent() else {
            return Vec::new();
        };
        all::<adw::ActionRow>(row.upcast_ref())
            .iter()
            .filter(|r| !r.is::<adw::SwitchRow>() && r.title() != "Agent Folders")
            .map(|r| r.title().to_string())
            .collect()
    };
    println!("bench commands prefs agent={:?}", folders());
    if let (Ok(png), Some(row)) = (std::env::var("ACCENT_BENCH_COMMANDS_SHOT"), agent()) {
        row.set_expanded(true);
        glib::timeout_future(Duration::from_millis(300)).await;
        for scroller in all::<gtk::ScrolledWindow>(&dialog) {
            let at = scroller.vadjustment();
            at.set_value(at.upper() - at.page_size());
        }
        glib::timeout_future(Duration::from_millis(300)).await;
        let png = Path::new(&png).with_extension("agent.png");
        println!(
            "bench commands prefs agent shot={}",
            super::minimap::window_png(&app.window, &png)
        );
    }
    // Folders picked with Add Folders…, which the chooser's answer draws again as this reload
    // does, then one taken out by its button, each holding the keyboard as a click leaves it: more
    // than the page shows, so the rows above them are out of sight.
    if let Some(row) = agent() {
        row.set_expanded(true);
    }
    glib::timeout_future(Duration::from_millis(300)).await;
    if let Some(at) = &at {
        at.set_value(at.upper() - at.page_size());
    }
    let add = agent().and_then(|row| button(row.upcast_ref(), "Add Folders…"));
    if let Some(add) = add {
        add.grab_focus();
    }
    glib::timeout_future(Duration::from_millis(300)).await;
    let before = at.as_ref().map_or(0.0, |a| a.value());
    let mut vault = app.config.borrow().vault(&root);
    let picked = ["Daily", "Projects"].map(String::from).into_iter();
    vault.agent_dirs = Some(
        picked
            .chain((1..=28).map(|i| format!("Area {i:02}")))
            .collect(),
    );
    app.config.borrow_mut().set_vault(&root, vault);
    let _ = WidgetExt::activate_action(&dialog, "preferences.reload", None);
    glib::timeout_future(Duration::from_millis(800)).await;
    println!(
        "bench commands prefs agent picked={} kept={} focus={:?}",
        folders().len(),
        kept(&at, before),
        focused(app)
    );
    // The last folder's button, at the foot of the list, then the others.
    let removes = || -> Vec<gtk::Button> {
        let Some(row) = agent() else {
            return Vec::new();
        };
        all::<gtk::Button>(row.upcast_ref())
            .into_iter()
            .filter(|b| b.tooltip_text().as_deref() == Some("Remove"))
            .collect()
    };
    if let Some(remove) = removes().pop() {
        remove.grab_focus();
        glib::timeout_future(Duration::from_millis(300)).await;
        let before = at.as_ref().map_or(0.0, |a| a.value());
        remove.emit_clicked();
        glib::timeout_future(Duration::from_millis(800)).await;
        println!(
            "bench commands prefs agent removed={} kept={} focus={:?}",
            folders().len(),
            kept(&at, before),
            focused(app)
        );
    }
    for _ in 0..40 {
        let Some(remove) = removes().pop() else {
            break;
        };
        remove.emit_clicked();
        glib::timeout_future(Duration::from_millis(100)).await;
    }
    // The last folder out leaves the limit on with nothing shown; only the switch lifts it.
    let stored = || app.config.borrow().vault(&root).agent_dirs;
    let subtitle = || {
        agent()
            .map(|r| r.subtitle().to_string())
            .unwrap_or_default()
    };
    println!(
        "bench commands prefs agent={:?} stored={:?} says={:?}",
        folders(),
        stored(),
        subtitle()
    );
    let limit = agent().and_then(|row| all::<adw::SwitchRow>(row.upcast_ref()).into_iter().next());
    if let Some(limit) = limit {
        limit.set_active(false);
    }
    glib::timeout_future(Duration::from_millis(100)).await;
    println!(
        "bench commands prefs limit off stored={:?} says={:?}",
        stored(),
        subtitle()
    );
    bench_quit(app);
}

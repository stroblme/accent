//! Build windows and shared fonts, icons and CSS.

use super::*;
use crate::shell::{Loose, WindowKey};
use accent_core::order::{Order, Sort};

pub fn build_window(
    gtk_app: &adw::Application,
    shell: &Rc<Shell>,
    key: &WindowKey,
    note: Option<String>,
) -> Option<Rc<App>> {
    let root = key.vault().map(Path::to_path_buf);
    install_document_font();
    install_icons();
    install_chrome_css();
    theme::apply(shell.config.borrow().theme);
    theme::set_recolour(shell.config.borrow().recolour);
    crate::typing::set_list_tabs(shell.config.borrow().indent_lists_with_tabs);

    // No root is a window opened on a file or on shells: no index to build and no watcher to run.
    // A root that is an `ssh://` address is a vault on another machine — it opens the same way and
    // returns just as fast, because the connection is made on a thread and reports itself through
    // the events like the indexing does.
    let (vault, events) = match &root {
        Some(root) => {
            let config = || shell.config.borrow();
            let opened = match ssh::is_remote_path(root) {
                true => Vault::open_remote(&root.to_string_lossy(), config().vault(root)),
                false => Vault::open(root, config().local_vault(root)),
            };
            match opened {
                Ok((vault, events)) => {
                    vault.set_ghost(shell.config.borrow().ghost_text);
                    vault.set_words(shell.config.borrow().word_suggestions);
                    (Some(Arc::new(vault)), Some(events))
                }
                Err(e) => {
                    eprintln!("cannot open {}: {e:#}", root.display());
                    return None;
                }
            }
        }
        None => (None, None),
    };
    // Touched now, so the window title and any picker opened in this window read the list the
    // way it will be written; the write itself waits for the post-present idle below, an fsync
    // being no part of building a widget tree.
    if let Some(saved) = key.saved_as() {
        shell.config.borrow_mut().touch_recent(saved);
    }

    // A window with no vault is named for what it holds rather than for a folder it has not got:
    // a terminal session by its name, the shells' window says so, a window of documents carries
    // the application's name.
    let vault_name = match key {
        WindowKey::Vault(root) => root
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| root.display().to_string()),
        WindowKey::Terminal(key) => terminal::session_name(key).unwrap_or_default().to_string(),
        WindowKey::Loose(Loose::Terminal) => "Terminal".to_string(),
        WindowKey::Loose(Loose::Documents | Loose::Apart) => "Accent".to_string(),
    };
    // A remote window says which machine it is on, beside the vault's name. Nothing else in the
    // chrome differs: it is the same vault, and the point is that it behaves like one.
    let host = vault
        .as_deref()
        .and_then(Vault::remote)
        .map(|r| r.url().host.clone())
        .unwrap_or_default();
    // What the task manager and the window switcher show, which is the one place a window has to
    // be told apart from the others: the vault, and the machine it is on when that is not this
    // one. The header's title says the same, the one source of both. Fixed for the life of the
    // window — the subtitle is where the open file is named — except a window of documents, which
    // has no vault and takes the file in front's name (`App::sync_window_title`).
    let window_title = match host.is_empty() {
        true => vault_name,
        false => format!("{vault_name} ({host})"),
    };
    let title = adw::WindowTitle::new(&window_title, "");
    let recent = Rc::new(RefCell::new(Vec::new()));
    let first = Pane::new(&tab_menu(), recent.clone());
    // Hidden until something goes wrong with a connection, which for a local vault is never.
    let connection = adw::Banner::builder().button_label("Reconnect").build();
    // Hidden until the vault's worker is gone (`Event::WorkerGone`): only a new one, which
    // Reload Window starts, watches and indexes the vault again.
    let unwatched = adw::Banner::builder()
        .title("This vault is no longer watched or indexed")
        .button_label("Reload Window")
        .action_name("win.reload-window")
        .build();
    // Hidden until the first `Progress`, so a warm start that never reports one never shows it.
    // Going visible costs the content 4 px once, at the moment indexing ends; a `GtkRevealer`
    // would slide it away instead if that ever reads as a jump.
    let statusbar = statusbar::Bar::new();

    // An empty vault window should say so rather than showing a blank rectangle; what it says is
    // `App::sync_placeholder`'s.
    let placeholder = adw::StatusPage::new();
    // The panes hang off a bin, so a split can swap the whole arrangement for a `GtkPaned` the
    // same way it swaps one branch of it (`panes::split`).
    let panes_root = adw::Bin::builder().child(first.widget()).build();
    let content = gtk::Stack::new();
    content.add_named(&panes_root, Some("tabs"));
    content.add_named(&placeholder, Some("empty"));
    content.set_visible_child_name("empty");

    let toasts = crate::toasts::Toasts::new(&content);

    // Split headers, as GNOME Files and VS Code have them: the sidebar is a full-height column
    // with a header of its own, and the tab bar belongs to the editor column. The two header
    // bars share the window controls so they still read as one titlebar.
    let sidebar_header = adw::HeaderBar::new();
    sidebar_header.set_show_start_title_buttons(true);
    sidebar_header.set_show_end_title_buttons(false);
    // `build_sidebar` makes the pane switcher this header's title widget. Until then a label keeps
    // the header from falling back to the window title, which here is the application name next to
    // the vault name on the right.
    sidebar_header.set_title_widget(Some(&gtk::Label::new(None)));
    // libadwaita gives a header that shares its toolbar area with another bar 3 px of padding and
    // the bar area another 3, but a lone header keeps the default 6 above and 7 below. This one is
    // alone in its column while the main header sits above the tab bar, so without the correction
    // in `install_chrome_css` the two headers hold their contents in bands of different heights.
    sidebar_header.add_css_class("accent-lone-header");

    let sidebar_column = adw::ToolbarView::builder().width_request(200).build();
    sidebar_column.add_top_bar(&sidebar_header);

    let header = adw::HeaderBar::new();
    header.set_title_widget(Some(&title));
    // The toggle belongs to the header that never goes away, as in Files and Text Editor: in the
    // sidebar's own header, hiding the sidebar takes the way back with it. An icon toggle in a
    // header bar is already flat, so it reads as one family with the view-mode group at the other
    // end of the bar without a style class of its own.
    let toggle = gtk::ToggleButton::builder()
        .icon_name("sidebar-show-symbolic")
        .tooltip_text("Toggle Sidebar")
        .valign(gtk::Align::Center)
        .build();
    header.pack_start(&toggle);
    toggle
        .bind_property("active", &sidebar_column, "visible")
        .bidirectional()
        .sync_create()
        .build();
    toggle.set_active(true);
    // The start window controls sit in the sidebar header, so the main header takes them over
    // while the sidebar is hidden. Nothing moves on the default GNOME layout, where that side is
    // empty; a user who keeps buttons on the left does not lose them.
    sidebar_column
        .bind_property("visible", &header, "show-start-title-buttons")
        .invert_boolean()
        .sync_create()
        .build();
    // Toggle Preview has its action, its chord and its palette entry, and no header button: that
    // place is the drawing tools'.
    let drawing = gtk::ToggleButton::builder()
        .icon_name("document-edit-symbolic")
        .tooltip_text(label_of("win.pdf-draw"))
        .action_name("win.pdf-draw")
        .valign(gtk::Align::Center)
        .visible(false)
        .build();
    drawing.add_css_class("flat");
    // Undo and Redo for the drawing, beside the toggle that puts the tools out and shown as a
    // pair while one is in hand with something to walk (`App::sync_history`). A click fires the
    // action rather than the button being one of its actionables, which would tie the button's
    // sensitivity to the action — and the actions stay enabled, so a key pressed while the
    // render thread is busy still queues its step. Of a PDF's, a diagram's and a notebook's, the
    // one enabled is the tab in front's (`App::sync_applicable`). A click leaves the keyboard on
    // the page, where `Ctrl+Z` is.
    let history = |icon: &str, actions: [&'static str; 3]| {
        let button = gtk::Button::builder()
            .icon_name(icon)
            .tooltip_text(label_of(actions[0]))
            .valign(gtk::Align::Center)
            .focus_on_click(false)
            .visible(false)
            .build();
        button.connect_clicked(move |button| {
            let Some(window) = button.root().and_downcast::<gtk::ApplicationWindow>() else {
                return;
            };
            let mut walks = actions.iter().filter_map(|a| window.lookup_action(&a[4..]));
            if let Some(action) = walks.find(|action| action.is_enabled()) {
                action.activate(None);
            }
        });
        button
    };
    let (undo, redo) = (
        history(
            "edit-undo-symbolic",
            ["win.pdf-undo", "win.diagram-undo", "win.notebook-undo"],
        ),
        history(
            "edit-redo-symbolic",
            ["win.pdf-redo", "win.diagram-redo", "win.notebook-redo"],
        ),
    );
    let menu = menu_button(key);
    header.pack_end(&menu);
    header.pack_end(&drawing);
    header.pack_end(&redo);
    header.pack_end(&undo);

    // The two headers must end at the same height or the switcher row and the tab bar under them
    // cannot line up. They do at the default font (both 40 px), but the sidebar header is empty
    // and stays at Adwaita's minimum while this one grows with the window title: measured at
    // 20 pt, the switcher row starts 14 px above the tab bar without this. The widgets keep the
    // group alive.
    let headers = gtk::SizeGroup::new(gtk::SizeGroupMode::Vertical);
    headers.add_widget(&sidebar_header);
    headers.add_widget(&header);

    // The panes' tab bars carry the fade class too, so the chrome still hides as one
    // (DESIGN.md); `Pane::new` adds it to each of them.
    sidebar_header.add_css_class("chrome-fade");
    header.add_css_class("chrome-fade");

    // A remote vault's connection, a print and an export each fill the one bar right above the
    // status bar, whatever pane started them (DESIGN.md, Loading), laid over the bottom of the
    // document column so it reserves no height. The text stays in the status bar.
    let connect = connect::Bar::new();
    toasts.widget().add_overlay(connect.widget());

    // Only the header is a top bar now: the tab bars belong to the panes, so they sit inside
    // `content` and presentation mode takes them away with it rather than unrevealing them.
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.add_top_bar(&connection);
    toolbar.add_top_bar(&unwatched);
    // A bottom bar rather than a row inside the content: presentation mode takes it away with the
    // header for one line, and the find bar and the terminal panel stack above it.
    toolbar.add_bottom_bar(statusbar.widget());
    toolbar.set_content(Some(toasts.widget()));

    // One flat background across sidebar, chrome and document (DESIGN.md, Colour): without it
    // the two columns sit on `--window-bg-color` and band against the note. The header bars and
    // the tab bar need nothing of their own; `AdwToolbarView` draws its top bars flat by default,
    // so they take the colour set here.
    sidebar_column.add_css_class("accent-flat");
    toolbar.add_css_class("accent-flat");

    // ponytail: a plain `GtkPaned` so the sidebar can be dragged, which `AdwOverlaySplitView`
    // cannot do. A narrow window hides the sidebar through a breakpoint of ours instead
    // (`App::install_collapse`); what the split view had and this lacks is laying the sidebar
    // over the note when it is asked for there.
    let split = gtk::Paned::builder()
        .orientation(gtk::Orientation::Horizontal)
        .start_child(&sidebar_column)
        .end_child(&toolbar)
        .resize_start_child(false)
        .shrink_start_child(false)
        .resize_end_child(true)
        .position(Session::default().sidebar_width)
        .build();
    // The handle between the columns is the paned's own pixel, not either column's, so the paned
    // is flat too: at High, where the handle fades (`.dividers-hidden`), the gap it leaves would
    // otherwise be a stripe of the window's background.
    split.add_css_class("accent-flat");

    // The card a held `Ctrl+Tab` shows, over the whole window as a dialog is.
    let switcher = crate::switcher::Switcher::new();
    let overlay = gtk::Overlay::builder().child(&split).build();
    switcher.attach(&overlay);

    let window = adw::ApplicationWindow::builder()
        .application(gtk_app)
        .title(&window_title)
        .default_width(1100)
        .default_height(760)
        .content(&overlay)
        .build();

    let app = Rc::new(App {
        key: RefCell::new(key.clone()),
        vault: vault.clone(),
        // (`vault` is an `Option` here: `None` is a window opened on a file, with no folder.)
        shell: Rc::downgrade(shell),
        config: shell.config.clone(),
        window: window.clone(),
        panes: RefCell::new(vec![first.clone()]),
        active_pane: RefCell::new(first.clone()),
        recent,
        cycle: RefCell::new(None),
        switcher,
        nav: RefCell::default(),
        reopening: RefCell::new(None),
        title,
        toasts,
        #[cfg(feature = "bench")]
        toasted: Cell::new(0),
        connection,
        unwatched,
        retry: Default::default(),
        connect,
        corpus: RefCell::new(Corpus::default()),
        statusbar,
        docs: RefCell::new(Vec::new()),
        pending: pending::Pending::default(),
        whole: RefCell::default(),
        launched: RefCell::new(Vec::new()),
        restore: RefCell::new(std::rc::Weak::new()),
        tree: OnceCell::new(),
        sidebar: OnceCell::new(),
        bibliography: OnceCell::new(),
        git: OnceCell::new(),
        excluded: RefCell::new(None),
        references: RefCell::new(None),
        goals: RefCell::new(None),
        code_tab: RefCell::default(),
        details_stat: RefCell::new(None),
        ops: OnceCell::new(),
        preferences: OnceCell::new(),
        preview: RefCell::new(None),
        inverted_images: Rc::default(),
        web_images: Rc::default(),
        debugger: Default::default(),
        told_unheld: Cell::new(false),
        split,
        sidebar_column,
        sidebar_header,
        toolbar,
        header,
        drawing_button: drawing.clone(),
        undo_button: undo,
        redo_button: redo,
        tool: Cell::new(pdfview::Mode::Pen),
        ring_at: Cell::new(None),
        menu,
        content: content.clone(),
        zoom: Cell::new(1.0),
        presenting: Cell::new(None),
        laser: OnceCell::new(),
        collapsed: Cell::new(None),
        chrome_hidden: Cell::new(false),
        navigating: Cell::new(false),
        reconciled: Cell::new(false),
        fetching: RefCell::default(),
        relinks: RefCell::default(),
        restored: Cell::new(false),
        reloading: Cell::new(false),
        reloads: RefCell::new(Vec::new()),
        menu_page: RefCell::new(None),
        pinned: RefCell::new(Vec::new()),
        tree_painted: Cell::new(0),
        refresh: widgets::Debounce::new(RENDER),
        preview_idle: widgets::Debounce::new(preview::idle_for()),
        pdf_links: widgets::Debounce::new(PDF_LINKS),
        session: widgets::Debounce::new(session::SESSION),
        recent_files: RefCell::new(Vec::new()),
        recent_commands: RefCell::new(Vec::new()),
        templates: RefCell::new(Vec::new()),
        captured: gtk::ShortcutController::new(),
    });
    if let Some(vault) = &vault {
        let ops = build_ops(&app, vault);
        // Every file menu's items, the tree's, the tabs' and the Git pane's, resolve here.
        app.window
            .insert_action_group(fileops::GROUP, Some(&fileops::actions(&ops)));
        let _ = app.ops.set(ops);
    }
    app.sync_placeholder();

    // Vault panes need an index. A vaultless window keeps Outline and Git for its focused shell.
    match &vault {
        Some(vault) => {
            let rows = gio::ListStore::new::<gtk::StringObject>();
            build_sidebar(&app, &rows, vault);
        }
        // Outline and Git, collapsed: a window opened on one file is that file, and the
        // sidebar is there for when it is asked for with F9 or Ctrl+Shift+W.
        None => {
            build_outline_sidebar(&app);
            app.sidebar_column.set_visible(false);
        }
    }
    if vault.is_none() {
        let weak = Rc::downgrade(&app);
        glib::timeout_add_local(Duration::from_secs(3), move || {
            let Some(app) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if app.window.is_active()
                && app.sidebar_column.is_visible()
                && app.sidebar.get().is_some_and(|s| s.is_showing("git"))
            {
                app.sync_terminal_git();
            }
            glib::ControlFlow::Continue
        });
    }

    // The banner's one button. `reconnect` returns before the connection exists and reports
    // itself through the events, so the banner is what says it is working — and stops taking
    // presses — until `Event::Connected` takes it down or `Event::Disconnected` puts a fresh
    // reason, or the next automatic attempt's countdown, on it.
    app.connection.connect_button_clicked(glib::clone!(
        #[weak(rename_to = app)]
        app,
        move |_| app.reconnect_now()
    ));

    wire_pane(&app, &first);

    install_actions(&app);
    app.refresh_templates();
    wire_window(&app);
    app.install_collapse();
    if vault.is_some() {
        wire_tree(&app);
    }

    window.connect_map(|_| tracing::debug!(t_ms = ms(), "window mapped"));
    window.present();
    // GTK's show gives the keyboard to the first widget that takes it, found in child order
    // before anything is laid out: Sort Files, atop the Files pane. Nothing has it until the
    // restore hands it to the tab in front (`App::restore_panes`) or the reader picks something.
    gtk::prelude::GtkWindowExt::set_focus(&window, gtk::Widget::NONE);
    tracing::debug!(t_ms = ms(), "window presented");

    // Behind everything the window opens with, the session restore included: the dialog is
    // waited for by nobody until it is asked for, and then it should not have to be built.
    let weak = Rc::downgrade(&app);
    glib::idle_add_local_full(glib::Priority::LOW, move || {
        if let Some(app) = weak.upgrade() {
            app.prepared_preferences();
            // The program a terminal editor goes by on this machine, asked before a file opens in
            // it ([`editors::binary`]).
            if editors::probed(app.config.borrow().editor) {
                editors::installed(None, |_| {});
            }
        }
        glib::ControlFlow::Break
    });

    glib::idle_add_local_once(glib::clone!(
        #[weak]
        app,
        move || {
            // Before the save below, which is what rewrites the keys it reads out of the file.
            retired_daily_keys(&app);
            // The recent list, written once the window the user asked for is on screen.
            if app.key.borrow().saved_as().is_some()
                && let Err(e) = app.config.borrow().save()
            {
                tracing::warn!("saving config: {e:#}");
            }
            // A remote vault that has not answered has nothing to read a tab out of yet, so the
            // restore waits for `Event::Connected` rather than filling the window with failures.
            // Everything else restores here, before the first frame anyone looks at.
            if !app.offline() {
                app.restore_session();
            }
            let session = matches!(*app.key.borrow(), WindowKey::Terminal(_));
            match note {
                Some(named) => app.open_named(&named),
                // A terminal session is its shells, so one that came back with none — a new
                // name, or every shell closed — starts with one at home.
                None if session && app.terminals().is_empty() => app.open_terminal(),
                None => {}
            }
        }
    ));
    #[cfg(feature = "bench")]
    bench::install_bench_hooks(&app);
    if let Some(events) = events {
        start_events(&app, events);
    }
    Some(app)
}

/// The sidebar for a window with a vault: the tree, the index panes and the outline.
fn build_sidebar(app: &Rc<App>, rows: &gio::ListStore, vault: &Arc<Vault>) {
    // Listed in its order from the first listing, before the session is put back.
    let order = Order {
        sort: vault.session().file_order,
        folders_among_files: app.config.borrow().folders_among_files,
    };
    let tree = tree::build(
        vault.clone(),
        rows,
        app.config.borrow().show_hidden,
        order,
        tree::Hooks {
            // The row's kind used to decide what opened. `open_path` reads the name itself, so the
            // tree no longer has to agree with it about what a file is. A row opens as a preview:
            // one click is looking, not keeping. A double click keeps the tab its first click
            // opened, as a double click on the tab does, or will keep it once it lands. A link to
            // nothing has nothing to open, and its first click says so.
            on_activate: Rc::new(glib::clone!(
                #[weak]
                app,
                move |kind, row: &str, double| {
                    // A host's file outside the vault opens as the host's, and only text does.
                    let host = row.starts_with('/') && app.vault().is_some_and(|v| v.is_remote());
                    let Some(rel) = crate::outside::tab_key(row, host) else {
                        return app.cannot(&format!("open {row}"), "only text opens from the host");
                    };
                    let rel = rel.as_str();
                    match (double, app.doc_for(rel)) {
                        (false, _) if kind == tree::DANGLING => {
                            app.cannot(&format!("open {rel}"), "the file it links to is missing")
                        }
                        _ if kind == tree::DANGLING => {}
                        (true, Some(doc)) => app.promote(doc.page()),
                        (true, None) if let Some(page) = app.editing(rel) => app.promote(&page),
                        (true, None) => app.pending.keep(rel),
                        (false, _) => app.open_preview(rel),
                    }
                }
            )),
            // A drag out of the tree is the only notice the panes get that their drop zones should
            // go up, every window's; a tab drag announces itself through
            // `AdwTabView:is-transferring-page`.
            on_drag: Rc::new(glib::clone!(
                #[weak]
                app,
                move |on| {
                    if let Some(shell) = app.shell.upgrade() {
                        shell.tree_drag(&app, on);
                    }
                }
            )),
            // A row dropped back into the tree moves the file, and a marked row the whole set.
            // Where they may land at all is decided before the drop; what is left is the same
            // plan-and-rewrite Rename goes through.
            on_move: Rc::new(glib::clone!(
                #[weak]
                app,
                move |moves: Vec<(String, String)>| {
                    if let Some(ops) = app.ops() {
                        fileops::move_all(ops, moves);
                    }
                }
            )),
            // Files dragged in from another application go through the same path a paste of GNOME
            // Files' clipboard takes, so the name clashes, the remote vaults and the toast are
            // already answered for.
            on_import: Rc::new(glib::clone!(
                #[weak]
                app,
                move |files: Vec<PathBuf>, dir: String, cut: bool| {
                    if let Some(ops) = app.ops() {
                        fileops::import(ops, &dir, files, cut);
                    }
                }
            )),
            // A PDF dropped onto another PDF's row puts its pages after the other's, in its tab.
            on_append: Rc::new(glib::clone!(
                #[weak]
                app,
                move |from: String, onto: String| app.append_pdf(&from, &onto)
            )),
            foreign: Rc::new(glib::clone!(
                #[weak]
                app,
                #[upgrade_or]
                false,
                move || app.dragged_from().is_some()
            )),
            // Rows from another window's tree are copied from that window's vault into this one.
            on_carry: Rc::new(glib::clone!(
                #[weak]
                app,
                move |rels: Vec<String>, dir: String, moving: bool| {
                    if let (Some(from), Some(ops)) = (app.dragged_from(), app.ops())
                        && let Some(source) = from.ops()
                    {
                        fileops::carry_in(ops, source, rels, &dir, moving);
                    }
                }
            )),
        },
    );
    // The tree owns its scroller now, wrapped in a box the context menu can parent itself to.
    let (files, files_view) = (tree.widget().clone(), tree.view().clone().upcast());
    let _ = app.tree.set(tree);
    sort_action(app, order.sort);

    let data = sidebar::Data {
        search: search_data(app, vault),
        tags: tags_data(vault),
        ports: ports_data(vault),
        debug: debug_data(app),
        python: sidebar::PythonData {
            list: Rc::new(glib::clone!(
                #[weak]
                app,
                move |then| app.python_environments(then)
            )),
            pick: Rc::new(glib::clone!(
                #[weak]
                app,
                move |command| app.pick_python(command)
            )),
            kernels: Rc::new(glib::clone!(
                #[weak]
                app,
                move |then| app.kernel_choices(then)
            )),
            pick_kernel: Rc::new(glib::clone!(
                #[weak]
                app,
                move |name| app.pick_kernel(name)
            )),
        },
    };
    let git = build_git(app, Arc::new(git::Source::Vault(vault.clone())));
    adopt_sidebar(
        app,
        Some((files, files_view, data)),
        Some((git.widget().clone(), git.divider().clone())),
    );
    let _ = app.git.set(git);
    if let Some(git) = app.git.get() {
        git.schedule_refresh(git::Depth::Discover);
    }
    if let Some(sidebar) = app.sidebar.get() {
        sidebar.set_python(&vault.config().debug.python);
    }
}

/// What the Code pane's debugger sections ask of the session; the window drops an answer about a
/// program that has moved on since (`App::debug_frames`).
fn debug_data(app: &Rc<App>) -> sidebar::DebugData {
    sidebar::DebugData {
        frames: Rc::new(glib::clone!(
            #[weak]
            app,
            move |thread, then| app.debug_frames(thread, then)
        )),
        children: Rc::new(glib::clone!(
            #[weak]
            app,
            move |reference, then| app.debug_children(reference, then)
        )),
        frame: Rc::new(glib::clone!(
            #[weak]
            app,
            move |frame| app.select_frame(frame)
        )),
        breakpoint: Rc::new(glib::clone!(
            #[weak]
            app,
            move |row: &str| {
                if app.open_cell_row(row) {
                    return;
                }
                if let Some(loc) = reference_target(row) {
                    app.open_at(&loc);
                }
            }
        )),
        edit: Rc::new(glib::clone!(
            #[weak]
            app,
            move |key: &str, edited| app.edit_breakpoint(key, edited)
        )),
        watch: Rc::new(glib::clone!(
            #[weak]
            app,
            move |expression: &str| app.add_watch(expression)
        )),
        unwatch: Rc::new(glib::clone!(
            #[weak]
            app,
            move |expression: &str| app.remove_watch(expression)
        )),
        exception: Rc::new(glib::clone!(
            #[weak]
            app,
            move |filter: &str, on| app.set_exception(filter, on)
        )),
    }
}

/// What the Search pane asks of the index, and of the folders outside the vault the Files tree
/// lists, which it greps whatever the All toggle says.
fn search_data(app: &Rc<App>, vault: &Arc<Vault>) -> sidebar::SearchData {
    let roots = app
        .tree
        .get()
        .map(tree::Tree::outside_roots)
        .unwrap_or_default();
    let listed = {
        let roots = roots.clone();
        move || roots.lock().unwrap_or_else(|e| e.into_inner()).clone()
    };
    sidebar::SearchData {
        outside: Rc::new({
            let listed = listed.clone();
            move || !listed().is_empty()
        }),
        // The one closure the sidebar calls off the main loop, which is why the vault is an `Arc`.
        search: Arc::new({
            let vault = vault.clone();
            move |query| match query {
                sidebar::Query::Fts(text, all) => {
                    sidebar::Answer::Fts(vault.search(&text, SEARCH_LIMIT, all).unwrap_or_default())
                }
                sidebar::Query::Grep { text, options, all } => {
                    // `total` is what Replace All would rewrite, not how many rows there are:
                    // the walked trees below add rows and nothing to it. The button promises
                    // edits.
                    let (hits, total) = vault
                        .grep(&text, options, SEARCH_LIMIT, all)
                        .unwrap_or_default();
                    // What the index holds first, because that is what it can count; with
                    // All on, the trees it was never asked to hold get whatever room is left.
                    let mut walked = match all {
                        true => vault
                            .grep_unindexed(
                                &text,
                                options,
                                SEARCH_LIMIT.saturating_sub(hits.len()),
                                &|| false,
                            )
                            .unwrap_or_default(),
                        false => Vec::new(),
                    };
                    let room = SEARCH_LIMIT.saturating_sub(hits.len() + walked.len());
                    walked.extend(crate::work::or_empty(
                        "searching the folders outside the vault",
                        vault.grep_outside(&listed(), &text, options, room, &|| false),
                    ));
                    sidebar::Answer::Grep {
                        hits,
                        total,
                        walked,
                    }
                }
                // The query's text, as a case-insensitive literal.
                sidebar::Query::Walk {
                    text,
                    limit,
                    stop,
                    all,
                } => {
                    let options = accent_api::Options::default();
                    let mut walked = match all {
                        true => crate::work::or_empty(
                            "searching the unindexed files",
                            vault.grep_unindexed(&text, options, limit, &*stop),
                        ),
                        false => Vec::new(),
                    };
                    walked.extend(crate::work::or_empty(
                        "searching the folders outside the vault",
                        vault.grep_outside(
                            &listed(),
                            &text,
                            options,
                            limit.saturating_sub(walked.len()),
                            &*stop,
                        ),
                    ));
                    sidebar::Answer::Walked(walked)
                }
            }
        }),
        replace_all: Box::new(glib::clone!(
            #[weak]
            app,
            move |query: String,
                  options: accent_api::Options,
                  replacement: String,
                  literal: bool,
                  include_ignored: bool,
                  done: Box<dyn FnOnce()>| {
                app.replace_in_files(query, options, replacement, literal, include_ignored, done)
            }
        )),
        read: Arc::new({
            let vault = vault.clone();
            move |rel| match accent_core::path::file_type(rel) {
                // A file outside the vault, read where it is.
                _ if rel.starts_with('/') => match vault.read_named(rel) {
                    Ok(accent_api::Read::Text(text)) => Some(text.text),
                    _ => None,
                },
                // Its pages' text, as the index holds it: the file is no text to read.
                accent_core::path::FileType::Pdf => vault.indexed_text(rel).ok().flatten(),
                _ => match vault.read_text(rel) {
                    Ok(accent_api::Read::Text(text)) => Some(text.text),
                    _ => None,
                },
            }
        }),
    }
}

/// What the Tags section asks of the index.
fn tags_data(vault: &Arc<Vault>) -> sidebar::TagsData {
    sidebar::TagsData {
        tags: Arc::new({
            let vault = vault.clone();
            move || vault.tags().unwrap_or_default()
        }),
        files_with_tag: Arc::new({
            let vault = vault.clone();
            move |tag| {
                vault
                    .files_with_tag(tag)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|f| f.rel_path)
                    .collect()
            }
        }),
    }
}

/// Reuse the SSH master and connection-owned forward list so forwards survive reconnects.
fn ports_data(vault: &Arc<Vault>) -> sidebar::PortsData {
    sidebar::PortsData {
        add_forward: Arc::new({
            let vault = vault.clone();
            move |f| match vault.remote() {
                Some(r) => r.forward(f).map_err(|e| e.to_string()),
                None => Err("this vault is not remote".to_string()),
            }
        }),
        remove_forward: Arc::new({
            let vault = vault.clone();
            move |f| {
                if let Some(r) = vault.remote()
                    && let Err(e) = r.cancel_forward(f)
                {
                    tracing::warn!("cancelling the forward {f:?}: {e}");
                }
            }
        }),
        forwards: Box::new({
            let vault = vault.clone();
            move || vault.remote().map(|r| r.forwards()).unwrap_or_default()
        }),
    }
}

/// Wire Git hooks with weak window captures to avoid retaining the vault after window closure.
fn build_git(app: &Rc<App>, source: Arc<git::Source>) -> Rc<git::Panel> {
    let (held, toast, open, diff, compare, merge, leave, trash, changed, syncing, files, picked) = (
        Rc::downgrade(app),
        Rc::downgrade(app),
        Rc::downgrade(app),
        Rc::downgrade(app),
        Rc::downgrade(app),
        Rc::downgrade(app),
        Rc::downgrade(app),
        Rc::downgrade(app),
        Rc::downgrade(app),
        Rc::downgrade(app),
        Rc::downgrade(app),
        Rc::downgrade(app),
    );
    let fetching = Rc::downgrade(app);
    git::Panel::new(git::Hooks {
        file_menu: Box::new(move |key, gone| {
            // A file outside the vault is no path the file menu's actions take.
            let app = files.upgrade().filter(|_| !doc::is_loose_key(key));
            let Some(ops) = app.as_ref().and_then(|app| app.ops()) else {
                return Vec::new();
            };
            let facts = fileops::Facts {
                at: fileops::At::Git,
                remote: ops.vault.is_remote(),
                prints: export::printable_name(key),
                gone,
                ..fileops::Facts::default()
            };
            fileops::file_sections(key, &facts)
        }),
        tree: app.config.borrow().git_tree,
        recent: match &*source {
            git::Source::Vault(vault) => vault.session().recent_repos,
            _ => Vec::new(),
        },
        picked: Box::new(move || {
            if let Some(app) = picked.upgrade() {
                app.save_session_soon();
            }
        }),
        source,
        window: app.window.clone(),
        toast: Box::new(move |text| {
            if let Some(app) = toast.upgrade() {
                app.toast(text);
            }
        }),
        open: Box::new(move |key| {
            if let Some(app) = open.upgrade() {
                // A single click, the same as a tree row, so the same preview tab.
                app.open_preview(key);
            }
        }),
        // A row's tab was put up as it was clicked (`hold_diff`), and one closed since stays so.
        open_diff: Box::new(move |key, file, title, old, new, restored| {
            diff.upgrade()
                .filter(|app| restored || app.doc_for(key).is_some())
                .map(|app| app.open_diff(key, file, title, old, new, restored))
        }),
        hold_file: Box::new({
            let held = held.clone();
            move |key| {
                if let Some(app) = held.upgrade() {
                    app.hold_unread(key);
                }
            }
        }),
        hold_diff: Box::new({
            let held = held.clone();
            move |key, file, title, old, restored| {
                (held.upgrade()).and_then(|app| app.hold_diff(key, file, title, old, restored))
            }
        }),
        let_go: Box::new({
            let held = held.clone();
            move |key| {
                if let Some(app) = held.upgrade() {
                    app.let_go(key);
                }
            }
        }),
        fail: Box::new(move |key, why, retry| {
            held.upgrade()
                .is_some_and(|app| app.fail_held(key, why, retry))
        }),
        compare_file: Box::new(move |key, title, text, restored, register| {
            let Some(app) = compare.upgrade() else {
                return;
            };
            let (title, text) = (title.to_string(), text.to_string());
            let show = move |app: &Rc<App>, tab: &Rc<Tab>| {
                let name = doc::file_name(&tab.rel()).to_string();
                let compare = tab.compare(
                    &format!("{name} (Working Tree)"),
                    (&title, &text),
                    diff::Side::New,
                    false,
                    None,
                    "Working Tree",
                );
                if !register(Rc::downgrade(&compare)) {
                    tab.leave_compare();
                }
                // The editor is the working-tree side, and a tab can be behind its file: a change
                // a walk took into the index first reaches the watcher as no change at all. Asked
                // here, a tab that is reads the file again, and the comparison with it.
                app.file_changed(tab);
            };
            match restored {
                // The tab the restore has just put back, where it is and behind what its pane
                // shows: a reveal would be the reader's going there.
                true => {
                    if let Some(tab) = app.tab_for(key) {
                        show(&app, &tab);
                    }
                }
                // The file's own tab, put up as the row was clicked (`hold_file`) and read now,
                // unless it was closed since.
                false if app.doc_for(key).is_none() => {}
                false => app.with_tab(key, Opened::Preview, "compare", show),
            }
        }),
        merge_file: Box::new(move |key, stages, here, register| {
            let Some(app) = merge.upgrade() else {
                return;
            };
            let show = move |app: &Rc<App>, tab: &Rc<Tab>| {
                let merge = tab.merge(stages);
                register(Rc::downgrade(&merge));
                let (weak, tab_weak) = (Rc::downgrade(app), Rc::downgrade(tab));
                merge.connect_resolved(move || {
                    if let (Some(app), Some(tab)) = (weak.upgrade(), tab_weak.upgrade()) {
                        app.mark_resolved(&tab);
                    }
                });
                // As a comparison's: the tab may be behind the disk, where the markers are.
                app.file_changed(tab);
            };
            match here {
                // The tab showing the file, where it is: a restore's, or a comparison's.
                true => {
                    if let Some(tab) = app.tab_for(key) {
                        show(&app, &tab);
                    }
                }
                // The file's own tab, put up as the row was clicked, unless it was closed since.
                false if app.doc_for(key).is_none() => {}
                false => app.with_tab(key, Opened::Preview, "merge", show),
            }
        }),
        leave: Box::new(move |key| {
            if let Some(tab) = leave.upgrade().and_then(|app| app.tab_for(key)) {
                tab.leave_compare();
            }
        }),
        trash: Box::new(move |keys| {
            let Some(app) = trash.upgrade() else { return };
            if let Some(ops) = app.ops().cloned() {
                return fileops::discard_all(&ops, keys.to_vec());
            }
            let keys = keys.to_vec();
            glib::spawn_future_local(async move {
                let mut moved = 0;
                for key in keys {
                    let tabs: Vec<_> = app
                        .open_tabs()
                        .into_iter()
                        .filter(|tab| fileops::trashed_with(&key, &tab.rel()))
                        .collect();
                    let mut refused = false;
                    for tab in &tabs {
                        if let Err(error) = app.flush_tab(tab) {
                            app.cannot(&format!("trash {key}"), error);
                            refused = true;
                        }
                    }
                    if refused {
                        continue;
                    }
                    match gio::File::for_path(&key)
                        .trash_future(glib::Priority::DEFAULT)
                        .await
                    {
                        Ok(()) => {
                            moved += 1;
                            for doc in app
                                .docs()
                                .into_iter()
                                .filter(|doc| fileops::trashed_with(&key, &doc.key()))
                            {
                                if let Some(tab) = doc.tab() {
                                    tab.discard();
                                }
                                app.close_page(doc.page());
                            }
                        }
                        Err(error) => app.cannot(&format!("trash {key}"), error),
                    }
                }
                if moved > 0 {
                    app.toast(&format!("Moved {moved} to Trash"));
                }
                if let Some(git) = app.git.get() {
                    git.schedule_refresh(git::Depth::Status);
                }
            });
        }),
        changed: Box::new(move || {
            if let Some(app) = changed.upgrade() {
                app.on_git_changed();
            }
        }),
        syncing: Box::new(move |on| {
            if let Some(app) = syncing.upgrade() {
                app.statusbar.set_syncing(on);
            }
        }),
        fetching: Box::new(move || {
            if let Some(app) = fetching.upgrade() {
                app.sync_branch();
            }
        }),
    })
}

/// Standalone-file sidebar: Outline and terminal Git require no index.
fn build_outline_sidebar(app: &Rc<App>) {
    let git = build_git(app, Arc::new(git::Source::Empty));
    adopt_sidebar(
        app,
        None,
        Some((git.widget().clone(), git.divider().clone())),
    );
    let _ = app.git.set(git);
}

fn adopt_sidebar(
    app: &Rc<App>,
    vault: Option<(gtk::Widget, gtk::Widget, sidebar::Data)>,
    git: Option<(gtk::Widget, gtk::Paned)>,
) {
    let pane = sidebar::Sidebar::new(
        vault,
        git,
        glib::clone!(
            #[weak]
            app,
            move |rel: &str, at: Option<sidebar::Target>| app.open_note_at(rel, at)
        ),
        glib::clone!(
            #[weak]
            app,
            // A row with no line is a file an outgoing link leads to, followed as the link is:
            // New File for one nothing answers to.
            move |row: &str| match reference_target(row) {
                Some(loc) => app.open_at(&loc),
                None => app.open_target(row, false),
            }
        ),
        // As a drag out of the tree does: every window's drop sheets go up.
        glib::clone!(
            #[weak]
            app,
            move |on| {
                if let Some(shell) = app.shell.upgrade() {
                    shell.tree_drag(&app, on);
                }
            }
        ),
    );
    // The switcher is the sidebar header's title widget rather than a top bar of its own, so the
    // sidebar spends no band on an empty header: the pane icons sit level with the collapse toggle
    // in the main header, and the tree starts level with the tab bar. `AdwHeaderBar` centres a
    // title widget, and the header-to-header size group already keeps the two bands equal, so the
    // switcher needs neither a box around it nor a size group of its own.
    // A remote vault is the only one with ports to forward, and that is settled when the window
    // is built rather than discovered later, so unlike the Git pane this needs no refresh to say.
    pane.set_ports_visible(app.vault().is_some_and(|v| v.is_remote()));
    app.sidebar_header.set_title_widget(Some(pane.switcher()));
    // The panes fade while the user types, on the same transition as the bars.
    pane.widget().add_css_class("chrome-fade");
    // The Outline pane and the Details section do nothing while they are out of sight, so they
    // catch up when they come to the front.
    pane.connect_pane_shown(glib::clone!(
        #[weak]
        app,
        move || {
            app.follow_outline();
            app.follow_references();
            app.stat_details();
            app.sync_details();
            app.refresh_goals();
            app.sync_terminal_git();
        }
    ));
    // Which sections are open is session state; and the References section, which follows a
    // code tab's caret only while it is on screen, catches up as it opens, as Details does.
    pane.connect_section_toggled(glib::clone!(
        #[weak]
        app,
        move |name, open| {
            app.save_session_soon();
            match (name, open) {
                ("references", true) => app.refresh_references(),
                ("details", true) => {
                    app.stat_details();
                    app.sync_details();
                }
                _ => {}
            }
        }
    ));
    pane.connect_links_direction(glib::clone!(
        #[weak]
        app,
        move || app.refresh_references()
    ));
    let bibliography = bibliography::Panel::new(app);
    pane.add_bibliography(&bibliography.root);
    let _ = app.bibliography.set(bibliography);
    app.sidebar_column.set_content(Some(pane.widget()));
    let _ = app.sidebar.set(pane);
}

/// Report retired `daily_*` settings once in the window and log.
///
/// Users must migrate to vault-local template `accent-target:` lines. Do not rewrite vault
/// content; retired config keys disappear on the next save. Unreadable configs stay silent.
fn retired_daily_keys(app: &Rc<App>) {
    let Some(root) = app.vault().map(|v| v.root()) else {
        return;
    };
    let Some((target, template)) = accent_core::config::daily_keys(&root) else {
        return;
    };
    let dir = app.config.borrow().vault(&root).templates_dir;
    let file = match template {
        Some(t) => accent_core::template::candidates(&dir, &t)
            .pop()
            .unwrap_or(t),
        None => format!("a template in {dir}"),
    };
    let say = format!("Daily notes now use templates. Add `accent-target: {target}` to {file}");
    tracing::warn!("{say}");
    app.toast(&say);
}

/// Supply file-operation callbacks with weak window captures to avoid retaining closed vaults.
fn build_ops(app: &Rc<App>, vault: &Arc<Vault>) -> Rc<fileops::Ops> {
    let toast = Rc::downgrade(app);
    let transferring = Rc::downgrade(app);
    let transfer_count = Rc::downgrade(app);
    let open = Rc::downgrade(app);
    let flush = Rc::downgrade(app);
    let reload = Rc::downgrade(app);
    let close = Rc::downgrade(app);
    let reconciled = Rc::downgrade(app);
    let draw = Rc::downgrade(app);
    let exclude = Rc::downgrade(app);
    let cut = Rc::downgrade(app);
    let moved = Rc::downgrade(app);
    let unmark = Rc::downgrade(app);
    let apart = Rc::downgrade(app);
    let terminal_editor = Rc::downgrade(app);
    let in_accent = Rc::downgrade(app);
    let relist = Rc::downgrade(app);
    let terminal = Rc::downgrade(app);
    let reveal = Rc::downgrade(app);
    let unlist = Rc::downgrade(app);
    let open_vault = Rc::downgrade(app);
    let make = Rc::downgrade(app);
    Rc::new(fileops::Ops {
        vault: vault.clone(),
        window: app.window.clone(),
        toast: Box::new(move |message| {
            if let Some(app) = toast.upgrade() {
                app.toast(message);
            }
        }),
        transferring: Box::new(move |what, running, stop| {
            if let Some(app) = transferring.upgrade() {
                app.statusbar.set_stoppable(what, running, stop);
            }
        }),
        transfer_count: Box::new(move |from, to| {
            if let Some(app) = transfer_count.upgrade() {
                app.statusbar.retell_transfer(from, to);
            }
        }),
        open: Box::new(move |rel, stops| {
            let Some(app) = open.upgrade() else { return };
            // Only a template's stops need the text tab: anything else opens as what it is, a PDF
            // in its viewer rather than refused as no text.
            if stops.is_empty() {
                return app.open_path(rel);
            }
            let stops = stops.to_vec();
            app.with_tab(rel, Opened::Kept, "open", move |_, tab| {
                tab.place_stops(&stops)
            });
        }),
        reconciled: Box::new(move || reconciled.upgrade().is_some_and(|app| app.reconciled.get())),
        flush: Box::new(move |rels| {
            let Some(app) = flush.upgrade() else { return };
            // Each path is a subtree and not only a key: a folder on its way to the trash or into
            // another folder takes every note under it, and their buffers have to be written out
            // before the file moves. `trashed_with` is the same "is under" the close path asks;
            // "" is the vault root, which it refuses and which here means every tab.
            for tab in app.open_tabs() {
                let under = rels
                    .iter()
                    .any(|rel| rel.is_empty() || fileops::trashed_with(rel, &tab.rel()));
                if under && tab.save.modified.get() {
                    app.save_tab_now(&tab);
                }
            }
        }),
        reload: Box::new(move |rels| {
            let Some(app) = reload.upgrade() else {
                return 0;
            };
            rels.iter()
                .filter_map(|rel| app.tab_for(rel))
                .filter(|tab| !app.refresh_tab(tab))
                .count()
        }),
        draw: Box::new(move |rel| {
            if let Some(app) = draw.upgrade() {
                app.open_drawing(rel);
            }
        }),
        exclude: Box::new(move |dir| {
            let Some(app) = exclude.upgrade() else { return };
            {
                let mut config = app.config.borrow_mut();
                if config.search.exclude.iter().any(|e| e == dir) {
                    return app.toast(&format!("{dir} is already left out of search"));
                }
                config.search.exclude.push(dir.to_string());
            }
            // The list is every vault's, so every window re-derives the set its tree dims and its
            // index leaves out (`App::sync_excluded`).
            app.config_changed();
            app.toast(&format!("Left {dir} out of search"));
        }),
        apart: Box::new(move |rel| {
            let Some(app) = apart.upgrade() else { return };
            let gtk_app = app.window.application().and_downcast::<adw::Application>();
            if let (Some(shell), Some(gtk_app)) = (app.shell.upgrade(), gtk_app) {
                shell.open_apart(&gtk_app, &app.root().join(rel), Opened::Kept);
            }
        }),
        terminal_editor: Box::new(move || {
            (terminal_editor.upgrade()).is_some_and(|app| !app.config.borrow().editor.is_accent())
        }),
        in_accent: Box::new(move |rel| {
            if let Some(app) = in_accent.upgrade() {
                app.open_in_accent(rel, None);
            }
        }),
        relist: Box::new(move |dir| {
            let Some(app) = relist.upgrade() else { return };
            let (Some(tree), Some(vault)) = (app.tree.get(), app.vault().cloned()) else {
                return;
            };
            // A folder the walk does not enter is listed off the disk, so listing it again is the
            // whole of it. One the index holds is listed out of the index, which only a walk of
            // the folder brings up to date with a file the watcher never reported; its "Indexed …"
            // toast says when that has landed, and the tree is refilled with it.
            if !tree.reload(dir) {
                return;
            }
            app.reloads.borrow_mut().push(dir.to_string());
            let (weak, dir) = (Rc::downgrade(&app), dir.to_string());
            glib::spawn_future_local(async move {
                let asked = dir.clone();
                let walked =
                    crate::work::attempt("reindex the folder", move || vault.rescan_dir(&asked));
                if let (Err(why), Some(app)) = (walked.await, weak.upgrade()) {
                    app.reloads.borrow_mut().retain(|d| *d != dir);
                    app.toast(&why);
                }
            });
        }),
        terminal: Box::new(move |dir| {
            if let Some(app) = terminal.upgrade() {
                app.open_terminal_in(dir);
            }
        }),
        reveal: Box::new(move |rel| {
            if let Some(app) = reveal.upgrade() {
                app.reveal_rel(rel, true);
            }
        }),
        unlist: Box::new(move |root| {
            if let Some(app) = unlist.upgrade() {
                app.remove_outside_folder(root);
            }
        }),
        open_vault: Box::new(move |dir| {
            if let Some(app) = open_vault.upgrade() {
                app.open_folder_as_vault(dir);
            }
        }),
        make: Box::new(move |rel, what| {
            if let Some(app) = make.upgrade() {
                app.make(rel, what);
            }
        }),
        cut: Box::new(move |rels| {
            let Some(app) = cut.upgrade() else { return };
            if let Some(tree) = app.tree.get() {
                tree.set_cut(rels.iter().cloned().collect());
            }
        }),
        clip: std::cell::RefCell::new(None),
        moved: Box::new(move |from, to| {
            if let Some(app) = moved.upgrade() {
                app.follow_rename(from, to);
            }
        }),
        unmark: Box::new(move || {
            if let Some(tree) = unmark.upgrade().as_ref().and_then(|app| app.tree.get()) {
                tree.clear_marks();
            }
        }),
        close: Box::new(move |rel| {
            let Some(app) = close.upgrade() else { return };
            // A folder in the trash takes everything under it, so every document at or below the
            // path goes with it — a PDF or an image as much as a note. The file is in the trash:
            // there is nothing left to save a buffer into, so the tab goes without the close
            // asking to write it back out again, and unsaved edits go with the file.
            for doc in app.docs() {
                if !fileops::trashed_with(rel, &doc.key()) {
                    continue;
                }
                if let Some(tab) = doc.tab() {
                    tab.discard();
                }
                app.close_page(doc.page());
            }
        }),
    })
}

/// `win.sort-files`, the radio items of the Files tree's Sort Files menu, its state the vault's
/// sort, which the session keeps.
fn sort_action(app: &Rc<App>, sort: Sort) {
    let action = gio::SimpleAction::new_stateful(
        "sort-files",
        Some(glib::VariantTy::STRING),
        &sort.name().to_variant(),
    );
    action.connect_change_state(glib::clone!(
        #[weak]
        app,
        move |action, value| {
            let Some(sort) = value.and_then(|v| v.str()).and_then(Sort::from_name) else {
                return;
            };
            action.set_state(&sort.name().to_variant());
            if let Some(tree) = app.tree.get() {
                tree.set_order(Order {
                    sort,
                    ..tree.order()
                });
            }
            app.save_session_soon();
        }
    ));
    app.window.add_action(&action);
}

/// Install the platform monospace at the document-font size for all editors.
///
/// Monospace aligns fences, tables and wikilinks while the size follows the system.
/// [`editor::font_css`] also generates tab zoom rules, keeping family and size consistent.
pub fn install_document_font() {
    let Some(display) = gdk::Display::default() else {
        return;
    };
    let provider = gtk::CssProvider::new();
    provider.load_from_string(&editor::font_css(
        &editor::default_font(),
        // The label too: the editor's sticky block title is a line of the document, and a tab at
        // the default zoom has no `#accent-doc-N` rule of its own for it to pick the face up from.
        "textview.accent-doc, label.accent-doc",
        1.0,
    ));
    // Replaced rather than stacked, the way `theme::apply` handles its own provider: this runs
    // once per window as well as on every font change, so adding would grow the display's
    // provider list for the life of the process.
    FONT.with_borrow_mut(|slot| {
        if let Some(old) = slot.replace(provider.clone()) {
            gtk::style_context_remove_provider_for_display(&display, &old);
        }
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    });
}

thread_local! {
    /// The document-font provider currently on the display, so the next call can take it off.
    static FONT: RefCell<Option<gtk::CssProvider>> = const { RefCell::new(None) };
}

/// Install application CSS for focus mode, compact chrome and editor theme integration.
///
/// Focus mode uses opacity to preserve layout, focus and accessibility. Hidden bars remove
/// scroller undershoots; High also dims dividers. `.accent-flat` matches document backgrounds.
///
/// A section header's arrow gets a gap before its title, which `GtkExpander` sets flush against
/// it. A section header is drawn as a `navigation-sidebar` row, with libadwaita's row
/// geometry and hover and press tints, so it reads as one of the rows it heads. Other rules
/// compact status buttons, outline inactive tabs and keep presentation backgrounds complete.
///
/// Application-priority CSS overrides GtkSourceView per property. Keep its search highlight,
/// style foreground on `text` and background on `textview`, and match the gutter to the page.
// ponytail: the header rule leans on libadwaita's own header padding (6 above a lone header,
// 3 + 3 above a stacked one) adding up to the same offset. Reach for `AdwToolbarView`'s spacing
// API instead if one ever appears; today the class is the only handle on it.
//
// A handle under the pointer takes the accent colour without changing size, so it says it can be
// dragged before it is. `box-shadow: none` is what makes it visible at all: Adwaita draws the line
// as a 1 px inset shadow over a transparent background, and on a 1 px handle that shadow covers
// the whole allocation, so a background colour alone would never show. The dragging rule above
// paints 3 px, of which the shadow still covers one; the hover rule follows it, so a handle being
// dragged is the same colour as one being aimed at and only the width changes.
//
// ponytail: `paned.dragging` widens the handle from 1 px to 3 px, which moves the pane beside it
// by 2 px for the length of the drag. Drawing outside the 1 px allocation instead, with an
// outline or a negative margin, was measured: it only ever reaches the side rendered before the
// handle, because the pane after it paints over the other. A 2 px shift while a divider is being
// dragged is invisible, so it is the cheaper of the two.
//
// The Files tree's rows hand their padding to the expander inside, as libadwaita's own `sidebar`
// rows do to their box, so the mark a Ctrl+click or a Shift+click puts on the expander has the
// row's shape: it used to sit inside the grey of the open file's row, a pill within a pill.
// Its arrow is drawn at Adwaita's `dimmed` opacity: the folder's icon and name say what the
// row is, the arrow only that it opens (user decision 2026-10-19). The row Reveal in Sidebar went
// to is outlined in the accent (`tree::Tree::flash`); every row holds that outline at no alpha,
// so taking the class off fades it rather than cutting it.
//
// An expander's arrow is one `pan-down` turned a quarter back while closed, so opening it turns
// the arrow rather than swapping icons: in a tree only while `widgets::turn_arrows` holds its
// class on, since a recycled row widget changes state on every bind. The Git pane's folder rows
// draw their chevron as an image (`accent-chevron`) turned the same way, its `:checked` and the
// class set by `git::changes::point`.
//
// The hover's popover takes the view's font, which libadwaita resets on a popover, as the text it
// is about has it.
//
// An Outline row's number lies over the end of its title, so the title keeps its room and nothing
// moves when it shows. Its backing is painted as the row is, the pane's background under
// libadwaita's tint for the row's state (7 % hovered, 13 % hovered and selected, 16 % and 19 %
// pressed), faded in over 12 px so a long title runs out under it, 6 px short of the number. Each
// layer fades from its own colour at no alpha, since a fade from `transparent` passes through
// black, a dark band on a dark theme. Only its label is dimmed: a dimmed backing would let the
// title show through. It fades in, and goes at once as the pointer leaves, with the row's tint,
// which libadwaita does not fade: a fade out would leave a tinted patch behind the pointer.
/// Register embedded icons and GtkSourceView language specifications and style schemes.
///
/// GResources make icons available before installation while retaining normal theme lookup
/// for Adwaita names.
pub(crate) fn install_icons() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        if let Err(e) = gio::resources_register_include!("accent.gresource") {
            tracing::warn!("icons: {e}");
            return;
        }
        // Ahead of GtkSourceView's own, so our copies of its specs are the ones read (the
        // first file of an id wins), and before any tab asks for a language: the path cannot change
        // once read.
        sourceview5::LanguageManager::default()
            .prepend_search_path("resource:///io/github/stroblme/Accent/language-specs/");
        sourceview5::StyleSchemeManager::default()
            .append_search_path("resource:///io/github/stroblme/Accent/styles/");
        let Some(display) = gdk::Display::default() else {
            return;
        };
        gtk::IconTheme::for_display(&display).add_resource_path("/io/github/stroblme/Accent/icons");
    });
}

fn install_chrome_css() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let Some(display) = gdk::Display::default() else {
            return;
        };
        // Written whatever `gtk-enable-animations` says: GTK runs no transition while it is off,
        // reading it at each change, so they follow the setting as it changes (DESIGN.md, Motion).
        let fade = format!(
            ".chrome-fade, paned > separator {{ transition: opacity {ms}ms ease; }} \
             scrolledwindow > undershoot {{ transition: box-shadow {ms}ms ease, \
               background-image {ms}ms ease; }} \
             .accent-toasts, .accent-progress {{ transition: transform {lift}ms {easing}; }} \
             .file-tree > row > treeexpander {{ transition: box-shadow {flash}ms ease-out; }} \
             .git-actions, .navigation-sidebar > row:hover .accent-row-number {{ \
               transition: opacity {lift}ms {easing}; }} \
             .accent-fetching {{ transition: opacity {lift}ms {easing}; }} \
             treeexpander.accent-turning > expander, image.accent-chevron.accent-turning, \
             expander-widget > box > title > expander {{ \
               transition: -gtk-icon-transform {lift}ms {easing}; }} ",
            ms = fade::RAMP_MS,
            lift = crate::widgets::FADE_MS,
            easing = crate::widgets::CSS_EASING,
            flash = crate::tree::FLASH_FADE_MS
        );
        let provider = gtk::CssProvider::new();
        // The `tabbar.inline tabbox` pair: a tab bar under the header bar carries its tabs 6 px
        // higher, level with the sidebar's first row (the Git pane's Commit), its height kept so
        // nothing under it moves; one under a split's divider keeps Adwaita's even padding.
        // The `.accent-pane` rules: a line across a tab or a sidebar pane, a rule, a divider
        // between sections or the one a scrolled window draws at an edge with more beyond it,
        // stops 6 px short of the pane's sides, so it never runs into the sidebar's line or a
        // split's divider. A scroller's line is an inset shadow, which a transparent border moves
        // in; a popover's lines are the popover's own.
        // The `magnifier` rule: GTK's text views and entries clip their touch loupe to its own
        // corners, which libadwaita leaves square inside the popover's 15 px ones (ISSUES.md,
        // libadwaita), so they get its radius less its 8 px padding until libadwaita sets one.
        provider.load_from_string(&format!(
            "{fade}.chrome-hidden {{ opacity: 0; }} \
             .chrome-away {{ opacity: {away}; }} \
             .bars-hidden scrolledwindow > undershoot {{ box-shadow: none; \
               background-image: none; }} \
             .accent-pane scrolledwindow > undershoot.top, \
               .accent-pane scrolledwindow > undershoot.bottom {{ \
               border-left: 6px solid transparent; border-right: 6px solid transparent; \
               background-clip: padding-box; }} \
             .accent-pane box.vertical > separator.horizontal, \
               .accent-pane paned.vertical > separator {{ \
               margin-left: 6px; margin-right: 6px; }} \
             .accent-pane popover box.vertical > separator.horizontal {{ \
               margin-left: 0; margin-right: 0; }} \
             .dividers-hidden paned > separator {{ opacity: 0; }} \
             .accent-drop-zone {{ background-color: var(--accent-bg-color); opacity: 0.3; }} \
             .accent-drop-bar {{ background-color: var(--accent-bg-color); border-radius: 2px; }} \
             .accent-drop-tip {{ padding: 6px 12px; border-radius: 9999px; }} \
             .accent-page-strip:drop(active) {{ box-shadow: none; }} \
             .file-tree > row {{ padding: 0; }} \
             .file-tree > row > treeexpander {{ padding: 0 8px; border-radius: 9px; }} \
             .file-tree > row > treeexpander > expander {{ opacity: var(--dim-opacity); }} \
             .file-tree > row > treeexpander.accent-marked {{ \
               background-color: color-mix(in srgb, var(--accent-bg-color) 25%, transparent); }} \
             .file-tree > row > treeexpander {{ \
               box-shadow: inset 0 0 0 2px rgb(from var(--accent-color) r g b / 0); }} \
             .file-tree > row > treeexpander.accent-revealed {{ \
               box-shadow: inset 0 0 0 2px var(--accent-color); transition: none; }} \
             .file-tree label.git-modified {{ color: var(--accent-color); }} \
             .file-tree label.git-added {{ color: {added}; }} \
             .git-actions {{ opacity: 0; }} \
             popover.git-branches button, popover.python-environments button {{ \
               font-weight: normal; }} \
             row:hover .git-actions, row:focus-within .git-actions {{ opacity: 1; }} \
             .accent-row-number {{ opacity: 0; padding-left: 18px; --accent-row-tint: 7%; \
               background-image: linear-gradient(to right, rgb(from currentColor r g b / 0), \
                 color-mix(in srgb, currentColor var(--accent-row-tint), transparent) 12px), \
               linear-gradient(to right, rgb(from var(--view-bg-color) r g b / 0), \
                 var(--view-bg-color) 12px); }} \
             .navigation-sidebar > row:hover .accent-row-number {{ opacity: 1; }} \
             .navigation-sidebar > row:selected:hover .accent-row-number {{ \
               --accent-row-tint: 13%; }} \
             .navigation-sidebar > row:active .accent-row-number {{ --accent-row-tint: 16%; }} \
             .navigation-sidebar > row:selected:active .accent-row-number {{ \
               --accent-row-tint: 19%; }} \
             .accent-page-number {{ padding: 2px 8px; border-radius: 9999px; }} \
             .git-log > row {{ margin-top: 0; margin-bottom: 0; }} \
             .git-ref {{ padding: 0 4px; border-radius: 6px; \
               background-color: color-mix(in srgb, currentColor 10%, transparent); }} \
             .git-ref.head {{ color: var(--accent-color); \
               background-color: color-mix(in srgb, var(--accent-bg-color) 15%, transparent); }} \
             .git-ref.remote {{ opacity: var(--dim-opacity); }} \
             .git-ref.tag {{ background-color: transparent; \
               box-shadow: inset 0 0 0 1px color-mix(in srgb, currentColor 40%, transparent); }} \
             paned.dragging > separator {{ min-width: 3px; min-height: 3px; \
               background-color: var(--border-color); }} \
             paned > separator:hover {{ box-shadow: none; \
               background-color: var(--accent-bg-color); }} \
             .accent-flat, .accent-flat:backdrop, \
               .accent-flat > revealer > box, .accent-flat > revealer > box:backdrop {{ \
               background-color: var(--view-bg-color); }} \
             .accent-flat > revealer > box {{ box-shadow: none; }} \
             tabbar.inline tabbox {{ padding-top: 0; padding-bottom: 12px; }} \
             paned.vertical > :last-child tabbar.inline tabbox {{ \
               padding-top: 6px; padding-bottom: 6px; }} \
             tabbar.accent-idle-pane tabbox:not(.single-tab) tab:selected:not(:hover) {{ \
               background-color: transparent; \
               box-shadow: inset 0 0 0 1px color-mix(in srgb, currentColor 25%, transparent); }} \
             .accent-bar-button {{ min-height: 0; padding: 0 6px; border-radius: 6px; }} \
             .accent-fetching {{ opacity: var(--dim-opacity); }} \
             .accent-strip-button {{ min-width: 0; min-height: 0; padding: 2px; \
               border-radius: 4px; }} \
             .exception-filters check {{ min-width: 12px; min-height: 12px; \
               -gtk-icon-size: 12px; padding: 2px; border-radius: 5px; }} \
             .exception-filters checkbutton {{ border-spacing: 6px; }} \
             box.linked.osd {{ border-radius: 6px; }} \
             .accent-switcher-backdrop {{ \
               background-color: rgb(from var(--shade-color) r g b / calc(alpha * 2)); }} \
             .accent-switcher {{ background-color: var(--dialog-bg-color); \
               color: var(--dialog-fg-color); border-radius: 15px; padding: 6px; \
               box-shadow: 0 0 14px 2px var(--shade-color), 0 0 0 1px var(--border-color); }} \
             .accent-statusbar {{ padding: 6px 12px; }} \
             .accent-toasts toast {{ margin: 0; }} \
             .accent-floating {{ background-color: color-mix(in srgb, var(--window-bg-color) 85%, \
               rgb(from var(--window-fg-color) r g b / 1)); \
               box-shadow: 0 1px 4px var(--shade-color); }} \
             .accent-ring-tool, .accent-ring-hub {{ min-width: 0; min-height: 0; padding: 0; }} \
             .accent-ring-tool:checked {{ background-color: var(--accent-bg-color); \
               color: var(--accent-fg-color); }} \
             .accent-ring-dim:not(:hover):not(:focus-visible) > * {{ \
               opacity: var(--dim-opacity); }} \
             .accent-label-editor {{ box-shadow: 0 0 0 1px var(--accent-bg-color), \
               0 1px 4px var(--shade-color); }} \
             .accent-current-layer {{ box-shadow: inset 3px 0 var(--accent-bg-color); }} \
             button.color > .accent-swatch {{ border-radius: 4px; \
               background-color: var(--view-bg-color); background-image: \
               repeating-linear-gradient(-45deg, \
                 color-mix(in srgb, var(--view-fg-color) 40%, transparent) 0, \
                 color-mix(in srgb, var(--view-fg-color) 40%, transparent) 1.5px, \
                 transparent 1.5px, transparent 5px); }} \
             button.toggle:indeterminate {{ background-image: \
               repeating-linear-gradient(-45deg, \
                 color-mix(in srgb, currentColor 25%, transparent) 0, \
                 color-mix(in srgb, currentColor 25%, transparent) 1.5px, \
                 transparent 1.5px, transparent 5px); }} \
             .accent-section > box > title {{ min-height: 36px; padding: 0 6px; margin: 2px 6px; \
               border-radius: 9px; }} \
             .accent-section > box > title:hover {{ \
               background-color: color-mix(in srgb, currentColor 7%, transparent); }} \
             .accent-section > box > title:active {{ \
               background-color: color-mix(in srgb, currentColor 16%, transparent); }} \
             @media (prefers-contrast: more) {{ .accent-section > box > title:hover, \
               .accent-section > box > title:active {{ box-shadow: inset 0 0 0 1px \
               color-mix(in srgb, currentColor var(--border-opacity), transparent); }} }} \
             .accent-section > box > title > expander:dir(ltr) {{ margin-right: 6px; }} \
             .accent-section > box > title > expander:dir(rtl) {{ margin-left: 6px; }} \
             .accent-unresolved {{ text-decoration-line: underline; \
               text-decoration-color: \
                 color-mix(in srgb, currentColor 25%, var(--view-bg-color)); }} \
             .accent-lone-header > windowhandle > box {{ padding-bottom: 0; }} \
             textview.accent-doc {{ color: var(--view-fg-color); \
               background-color: var(--view-bg-color); }} \
             textview.accent-doc text {{ color: var(--view-fg-color); }} \
             textview.accent-carets text {{ caret-color: transparent; }} \
             textview border gutter {{ background-color: var(--view-bg-color); }} \
             popover.accent-hover {{ font: inherit; }} \
             popover.accent-hover > contents {{ padding: {hover_y}px {hover_x}px; }} \
             popover.magnifier > contents > magnifier {{ border-radius: 7px; }} \
             popover.accent-completion > contents {{ padding: {inset}px; min-width: 240px; }} \
             popover.accent-completion listview {{ background: none; }} \
             popover.accent-completion listview > row {{ margin: 0; min-height: {text}px; \
               padding: {row_y}px {row}px; }} \
             popover.accent-completion .kind, popover.accent-completion .detail {{ \
               opacity: var(--dim-opacity); }} \
             popover.accent-completion .detail {{ margin-left: 12px; }} \
             popover.accent-completion .doc {{ margin: 3px 8px; }} \
             minimap {{ color: var(--view-fg-color); opacity: {map_rest}; }} \
             minimap:hover, minimap:active {{ opacity: 1; }} \
             minimap.chrome-hidden {{ opacity: 0; }} \
             expander {{ -gtk-icon-source: -gtk-icontheme(\"pan-down-symbolic\"); }} \
             expander, image.accent-chevron {{ -gtk-icon-transform: rotate(-90deg); }} \
             expander:dir(rtl), image.accent-chevron:dir(rtl) {{ \
               -gtk-icon-transform: rotate(90deg); }} \
             expander:checked, image.accent-chevron:checked {{ -gtk-icon-transform: none; }}",
            away = fade::FLOOR,
            map_rest = crate::minimap::REST_OPACITY,
            added = crate::diff::css_tint(crate::diff::ADDED_HUE),
            inset = crate::completion::CONTENTS_PADDING,
            row = crate::completion::ROW_PADDING,
            row_y = crate::completion::ROW_PADDING_Y,
            text = crate::completion::ROW_TEXT_MIN,
            hover_x = crate::hover::INSET_X,
            hover_y = crate::hover::INSET_Y,
        ));
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    });
}

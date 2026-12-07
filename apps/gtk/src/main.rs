//! Accent desktop application: GTK4 and libadwaita.
//!
//! [`shell::Shell::command_line`] handles launch forms from `accent --help`. Without a path,
//! the last vault or start screen opens. [`accent_api::Vault`] supplies the indexed tree
//! immediately; background reconciliation and watching report changes as [`Event`]s.

mod actions;
mod askpass;
mod assets;
mod attach;
#[cfg(feature = "bench")]
mod bench;
mod bibliography;
mod build;
mod clipboard;
mod codeblocks;
mod commands;
mod comment;
mod completion;
mod conflict;
mod connect;
mod debug;
mod details;
mod diagnostics;
mod diagram;
mod dialogs;
mod diff;
mod difftab;
mod doc;
mod editor;
mod editors;
mod events;
mod export;
mod fade;
mod fileops;
mod find;
mod fixes;
mod fold;
mod ghost;
mod git;
mod goals;
mod graph;
mod highlight;
mod hover;
mod lang;
mod laser;
mod layout;
mod loading;
mod look;
mod malloc;
mod marks;
mod math;
mod minimap;
mod multicaret;
mod nav;
mod notebook;
mod open;
mod organize;
mod palette;
mod paned;
mod panes;
mod pathfield;
mod pdf;
mod pending;
mod platform;
mod preview;
mod python;
mod recall;
mod reconnect;
mod refer;
mod references;
mod relink;
mod rendered;
mod replace;
mod ring;
mod save;
mod scrollable;
mod search_provider;
mod session;
mod settings;
mod shell;
mod shortcuts;
mod sidebar;
mod signature;
mod start;
mod statusbar;
mod switcher;
mod synctex;
mod templates;
mod terminal;
mod theme;
mod toasts;
mod tree;
mod typing;
mod widgets;
mod wire;
mod work;
mod wrap;
mod zoom;

use accent_api::{Config, Etag, Event, Location, Session, Vault, ssh};
use accent_core::config::{FocusMode, Layout, PdfZoom, ShellPlace};
use accent_core::index::Phase;
use accent_core::markdown::LinkKind;
use actions::{
    ACTIONS, accels_for, install_actions, label_of, menu_button, nav_action, pane_rect,
    primary_menu, tab_menu,
};
use adw::prelude::*;
use build::{build_window, install_document_font};
use doc::{Doc, Kind};
use editor::{Alert, Flavour, Prefs, Tab};
use events::start_events;
use gtk::{gdk, gio, glib, graphene};
use layout::{Collapsed, Presenting};
use open::Opened;
use panes::{Held, Pane, Place, Side, Spot, Zone};
use sourceview5::prelude::BufferExt;
// The widget and the tab kept the names the rest of the window calls them by when
// they moved into `pdf/`.
pub(crate) use pdf as pdfview;
pub(crate) use pdf::tab as pdftab;
use references::{PdfAnchor, char_range, reference_target};
use session::Corpus;
use shell::Shell;
#[cfg(feature = "bench")]
use sourceview5::prelude::ViewExt as _;
use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};
use toasts::Toast;
use wire::{choice_row, wire_pane, wire_tree, wire_window, written_at};
use zoom::{picture_of, stepped_zoom, track_pointer, zoom_on_pinch, zoom_on_wheel};

const APP_ID: &str = "io.github.stroblme.Accent";

/// Full-text hits the sidebar shows; beyond this the list stops being scannable.
const SEARCH_LIMIT: usize = 100;
/// DESIGN.md, Motion: the preview re-renders 300 ms after the last edit, and the status bar's
/// word count is read again on the same beat.
const RENDER: Duration = Duration::from_millis(300);

/// How long after a note changed every open PDF re-queries the links into it: long enough that a
/// burst of watcher events is one query per PDF rather than one per event.
const PDF_LINKS: Duration = Duration::from_millis(300);
/// How often the tree may be re-read while the first index is still running, in microseconds:
/// often enough that a cold start fills in as it goes, rarely enough to stay off the main loop.
const TREE_REPAINT: i64 = 250_000;
/// Save/etag tracing for conflict diagnosis: `RUST_LOG=accent::saves=debug accent <vault>`
/// records expected/written etags and watcher comparisons without unrelated debug output.
const SAVES: &str = "accent::saves";

/// Log startup milestone times with `RUST_LOG=accent=debug accent <vault>` to track
/// window latency without a profiler.
static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

fn ms() -> u128 {
    START
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_millis()
}

fn main() -> glib::ExitCode {
    malloc::tune();
    // Before anything reads a path into GTK's data, which the askpass dialog draws with too.
    #[cfg(target_os = "macos")]
    platform::bundle::setup();
    // ssh spawns accent as its own askpass helper; that process only answers the question.
    if let Some(code) = askpass::maybe_run() {
        return code;
    }
    // The vault's PDF text pass spawns accent to read one PDF; that process only reads it.
    if let Some(code) = accent_core::pdf_text::child() {
        return glib::ExitCode::from(code);
    }
    // And this is the process that spawns both: a Sync over ssh points git's ssh back at this
    // binary, and the pass its pdfium. Handed over rather than found, because the same code runs
    // in `accent-cli serve`, whose binary has neither mode.
    if let Ok(exe) = std::env::current_exe() {
        accent_core::git::set_askpass(exe.clone());
        accent_core::pdf_text::set_reader(exe.clone());
        // So is the `accent-cli` whose `ghost` runs ghost text: the one beside this binary, or
        // the static one in `lib/accent` where there is none, as in the Flatpak, inside whose
        // sandbox it runs, the one server there that is not the host's.
        let cli = Some(exe.with_file_name("accent-cli"))
            .filter(|cli| cli.is_file())
            .or_else(|| accent_api::ssh::server_binary(std::env::consts::ARCH));
        if let Some(cli) = cli {
            accent_api::language::set_cli(cli);
        }
    }
    // draw.io's stencil packs, where `make stencils` puts them: a diagram's library shapes are
    // drawn from there, in an export from the command line too.
    accent_drawio::shapes::library::set_dir(glib::user_data_dir().join("accent/stencils"));
    // `--help` and the like are answered here, never reaching a running instance; so is an
    // export from the command line, `accent-cli mcp`'s pages among them.
    if let Some(code) = export::cli::command(std::env::args_os()) {
        return code;
    }
    // GNOME Shell's search, which D-Bus starts this binary for, never reaches GTK either.
    if let Some(code) = search_provider::command(std::env::args_os()) {
        return code;
    }
    if let Some(code) = shell::local_command_line(std::env::args_os()) {
        return code;
    }
    #[cfg(feature = "termprops")]
    terminal::install_termprops();
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    tracing::debug!(t_ms = ms(), "main");

    let app = adw::Application::builder()
        .application_id(APP_ID)
        // The vault comes from argv, which GApplication would otherwise try to parse itself.
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();
    let config = Config::load();
    let shell = Rc::new(Shell {
        applied: RefCell::new(config.clone()),
        config: Rc::new(RefCell::new(config)),
        config_write: RefCell::new(None),
        config_monitor: RefCell::new(None),
        config_broken: Cell::new(false),
        windows: RefCell::new(Vec::new()),
        start: glib::WeakRef::new(),
        landing: RefCell::new(None),
        apart: RefCell::new(None),
        tree_drag: RefCell::new(None),
        keys: Cell::new((actions::Keys::Tab, false)),
    });
    shell.watch_config();
    // A `[shortcuts]` key naming no action binds nothing, silently — an action that was renamed
    // leaves exactly that behind. Said once per process; there is no migration. A template's
    // command is no table action, and is kept while its template is gone (`templates`).
    for name in shell.config.borrow().shortcuts.keys() {
        let template = templates::template(name).is_some();
        if !template && !ACTIONS.iter().any(|(action, _, _)| action == name) {
            tracing::warn!("shortcut for unknown action {name:?} in config.toml");
        }
    }
    shell.install_app_actions(&app);
    // The primary instance only, before its first window: see `terminal::sweep`.
    app.connect_startup(|_| terminal::sweep());
    app.connect_startup(|_| platform::install());
    // The keyboard moving to another window changes no `focus-widget` — each window keeps its
    // own — so which shell has it is asked again here, of the window that has it now.
    app.connect_active_window_notify({
        let shell = shell.clone();
        move |gtk_app| shell.sync_accels(gtk_app.upcast_ref())
    });
    app.connect_command_line({
        let shell = shell.clone();
        move |gtk_app, command_line| shell.command_line(gtk_app, command_line)
    });
    // The last window has gone, so a preference changed in the second before it would otherwise
    // die with the timer that was to write it. A remote vault closes on a thread of its own, and
    // the process waits for it, or its forwards stay on the lingering master.
    app.connect_shutdown({
        let shell = shell.clone();
        move |_| {
            shell.flush_config();
            accent_api::remote::finish_closing();
        }
    });
    app.run()
}

// ----------------------------------------------------------------------------------- app state

struct App {
    /// Window identity in a cell so saving a named session can replace it.
    key: RefCell<shell::WindowKey>,
    /// The vault this window is on, or `None` for a window opened on a file or on shells instead
    /// of a folder: no index, no watcher, and every tab keyed by an absolute path.
    ///
    /// `Arc`, not `Rc`: the sidebar's search runs its queries on a worker thread.
    vault: Option<Arc<Vault>>,
    /// Weak references to other window states for tab transfers; the shell owns their lifetime.
    shell: std::rc::Weak<Shell>,
    config: Rc<RefCell<Config>>,
    window: adw::ApplicationWindow,
    /// Panes in creation order for iteration; the widget tree under `root` owns their arrangement.
    panes: RefCell<Vec<Rc<Pane>>>,
    /// The pane a note opens into and the one the find bar and the preview follow.
    active_pane: RefCell<Rc<Pane>>,
    /// Every pane's tabs, the one selected most recently first, shared with the panes
    /// (`Pane::touch`): `Ctrl+Tab` walks the window's, a close falls back on its pane's.
    recent: Rc<RefCell<Vec<adw::TabPage>>>,
    /// The order a held `Ctrl+Tab` walks, fixed at its first press, and how far it has walked;
    /// `None` with no chord in flight.
    cycle: RefCell<Option<(Vec<adw::TabPage>, usize)>>,
    /// The card listing [`Self::cycle`] over the window while the chord is held.
    switcher: switcher::Switcher,
    /// Back and forward across the window's documents and panes.
    nav: RefCell<panes::Nav>,
    /// A closed file Back or Forward is opening again: its tab landing is not a jump of its own.
    reopening: RefCell<Option<String>>,
    title: adw::WindowTitle,
    toasts: Rc<toasts::Toasts>,
    /// Toast count for drills checking that repeated events do not duplicate messages.
    #[cfg(feature = "bench")]
    toasted: Cell<usize>,
    /// Persistent reconnect banner for all tabs when a remote vault stops answering.
    /// Use a banner because the disconnected state needs a decision.
    connection: adw::Banner,
    /// Persistent banner once the vault's worker is gone, offering Reload Window.
    unwatched: adw::Banner,
    /// The automatic reconnect that banner counts down to.
    retry: reconnect::Retry,
    /// How far a remote vault has got in coming up, across the top of the document column. Only
    /// a remote vault's window puts it in the layout at all.
    connect: connect::Bar,
    /// The bar along the bottom of the editor column: progress, branch, file type, word count.
    statusbar: statusbar::Bar,
    /// Open tabs in a vector because renames can change their keys.
    docs: RefCell<Vec<Doc>>,
    /// What waits on documents still being opened, by key: see [`pending::Pending`].
    pending: pending::Pending,
    /// Files the reader asked to Open Anyway past the size limit, which every read of them then
    /// takes whole ([`App::read_cap`]).
    whole: RefCell<HashSet<String>>,
    /// The tabs the files of the last launch naming several have landed in so far, each with its
    /// place among them: see [`App::land_in_order`].
    launched: RefCell<Vec<(usize, glib::WeakRef<adw::TabPage>)>>,
    /// The session restore while its tabs are still landing: see [`App::reader_in`].
    restore: RefCell<std::rc::Weak<session::Restore>>,
    /// Set once, after `App` exists, by the sidebar the tree lives in.
    tree: OnceCell<tree::Tree>,
    /// Files / Search / Tags / References over the vault tree.
    sidebar: OnceCell<sidebar::Sidebar>,
    bibliography: OnceCell<Rc<bibliography::Panel>>,
    /// The Git pane, in a vault window whose sidebar has one. Set once, with the sidebar.
    git: OnceCell<Rc<git::Panel>>,
    /// Last applied git/search exclusion set, `None` before refresh. Cache it to avoid
    /// thousands of unchanged `UPDATE`s on every save.
    excluded: RefCell<Option<HashSet<String>>>,
    /// Latest References request; replace pending work as the caret moves to cancel stale queries.
    references: RefCell<Option<glib::JoinHandle<()>>>,
    /// The goals request in flight, replaced the same way.
    goals: RefCell<Option<glib::JoinHandle<()>>>,
    /// The key of the last tab in front the Code pane was for (`App::code_doc`).
    code_tab: RefCell<Option<String>>,
    /// Last Details stat target/answer; `None` while pending or missing (`App::stat_details`).
    details_stat: RefCell<Option<(String, Option<Etag>)>>,
    ops: OnceCell<Rc<fileops::Ops>>,
    /// Built on idle once the window is up, so the first open of Preferences is quick too.
    preferences: OnceCell<settings::Preferences>,
    /// The presented note's preview, created on F5 so text-only startup builds none. Release
    /// after hidden idle and recreate on demand (`preview_idle`). A note's preview tab has its
    /// own (`rendered.rs`).
    preview: RefCell<Option<preview::Preview>>,
    /// The pending release of the preview, from when it went out of sight.
    preview_idle: widgets::Debounce,
    /// Session-only inverted-image keys shared by image tabs and previews.
    inverted_images: Rc<RefCell<HashSet<String>>>,
    /// Diagram keys with Load permission for web images; persisted in session and shared with embeds.
    web_images: Rc<RefCell<HashSet<String>>>,
    /// Breakpoints, kept in the session for the files no tab has open.
    debugger: debug::Debugger,
    /// Whether this window has said that its shells are not held (no `accent-cli` beside it).
    told_unheld: Cell<bool>,
    /// Palette corpus kept warm on a worker so opening it does not wait for a remote round trip.
    corpus: RefCell<Corpus>,
    /// Sidebar on the left, editor column on the right; drag the handle to resize.
    split: gtk::Paned,
    /// The sidebar column itself: hiding the sidebar is hiding this widget.
    sidebar_column: adw::ToolbarView,
    sidebar_header: adw::HeaderBar,
    /// The editor column: presentation mode unreveals its top bars, which is the header. The tab
    /// bars belong to the panes and go with `content`.
    toolbar: adw::ToolbarView,
    header: adw::HeaderBar,
    /// The header's Drawing toggle, shown only over a PDF.
    drawing_button: gtk::ToggleButton,
    /// Undo and Redo beside it, shown as a pair while either has something to walk.
    undo_button: gtk::Button,
    redo_button: gtk::Button,
    /// The tool the ring offers when it comes back.
    tool: Cell<pdfview::Mode>,
    /// Where this window last left the ring, once the reader has moved it. `None` until then,
    /// which leaves each ring free to open in its own corner.
    ring_at: Cell<Option<(f64, f64)>>,
    menu: gtk::MenuButton,
    /// Swaps the pane tree for a placeholder while no note is open (DESIGN.md, States).
    content: gtk::Stack,
    /// Document zoom, applied to every tab and to the preview, never to the chrome.
    zoom: Cell<f64>,
    /// `Some` while presenting, holding what to restore on the way out.
    presenting: Cell<Option<Presenting>>,
    /// Presentation's laser pointer, built the first time `L` puts it up.
    laser: OnceCell<Rc<laser::Laser>>,
    /// `Some` while the window is too narrow for the sidebar (`layout::COLLAPSE`), holding what
    /// widening it puts back, which is also what the session saves.
    collapsed: Cell<Option<Collapsed>>,
    chrome_hidden: Cell<bool>,
    /// Suppress history recording during Back/Forward so the jump cannot clear forward history.
    navigating: Cell<bool>,
    /// Index-ready flag for backlinks, independent of progress-label visibility.
    reconciled: Cell<bool>,
    /// The keys whose bytes are on their way from a host ([`App::local_copy`]). Their count is the
    /// status bar's line meanwhile, so a PDF among them is not yet "Opening the document…".
    fetching: RefCell<HashMap<String, open::Fetching>>,
    /// Pending PDF link rewrites owned by document key so they survive tab closure ([`relink::Relinks`]).
    relinks: RefCell<HashMap<String, Rc<RefCell<relink::Relinks>>>>,
    /// Restore tabs after the first remote connection; prevent subsequent reconnects from duplicating them.
    restored: Cell<bool>,
    /// Whether the close under way is Reload Window's, which opens what this window showed again
    /// once it has gone ([`App::reload`]).
    reloading: Cell<bool>,
    /// Explicit folder-reload requests that need completion toasts; automatic scans remain silent.
    reloads: RefCell<Vec<String>>,
    /// Context-menu target rather than selected tab; clear after closing the menu so
    /// shared palette actions use the active tab.
    menu_page: RefCell<Option<adw::TabPage>>,
    /// The pinned tabs, in whichever panes they are: see [`App::is_pinned`].
    pinned: RefCell<Vec<adw::TabPage>>,
    /// When the tree was last re-read during the first index, from `glib::monotonic_time`.
    tree_painted: Cell<i64>,
    /// The pending post-edit refresh: the preview's re-render and the status bar's word count.
    refresh: widgets::Debounce,
    /// The pending re-query of the note links every open PDF highlights.
    pdf_links: widgets::Debounce,
    /// The pending session write. First-wins ([`widgets::Debounce::call_once`]): a steady stream
    /// of edits must not push the write off indefinitely.
    session: widgets::Debounce,
    /// MRU files and commands for palette ranking; record opens because the index only knows mtimes.
    recent_files: RefCell<Vec<String>>,
    recent_commands: RefCell<Vec<String>>,
    /// The templates that name a target, each a command of its own (`templates`).
    templates: RefCell<Vec<String>>,
    /// Window-captured editor chords; rebuild the controller on rebinding (`actions::fill_captured`).
    captured: gtk::ShortcutController,
}

impl App {
    /// The vault, for everything that needs one. A window without one still edits and saves;
    /// what it cannot do is index, search, link or remember a session.
    fn vault(&self) -> Option<&Arc<Vault>> {
        self.vault.as_ref()
    }

    /// The vault root that keys are relative to.
    ///
    /// ponytail: a window with no vault answers `/`, which is never seen: every key such a window
    /// holds is absolute, and joining an absolute path onto any root gives the path back.
    fn root(&self) -> PathBuf {
        self.vault
            .as_ref()
            .map_or_else(|| PathBuf::from("/"), |v| v.root())
    }

    /// Vault host shown in the subtitle regardless of active tab; empty for local files.
    fn host(&self) -> String {
        self.vault()
            .and_then(|v| v.remote().map(|r| r.url().host.clone()))
            .unwrap_or_default()
    }

    /// Whether `key` belongs to the remote host; loose tabs stay local even in a remote-vault window.
    fn on_host(&self, key: &str) -> bool {
        (!doc::is_loose_key(key) || doc::host_file_path(key).is_some())
            && self.vault().is_some_and(|v| v.is_remote())
    }

    /// Whether the remote vault is connecting or disconnected; retry pending reads on `Event::Connected`.
    fn offline(&self) -> bool {
        self.vault()
            .and_then(|v| v.remote())
            .is_some_and(|r| r.state() != accent_api::remote::State::Connected)
    }

    /// Preserve tab buffers during disconnection; unsaved edits live there, and save failures show toasts.
    fn show_connection_banner(&self, why: &str) {
        self.connection.set_title(why);
        self.connection.set_button_label(Some("Reconnect"));
        self.connection.set_revealed(true);
    }

    fn hide_connection_banner(&self) {
        self.connection.set_revealed(false);
    }

    /// Say why something needs a folder open, for the actions that do — a folder on this machine,
    /// for the few that write next to a file rather than through the vault.
    fn needs_vault(&self, what: &str) {
        self.toast(&format!("Open a local folder to {what}"));
    }

    fn toast(&self, text: &str) {
        self.add_toast(Toast::new(text));
    }

    /// A [`toast`](Self::toast) with a button on it, which runs `act` when pressed.
    fn toast_with(&self, text: &str, button: &str, act: impl Fn() + 'static) {
        self.add_toast(Toast::new(text).button(button, act));
    }

    fn add_toast(&self, toast: Toast) {
        #[cfg(feature = "bench")]
        self.toasted.set(self.toasted.get() + 1);
        self.toasts.add(toast);
    }

    /// Show a failure as `Cannot <what>: <why>`; multiline explanations belong in dialogs.
    fn cannot(&self, what: &str, why: impl std::fmt::Display) {
        self.toast(&format!("Cannot {what}: {why:#}"));
    }

    /// Shared vault file operations for tree, tab menus and palette; `None` in standalone-file windows.
    fn ops(&self) -> Option<&Rc<fileops::Ops>> {
        self.ops.get()
    }

    /// The file operations, or a toast saying why there are none.
    fn need_ops(&self, what: &str) -> Option<&Rc<fileops::Ops>> {
        let ops = self.ops();
        if ops.is_none() {
            self.needs_vault(what);
        }
        ops
    }

    /// Active text tab for buffer operations; other document kinds leave these actions inactive.
    fn active(&self) -> Option<Rc<Tab>> {
        self.active_doc()?.tab().cloned()
    }

    /// What the active tab is showing, which the drills ask after.
    #[cfg(feature = "bench")]
    fn active_key(&self) -> Option<String> {
        Some(self.active_doc()?.key())
    }

    fn active_doc(&self) -> Option<Doc> {
        self.doc_of(&self.pane())
    }

    /// Document in `pane`, independently of active-pane state, for its own find bar.
    fn doc_of(&self, pane: &Pane) -> Option<Doc> {
        self.doc_for_page(&pane.tabs.selected_page()?)
    }

    fn tab_of(&self, pane: &Pane) -> Option<Rc<Tab>> {
        self.doc_of(pane)?.tab().cloned()
    }

    fn pdf_of(&self, pane: &Pane) -> Option<Rc<pdftab::PdfTab>> {
        self.doc_of(pane)?.pdf().cloned()
    }

    /// Retarget Find to the pane's document; hide it over shells because VTE owns their scrollback.
    fn retarget_find(&self, pane: &Pane) {
        pane.find.retarget(self.tab_of(pane), self.finder_of(pane));
        let graph = self.graph_of(pane);
        if self.notebook_of(pane).is_some() || self.rendered_in(pane).is_some() || graph.is_some() {
            pane.find.research();
        }
        // A query its pane's bar was put away on while another tab was in front leaves it whole.
        if let Some(graph) = graph.filter(|_| !pane.find.is_open()) {
            graph.find_clear();
        }
        if self.shows_shell(pane) {
            pane.find.close();
        }
    }

    /// The text `pane`'s find bar searches: the column of its document the keyboard is in, a
    /// comparison's read-only one included (user decision 2026-11-06), or the document's own.
    fn finder_of(&self, pane: &Pane) -> Option<Rc<editor::Finder>> {
        let focused = self.focused().and_downcast::<sourceview5::View>();
        self.doc_of(pane)?.finder(focused.as_ref())
    }

    /// Whether what `pane` is showing is a shell, which is the one document neither find nor go
    /// to line can address: vte keeps its own scrollback and counts no lines of ours.
    fn shows_shell(&self, pane: &Pane) -> bool {
        self.doc_of(pane)
            .is_some_and(|doc| doc.terminal().is_some())
    }

    /// Open Find in the active pane, preserving other panes' queries; ignore shells.
    fn open_find(&self, mode: find::Mode) {
        let pane = self.pane();
        if self.shows_shell(&pane) {
            return;
        }
        pane.find.open(mode);
    }

    fn doc_for_page(&self, page: &adw::TabPage) -> Option<Doc> {
        self.docs
            .borrow()
            .iter()
            .find(|d| d.page() == page)
            .cloned()
    }

    fn doc_for(&self, key: &str) -> Option<Doc> {
        self.docs.borrow().iter().find(|d| d.key() == key).cloned()
    }

    /// The key `path` opens under in this window: vault-relative inside the vault, absolute
    /// outside it, which is what a file from another window's vault always is. A remote vault's
    /// root is a path on its host, so a file of this machine is never inside it.
    fn key_for(&self, path: &Path) -> String {
        self.vault()
            .filter(|vault| !vault.is_remote())
            .and_then(|vault| path.strip_prefix(vault.root()).ok())
            .and_then(Path::to_str)
            .map(str::to_string)
            .unwrap_or_else(|| path.to_string_lossy().into_owned())
    }

    fn tab_for(&self, rel: &str) -> Option<Rc<Tab>> {
        self.doc_for(rel)?.tab().cloned()
    }

    fn is_active(&self, tab: &Rc<Tab>) -> bool {
        self.active().is_some_and(|a| Rc::ptr_eq(&a, tab))
    }

    /// Clone tab handles before callbacks so reentry into `open` cannot conflict with a live borrow.
    fn open_tabs(&self) -> Vec<Rc<Tab>> {
        self.docs
            .borrow()
            .iter()
            .filter_map(|d| d.tab().cloned())
            .collect()
    }

    /// Every open document, cloned out for the same reason as [`App::open_tabs`].
    fn docs(&self) -> Vec<Doc> {
        self.docs.borrow().clone()
    }

    /// The open documents of one kind, cloned out likewise.
    fn pdfs(&self) -> Vec<Rc<pdftab::PdfTab>> {
        self.docs
            .borrow()
            .iter()
            .filter_map(|d| d.pdf().cloned())
            .collect()
    }

    fn images(&self) -> Vec<Rc<doc::Viewer>> {
        self.docs
            .borrow()
            .iter()
            .filter_map(|d| match d {
                Doc::Image(image) => Some(image.clone()),
                _ => None,
            })
            .collect()
    }

    fn diffs(&self) -> Vec<Rc<difftab::DiffTab>> {
        self.docs
            .borrow()
            .iter()
            .filter_map(|d| d.diff().cloned())
            .collect()
    }

    fn terminals(&self) -> Vec<Rc<terminal::Term>> {
        self.docs
            .borrow()
            .iter()
            .filter_map(|d| d.terminal().cloned())
            .collect()
    }

    /// Keep the window subtitle, the Info pane and the preview in step with the active tab.
    fn sync_active(self: &Rc<Self>) {
        self.sync_bibliography();
        self.sync_window_title();
        self.sync_terminal_git();
        self.retarget_find(&self.pane());
        // F5 presents whatever comes to the front as it presented the tab it began on: a held
        // `Ctrl+Tab` steps through the presented pane's tabs.
        if self.presenting.get().is_some() {
            self.lay_out();
        }
        // The header's Drawing toggle follows the tab in front, and so do SyncTeX's two commands
        // and Invert Image Colours.
        self.sync_drawing();
        self.sync_synctex(self.active_doc());
        self.sync_image_invert();
        self.sync_graphs();
        self.sync_graph_actions();
        // The tree's selection follows the tab in front, so the sidebar says which file is open
        // rather than which row the pointer last crossed. A diff, a terminal and a file from
        // outside the vault have no row to point at, and clear it.
        if let Some(tree) = self.tree.get() {
            let open = self.active_doc().and_then(|doc| doc.file());
            tree.set_active(open.filter(|key| !doc::is_loose_key(key)).as_deref());
        }
        self.sync_info();
        self.sync_code_pane();
        let Some(doc) = self.active_doc() else {
            self.title.set_subtitle("");
            self.refresh_references();
            // The bar speaks for the tab in front, so with none it says nothing: the last
            // document's "Markdown · 2 words" used to stay under an empty document column,
            // because this path returned before either readout was asked again. The Outline
            // pane is the same: a closed PDF left its bookmarks or its thumbnail strip in the
            // sidebar, and `sync_outline` already says "No Outline" for no
            // document at all. So are the progress slot, where a PDF closed while it was still
            // opening left "Opening the document…", and the presented preview, which kept the last
            // note.
            self.sync_status();
            self.sync_outline();
            self.sync_properties();
            self.sync_applicable();
            self.sync_opening();
            self.refresh_zoom();
            self.clear_preview();
            return;
        };
        self.stat_details();
        // A diff is not a file: it is no note anyone opened, and its key names a comparison
        // rather than a path, so the subtitle says what the tab is called instead. A shell says
        // where it is running, which is VTE's own answer rather than the tab's label; a terminal
        // editor names its file, as a text tab does.
        match doc.file() {
            None => self.title.set_subtitle(&match doc.terminal() {
                Some(term) => term.subtitle(),
                None => doc.page().title().to_string(),
            }),
            Some(key) => {
                if doc::host_file_path(&key).is_none() {
                    self.file_used(&key);
                }
                // The title above names the host on a remote vault, so the path needs no more.
                self.title.set_subtitle(&match doc::is_loose_key(&key) {
                    true => doc::host_file_path(&key)
                        .map(str::to_string)
                        .unwrap_or_else(|| fileops::display_path(&self.root(), &key)),
                    false => key.clone(),
                });
            }
        }
        // The preview is about notes. A source file, an image or a status page leaves it empty
        // rather than showing the last note's, and F5 presents each as it is.
        let note = doc.tab().filter(|t| t.flavour().is_note()).cloned();
        self.refresh_references();
        self.sync_status();
        self.sync_outline();
        self.sync_properties();
        // Every command as it applies to the tab now in front, after the Code and Properties
        // panes, which some act on or show.
        self.sync_applicable();
        self.sync_opening();
        self.refresh_zoom();
        match note {
            Some(tab) => self.render(&tab),
            // Nothing here is markdown, so the preview shows nothing rather than the last note
            // it happened to be given.
            None => self.clear_preview(),
        }
    }

    /// A window of documents with no vault is told apart in the switcher by the file in front, as a
    /// vault's window is by its vault: several of them would otherwise all read "Accent".
    fn sync_window_title(&self) {
        use shell::{Loose, WindowKey};
        if !matches!(
            *self.key.borrow(),
            WindowKey::Loose(Loose::Documents | Loose::Apart)
        ) {
            return;
        }
        let file = self.active_doc().filter(|doc| !doc.is_transient());
        let name = file
            .as_ref()
            .map(|doc| doc::file_name(&doc.key()).to_owned());
        self.window
            .set_title(Some(name.as_deref().unwrap_or("Accent")));
    }

    /// Select Info sections by active document: file details, note tags, shell details or an empty state.
    fn sync_info(&self) {
        let Some(sidebar) = self.sidebar.get() else {
            return;
        };
        let doc = self.side_doc();
        let key = doc.as_ref().map(Doc::key).unwrap_or_default();
        // A terminal editor's tab stands for its file, whose links it shows as a text tab does.
        let file = doc.as_ref().is_some_and(|doc| doc.file().is_some());
        let shell = !file && matches!(doc, Some(Doc::Terminal(_)));
        let note = doc.as_ref().and_then(rendered::Note::of).is_some();
        sidebar.sync_info(&key, file, shell, note);
    }

    fn clear_preview(&self) {
        if let Some(preview) = self.preview.borrow().as_ref() {
            preview.render("", "");
        }
    }

    /// Fill the Outline pane from the active tab: a note's headings, or a sentence saying why
    /// there are none.
    fn sync_outline(self: &Rc<Self>) {
        let Some(sidebar) = self.sidebar.get() else {
            return;
        };
        let Some(doc) = self.side_doc() else {
            return sidebar.set_outline(None);
        };
        // A PDF's outline is its bookmarks, with the page thumbnails under them, or the
        // thumbnails alone where it has neither bookmarks nor comments.
        if let Some(pdf) = doc.pdf() {
            // Still being opened on the render thread, so there is nothing to say yet and the
            // thumbnails alone would be a guess; or it never opened, and has no pages to list.
            if pdf.page_count() == 0 {
                let (title, body) = match pdf.opening() {
                    true => ("Opening…", "Reading the document."),
                    false => ("No Outline", "This PDF could not be opened."),
                };
                return sidebar.set_outline(Some(&sidebar::outline_note(title, body)));
            }
            // A bookmark's row goes where it leads, a comment's to the comment, which it pins.
            let outline = pdf.outline();
            let mut rows: Vec<(sidebar::Line, pdftab::Row)> = outline
                .iter()
                .enumerate()
                .map(|(at, entry)| {
                    let line = sidebar::Line::new(entry.depth as u8 + 1, entry.title.clone());
                    (line, pdftab::Row::Bookmark(at))
                })
                .collect();
            rows.extend(pdf.comment_rows());
            if rows.is_empty() {
                return sidebar.set_outline_strip(&pdf.thumbnails());
            }
            let jump = self.side_jump(glib::clone!(
                #[weak]
                pdf,
                move |row| pdf.go_to_row(row)
            ));
            // A bookmark shows the page it leads to here; a comment's rows are under their page's.
            let pages: Vec<Option<usize>> = outline.iter().map(|entry| entry.page).collect();
            let number = move |row| match row {
                pdftab::Row::Bookmark(at) => pages.get(at).copied().flatten().map(|p| p + 1),
                pdftab::Row::Page(_) | pdftab::Row::Comment(..) => None,
            };
            sidebar.set_outline_rows(&doc.key(), &rows, jump, number, Some(&pdf.thumbnails()));
            // The bookmarks are new, or a page edit moved them: either way the one the page being
            // read is under may be another.
            return self.follow_outline();
        }
        // A diagram's outline is its pages, as a PDF's is its bookmarks, with their thumbnails
        // under them.
        if let Some(d) = doc.diagram() {
            let rows: Vec<(sidebar::Line, usize)> = d
                .page_names()
                .into_iter()
                .enumerate()
                .map(|(i, name)| (sidebar::Line::new(1, name), i))
                .collect();
            let jump = self.side_jump(glib::clone!(
                #[weak]
                d,
                move |page| d.goto_page(page)
            ));
            let number = |page: usize| Some(page + 1);
            sidebar.set_outline_rows(&doc.key(), &rows, jump, number, Some(&d.thumbnails()));
            return self.follow_outline();
        }
        // A notebook's is its markdown cells' headings.
        if let Some(nb) = doc.notebook() {
            let rows: Vec<_> = nb
                .outline()
                .into_iter()
                .map(|(level, text, at)| (sidebar::Line::new(level, text), at))
                .collect();
            if rows.is_empty() {
                let body = "Add headings to Markdown cells to build an outline.";
                let none = sidebar::outline_note("No Headings", body);
                return sidebar.set_outline(Some(&none));
            }
            let jump = self.side_jump(glib::clone!(
                #[weak(rename_to = app)]
                self,
                #[weak]
                nb,
                move |at| app.notebook_outline_jump(&nb, at)
            ));
            // A heading's place is a cell and a character in it, which no single number says.
            if sidebar.set_outline_rows(&doc.key(), &rows, jump, |_| None, None) {
                self.follow_outline();
            }
            return;
        }
        // A terminal editor's is its file's, as last saved.
        if let Some(term) = doc.terminal().filter(|term| term.file().is_some()) {
            return self.outline_saved(sidebar, term);
        }
        let Some(tab) = doc.tab() else {
            // A shell and a comparison are no file, and take the pane's own "Open a file…".
            let none = match doc {
                Doc::Image(_) => Some("An image has no headings or bookmarks."),
                Doc::Status(_) | Doc::Loading(_) => Some("This file has nothing to outline."),
                _ => None,
            };
            let note = none.map(|body| sidebar::outline_note("No Outline", body));
            return sidebar.set_outline(note.as_ref());
        };
        // The same list whatever the tab holds: a note's headings and a source file's functions
        // are both what the language layer calls symbols.
        let rows = tab.lang.outline();
        if rows.is_empty() {
            let language = tab.language().unwrap_or_else(|| "this file".to_string());
            let (title, body) = match tab.lang.support().and_then(|s| s.missing.clone()) {
                Some(_) => (
                    "No Language Server",
                    format!("Symbols need a language server for {language}."),
                ),
                None if tab.flavour().is_note() => (
                    "No Headings",
                    "Add headings to build an outline.".to_string(),
                ),
                None => ("No Symbols", "No symbols found in this file.".to_string()),
            };
            return sidebar.set_outline(Some(&sidebar::outline_note(title, &body)));
        }
        let rows: Vec<_> = rows
            .into_iter()
            .map(|(level, text, at)| (sidebar::Line::new(level, text), at))
            .collect();
        let fresh = sidebar.set_outline_rows(
            &doc.key(),
            &rows,
            self.side_jump(glib::clone!(
                #[weak(rename_to = app)]
                self,
                #[weak]
                tab,
                move |at| app.outline_jump(&rendered::Note::Tab(tab), at)
            )),
            sidebar::line_number,
            None,
        );
        // A new list opens on the caret's section, and a refill catches up with a caret moved
        // since the last edit, which was followed against the rows of the text before it. One
        // refilled after an edit stays as it was.
        if fresh || tab.caret_moved() {
            self.follow_outline();
        }
    }

    /// Whether Outline already shows No Language Server for `tab`, so Go to Definition
    /// can avoid a duplicate message. Match [`App::sync_outline`]'s empty/missing-server state.
    fn outline_says_missing(&self, tab: &Rc<Tab>) -> bool {
        self.sidebar_column.is_visible()
            && self.sidebar.get().is_some_and(|s| s.is_showing("outline"))
            && self.is_active(tab)
            && tab.lang.outline().is_empty()
    }

    /// Follow the caret's heading/symbol, PDF bookmark, diagram page or notebook heading and
    /// scroll it into view. Skip hidden Outline; showing it catches up.
    fn follow_outline(&self) {
        let Some(sidebar) = self.sidebar.get() else {
            return;
        };
        if !self.sidebar_column.is_visible() || !sidebar.is_showing("outline") {
            return;
        }
        let tab = match self.side_doc() {
            Some(Doc::Text(tab)) => tab,
            // Above the first bookmark the list goes back to its top, as above a note's first
            // heading.
            Some(Doc::Pdf(pdf)) => {
                let row = pdf.bookmark_row();
                return sidebar.follow_outline(&pdf.key(), row, row.or(Some(0)));
            }
            Some(Doc::Diagram(d)) => {
                let row = Some(d.page_index());
                return sidebar.follow_outline(&d.key(), row, row);
            }
            Some(Doc::Notebook(nb)) => {
                let (row, above) = nb.outline_row();
                return sidebar.follow_outline(&nb.key(), row, row.or(above.then_some(0)));
            }
            _ => return,
        };
        let line = lang::pos_of(&tab.buffer.iter_at_mark(&tab.buffer.get_insert())).line;
        let row = tab.lang.outline_row(line);
        // Above the first heading nothing is selected and the list goes back to its top, rather
        // than showing a part of the file the caret is not in. A gap between two functions keeps
        // the list where it is, or it would jump to the top and back as the caret crossed one.
        let shown = row.or(tab.lang.above_outline(line).then_some(0));
        sidebar.follow_outline(&tab.rel(), row, shown);
    }

    /// The file's own facts in the status bar: what it is, whether it is saved, and its one
    /// count — a note's words, a code tab's diagnostics, a PDF's page.
    fn sync_status(&self) {
        let doc = self.active_doc();
        let (kind, facts) = match &doc {
            Some(Doc::Text(tab)) => match tab.flavour() {
                editor::Flavour::Note(syntax) => (
                    Some(match syntax {
                        accent_core::note::Syntax::Markdown => "Markdown".to_string(),
                        accent_core::note::Syntax::Org => "Org".to_string(),
                    }),
                    Some(statusbar::words_label(tab.words())),
                ),
                // A code tab counts what is wrong with it instead: words are a prose fact.
                editor::Flavour::Code => (
                    Some(statusbar::code_label(
                        tab.language().as_deref(),
                        &tab.encoding_label(),
                    )),
                    diagnostics::counts(&tab.diagnostics()),
                ),
                editor::Flavour::Csv(delim) => (
                    Some(statusbar::code_label(
                        Some(if delim == Some(b'\t') { "TSV" } else { "CSV" }),
                        &tab.encoding_label(),
                    )),
                    None,
                ),
            },
            // Where the reader is, in the slot a note fills with its word count — and what the
            // pointer is doing to the page, while it is doing anything but reading.
            Some(Doc::Pdf(pdf)) => {
                let facts = match (pdf.page_label(), pdf.mode_label()) {
                    (Some(page), Some(mode)) => Some(format!("{page} · {mode}")),
                    (page, mode) => page.or_else(|| mode.map(str::to_string)),
                };
                (Some("PDF".to_string()), facts)
            }
            Some(Doc::Diagram(d)) => (Some("Diagram".to_string()), d.facts()),
            // A notebook's cells, and after them what is wrong with its code, in every cell.
            Some(Doc::Notebook(n)) => (
                Some(n.kind_label()),
                Some(match n.diagnostics_counts() {
                    Some(counts) => format!("{} · {counts}", n.facts()),
                    None => n.facts(),
                }),
            ),
            Some(Doc::Image(_)) => (Some("Image".to_string()), None),
            Some(Doc::Terminal(_)) => (Some("Terminal".to_string()), None),
            Some(Doc::Rendered(_)) => (Some("Preview".to_string()), None),
            Some(Doc::Graph(g)) => (Some("Graph".to_string()), Some(g.facts())),
            Some(Doc::Status(_) | Doc::Loading(_)) | Some(Doc::Diff(_)) | None => (None, None),
        };
        self.statusbar.set_kind(kind.as_deref());
        let starting = doc
            .as_ref()
            .and_then(Doc::language_document)
            .and_then(|doc| doc.starting());
        self.statusbar.set_starting(starting.as_deref());
        self.statusbar
            .set_checking(self.active().and_then(|tab| tab.lang.checking.get()));
        self.statusbar
            .set_front(self.active().map(|tab| tab.rel()).as_deref());
        // The count of what is wrong with a document is also the switch that keeps it out of the
        // text, and a PDF's page count opens the page commands for that page; every other count
        // is a readout with nothing to press.
        let hidden = match &doc {
            Some(Doc::Text(tab)) if tab.flavour() == editor::Flavour::Code && facts.is_some() => {
                Some(tab.diagnostics_hidden())
            }
            Some(Doc::Notebook(n)) if n.diagnostics_counts().is_some() => {
                Some(n.diagnostics_hidden())
            }
            _ => None,
        };
        let press = match (&doc, hidden) {
            (_, Some(true)) => Some("Show these in the text"),
            (_, Some(false)) => Some("Hide these in the text; the pointer still shows them"),
            (Some(Doc::Pdf(pdf)), None) if pdf.page_count() > 0 => Some("Add or delete a page"),
            (Some(Doc::Diagram(_)), None) => Some("Go to, add or delete a page"),
            _ => None,
        };
        self.statusbar.set_facts(facts.as_deref(), press);
        // Only a text tab has a buffer that can be ahead of the disk; the dot is the tab's own,
        // so one symbol means "unsaved" in both places.
        self.statusbar.set_unsaved(match &doc {
            Some(Doc::Text(t)) => t.save.modified.get(),
            Some(Doc::Diagram(d)) => d.save.modified.get(),
            Some(Doc::Notebook(n)) => n.save.modified.get(),
            _ => false,
        });
        self.sync_selection();
        self.sync_branch();
        self.sync_details();
    }

    /// The status bar's count of what is selected in the text tab in front, or nothing where
    /// nothing is.
    fn sync_selection(&self) {
        let chars = match self.active_doc() {
            Some(Doc::Text(tab)) => tab.selected_chars(),
            _ => 0,
        };
        let text = (chars > 0).then(|| statusbar::characters_label(chars));
        self.statusbar.set_selected(text.as_deref());
    }

    /// Restyle custom-painted content after theme or accent changes, before the next paint.
    ///
    /// AdwStyleManager notifies before installing new CSS, so synchronous colour reads still
    /// see the old theme. An idle can be too late for the next frame. Use its layout phase,
    /// after style validation and before paint; fall back to an idle when no frame clock exists.
    fn restyle_all(self: &Rc<Self>) {
        let app = Rc::downgrade(self);
        let restyle = move || {
            if let Some(app) = app.upgrade() {
                app.restyle_now();
            }
        };
        let Some(clock) = self.window.frame_clock() else {
            glib::idle_add_local_once(restyle);
            return;
        };
        // After the window's handler, which is the one that validates the style.
        let handler = Rc::new(RefCell::new(None));
        let id = clock.connect_local("layout", true, {
            let handler = handler.clone();
            move |values| {
                if let (Some(id), Ok(clock)) = (handler.take(), values[0].get::<gdk::FrameClock>())
                {
                    clock.disconnect(id);
                }
                restyle();
                None
            }
        });
        handler.replace(Some(id));
        clock.request_phase(gdk::FrameClockPhase::LAYOUT);
    }

    /// Restyle after the CSS cascade settles; deferral stays in [`App::restyle_all`].
    fn restyle_now(self: &Rc<Self>) {
        for tab in self.open_tabs() {
            tab.restyle();
        }
        for diff in self.diffs() {
            diff.restyle();
        }
        self.recolour_files();
        for term in self.terminals() {
            term.restyle();
        }
        self.restyle_graphs();
    }

    /// Apply theme/Preferences recolouring to file tabs and preview; used by restyling and kind toggles.
    fn recolour_files(self: &Rc<Self>) {
        // A PDF is rendered in the theme's colours rather than recoloured, so this is a re-render
        // of whatever is on screen.
        for pdf in self.pdfs() {
            pdf.restyle();
        }
        // A diagram is painted through the theme's colours, so this is a repaint.
        for diagram in self.diagrams() {
            diagram.restyle();
        }
        // A notebook's editors take the new scheme, and its pictures are recoloured again, those
        // of its preview tab's view too.
        for notebook in self.notebooks().iter().chain(&self.notebook_viewers()) {
            notebook.restyle();
        }
        // An image is recoloured again from the texture it was read to.
        for image in self.images() {
            self.show_image(&image, None);
        }
        // A note's pictures are drawn in the look, so a new one recolours them.
        let mut look = false;
        self.each_preview(|p| look |= p.restyle());
        if look {
            self.reshow_preview_images();
        }
    }

    /// What a launch names after the window's key: a note in a vault's window, and in a terminal
    /// session's where to open another shell.
    fn open_named(self: &Rc<Self>, named: &str) {
        let session = matches!(*self.key.borrow(), shell::WindowKey::Terminal(_));
        match session {
            true => self.open_terminal_named(named),
            false => self.open_path(named),
        }
    }

    /// A shell where a launch said: on a host for an `ssh://` address, and otherwise in the
    /// directory here that `at` names.
    fn open_terminal_named(self: &Rc<Self>, at: &str) {
        match ssh::parse(at) {
            Ok(url) => self.open_remote_terminal(url),
            Err(_) => self.open_terminal_at(Some(PathBuf::from(at))),
        }
    }

    /// Open a shell in the active pane at the vault root, or home without a vault.
    fn open_terminal(self: &Rc<Self>) {
        self.open_terminal_at(None);
    }

    /// Open at the explicit `accent --terminal <dir>` directory; ordinary New Terminal uses the vault root.
    fn open_terminal_at(self: &Rc<Self>, cwd: Option<PathBuf>) {
        // A remote vault's shell opens on the remote, unless the caller named a directory here:
        // `accent --terminal <dir>` means this machine whatever window it lands in.
        if cwd.is_none()
            && let Some(remote) = self.vault().and_then(|v| v.remote())
        {
            return self.open_remote_terminal(remote.url().clone());
        }
        let cwd = cwd.unwrap_or_else(|| match self.vault() {
            Some(vault) => vault.root(),
            None => glib::home_dir(),
        });
        self.open_shell(
            terminal::new_key(),
            terminal::Shell::Local(cwd),
            Opened::Kept,
        );
    }

    /// Open in Terminal on a folder row: a shell in the vault's folder `rel`, on the host for a
    /// remote vault, as New Terminal opens one at the root.
    fn open_terminal_in(self: &Rc<Self>, rel: &str) {
        let Some(vault) = self.vault() else { return };
        let dir = vault.root().join(rel);
        match vault.remote() {
            Some(remote) => {
                let mut at = remote.url().clone();
                at.path = dir;
                self.open_remote_terminal(at);
            }
            None => self.open_terminal_at(Some(dir)),
        }
    }

    /// A shell on the host `at` names, in its path.
    fn open_remote_terminal(self: &Rc<Self>, at: ssh::Url) {
        let key = terminal::new_key();
        match self.remote_shell(at) {
            Ok(shell) => self.open_shell(key, shell, Opened::Kept),
            Err(why) => self.cannot("open a terminal on the host", why),
        }
    }

    /// Show the host/path form, prefilled from the active remote shell or remote vault.
    fn choose_remote_terminal(self: &Rc<Self>) {
        let at = match self.active_doc() {
            Some(Doc::Terminal(term)) => term.at().and_then(|at| ssh::parse(&at).ok()),
            _ => None,
        }
        .or_else(|| {
            let remote = self.vault().and_then(|v| v.remote());
            remote.map(|r| r.url().clone())
        });
        let recent = self.config.borrow().recent_vaults.clone();
        start::connect_dialog(
            &self.window,
            at.as_ref(),
            &recent,
            "New Remote Terminal",
            "Open",
            glib::clone!(
                #[weak(rename_to = app)]
                self,
                move |address| {
                    // The form only hands over an address that parses.
                    if let Ok(at) = ssh::parse(&address) {
                        app.open_remote_terminal(at);
                    }
                }
            ),
        );
    }

    /// Open held shell `key` on `at`, reusing the vault master on the same host or a host-specific master.
    fn remote_shell(&self, at: ssh::Url) -> Result<terminal::Shell, String> {
        let link = match self.vault().and_then(|v| v.remote()) {
            Some(remote) if remote.url().authority() == at.authority() => remote.url().clone(),
            _ => accent_api::link::host(&at),
        };
        terminal::Shell::remote(at, link)
    }

    /// Put back a shell the session remembers, in its own pane, where it last was: its directory,
    /// or home when that has gone since, and on a host the path it was opened at. One that ran a
    /// command of the user's is taken up only if the command still runs, and a terminal editor
    /// comes back with its editor.
    fn restore_shell(self: &Rc<Self>, key: &str, place: Option<&ShellPlace>) {
        let at = place.map_or("", |p| p.at.as_str());
        let shell = match ssh::is_remote(at) {
            true => match ssh::parse(at)
                .map_err(|e| e.to_string())
                .and_then(|url| self.remote_shell(url))
            {
                Ok(shell) => shell,
                Err(why) => return self.cannot("put back a shell on the host", why),
            },
            false => terminal::Shell::Local(
                Some(PathBuf::from(at))
                    .filter(|dir| dir.is_dir())
                    .unwrap_or_else(glib::home_dir),
            ),
        };
        if let Some(edits) = place.and_then(|p| p.edits.clone()) {
            return self.restore_editor(key, shell, edits);
        }
        let run = place
            .and_then(|p| p.command.clone())
            .map(terminal::Run::resume);
        self.open_term(key.to_string(), shell, Opened::Restored, None, run);
    }

    /// Shared shell opener; restored shells use their saved pane without taking focus or replacing its active tab.
    fn open_shell(self: &Rc<Self>, key: String, shell: terminal::Shell, how: Opened) {
        self.open_shell_at(key, shell, how, None);
    }

    /// [`open_shell`](Self::open_shell) at a place in a pane's bar rather than at the end of the
    /// pane the key goes to.
    fn open_shell_at(
        self: &Rc<Self>,
        key: String,
        shell: terminal::Shell,
        how: Opened,
        at: Option<(Rc<Pane>, i32)>,
    ) {
        self.open_term(key, shell, how, at, None);
    }

    /// [`open_shell_at`](Self::open_shell_at) for a shell that may run one of the user's
    /// commands, `run`, in place of its prompt.
    fn open_term(
        self: &Rc<Self>,
        key: String,
        shell: terminal::Shell,
        how: Opened,
        at: Option<(Rc<Pane>, i32)>,
        run: Option<terminal::Run>,
    ) {
        let term = self.wire_term(key, shell, how, at, run);
        let view = term.view.clone();
        self.select_new_page(&term.page, how);
        if how == Opened::Restored {
            return;
        }
        // The terminal itself, not the scroller around it: focus on the wrapper leaves the shell
        // unable to hear a keystroke, which is a terminal you have to click before you can type
        // in. From an idle, because the page has only just been selected and the widget it holds
        // is not on screen to take focus until the frame it was added in is done.
        glib::idle_add_local_once(move || {
            view.grab_focus();
        });
    }

    /// A shell's tab, opened and wired into the window, not yet selected: what a shell and a
    /// terminal editor (`editors.rs`) share.
    fn wire_term(
        self: &Rc<Self>,
        key: String,
        shell: terminal::Shell,
        how: Opened,
        at: Option<(Rc<Pane>, i32)>,
        run: Option<terminal::Run>,
    ) -> Rc<terminal::Term> {
        use vte4::TerminalExt as _;
        // Said once per window, the first time a shell here could have been held and was not.
        // The Flatpak ships accent-cli, so there it means host commands were revoked.
        if matches!(shell, terminal::Shell::Local(_))
            && terminal::cli().is_none()
            && !self.told_unheld.replace(true)
        {
            self.toast(match Path::new("/.flatpak-info").exists() {
                true => "Host access unavailable. Terminals will not persist",
                false => "Install accent-cli to keep terminals running after Accent exits",
            });
        }
        let (tabs, at) = match at {
            Some((pane, at)) => (pane.tabs.clone(), Some(at)),
            None => (self.tabs_for(&key), None),
        };
        let share_vault = self
            .vault()
            .filter(|vault| shell.shareable(vault.remote().map(|remote| remote.url())))
            .map(|vault| vault.root());
        let term = terminal::open(&tabs, at, &shell, key, share_vault, run);
        // A new shell is part of the session, as a new tab is; a restored one is in it already.
        if how != Opened::Restored {
            self.save_session_soon();
        }
        // The shell's own zoom, not the document's. Capture phase: VTE binds Ctrl+scroll to a font
        // scale of its own, which would move the terminal without the readout ever hearing of it.
        zoom_on_wheel(
            &term.view,
            gtk::PropagationPhase::Capture,
            glib::clone!(
                #[weak(rename_to = app)]
                self,
                #[weak]
                term,
                move |out| {
                    term.set_zoom(stepped_zoom(term.zoom(), out));
                    app.refresh_zoom();
                }
            ),
        );
        // The subtitle is taken when a tab comes to the front, and VTE has not reported a title
        // by then: the shell is still starting. So the header hears about each one as it lands,
        // which is also what follows a `cd` into another directory; and the Details section asks
        // the holder again, which is what follows a command starting and ending.
        terminal::on_report(
            &term,
            glib::clone!(
                #[weak(rename_to = app)]
                self,
                move |term: &Rc<terminal::Term>| {
                    if app.active_doc().is_some_and(|doc| doc.page() == &term.page) {
                        if term.file().is_none() {
                            app.title.set_subtitle(&term.subtitle());
                        }
                        app.stat_details();
                        app.sync_terminal_git();
                    }
                }
            ),
        );
        terminal::on_exit(
            &term,
            glib::clone!(
                #[weak(rename_to = app)]
                self,
                move |term, ended| match ended {
                    terminal::Ended::Missing => app.editor_missing(term),
                    _ => app.close_page(&term.page),
                }
            ),
            glib::clone!(
                #[weak(rename_to = app)]
                self,
                move |term| app.apply_terminal_git(term)
            ),
        );
        // A key in one lost shell brings back every shell of this window the same link took: the
        // reader asking in one is asking for them all. Not another window's, which is another
        // place the reader may not be looking at.
        terminal::on_reconnect(
            &term,
            glib::clone!(
                #[weak(rename_to = app)]
                self,
                move |term: &Rc<terminal::Term>| {
                    term.reopen();
                    for other in app.terminals() {
                        if other.shares_link(term) {
                            other.reopen();
                        }
                    }
                }
            ),
        );
        // A path in its output opens here, from the vault's host for a shell held there.
        terminal::on_file_link(
            &term,
            self.vault(),
            glib::clone!(
                #[weak(rename_to = app)]
                self,
                move |link| app.open_terminal_link(link)
            ),
        );
        // A `cd` is where the session will put the shell back, so it is written down like a move
        // of the caret would be.
        term.view
            .connect_current_directory_uri_changed(glib::clone!(
                #[weak(rename_to = app)]
                self,
                move |_| app.save_session_soon()
            ));
        self.docs.borrow_mut().push(Doc::Terminal(term.clone()));
        term
    }

    /// Show the active file's repository branch, including nested repositories, dimmed while that
    /// repository is fetched; comparisons retain the prior readout.
    fn sync_branch(&self) {
        let Some(git) = self.git.get() else {
            return;
        };
        let key = self.active_doc().and_then(|d| d.file());
        self.statusbar
            .set_branch(git.branch_label(key.as_deref()).as_deref());
        self.statusbar.set_fetching(git.fetching(key.as_deref()));
    }

    /// Follow the focused shell without opening a vault or index on its directory.
    fn sync_terminal_git(self: &Rc<Self>) {
        if self.vault().is_some() {
            return;
        }
        let Some(Doc::Terminal(term)) = self.active_doc() else {
            if let Some(git) = self.git.get() {
                git.set_source(git::Source::Empty);
            }
            return;
        };
        self.apply_terminal_git(&term);
        if self.sidebar_column.is_visible() && term.git_at().is_some() {
            let weak = Rc::downgrade(self);
            term.ask(move |term| {
                if let Some(app) = weak.upgrade() {
                    app.apply_terminal_git(term);
                    if app.active_doc().is_some_and(|doc| doc.page() == &term.page)
                        && app.sidebar.get().is_some_and(|s| s.is_showing("git"))
                        && let Some(git) = app.git.get()
                    {
                        git.schedule_refresh(git::Depth::Status);
                    }
                }
            });
        }
    }

    fn apply_terminal_git(self: &Rc<Self>, term: &Rc<terminal::Term>) {
        if self.vault().is_some()
            || !self
                .active_doc()
                .is_some_and(|doc| doc.page() == &term.page)
        {
            return;
        }
        let Some(git) = self.git.get() else { return };
        let source = match term.git_at() {
            Some(terminal::GitAt::Local(cwd)) => git::Source::Local(cwd),
            Some(terminal::GitAt::Remote(url, cwd)) => {
                match accent_api::git_remote::RemoteGit::new(url) {
                    Ok(remote) => git::Source::Remote {
                        git: Box::new(remote),
                        cwd,
                    },
                    Err(error) => {
                        tracing::debug!("remote Git source: {error}");
                        git::Source::Empty
                    }
                }
            }
            None => git::Source::Empty,
        };
        git.set_source(source);
    }

    /// Apply all window updates after Git refresh in one place rather than separate pane hooks.
    fn on_git_changed(self: &Rc<Self>) {
        let (Some(sidebar), Some(git)) = (self.sidebar.get(), self.git.get()) else {
            return;
        };
        // A vault under no version control keeps the switcher it had (DESIGN.md, Layout map).
        sidebar.set_git_visible(git.has_repos());
        self.sync_excluded(git);
        self.sync_tints(git);
        self.after_git_changed(git);
    }

    /// What the Files tree tints: git's changes, or none while Preferences says not to.
    fn sync_tints(&self, git: &git::Panel) {
        let Some(tree) = self.tree.get() else {
            return;
        };
        tree.set_changed(match self.config.borrow().git_tint {
            true => git.changed(),
            false => Vec::new(),
        });
    }

    /// Combine git ignores and `[search]` exclusions, including vaults without a repository.
    fn sync_excluded(self: &Rc<Self>, git: &git::Panel) {
        let mut excluded = git.ignored();
        excluded.extend(self.config.borrow().search.exclude.iter().cloned());
        // Only where it really moved. A refresh lands on every save and the write below is a few
        // thousand `UPDATE`s on a large vault — the very write DESIGN.md's "Index writes" entry
        // records as contending with autosave's reindex. The set that was written last is kept so
        // the question can be asked at all, and it starts as `None` rather than empty: the first
        // refresh of a window has to clear whatever the last session recorded.
        if self.excluded.borrow().as_ref() == Some(&excluded) {
            return;
        }
        if let Some(tree) = self.tree.get() {
            tree.set_ignored(excluded.clone());
        }
        // The same set the tree dims its rows with, handed to the index so every query can leave
        // it out. It is a few thousand `UPDATE`s on a large vault, so it goes to a worker thread;
        // a search already on screen is asked again once it lands, because its answer changed
        // without the box being touched.
        let Some(vault) = self.vault.clone() else {
            self.excluded.replace(Some(excluded));
            return;
        };
        let ignored: Vec<String> = excluded.iter().cloned().collect();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let written =
                crate::work::off_thread("exclusion-set", move || vault.set_excluded(&ignored))
                    .await;
            match written {
                Some(Ok(())) => {}
                Some(Err(e)) => return tracing::warn!("recording the exclusion set: {e}"),
                None => return,
            }
            if let Some(app) = weak.upgrade() {
                // Recorded only now: a write that failed — a remote one that outlasted the RPC
                // deadline, say — has to be tried again by the next refresh rather than be
                // remembered as done.
                app.excluded.replace(Some(excluded));
                if let Some(sidebar) = app.sidebar.get() {
                    sidebar.requery_search();
                }
            }
        });
    }

    /// What follows every git refresh, whether or not the exclusion set moved with it.
    fn after_git_changed(self: &Rc<Self>, git: &Rc<git::Panel>) {
        self.sync_branch();
        // A repository found, or a merge begun or ended, changes what the git commands can do.
        self.sync_applicable();
        // Only when HEAD actually moved: every open tab costs a `git show`, and a refresh that
        // merely noticed an edit is telling us about the very buffer the marks came from.
        if git.head_changed() {
            for tab in self.open_tabs() {
                if git.is_shell_remote() {
                    tab.set_head(None);
                } else {
                    self.fetch_head(&tab);
                }
            }
        }
    }

    /// Give a tab the committed text its gutter draws against.
    fn fetch_head(&self, tab: &Rc<Tab>) {
        let Some(git) = self.git.get().filter(|_| !tab.is_scratch()) else {
            return;
        };
        let weak = Rc::downgrade(tab);
        git.head_text(&tab.rel(), move |head| {
            if let Some(tab) = weak.upgrade() {
                tab.set_head(head);
            }
        });
    }

    /// Tell the status bar whether the active tab is a PDF still being opened: not one whose bytes
    /// are on their way, which the status bar counts, nor one whose fetch failed.
    fn sync_opening(self: &Rc<Self>) {
        let opening = self
            .active_doc()
            .and_then(|doc| doc.pdf().cloned())
            .is_some_and(|pdf| {
                pdf.opening()
                    && !pdf.fetch_failed()
                    && !self.fetching.borrow().contains_key(&pdf.key())
            });
        self.statusbar.set_opening(opening);
    }

    /// Toggle the shared Minimap preference in every window, as Preferences does.
    fn toggle_minimap(&self) {
        {
            let mut config = self.config.borrow_mut();
            config.minimap = !config.minimap;
        }
        self.config_changed();
    }

    /// Hand a URL to the desktop.
    fn launch(&self, uri: &str) {
        gtk::UriLauncher::new(uri).launch(Some(&self.window), gio::Cancellable::NONE, |result| {
            if let Err(e) = result {
                tracing::warn!("cannot open link in browser: {e}");
            }
        });
    }

    /// Seed Search from the first line of the text selected in the focused widget, whatever it
    /// is. Without a selection the box keeps its query: neither the caret's word nor a find bar's
    /// query stands in.
    fn seed_search(&self) {
        let Some(sidebar) = self.sidebar.get() else {
            return;
        };
        let Some(focus) = gtk::prelude::GtkWindowExt::focus(&self.window) else {
            return;
        };
        if sidebar.holds_search(&focus) {
            return;
        }
        let selected = widgets::selected_text(&focus).or_else(|| {
            let docs = self.docs();
            docs.iter()
                .filter_map(Doc::pdf)
                .find_map(|pdf| pdf.selection_in(&focus))
        });
        if let Some(text) = selected.as_deref().and_then(widgets::search_query) {
            sidebar.set_search_text(&text);
        }
    }

    fn show_pane(&self, name: &str) {
        // A window with no vault has only Info and the outline, and asking for a pane it does
        // not have must not open an empty column.
        if !self.sidebar.get().is_some_and(|s| s.has_pane(name)) {
            return;
        }
        self.sidebar_column.set_visible(true);
        if let Some(sidebar) = self.sidebar.get() {
            sidebar.show_pane(name);
        }
    }

    /// The Info pane with its section `name` open, the keyboard left where it is.
    fn show_section(&self, name: &str) {
        if !self.sidebar.get().is_some_and(|s| s.has_pane("info")) {
            return;
        }
        self.sidebar_column.set_visible(true);
        if let Some(sidebar) = self.sidebar.get() {
            sidebar.show_section(name);
        }
    }

    /// The vault path the tab context menu acts on: the page that was right-clicked, or the
    /// active tab when the same action is fired from the palette.
    fn menu_rel(&self) -> Option<String> {
        let Some(page) = self.menu_page.borrow().clone() else {
            return self.active_doc().and_then(|d| d.file());
        };
        self.doc_for_page(&page).and_then(|d| d.file())
    }

    /// The selected tree row, where it is one the app may act on. A row inside a dependency tree
    /// lists and opens but is never changed, so it is no target for a rename, a new note or a
    /// trash (`tree::Row::dependency`).
    fn selected_row(&self) -> Option<tree::Row> {
        self.tree.get()?.selected().filter(|row| !row.dependency)
    }

    /// The directory the tree selection points at: the folder itself, or the one a file sits in.
    fn selected_dir(&self) -> Option<String> {
        let row = self.selected_row()?;
        match row.is_dir() {
            true => Some(row.rel),
            false => Some(
                row.rel
                    .rsplit_once('/')
                    .map(|(dir, _)| dir)
                    .unwrap_or("")
                    .to_string(),
            ),
        }
    }

    /// Put the config this window has just changed into effect in every open window, and write it
    /// a second later, so a run of ring picks is one write. The route for every surface that
    /// writes a preference outside the dialog — Toggle Minimap, Show Hidden Files, a drawing ring
    /// pick, a rebound chord, Leave Out of Search — so none of them is left acting on its own
    /// window alone.
    fn config_changed(&self) {
        let config = self.config.borrow().clone();
        if let Some(shell) = self.shell.upgrade() {
            shell.apply_config(&config);
            shell.save_config_soon();
        }
    }

    /// Put a config into effect in this window: everything an edit in the preferences dialog, a
    /// Restore Defaults, a re-read from disk or [`Self::config_changed`] can have changed.
    /// Reached through [`Shell::apply_config`], which does this for every window and puts the
    /// theme on screen first. The costly parts run only where `changed` says their inputs moved.
    fn apply_config(self: &Rc<Self>, config: &Config, changed: &shell::Changed) {
        if let Some(vault) = self.vault().filter(|_| changed.vault) {
            // Here, on the main loop, in the order they were changed: a remote vault records
            // them at once and sends them on from a thread of its own, in that order
            // (`Remote::send_hello`).
            let next = match vault.is_remote() {
                true => config.vault(&self.root()),
                false => config.local_vault(&self.root()),
            };
            let python_changed = vault.config().debug.python != next.debug.python;
            vault.set_config(next);
            // The Templates folder may be another.
            self.refresh_templates();
            vault.set_ghost(config.ghost_text);
            vault.set_words(config.word_suggestions);
            if python_changed {
                if let Some(sidebar) = self.sidebar.get() {
                    sidebar.set_python(&vault.config().debug.python);
                }
                for doc in self.docs() {
                    match doc {
                        Doc::Text(tab)
                            if tab
                                .buffer
                                .language()
                                .is_some_and(|language| language.id() == "python3") =>
                        {
                            lang::reopen(&tab);
                        }
                        Doc::Notebook(tab) if tab.is_python() => tab.reopen_language(),
                        _ => {}
                    }
                }
            }
        }
        if changed.shortcuts {
            self.sync_commands();
            self.refresh_accels();
            self.sync_placeholder();
        }
        for tab in self.open_tabs() {
            if changed.font {
                tab.set_font(config.editor_font.as_deref(), self.zoom.get());
            }
            tab.set_spellcheck(config.spellcheck);
            tab.set_ghost_text(config.ghost_text);
            tab.set_minimap(config.minimap);
            tab.set_line_numbers(config.line_numbers);
            tab.set_column_width(config.column_width);
            tab.set_indent_width(config.indent_width);
        }
        let notebooks: Vec<_> = self
            .notebooks()
            .into_iter()
            .chain(self.notebook_viewers())
            .collect();
        // A notebook's rendered cells are set in the Preview Font by the notebook's own rule.
        for notebook in &notebooks {
            notebook.set_preview_font(config.preview_font.as_deref());
        }
        self.each_preview(|p| {
            p.set_font(config.preview_font.as_deref());
            p.set_column(config);
        });
        if changed.font {
            for diff in self.diffs() {
                diff.set_font(config.editor_font.as_deref(), self.zoom.get());
            }
            for notebook in &notebooks {
                notebook.set_font(config.editor_font.as_deref(), self.zoom.get());
            }
            // The goals are set in the editor's font when they land.
            self.refresh_goals();
        }
        for notebook in self.notebooks() {
            notebook.set_spellcheck(config.spellcheck);
            notebook.set_ghost_text(config.ghost_text);
            notebook.set_indent_width(config.indent_width);
            notebook.set_save_limit(self.read_cap(&notebook.key()));
        }
        for diff in self.diffs() {
            diff.set_indent_width(config.indent_width);
            diff.set_page(config.column_width, config.line_numbers);
        }
        for pdf in self.pdfs() {
            pdf.set_drawing_config(config.drawing.clone());
        }
        for diagram in self.diagrams() {
            diagram.set_spellcheck(config.spellcheck);
            diagram.set_font(config.editor_font.as_deref());
            diagram.set_options(config.diagram);
        }
        if let Some(git) = self.git.get() {
            git.set_tree(config.git_tree);
            // Only once git has answered: the first answer reads the list itself, and a set
            // written before it would drop what the last session left out until it lands.
            if self.excluded.borrow().is_some() {
                self.sync_excluded(git);
            }
            self.sync_tints(git);
        }
        if let Some(tree) = self.tree.get() {
            tree.set_show_hidden(config.show_hidden);
            tree.set_order(accent_core::order::Order {
                folders_among_files: config.folders_among_files,
                ..tree.order()
            });
        }
        if let Some(action) = self.window.lookup_action("show-hidden-files") {
            action.change_state(&config.show_hidden.to_variant());
        }
        if let Some(action) = self.window.lookup_action("diagram-grid") {
            action.change_state(&config.diagram.grid.to_variant());
        }
        // Switching to or away from Solarized does not change the system's dark state, so the
        // notify handler that usually restyles never fires here.
        if changed.theme {
            self.restyle_all();
        } else if changed.recolour {
            self.recolour_files();
        }
    }

    /// The config it shows is already the file's: a hand edit is taken in as it lands
    /// (`Shell::watch_config`), so nothing is read again here.
    fn preferences(&self) {
        self.prepared_preferences().present(&self.window);
    }

    fn prepared_preferences(&self) -> &settings::Preferences {
        self.preferences.get_or_init(|| {
            // Every window, not just the one the dialog is over: the config is the process's.
            let shell = self.shell.clone();
            settings::Preferences::new(
                self.config.clone(),
                self.vault().map(|v| v.root().to_path_buf()),
                move |config: &Config| {
                    if let Some(shell) = shell.upgrade() {
                        shell.apply_config(config);
                    }
                },
            )
        })
    }

    fn about(&self) {
        let about = adw::AboutDialog::builder()
            .application_name("accent")
            .application_icon(APP_ID)
            .version(env!("CARGO_PKG_VERSION"))
            .developer_name("stroblme")
            .license_type(gtk::License::Gpl30)
            .website("https://github.com/stroblme/accent")
            .comments("Markdown and PDF knowledge editor.")
            .build();
        // Below the website on the Details page.
        about.add_link("Documentation", "https://stroblme.github.io/accent/");
        widgets::smooth_wheels(about.upcast_ref());
        about.present(Some(&self.window));
        dialogs::close_on_outside_press(about.upcast_ref());
    }
}

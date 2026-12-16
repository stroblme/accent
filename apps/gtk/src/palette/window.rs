//! Window integration for the palette: the lists it ranks, kept warm, what this window used last,
//! and what a picked row does.

use crate::work::or_empty;
use crate::*;
use accent_api::SymbolName;

/// What the palette lists before the user types anything.
pub(crate) const RECENT_FILES: usize = 50;

/// Limit recently used commands in the session while retaining common actions.
pub(crate) const RECENT_COMMANDS: usize = 20;

/// What the palette lists, kept warm so the dialog never waits on the vault.
#[derive(Default)]
pub struct Corpus {
    /// Files followed by unresolved note targets, ranked together with existing files winning ties.
    /// Gitignored folders use the last explicit walk after indexed files.
    files: palette::Files,
    /// Live file-list handle for the open palette, refreshing ranks when delayed listings arrive.
    open: Option<palette::Refill>,
    tags: Rc<Vec<String>>,
    /// The index's recently changed notes, up to [`RECENT_FILES`]: one refresh behind at worst,
    /// which a list of what changed lately can afford.
    recent: Rc<Vec<String>>,
    /// Whether `@` has been typed in this window, so that Go to Symbol's list (`files.symbols`)
    /// is held and read again where the files are: as the palette opens, a walk ends or the link
    /// comes back.
    symbols_wanted: bool,
    /// The templates that name a target, each a command of its own (`templates`).
    pub(crate) templates: Vec<String>,
}

/// What this window used last, newest first: the files it opened, which the index cannot tell
/// from its modification times, and the commands picked in the palette.
#[derive(Default)]
pub(crate) struct Recents {
    files: RefCell<Vec<String>>,
    commands: RefCell<Vec<String>>,
}

impl Recents {
    /// Put `rel` first among the files; false where it was first already.
    pub(crate) fn touch_file(&self, rel: &str) -> bool {
        if self.files.borrow().first().is_some_and(|r| r == rel) {
            return false;
        }
        accent_core::config::touch(&mut self.files.borrow_mut(), rel, RECENT_FILES);
        true
    }

    /// Put `rels` first among the files, the last of them first.
    pub(crate) fn touch_files(&self, rels: &[String]) {
        let mut files = self.files.borrow_mut();
        for rel in rels {
            accent_core::config::touch(&mut files, rel, RECENT_FILES);
        }
    }

    /// Forget `rel` and what was under it among the files; whether there was any.
    pub(crate) fn forget_under(&self, rel: &str) -> bool {
        let mut files = self.files.borrow_mut();
        let before = files.len();
        files.retain(|used| !accent_core::path::is_under(used, rel));
        files.len() < before
    }

    /// Forget each of `gone` among the files.
    pub(crate) fn drop_gone(&self, gone: &[String]) {
        self.files.borrow_mut().retain(|rel| !gone.contains(rel));
    }

    /// Give `to` the place of `from`. A file renamed over one already listed, a temporary file
    /// written into place, keeps that file's place.
    pub(crate) fn renamed(&self, from: &str, to: &str) {
        let mut files = self.files.borrow_mut();
        if files.iter().any(|rel| rel == to) {
            files.retain(|rel| rel != from);
        }
        accent_core::config::rename_in(&mut files, from, to);
    }

    /// The files in the vault: one from outside it has no path in it.
    pub(crate) fn in_vault(&self) -> Vec<String> {
        self.files
            .borrow()
            .iter()
            .filter(|rel| !doc::is_loose_key(rel))
            .cloned()
            .collect()
    }

    /// Put `action` first among the commands.
    pub(crate) fn touch_command(&self, action: &str) {
        accent_core::config::touch(&mut self.commands.borrow_mut(), action, RECENT_COMMANDS);
    }

    /// Put a stored session's files and commands in front of what is here, each in its own order.
    pub(crate) fn restore(&self, files: &[String], commands: &[String]) {
        for rel in files.iter().rev() {
            accent_core::config::touch(&mut self.files.borrow_mut(), rel, RECENT_FILES);
        }
        for action in commands.iter().rev() {
            accent_core::config::touch(&mut self.commands.borrow_mut(), action, RECENT_COMMANDS);
        }
    }

    /// The files and the commands as they are now.
    pub(crate) fn snapshot(&self) -> (Vec<String>, Vec<String>) {
        (self.files.borrow().clone(), self.commands.borrow().clone())
    }
}

impl App {
    /// Refresh palette files off-thread, retaining an immediately available list.
    ///
    /// Reconciliation and palette opening refresh indexed files. Only opening requests `relist`
    /// of gitignored folders because that requires a full vault walk.
    pub fn refresh_corpus(self: &Rc<Self>, relist: bool) {
        let Some(vault) = self.vault().cloned() else {
            return;
        };
        // Told again with the lists, so a vault opened or a link come back has it too.
        self.share_used();
        self.refresh_templates();
        // A file from outside the vault has no path in it to ask about.
        let opened = self.recents.in_vault();
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let loaded = crate::work::off_thread("corpus", move || {
                // Never widened: Go to File has no All toggle, and the tree is where an ignored
                // file is reached, dimmed but listed.
                let mut files = or_empty("listing the files", vault.file_paths(false));
                let ignored = palette::with_ignored(
                    &mut files,
                    or_empty("listing the ignored notes", vault.ignored_notes(relist)),
                );
                let real = files.len();
                // What this window opened and is gone since: deleted, or renamed where no event
                // said so. A typed query ranks the history with the files, so a gone one would
                // be offered again. Only the files the index does not list are asked about, and
                // only an answer of "nothing there" drops one: a link that is down says nothing.
                let gone: Vec<String> = {
                    let listed: HashSet<&str> = files.iter().map(String::as_str).collect();
                    opened
                        .into_iter()
                        .filter(|rel| !listed.contains(rel.as_str()))
                        .filter(|rel| matches!(vault.stat(rel), Ok(None)))
                        .collect()
                };
                // A question the vault cannot answer leaves the files alone, and the aliases none.
                files.extend(or_empty("listing the missing notes", vault.missing_notes()));
                let aliases = or_empty("listing the aliases", vault.note_aliases());
                (
                    (files, real, ignored, gone, aliases),
                    or_empty("listing the tags", vault.tags())
                        .into_iter()
                        .map(|(name, _)| name)
                        .collect::<Vec<_>>(),
                    or_empty("listing the recent files", vault.recent_files(RECENT_FILES)),
                )
            })
            .await;
            if let (Some(app), Some(((files, real, ignored, gone, aliases), tags, recent))) =
                (weak.upgrade(), loaded)
            {
                app.recents.drop_gone(&gone);
                if let Some(panel) = app.bibliography.get() {
                    panel.files(&files[..real]);
                }
                let files = palette::Files {
                    paths: Rc::new(files),
                    real,
                    ignored: Rc::new(ignored),
                    aliases: Rc::new(aliases),
                    symbols: app.corpus.borrow().files.symbols.clone(),
                };
                {
                    let mut corpus = app.corpus.borrow_mut();
                    corpus.files = files;
                    corpus.tags = Rc::new(tags);
                    corpus.recent = Rc::new(recent);
                }
                app.refill_palette();
            }
        });
    }

    /// Read Go to Symbol's list off the main loop, on the host for a remote vault, and hand it
    /// to an open palette as the files are, once `@` has been typed in this window.
    pub fn refresh_symbols(self: &Rc<Self>) {
        let Some(vault) = self.vault().cloned() else {
            return;
        };
        if !self.corpus.borrow().symbols_wanted {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let read = crate::work::off_thread("symbols", move || vault.symbol_names()).await;
            let (Some(app), Some(read)) = (weak.upgrade(), read) else {
                return;
            };
            let symbols = Rc::new(or_empty("listing the symbols", read));
            app.corpus.borrow_mut().files.symbols = Some(symbols);
            app.refill_palette();
        });
    }

    /// Hand an open palette the lists as they are now. Taken out while the dialog ranks:
    /// nothing it runs may find the corpus borrowed.
    fn refill_palette(&self) {
        let (files, open) = {
            let mut corpus = self.corpus.borrow_mut();
            (corpus.files.clone(), corpus.open.take())
        };
        if let Some(refill) = open {
            refill(files);
            self.corpus.borrow_mut().open.get_or_insert(refill);
        }
    }

    pub fn palette(self: &Rc<Self>, initial: palette::Mode) {
        // This one shows what is already here, and takes the fresh files when they land. Only Go
        // to File walks the gitignored folders again for its notes.
        self.refresh_corpus(initial == palette::Mode::Files);
        self.refresh_symbols();
        // Two answers to "recent": what this window opened, and what changed on disk. The first
        // is what the user means, so it leads and the index's mtime list fills the page below it.
        let (mru, used) = self.recents.snapshot();
        let mut recent = mru.clone();
        for rel in self.corpus.borrow().recent.iter() {
            if !recent.contains(rel) {
                recent.push(rel.clone());
            }
        }
        // Pruned before the config is borrowed for the rest: dropping a gone folder writes it.
        let vaults = start::recent_vaults(&self.config);
        // Only what applies to the window as it stands is listed, read afresh: a pin, a comparison
        // or a conflict may have come or gone since the tab came to the front.
        self.sync_applicable();
        let listed = self.listed();
        // What the SyncTeX pair cannot run for over a LaTeX build without a SyncTeX file, and
        // Initialize Git Repository in a repository: listed greyed, saying why.
        let (source, show) = self.synctex_missing(self.active_doc().as_ref());
        let no_synctex = self.no_synctex(self.active_doc().as_ref());
        let repository =
            self.vault().is_some() && self.git.get().is_some_and(|git| git.vault_in_repository());
        let why = |action: &str| match action {
            "win.pdf-go-to-source" if source => Some(no_synctex.to_string()),
            "win.show-in-pdf" if show => Some(no_synctex.to_string()),
            "win.git-init" if repository => Some("The vault is in a Git repository".to_string()),
            _ => None,
        };
        let config = self.config.borrow();
        let key = self.key.borrow();
        let templates = crate::templates::items(&config, &self.corpus.borrow().templates, &used);
        let sources = palette::Sources {
            recent,
            mru,
            // Every file, not only the notes: a source file has to be reachable by name too.
            files: self.corpus.borrow().files.clone(),
            commands: ACTIONS
                .iter()
                .map(|(action, label, _)| palette::Item::Command {
                    action: action.to_string(),
                    label: label.to_string(),
                    accels: accels_for(&config, action),
                    recent: used.iter().position(|a| a == action),
                    why: why(action),
                    listed: why(action).is_some() || listed(action),
                })
                .chain(crate::commands::items(&config, &used))
                .chain(templates)
                .collect(),
            tags: self.corpus.borrow().tags.clone(),
            // Filtered here rather than in the dialog: the window is the only thing that knows
            // which vault it is already on, and a row that raises the window it was picked from
            // would be the one row in the list that does nothing.
            vaults: start::other_vaults(&vaults, self.vault().map(|v| v.key()).or(key.saved_as())),
            // The tab bar's own chords: no command runs them, so they are not rows, but a
            // rebind that took one would be shadowed by a controller the dialog cannot see.
            taken: panes::widget_chords()
                .into_iter()
                .map(|(accel, what)| (accel.to_string(), what.to_string()))
                .collect(),
            // Weak, like the pick callback below: this closure outlives the call and a strong
            // handle here would keep the window alive through the dialog.
            on_rebind: Box::new({
                let app = Rc::downgrade(self);
                move |action: &str, accels: Option<Vec<String>>| match app.upgrade() {
                    Some(app) => app.rebind(action, accels),
                    None => Vec::new(),
                }
            }),
            // Go to Symbol's list, read the first time `@` is typed and refilled as the files are.
            on_symbols: Box::new({
                let app = Rc::downgrade(self);
                move || {
                    let Some(app) = app.upgrade() else {
                        return;
                    };
                    let first =
                        !std::mem::replace(&mut app.corpus.borrow_mut().symbols_wanted, true);
                    if first {
                        app.refresh_symbols();
                    }
                }
            }),
            // The start screen's own removal, so one list is written one way.
            on_forget: Box::new({
                let app = Rc::downgrade(self);
                move |key: &str, removed: Box<dyn FnOnce()>| {
                    if let Some(app) = app.upgrade()
                        && let Some(shell) = app.shell.upgrade()
                    {
                        shell.remove_recent(app.window.upcast_ref(), Path::new(key), removed);
                    }
                }
            }),
        };
        drop(key);
        drop(config);
        let refill = palette::present(
            &self.window,
            initial,
            sources,
            glib::clone!(
                #[weak(rename_to = app)]
                self,
                move |item: &palette::Item, shift: bool| match item {
                    palette::Item::File(rel)
                    | palette::Item::Ignored(rel)
                    | palette::Item::Alias { rel, .. } => app.open_as(rel, Opened::Picked),
                    // Followed as the link would be: New File, unless the note has been written
                    // since the list was read.
                    palette::Item::Missing(rel) => app.open_target(rel, false),
                    // Remembered first: Quit and Close Vault save the session on their way out.
                    palette::Item::Command { action, why, .. } => {
                        if why.is_none() {
                            app.command_used(action);
                        }
                        let _ = WidgetExt::activate_action(&app.window, action, None);
                    }
                    palette::Item::Tag(tag) => app.show_tag(tag),
                    palette::Item::Symbol(symbol) => app.goto_symbol(symbol),
                    // Through the shell, which raises the window that vault already has rather
                    // than opening a second one on the same index, session and watcher. With
                    // Shift this window's vault then closes as Close Vault closes it, its unsaved
                    // files written or asked about first, once the other has a window to go to.
                    palette::Item::Vault(key) => {
                        if let (Some(shell), Some(gtk_app)) = (
                            app.shell.upgrade(),
                            app.window.application().and_downcast::<adw::Application>(),
                        ) {
                            shell.open_vault(&gtk_app, PathBuf::from(key), None);
                            if shift
                                && app.vault().is_some()
                                && shell.app_for(Path::new(key)).is_some()
                            {
                                app.window.close();
                            }
                        }
                    }
                }
            ),
        );
        self.corpus.borrow_mut().open = Some(refill);
    }

    /// The Info pane's Tags section with `tag` picked, the sidebar brought up for it: a tag
    /// picked in the palette, or clicked in the preview.
    pub(crate) fn show_tag(&self, tag: &str) {
        self.sidebar_column.set_visible(true);
        if let Some(sidebar) = self.sidebar.get() {
            sidebar.show_tag(tag);
        }
    }

    /// The Search pane with `query` in its box, which runs it: a link to a search's results
    /// followed in the preview, as Android writes one for a saved search's Show Results.
    pub(crate) fn show_search(&self, query: &str) {
        if let Some(sidebar) = self.sidebar.get() {
            sidebar.set_search_text(query);
        }
        self.show_pane("search");
    }

    /// Open the file a declaration is in, as Go to File does, with the caret on its name.
    pub(crate) fn goto_symbol(self: &Rc<Self>, symbol: &SymbolName) {
        self.mark();
        if self.edit_at(&symbol.rel_path, (symbol.line, None), Opened::Picked) {
            return;
        }
        let name = symbol.name.clone();
        let (first, last) = (
            symbol.line.saturating_sub(1),
            symbol.end_line.saturating_sub(1),
        );
        self.with_tab(&symbol.rel_path, Opened::Picked, "go to", move |_, tab| {
            let text = tab.text();
            let lines: Vec<&str> = text.lines().collect();
            tab.goto_pos(lang::name_at(&lines, first, last, &name));
        });
    }

    /// Remember that this file was just looked at. Called from `sync_active`, so it covers
    /// opening a file, switching to its tab and coming back to the window.
    pub fn file_used(self: &Rc<Self>, rel: &str) {
        if self.recents.touch_file(rel) {
            self.save_session_soon();
            self.share_used();
        }
    }

    /// Count files that appeared in the vault as used, the last of them first: a PDF a citation
    /// downloaded, a picture pasted, a note a sync or an agent wrote ([`Event::FilesUsed`]).
    pub fn files_used(self: &Rc<Self>, rels: &[String]) {
        self.recents.touch_files(rels);
        self.save_session_soon();
        self.share_used();
    }

    /// Forget `rel`, and what was under it, among the files used: a temporary file counted as
    /// added and deleted since would otherwise hold a place there.
    pub fn file_gone(self: &Rc<Self>, rel: &str) {
        if self.recents.forget_under(rel) {
            self.save_session_soon();
            self.share_used();
        }
    }

    /// Tell the vault the files this window used last, which `[[` and `#` completion rank first
    /// as Go to File does: off the main loop, since a remote vault takes a round trip.
    fn share_used(&self) {
        let Some(vault) = self.vault().cloned() else {
            return;
        };
        let used = self.recents.in_vault();
        gio::spawn_blocking(move || {
            if let Err(e) = vault.used_files(&used) {
                tracing::debug!("sharing the files used: {e:#}");
            }
        });
    }

    /// Remember a command picked in the palette, by full action name: one run by its chord, a
    /// menu or a button is reachable without the palette's recents.
    pub fn command_used(self: &Rc<Self>, action: &str) {
        self.recents.touch_command(action);
        self.save_session_soon();
    }
}

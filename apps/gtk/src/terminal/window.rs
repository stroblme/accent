//! Terminal tabs in the window, each a shell opened here or on a host or put back from the
//! session, and wired into the window's panes, zoom and session.

use crate::*;

impl App {
    /// A shell where a launch said: on a host for an `ssh://` address, and otherwise in the
    /// directory here that `at` names.
    pub(crate) fn open_terminal_named(self: &Rc<Self>, at: &str) {
        match ssh::parse(at) {
            Ok(url) => self.open_remote_terminal(url),
            Err(_) => self.open_terminal_at(Some(PathBuf::from(at))),
        }
    }

    /// Open a shell in the active pane at the vault root, or home without a vault.
    pub(crate) fn open_terminal(self: &Rc<Self>) {
        self.open_terminal_at(None);
    }

    /// Open at the explicit `accent --terminal <dir>` directory; ordinary New Terminal uses the vault root.
    pub(crate) fn open_terminal_at(self: &Rc<Self>, cwd: Option<PathBuf>) {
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
    pub(crate) fn open_terminal_in(self: &Rc<Self>, rel: &str) {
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
    pub(crate) fn choose_remote_terminal(self: &Rc<Self>) {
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
    pub(crate) fn remote_shell(&self, at: ssh::Url) -> Result<terminal::Shell, String> {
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
    pub(crate) fn restore_shell(self: &Rc<Self>, key: &str, place: Option<&ShellPlace>) {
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
    pub(crate) fn open_shell_at(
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
    pub(crate) fn open_term(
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
    pub(crate) fn wire_term(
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
}

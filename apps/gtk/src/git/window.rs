//! Window integration for the Git pane: the repository a shell is in where no vault has one,
//! and what follows every refresh.

use crate::*;

impl App {
    /// Follow the focused shell without opening a vault or index on its directory.
    pub(crate) fn sync_terminal_git(self: &Rc<Self>) {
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

    pub(crate) fn apply_terminal_git(self: &Rc<Self>, term: &Rc<terminal::Term>) {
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
    pub(crate) fn on_git_changed(self: &Rc<Self>) {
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
    pub(crate) fn sync_tints(&self, git: &git::Panel) {
        let Some(tree) = self.tree.get() else {
            return;
        };
        tree.set_changed(match self.config.borrow().git_tint {
            true => git.changed(),
            false => Vec::new(),
        });
    }

    /// Combine git ignores and `[search]` exclusions, including vaults without a repository.
    pub(crate) fn sync_excluded(self: &Rc<Self>, git: &git::Panel) {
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
    pub(crate) fn fetch_head(&self, tab: &Rc<Tab>) {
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
}

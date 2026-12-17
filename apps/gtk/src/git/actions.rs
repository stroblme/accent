//! Run commit, sync, branch and staging commands off the main thread, then refresh.
//!
//! Failures use the window's `Cannot <what>: <why>` wording; dialogs are reserved for
//! transcripts that need to be read in full.

use super::changes::Section;
use super::*;
use crate::dialogs;
use accent_api::Error;
use accent_core::Error as Core;

/// What a refusal does with git's own words, beyond saying them.
pub(super) enum Fail {
    /// Say it and stop, which is every command here but one.
    Say,
    /// A branch delete refused because its commits are not merged ([`Core::NotMerged`]): ask,
    /// and run it again with `--force`.
    AskToForce,
}

/// The local roots this pane's unfinished jobs can still be running Git in, even after focus
/// changes to another shell. Several jobs may share a root.
#[derive(Default)]
pub(super) struct RunningGit(Vec<Vec<PathBuf>>);

impl RunningGit {
    pub(super) fn start(&mut self, roots: &[PathBuf]) {
        if !roots.is_empty() {
            self.0.push(roots.to_vec());
        }
    }

    pub(super) fn finish(&mut self, roots: &[PathBuf]) {
        if let Some(at) = self.0.iter().position(|job| job == roots) {
            self.0.remove(at);
        }
    }

    fn roots(&self) -> HashSet<PathBuf> {
        self.0.iter().flatten().cloned().collect()
    }
}

/// What a close waiting for git does once the commands under way have ended, told whether they
/// all went through ([`Panel::when_done`]).
type Leave = Box<dyn FnOnce(bool)>;

/// The command [`Panel::run`] has running, from the control it was asked from to the refresh
/// that shows what it did.
#[derive(Default)]
pub(super) struct Running {
    /// The control the running command was asked from, which spins until it answers.
    acting: RefCell<Option<gtk::Widget>>,
    /// The pane's buttons that run git, made so far: insensitive while a command runs, but for
    /// the one it was asked from ([`Panel::hold`]). Weak, as rows make theirs as they need them.
    actors: RefCell<Vec<glib::WeakRef<gtk::Widget>>>,
    /// The sync in flight has pulled and is pushing: raised by the worker between the two calls,
    /// so a closing window knows which half it has caught ([`Panel::busy`]), on a host as here.
    pushing: Arc<AtomicBool>,
    /// How many commands [`Panel::run`] has running, which is one at most: what a closing window
    /// waits for ([`Panel::busy`]).
    jobs: Cell<usize>,
    /// A command has answered and the pane is held until the refresh after it shows what it did,
    /// which a close does not wait for.
    settling: Cell<bool>,
    /// A close waiting for those commands to end ([`Panel::when_done`]), told whether they all
    /// went through.
    leaving: RefCell<Option<Leave>>,
}

impl Panel {
    /// Run a command on the selected repository off the main thread, report its result and
    /// refresh. `what` completes `Cannot <what>: <why>`; `from` is the control it was asked from,
    /// which spins until it answers ([`Panel::hold`]).
    fn command(
        self: &Rc<Self>,
        what: String,
        from: Option<gtk::Widget>,
        on_err: Fail,
        job: impl FnOnce(&Source, &Repo) -> accent_api::Result<String> + Send + 'static,
    ) {
        self.command_then(what, from, on_err, None, job, |_| ());
    }

    /// [`Panel::command`] with something to do back on the main thread once it worked, which only
    /// the commit box needs: a widget cannot be touched from the worker the job runs on. `roots`
    /// are the repositories it runs git in, the selected one where `None`.
    fn command_then(
        self: &Rc<Self>,
        what: String,
        from: Option<gtk::Widget>,
        on_err: Fail,
        roots: Option<Vec<PathBuf>>,
        job: impl FnOnce(&Source, &Repo) -> accent_api::Result<String> + Send + 'static,
        then: impl FnOnce(&Rc<Panel>) + 'static,
    ) {
        let repo = {
            let state = self.state.borrow();
            match state.repos.get(state.selected) {
                Some(repo) => repo.clone(),
                None => return,
            }
        };
        let roots = roots.unwrap_or_else(|| vec![repo.root.clone()]);
        self.run(
            what,
            from,
            on_err,
            roots,
            move |vault| job(vault, &repo),
            then,
        );
    }

    /// The one way a command runs, with a repository or before there is one ([`Panel::init`]):
    /// one at a time, the pane held meanwhile ([`Panel::hold`]), and `roots` stopped when the
    /// window closes. A Sync or a Sync All also leaves the status bar's branch doing nothing
    /// through [`Hooks::syncing`]. One that goes through holds the pane on until the refresh of
    /// `roots` after it shows what it did, its toast coming with it: a pane let go before that
    /// showed the rows from before it, a file just committed still staged, and Commit read the
    /// index from them.
    fn run(
        self: &Rc<Self>,
        what: String,
        from: Option<gtk::Widget>,
        on_err: Fail,
        roots: Vec<PathBuf>,
        job: impl FnOnce(&Source) -> accent_api::Result<String> + Send + 'static,
        then: impl FnOnce(&Rc<Panel>) + 'static,
    ) {
        if self.refused(&what, from.as_ref()) {
            return;
        }
        let sync = from.as_ref().is_some_and(|from| {
            from == self.sync.upcast_ref::<gtk::Widget>()
                || from == self.sync_all.upcast_ref::<gtk::Widget>()
        });
        if sync {
            (self.hooks.syncing)(true);
        }
        self.running.jobs.set(self.running.jobs.get() + 1);
        *self.running.acting.borrow_mut() = from;
        self.hold();
        // The last window closing must not end the process under git (`Panel::stop`).
        let hold = self.hooks.window.application().map(|app| app.hold());
        let panel = self.clone();
        let vault = self.source();
        let asked = Ask::repos(roots.iter().cloned());
        let roots = if vault.is_remote() { Vec::new() } else { roots };
        self.running_git.borrow_mut().start(&roots);
        let generation = self.source_generation.get();
        glib::spawn_future_local(async move {
            let done = crate::work::off_thread("git", move || job(&vault)).await;
            panel.running_git.borrow_mut().finish(&roots);
            panel.running.jobs.set(panel.running.jobs.get() - 1);
            drop(hold);
            if panel.gone.get() {
                return;
            }
            let ok = matches!(done, Some(Ok(_)));
            // Still held, its control spinning, where it went through; let go where git refused,
            // there being nothing to wait for. Sync comes back as `sync_state` last left it,
            // which the refresh below brings up to date.
            panel.running.settling.set(ok);
            if !ok {
                panel.let_go();
            }
            panel.running.pushing.store(false, Ordering::Relaxed);
            if sync {
                (panel.hooks.syncing)(false);
            }
            // A close waiting for git: the last command to go through closes the window, and one
            // that fails keeps it open under the failure said below.
            if (!ok || panel.running.jobs.get() == 0)
                && let Some(leave) = panel.running.leaving.take()
            {
                // No refresh follows to let go of the pane, and the close can still be turned
                // down by what it asks next.
                if ok {
                    panel.running.settling.set(false);
                    panel.let_go();
                }
                leave(ok);
                if ok {
                    return;
                }
            }
            if panel.source_generation.get() != generation {
                panel.running.settling.set(false);
                return panel.let_go();
            }
            let said = match done {
                Some(Ok(message)) => {
                    then(&panel);
                    Some(message)
                }
                Some(Err(e)) => {
                    let message = match lost(&e) {
                        true => format!("{e}; {ON_THE_HOST}"),
                        false => e.to_string(),
                    };
                    match (on_err, e) {
                        (Fail::AskToForce, Error::Core(Core::NotMerged { branch, kept })) => {
                            panel.confirm_delete(branch, kept.as_deref())
                        }
                        _ => panel.failed(&what, &message),
                    }
                    None
                }
                // A command the user pressed a button for: a worker that stopped is reported the
                // way any other failure of it is, rather than leaving the spinner's reset as the
                // only sign anything happened.
                None => {
                    panel.failed(&what, "the worker stopped");
                    None
                }
            };
            // Straight away, not through the debounce, and of the repositories it ran in alone:
            // the user asked for this and is watching the row it moves. The debounce is there to
            // fold a burst of watcher events into one query, and the `.git` write this just made
            // schedules one of those for every repository anyway. A vault that had no repository
            // looks for the one a `git init` made.
            let asked = match panel.has_repos() {
                true => asked,
                false => Depth::Discover.into(),
            };
            panel.refresh_now(asked, move |panel| {
                if panel.running.settling.replace(false) {
                    panel.let_go();
                }
                if let Some(message) = said.filter(|_| panel.source_generation.get() == generation)
                {
                    (panel.hooks.toast)(&message);
                }
            });
        });
    }

    /// Whether a command is running, which is one at a time, or the refresh after it has yet to
    /// show what it did.
    pub(super) fn held(&self) -> bool {
        self.running.jobs.get() > 0 || self.running.settling.get()
    }

    /// The command is over as far as the pane goes: its control stops spinning, and the pane's
    /// other actions come back.
    fn let_go(&self) {
        self.hold();
        self.running.acting.take();
    }

    /// What a branch operation spins: the branch button, its popover having gone.
    fn on_branch(&self) -> Option<gtk::Widget> {
        Some(self.branch.clone().upcast())
    }

    /// Whether `control` may be pressed as far as the command running goes: always while none
    /// is, and then only where it is what the command was asked from.
    pub(super) fn may(&self, control: &impl IsA<gtk::Widget>) -> bool {
        !self.held() || self.running.acting.borrow().as_ref() == Some(control.upcast_ref())
    }

    /// Make `control` one of the pane's actions, insensitive while a command runs ([`Panel::hold`]).
    pub(super) fn actor(&self, control: &impl IsA<gtk::Widget>) {
        control.set_sensitive(self.may(control));
        self.running
            .actors
            .borrow_mut()
            .push(control.upcast_ref().downgrade());
    }

    /// Put the pane's actions in step with the command running, if one is: the control it was
    /// asked from shows a spinner and stays live, keeping the keyboard, which GTK takes off a
    /// widget made insensitive; every other action is insensitive until git answers, so a press
    /// on a slow link is answered at once and no second command races the first for git's lock.
    fn hold(&self) {
        if let Some(acting) = self.running.acting.borrow().as_ref() {
            spin(acting, self.held());
        }
        let actors: Vec<gtk::Widget> = {
            let mut actors = self.running.actors.borrow_mut();
            actors.retain(|actor| actor.upgrade().is_some());
            actors.iter().filter_map(glib::WeakRef::upgrade).collect()
        };
        for actor in actors {
            actor.set_sensitive(self.may(&actor));
        }
        self.sync_state();
        self.sync_commit();
    }

    /// The command running as the pane shows it: whether one is, whether the control it was
    /// asked from spins and is live, and whether Sync, the branch button and Commit are.
    /// `ACCENT_BENCH_GIT` and nothing else.
    #[cfg(feature = "bench")]
    pub fn held_hint(&self) -> String {
        let acting = self.running.acting.borrow().clone();
        let spins = acting.as_ref().is_some_and(|control| {
            control
                .property::<Option<gtk::Widget>>("child")
                .and_downcast::<gtk::Stack>()
                .is_some_and(|slot| slot.visible_child_name().as_deref() == Some("spinner"))
        });
        format!(
            "held={} spins={spins} acting_live={} sync={} branch={} commit={}",
            self.held(),
            acting.is_some_and(|control| control.is_sensitive()),
            self.sync.is_sensitive(),
            self.branch.is_sensitive(),
            self.commit.is_sensitive()
        )
    }

    /// Whether a command has to be turned away because one is running. The control already
    /// spinning, pressed again, is answered by its spinner; anything else, a palette command or a
    /// comparison's hunk, says why nothing happens.
    fn refused(&self, what: &str, from: Option<&gtk::Widget>) -> bool {
        if !self.held() {
            return false;
        }
        if from.is_none() || from != self.running.acting.borrow().as_ref() {
            (self.hooks.toast)(&format!(
                "Cannot {what}: another Git command is still running"
            ));
        }
        true
    }

    /// Initialize Git Repository: `git init` at the vault's root, on the host for a remote vault.
    /// The pane, which a vault without a repository hides, shows itself with the refresh after.
    pub fn init(self: &Rc<Self>) {
        let source = self.source();
        let Source::Vault(vault) = source.as_ref() else {
            return;
        };
        let vault = vault.clone();
        self.run(
            "initialize a Git repository".to_string(),
            None,
            Fail::Say,
            Vec::new(),
            move |_| {
                vault
                    .git_init()
                    .map(|()| "Initialized a Git repository".to_string())
            },
            |_| (),
        );
    }

    /// Whether closing the window now would cut git off while it rewrites the files: any command
    /// the pane has running, except a sync that has reached its push, which like a fetch is
    /// stopped instead ([`Panel::stop`]) (DESIGN.md, States).
    pub fn busy(&self) -> bool {
        self.running.jobs.get() > usize::from(self.pushing())
    }

    /// Whether the sync in flight has pulled and is pushing: the flag goes down with every
    /// command's end.
    pub fn pushing(&self) -> bool {
        self.running.pushing.load(Ordering::Relaxed)
    }

    /// Call `then` once the commands under way have ended, with whether they all went through,
    /// or at once where none is running. What a close [`Panel::busy`] held back waits on.
    pub fn when_done(&self, then: impl FnOnce(bool) + 'static) {
        match self.running.jobs.get() {
            0 => then(true),
            _ => *self.running.leaving.borrow_mut() = Some(Box::new(then)),
        }
    }

    /// Whether a close is already waiting on git, which a second one leaves to it.
    pub fn closing(&self) -> bool {
        self.running.leaving.borrow().is_some()
    }

    /// The window is closing for good: stop the fetches and pushes still running here, and let
    /// everything else end without a word, there being nowhere left to say it. A remote vault's
    /// git is the host's, which finishes it within its own bounds once the link closes.
    pub fn stop(&self) {
        self.gone.set(true);
        for root in self.running_git.borrow().roots() {
            git::interrupt(&root);
        }
    }

    /// Report one-line git refusals in a toast and longer output in a dialog, retaining the full
    /// transfer explanation.
    fn failed(&self, what: &str, message: &str) {
        if message.lines().count() < 2 {
            return (self.hooks.toast)(&format!("Cannot {what}: {}", reason(message)));
        }
        let dialog = dialogs::alert(
            &format!("Cannot {what}"),
            message,
            &[("close", "Close", adw::ResponseAppearance::Default)],
            "close",
        );
        dialog.present(Some(&self.hooks.window));
    }

    pub(super) fn do_commit(self: &Rc<Self>) {
        // The button reads Continue while a rebase is under way, and that is what it does.
        if self.rebasing() {
            return self.continue_rebase();
        }
        let message = self.message_text();
        // A merge under way commits with git's own message where the box is empty.
        let merging = self.merging();
        // `Ctrl+Return` reaches here without the button, so it asks what the button asked.
        if (message.trim().is_empty() && !merging) || self.unresolved() {
            return;
        }
        // Nothing staged means "commit what changed", which is `git commit -a`: every tracked
        // file goes in and an untracked one stays untracked, as VS Code's smart commit does. Never
        // during a merge, where it would stage the unresolved files with their markers in them.
        let all = !merging && !self.to_commit().0;
        // With nothing else to take, git would only refuse, and say why on stdout alone.
        if all && self.only_untracked() {
            return (self.hooks.toast)("Stage untracked files before committing");
        }
        // The box is cleared once the commit is in, not before it runs: a commit git refuses — an
        // unset identity, a hook that said no, nothing staged after all — must leave the message
        // where it was written rather than make the user type it again.
        self.command_then(
            "commit".to_string(),
            Some(self.commit.clone().upcast()),
            Fail::Say,
            None,
            move |vault, repo| {
                vault
                    .git_commit(repo, &message, all)
                    .map(|id| format!("Committed {id}"))
            },
            |panel| {
                panel.to_head.set(panel.commit.has_focus());
                panel.message.buffer().set_text("");
            },
        );
    }

    /// Pull and then push the repository `key` sits in, or the selected one where `key` names no
    /// repository. The pane's selection follows, so the status bar's branch and the pane never
    /// end up talking about two different repositories.
    pub fn sync(self: &Rc<Self>, key: Option<&str>) {
        // Before the pick below: a sync turned away must not move the pane to another repository.
        let from: gtk::Widget = self.sync.clone().upcast();
        if self.refused("sync", Some(&from)) {
            return;
        }
        let index = {
            let state = self.state.borrow();
            key.and_then(|key| index_of(&state, &self.source().key_root(), key))
                .unwrap_or(state.selected)
        };
        if self.state.borrow().selected != index {
            // The notify this fires is the same one a user's pick fires, refresh included: the
            // pick sets aside what the pane holds about the repository it leaves.
            self.chooser.set_selected(index as u32);
        }
        // What the branch said before the transfer, which is what a sync is about to move. Read
        // here rather than counted afterwards: the refresh that follows has already taken both
        // counts back to zero.
        let moved = self
            .state
            .borrow()
            .statuses
            .get(index)
            .map(|s| (s.branch.behind, s.branch.ahead))
            .unwrap_or_default();
        let (fetch_lock, pushing) = (self.fetch_lock.clone(), self.running.pushing.clone());
        self.command(
            "sync".to_string(),
            Some(from),
            Fail::Say,
            move |vault, repo| {
                // Behind a background fetch still running, which its pull would race for the refs.
                let _fetched = fetch_lock.lock();
                // Two calls, so the window can tell the halves apart. A close in the instant between
                // the flag and git starting its push lets that push finish, as a host's always does.
                let pulled = vault.git_pull(repo)?;
                pushing.store(true, Ordering::Relaxed);
                let pushed = vault.git_push(repo)?;
                tracing::debug!("git sync: {pulled}\n{pushed}");
                Ok(match moved {
                    (0, 0) => "Synced".to_string(),
                    (pulled, pushed) => format!("Synced · {pulled} pulled, {pushed} pushed"),
                })
            },
        );
    }

    /// Pull and then push every repository, one after another, carrying on past one that fails,
    /// and name in one toast at the end each that did not sync and why. One stopped in a merge or
    /// a rebase is left alone and named with them: its pull would only be refused.
    pub fn sync_all(self: &Rc<Self>) {
        let repos: Vec<(Repo, Option<&str>)> = {
            let state = self.state.borrow();
            let stopped = |status: &Status| match (status.merging, status.rebasing) {
                (true, _) => Some("a merge is in progress"),
                (_, true) => Some("a rebase is in progress"),
                _ => None,
            };
            let statuses = state.statuses.iter().map(stopped);
            state.repos.iter().cloned().zip(statuses).collect()
        };
        let (fetch_lock, pushing) = (self.fetch_lock.clone(), self.running.pushing.clone());
        let from = Some(self.sync_all.clone().upcast());
        let what = "sync every repository".to_string();
        let roots = repos.iter().map(|(repo, _)| repo.root.clone()).collect();
        self.command_then(
            what,
            from,
            Fail::Say,
            Some(roots),
            move |vault, _| {
                let _fetched = fetch_lock.lock();
                let (mut left, mut gone) = (Vec::new(), false);
                for (repo, stopped) in &repos {
                    if let Some(why) = stopped {
                        left.push(format!("{} ({why})", repo.name));
                        continue;
                    }
                    // Down again before each pull: a close waits for a pull, and stops a push.
                    pushing.store(false, Ordering::Relaxed);
                    let synced = vault
                        .git_pull(repo)
                        .map_err(|e| (lost(&e), why_not(&e.to_string(), "the pull")))
                        .and_then(|_| {
                            pushing.store(true, Ordering::Relaxed);
                            let pushed = vault.git_push(repo);
                            pushed.map_err(|e| (lost(&e), why_not(&e.to_string(), "the push")))
                        });
                    if let Err((lost, why)) = synced {
                        gone |= lost;
                        left.push(format!("{} ({why})", repo.name));
                    }
                }
                match (left.is_empty(), repos.len()) {
                    (true, 1) => Ok("Synced 1 repository".to_string()),
                    (true, n) => Ok(format!("Synced {n} repositories")),
                    (false, _) if gone => Err(Error::Core(Core::Git(format!(
                        "{}; {ON_THE_HOST}",
                        left.join(", ")
                    )))),
                    (false, _) => Err(Error::Core(Core::Git(left.join(", ")))),
                }
            },
            |_| (),
        );
    }

    /// Switch local branches, letting git reject changes that would overwrite uncommitted work.
    /// Refresh the chooser afterward so a refused switch still shows the actual HEAD.
    pub(super) fn checkout(self: &Rc<Self>, branch: String) {
        // The row a detached HEAD adds to the list is a readout, not a branch to switch to.
        if !self.state.borrow().branches.local.contains(&branch) {
            return;
        }
        let asked = branch.clone();
        self.command(
            format!("switch to {branch}"),
            self.on_branch(),
            Fail::Say,
            move |vault, repo| {
                vault
                    .git_checkout(repo, &asked)
                    .map(|()| format!("Switched to {asked}"))
            },
        );
    }

    /// Check out a remote-tracking branch as a local branch that tracks it, which is `git switch
    /// --track`. git names the branch after the remote one and refuses where that name is taken.
    pub(super) fn track(self: &Rc<Self>, remote: String) {
        let asked = remote.clone();
        self.command(
            format!("check out {remote}"),
            self.on_branch(),
            Fail::Say,
            move |vault, repo| {
                vault
                    .git_track(repo, &asked)
                    .map(|()| format!("Switched to {}", local_name(&asked)))
            },
        );
    }

    /// Create and switch to a branch from HEAD. Normalise unsupported name characters through
    /// [`git::branch_name`] and preview the resulting name. Git validates collisions and
    /// worktree safety; [`Panel::command`] reports refusals and refreshes.
    pub fn create_branch(self: &Rc<Self>) {
        self.branch_menu.popdown();
        let entry = dialogs::name_entry("Branch name", "");
        let named = gtk::Label::builder()
            .xalign(0.0)
            .ellipsize(pango::EllipsizeMode::Middle)
            .build();
        named.add_css_class("dimmed");
        let form = gtk::Box::new(gtk::Orientation::Vertical, 12);
        form.append(&entry);
        form.append(&named);
        let dialog = dialogs::name_dialog("Create Branch", "Create", &form);
        // Weak: the entry is the dialog's own child, and its handler holding the dialog would be
        // a cycle.
        let asked = dialog.downgrade();
        let show = move |entry: &gtk::Entry| {
            let typed = entry.text();
            let name = git::branch_name(&typed);
            named.set_label(&format!("Will be created as {name}"));
            named.set_visible(!name.is_empty() && name != typed.trim());
            if let Some(dialog) = asked.upgrade() {
                dialog.set_response_enabled(dialogs::CONFIRM, !name.is_empty());
            }
        };
        show(&entry);
        entry.connect_changed(show);

        let (panel, field, generation) =
            (self.clone(), entry.clone(), self.source_generation.get());
        dialogs::choose(&dialog, Some(&self.hooks.window), move |response| {
            let name = git::branch_name(&field.text());
            if response != dialogs::CONFIRM
                || name.is_empty()
                || panel.source_generation.get() != generation
            {
                return;
            }
            let asked = name.clone();
            panel.command(
                format!("create {name}"),
                panel.on_branch(),
                Fail::Say,
                move |vault, repo| {
                    vault
                        .git_create_branch(repo, &asked, true)
                        .map(|()| format!("Switched to {asked}"))
                },
            );
        });
        // After `choose` has presented the dialog: the entry is mapped only by then.
        entry.grab_focus();
    }

    /// Delete a local branch.
    ///
    /// Unforced first, measured against HEAD, never against a guess of ours at a default branch.
    /// Its one refusal worth escalating is "not fully merged", which asks before forcing it;
    /// every other refusal is reported as it comes.
    pub(super) fn delete_branch(self: &Rc<Self>, name: String, force: bool) {
        let asked = name.clone();
        let on_err = match force {
            true => Fail::Say,
            false => Fail::AskToForce,
        };
        self.command(
            format!("delete {name}"),
            self.on_branch(),
            on_err,
            move |vault, repo| {
                vault
                    .git_delete_branch(repo, &asked, force)
                    .map(|()| format!("Deleted {asked}"))
            },
        );
    }

    /// The one delete that can lose commits, so it asks first (DESIGN.md, States), saying where
    /// they would still be.
    fn confirm_delete(self: &Rc<Self>, name: String, kept: Option<&str>) {
        let head = {
            let state = self.state.borrow();
            let status = state.statuses.get(state.selected);
            status.and_then(|s| s.branch.head.clone())
        }
        .unwrap_or_else(|| "HEAD".to_string());
        let body = match kept {
            Some(remote) => format!("Its commits are not in {head}. They are still on {remote}."),
            None => format!("Its commits are not in {head} and will be lost."),
        };
        let panel = self.clone();
        let generation = self.source_generation.get();
        dialogs::confirm(
            &self.hooks.window,
            &format!("Delete {name}?"),
            &body,
            "Delete",
            true,
            move || {
                if panel.source_generation.get() == generation {
                    panel.delete_branch(name, true);
                }
            },
        );
    }

    /// Pick one of the selected repository's other local branches and delete it: the palette's
    /// Delete Branch…, which is how the keyboard reaches the popover's trash buttons. The pick
    /// goes down the trash button's own path, asking again where the work is not merged.
    pub fn delete_other_branch(self: &Rc<Self>) {
        let others = self.other_branches();
        if others.is_empty() {
            return (self.hooks.toast)("No other branches to delete");
        }
        let labels: Vec<&str> = others.iter().map(String::as_str).collect();
        let picker = gtk::DropDown::from_strings(&labels);
        let form = dialogs::form();
        form.append(&dialogs::labelled("Branch", &picker));
        let dialog = dialogs::alert(
            "Delete Branch",
            "Select a branch to delete. Unmerged branches require confirmation.",
            &[
                ("cancel", "Cancel", adw::ResponseAppearance::Default),
                ("delete", "Delete", adw::ResponseAppearance::Destructive),
            ],
            "cancel",
        );
        dialog.set_extra_child(Some(&form));

        let panel = self.clone();
        let generation = self.source_generation.get();
        dialogs::choose(&dialog, Some(&self.hooks.window), move |response| {
            if response != "delete" || panel.source_generation.get() != generation {
                return;
            }
            if let Some(branch) = others.get(picker.selected() as usize) {
                panel.delete_branch(branch.clone(), false);
            }
        });
    }

    /// The selected repository's local branches other than the one HEAD is on: what Merge
    /// Branch… and Delete Branch… pick from.
    fn other_branches(&self) -> Vec<String> {
        let state = self.state.borrow();
        let head = state
            .statuses
            .get(state.selected)
            .and_then(|s| s.branch.head.as_ref());
        state
            .branches
            .local
            .iter()
            .filter(|b| Some(*b) != head)
            .cloned()
            .collect()
    }

    /// Pick one of the selected repository's other local branches and merge it into HEAD. The
    /// palette's Merge Branch… and the branch popover's both land here.
    pub fn merge_branch(self: &Rc<Self>) {
        self.branch_menu.popdown();
        let into = {
            let state = self.state.borrow();
            let Some(branch) = state.statuses.get(state.selected).map(|s| &s.branch) else {
                return;
            };
            let Some(into) = branch
                .head
                .clone()
                .or_else(|| branch.oid.as_deref().map(short))
            else {
                return;
            };
            into
        };
        let others = self.other_branches();
        if others.is_empty() {
            return (self.hooks.toast)("No other branches to merge");
        }
        let labels: Vec<&str> = others.iter().map(String::as_str).collect();
        let picker = gtk::DropDown::from_strings(&labels);
        let form = dialogs::form();
        form.append(&dialogs::labelled("Branch", &picker));
        let dialog = dialogs::name_dialog(&format!("Merge into {into}"), "Merge", &form);

        let panel = self.clone();
        let generation = self.source_generation.get();
        dialogs::choose(&dialog, Some(&self.hooks.window), move |response| {
            if response != dialogs::CONFIRM || panel.source_generation.get() != generation {
                return;
            }
            if let Some(branch) = others.get(picker.selected() as usize) {
                panel.merge(branch.clone());
            }
        });
    }

    /// Merge `branch` into HEAD. What git made of it is the toast; conflicts land in the Merge
    /// Conflicts section and the banner, with the refresh [`Panel::command`] brings.
    fn merge(self: &Rc<Self>, branch: String) {
        let asked = branch.clone();
        self.command(
            format!("merge {branch}"),
            self.on_branch(),
            Fail::Say,
            move |vault, repo| {
                vault.git_merge(repo, &asked).map(|merged| match merged {
                    git::Merge::UpToDate => format!("Already up to date with {asked}"),
                    git::Merge::FastForward => format!("Fast-forwarded to {asked}"),
                    git::Merge::Commit => format!("Merged {asked}"),
                    git::Merge::Conflicts(paths) => {
                        format!("Merging {asked}: conflicts in {}", files(paths.len()))
                    }
                })
            },
        );
    }

    /// Give up the merge under way. It throws away every resolution made so far, so it asks
    /// first (DESIGN.md, States).
    pub fn abort_merge(self: &Rc<Self>) {
        if !self.merging() {
            return (self.hooks.toast)("No merge in progress");
        }
        let panel = self.clone();
        let generation = self.source_generation.get();
        dialogs::confirm(
            &self.hooks.window,
            "Abort Merge?",
            "The files go back to how they were before the merge, and the conflicts resolved so \
             far are lost.",
            "Abort",
            true,
            move || {
                if panel.source_generation.get() != generation {
                    return;
                }
                panel.command(
                    "abort the merge".to_string(),
                    None,
                    Fail::Say,
                    |vault, repo| {
                        vault
                            .git_merge_abort(repo)
                            .map(|()| "Merge aborted".to_string())
                    },
                );
            },
        );
    }

    /// Carry on with the rebase under way, each commit keeping its own message. One that stops on
    /// the next commit's conflicts leaves the banner and the Merge Conflicts rows up, as a merge
    /// does, with the refresh [`Panel::command`] brings.
    fn continue_rebase(self: &Rc<Self>) {
        if self.unresolved() {
            return;
        }
        self.command(
            "continue the rebase".to_string(),
            Some(self.commit.clone().upcast()),
            Fail::Say,
            |vault, repo| {
                vault.git_rebase_continue(repo).map(|rebase| match rebase {
                    git::Rebase::Done => "Rebase finished".to_string(),
                    git::Rebase::Stopped(paths) if paths.is_empty() => "Rebase stopped".to_string(),
                    git::Rebase::Stopped(paths) => {
                        format!("Rebasing: conflicts in {}", files(paths.len()))
                    }
                })
            },
        );
    }

    /// Give up the rebase under way, which asks first for the reason [`Panel::abort_merge`] does.
    pub(super) fn abort_rebase(self: &Rc<Self>) {
        let panel = self.clone();
        let generation = self.source_generation.get();
        dialogs::confirm(
            &self.hooks.window,
            "Abort Rebase?",
            "The branch goes back to where it was before the rebase, and the conflicts resolved \
             so far are lost.",
            "Abort",
            true,
            move || {
                if panel.source_generation.get() != generation {
                    return;
                }
                panel.command(
                    "abort the rebase".to_string(),
                    None,
                    Fail::Say,
                    |vault, repo| {
                        vault
                            .git_rebase_abort(repo)
                            .map(|()| "Rebase aborted".to_string())
                    },
                );
            },
        );
    }

    /// Check out a commit with detached HEAD. Git refuses unsafe worktree overwrites, so no
    /// separate confirmation is needed. Refresh the branch readouts afterward.
    pub(super) fn detach(self: &Rc<Self>, oid: String, from: Option<gtk::Widget>) {
        let asked = oid.clone();
        self.command(
            format!("check out {}", short(&oid)),
            from,
            Fail::Say,
            move |vault, repo| {
                vault
                    .git_checkout_commit(repo, &asked)
                    .map(|()| format!("Checked out {}", short(&asked)))
            },
        );
    }

    /// A repository of its own among `paths` is left out: `git add` would record it as an
    /// embedded gitlink, with no more than a warning on stderr.
    pub(super) fn stage(self: &Rc<Self>, mut paths: Vec<String>, from: Option<gtk::Widget>) {
        paths.retain(|path| !own_repository(path));
        let n = paths.len();
        self.write("stage", paths, from, move |vault, repo, paths| {
            vault
                .git_stage(repo, paths)
                .map(|()| format!("Staged {}", files(n)))
        });
    }

    /// Mark Resolved, from the merge open on `key`: its file staged, which takes it out of Merge
    /// Conflicts, and the merge view with it once the refresh after has read that. `saved` says
    /// the file on disk is what the view shows, and nothing is staged otherwise; `left` blocks
    /// still in it are asked about first, git taking their markers for text.
    pub fn mark_resolved(self: &Rc<Self>, key: &str, saved: bool, left: usize) {
        let Some(what) = self.merge_on(key) else {
            return;
        };
        let name = split_name(&what.rel).1.to_string();
        if !saved {
            let why = format!("{name} could not be saved, so it is not marked resolved");
            return (self.hooks.toast)(&why);
        }
        let blocks = match left {
            1 => "a conflict".to_string(),
            n => format!("{n} conflicts"),
        };
        let question =
            format!("{name} still has {blocks}, whose markers would be committed as text.");
        let (panel, done) = (self.clone(), format!("Marked {name} resolved"));
        let generation = self.source_generation.get();
        let stage = move || {
            if panel.source_generation.get() != generation {
                return;
            }
            // The merge's repository, which need not be the one the pane shows by now.
            let roots = Some(vec![what.repo.root.clone()]);
            let job = move |vault: &Source, _: &Repo| {
                vault.git_stage(&what.repo, &[what.rel]).map(|()| done)
            };
            let what = format!("mark {name} resolved");
            panel.command_then(what, None, Fail::Say, roots, job, |_| ());
        };
        match left {
            0 => stage(),
            _ => dialogs::confirm(
                &self.hooks.window,
                "Mark Resolved?",
                &question,
                "Mark Resolved",
                true,
                stage,
            ),
        }
    }

    pub(super) fn unstage(self: &Rc<Self>, paths: Vec<String>, from: Option<gtk::Widget>) {
        let n = paths.len();
        self.write("unstage", paths, from, move |vault, repo, paths| {
            vault
                .git_unstage(repo, paths)
                .map(|()| format!("Unstaged {}", files(n)))
        });
    }

    /// Make `text` what the index holds for `rel`: Stage or Unstage Selected Lines. `repo` is the
    /// one the comparison was opened on, which need not be the one the pane shows by now.
    pub(super) fn stage_text(
        self: &Rc<Self>,
        repo: Repo,
        rel: String,
        text: String,
        unstage: bool,
    ) {
        let (what, done) = match unstage {
            false => ("stage the selected lines", "Staged the selected lines"),
            true => ("unstage the selected lines", "Unstaged the selected lines"),
        };
        let roots = Some(vec![repo.root.clone()]);
        let job = move |vault: &Source, _: &Repo| {
            vault
                .git_stage_text(&repo, &rel, &text)
                .map(|()| done.to_string())
        };
        self.command_then(what.to_string(), None, Fail::Say, roots, job, |_| ());
    }

    /// [`Panel::command`] for the three that take paths, which have to outlive the borrow.
    fn write(
        self: &Rc<Self>,
        what: &'static str,
        paths: Vec<String>,
        from: Option<gtk::Widget>,
        job: impl FnOnce(&Source, &Repo, &[String]) -> accent_api::Result<String> + Send + 'static,
    ) {
        if paths.is_empty() {
            return;
        }
        self.command(what.to_string(), from, Fail::Say, move |vault, repo| {
            job(vault, repo, &paths)
        });
    }

    /// The entries of one section under `under`: a folder's path with its slash, or `""` for the
    /// whole section, which is what its header's bulk button takes.
    pub(super) fn section_entries(&self, section: Section, under: &str) -> Vec<Entry> {
        let state = self.state.borrow();
        let Some(status) = state.statuses.get(state.selected) else {
            return Vec::new();
        };
        let entries: Box<dyn Iterator<Item = &Entry>> = match section {
            Section::Conflicts => Box::new(status.conflicts()),
            Section::Staged => Box::new(status.staged()),
            Section::Changes => Box::new(status.changes()),
        };
        entries
            .filter(|e| e.path.starts_with(under))
            .cloned()
            .collect()
    }

    /// [`Panel::section_entries`]' paths, for Stage and Unstage.
    pub(super) fn section_paths(&self, section: Section, under: &str) -> Vec<String> {
        self.section_entries(section, under)
            .into_iter()
            .map(|e| e.path)
            .collect()
    }

    /// Confirm Discard because it loses work (DESIGN.md, States). `folder` selects a folder or
    /// the whole section (`""`); `None` selects one file.
    ///
    /// Restore tracked files from the index. Trash untracked paths, with wholly untracked
    /// folders handled together by [`Panel::trash_untracked`]. Remote vaults delete permanently;
    /// this confirmation states that and no second question is shown. A remote shell leaves
    /// untracked files for its host terminal.
    pub(super) fn discard(
        self: &Rc<Self>,
        folder: Option<&str>,
        entries: Vec<Entry>,
        from: Option<gtk::Widget>,
    ) {
        let Some(repo) = ({
            let state = self.state.borrow();
            state.repos.get(state.selected).cloned()
        }) else {
            return;
        };
        // A repository of its own is never trashed: skipped, and counted in the question.
        let (kept, entries): (Vec<Entry>, Vec<Entry>) =
            entries.into_iter().partition(|e| own_repository(&e.path));
        let source = self.source();
        let (tracked, untracked, skipped) =
            split_discard_entries(entries, matches!(source.as_ref(), Source::Remote { .. }));
        if skipped > 0 && tracked.is_empty() {
            (self.hooks.toast)(REMOTE_UNTRACKED);
            return;
        }
        let what = match (folder, tracked.first().or(untracked.first())) {
            (_, None) => return,
            (Some(folder), _) => folder.to_string(),
            (None, Some(entry)) => split_name(&entry.path).1.to_string(),
        };
        let mut body = discard_body(
            &what,
            folder.is_some(),
            tracked.len(),
            untracked.len(),
            kept.len(),
            !source.is_remote(),
        );
        if skipped > 0 {
            body.push(' ');
            body.push_str(REMOTE_UNTRACKED);
        }
        let listed: Vec<String> = untracked.into_iter().map(|e| e.path).collect();
        let under = folder.map(str::to_string);
        let paths: Vec<String> = tracked.into_iter().map(|e| e.path).collect();
        let done = match folder {
            Some(_) => format!("Discarded {}", files(paths.len())),
            None => format!("Discarded {what}"),
        };
        let (heading, verb) = match folder {
            Some("") => ("Discard All Changes?", "Discard All"),
            _ => ("Discard Changes?", "Discard"),
        };
        let panel = self.clone();
        let generation = self.source_generation.get();
        dialogs::confirm(&self.hooks.window, heading, &body, verb, true, move || {
            if panel.source_generation.get() != generation {
                return;
            }
            if !listed.is_empty() {
                panel.trash_untracked(repo, under, listed);
            }
            if !paths.is_empty() {
                panel.write("discard", paths, from, move |vault, repo, paths| {
                    vault.git_discard(repo, paths).map(|()| done)
                });
            }
        });
    }

    /// Trash the untracked files `listed`: a file's own, as it is, and a folder's as git names
    /// them under the folder, so that a folder holding nothing tracked goes whole — one trash
    /// operation, one undo — and a folder beside tracked ones is not left behind emptied.
    fn trash_untracked(self: &Rc<Self>, repo: Repo, folder: Option<String>, listed: Vec<String>) {
        let panel = self.clone();
        let source = self.source();
        let generation = self.source_generation.get();
        glib::spawn_future_local(async move {
            let named = match folder {
                None => listed,
                Some(dir) => {
                    let (vault, asked) = (source.clone(), repo.clone());
                    let found = crate::work::attempt("list the untracked files", move || {
                        vault.git_untracked(&asked, &dir)
                    });
                    match found.await {
                        Ok(named) => to_trash(named, &listed),
                        Err(why) => return (panel.hooks.toast)(&why),
                    }
                }
            };
            if panel.source_generation.get() != generation {
                return;
            }
            let root = source.key_root();
            let keys: Vec<String> = named
                .iter()
                .map(|path| match source.as_ref() {
                    Source::Local(_) => repo
                        .root
                        .join(path.trim_end_matches('/'))
                        .to_string_lossy()
                        .into_owned(),
                    _ => vault_key(&root, &repo, path.trim_end_matches('/')),
                })
                .collect();
            match source.as_ref() {
                Source::Vault(_) => {
                    (panel.hooks.trash)(&keys);
                    panel.schedule_refresh(Depth::Status);
                }
                Source::Local(_) => (panel.hooks.trash)(&keys),
                Source::Remote { .. } => (panel.hooks.toast)(REMOTE_UNTRACKED),
                Source::Empty => {}
            }
        });
    }
}

const REMOTE_UNTRACKED: &str =
    "Untracked files on the host cannot be discarded here. Remove them in the host terminal.";

fn split_discard_entries(
    entries: Vec<Entry>,
    remote_shell: bool,
) -> (Vec<Entry>, Vec<Entry>, usize) {
    let (untracked, tracked): (Vec<_>, Vec<_>) = entries.into_iter().partition(|e| e.x == '?');
    match remote_shell {
        true => (tracked, Vec::new(), untracked.len()),
        false => (tracked, untracked, 0),
    }
}

/// What a folder's Discard trashes of git's answer for the folder ([`git::untracked`]): a folder
/// git names whole where a `listed` file is inside it, and a file where it was listed itself, so
/// nothing the question did not count goes with them — a file made since the refresh, say.
fn to_trash(named: Vec<String>, listed: &[String]) -> Vec<String> {
    named
        .into_iter()
        .filter(|path| {
            listed
                .iter()
                .any(|l| l == path || (path.ends_with('/') && l.starts_with(path.as_str())))
        })
        .collect()
}

/// Describe Discard for one file, a folder or the whole section (`""`): tracked files restored,
/// untracked files removed and nested repositories left alone. Say permanent deletion when
/// `trash` is unavailable on a remote vault.
fn discard_body(
    what: &str,
    folder: bool,
    tracked: usize,
    untracked: usize,
    kept: usize,
    trash: bool,
) -> String {
    let undone = match tracked > 0 || (untracked > 0 && !trash) {
        false => "",
        true => " This cannot be undone.",
    };
    if !folder {
        return match (untracked, trash) {
            (0, _) => format!("{what} returns to its staged version.{undone}"),
            (_, true) => format!("{what} is not tracked, so it moves to the trash."),
            (_, false) => format!("{what} is not tracked, so it is deleted permanently.{undone}"),
        };
    }
    let back = match tracked {
        0 => None,
        1 => Some("1 file returns to its staged version".to_string()),
        n => Some(format!("{n} files return to their staged versions")),
    };
    let trashed = match (untracked, trash) {
        (0, _) => None,
        (1, true) => Some("1 untracked file moves to the trash".to_string()),
        (n, true) => Some(format!("{n} untracked files move to the trash")),
        (1, false) => Some("1 untracked file is deleted permanently".to_string()),
        (n, false) => Some(format!("{n} untracked files are deleted permanently")),
    };
    let parts = back
        .into_iter()
        .chain(trashed)
        .collect::<Vec<_>>()
        .join(" and ");
    let kept = match kept {
        0 => String::new(),
        1 => " 1 nested repository is unchanged.".to_string(),
        n => format!(" {n} nested repositories are unchanged."),
    };
    match what {
        "" => format!("{parts}.{kept}{undone}"),
        _ => format!("In {what}, {parts}.{kept}{undone}"),
    }
}

/// The one line of a git refusal that fits in a toast: git's own first line, without the prefix
/// it puts on it and without the colon that introduces the file list underneath.
fn reason(message: &str) -> &str {
    message
        .lines()
        .next()
        .unwrap_or(message)
        .trim_start_matches("error: ")
        .trim_end_matches(':')
}

/// Why one repository of a Sync All did not sync, short enough to share a toast with the others:
/// git's last `error:` or `fatal:` line, which is where a refused push or an unreachable remote
/// says so; a one-line refusal of our own, such as a timeout, as it is; otherwise which `half`
/// stopped — a pull stopped by conflicts says so on stdout only, and stderr has just the fetch.
fn why_not(message: &str, half: &str) -> String {
    let said = message.lines().rev().find_map(|l| {
        l.strip_prefix("error: ")
            .or_else(|| l.strip_prefix("fatal: "))
    });
    match said {
        Some(said) => said.to_string(),
        None if message.lines().count() == 1 => message.to_string(),
        None => format!("{half} stopped"),
    }
}

/// What a failure adds where the link went while git was out on the host: the host goes on and
/// finishes it within its own bounds (`serve` waits for it once its client has gone), so the
/// link's own words would leave out that it may have worked after all.
const ON_THE_HOST: &str =
    "the host may still finish it, and the pane shows what it did once the link is back";

/// Whether the link went while `e`'s call was out on the host, rather than before it got there.
fn lost(e: &Error) -> bool {
    matches!(e, Error::Lost(_))
}

fn files(n: usize) -> String {
    match n {
        1 => "1 file".to_string(),
        n => format!("{n} files"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stop_roots_follow_running_jobs_across_source_switches() {
        let mut running = RunningGit::default();
        let old = vec![PathBuf::from("/repo-a")];
        running.start(&old);
        running.start(&old);
        let _focused_now = PathBuf::from("/repo-b");
        assert_eq!(running.roots(), HashSet::from([PathBuf::from("/repo-a")]));
        running.finish(&old);
        assert_eq!(running.roots(), HashSet::from([PathBuf::from("/repo-a")]));
        running.finish(&old);
        assert!(running.roots().is_empty());
    }

    #[test]
    fn a_folder_discard_trashes_an_untracked_folder_whole_and_only_what_was_listed() {
        let listed =
            ["new/deep/z.md", "new/q.md", "mixed/u.md", "mixed/sub/x.md"].map(String::from);
        let named = ["new/", "mixed/u.md", "mixed/sub/", "mixed/made-since.md"].map(String::from);
        assert_eq!(
            to_trash(named.to_vec(), &listed),
            ["new/", "mixed/u.md", "mixed/sub/"]
        );
    }

    #[test]
    fn remote_shell_discard_keeps_untracked_entries_for_host_terminal() {
        let entry = |path: &str, x| Entry {
            path: path.into(),
            orig: None,
            x,
            y: '.',
            unmerged: false,
            submodule: false,
        };
        let entries = vec![entry("edited.md", 'M'), entry("new.md", '?')];
        let (tracked, untracked, skipped) = split_discard_entries(entries.clone(), true);
        assert_eq!(tracked, vec![entries[0].clone()]);
        assert!(untracked.is_empty());
        assert_eq!(skipped, 1);
        let (tracked, untracked, skipped) = split_discard_entries(entries.clone(), false);
        assert_eq!(tracked, vec![entries[0].clone()]);
        assert_eq!(untracked, vec![entries[1].clone()]);
        assert_eq!(skipped, 0);
    }

    #[test]
    fn a_folder_discard_says_how_many_files_go_where() {
        assert_eq!(
            discard_body("a.md", false, 1, 0, 0, true),
            "a.md returns to its staged version. This cannot be undone."
        );
        assert_eq!(
            discard_body("new.md", false, 0, 1, 0, true),
            "new.md is not tracked, so it moves to the trash."
        );
        assert_eq!(
            discard_body("src", true, 3, 1, 0, true),
            "In src, 3 files return to their staged versions and 1 untracked file moves to the \
             trash. This cannot be undone."
        );
        assert_eq!(
            discard_body("src", true, 0, 2, 0, true),
            "In src, 2 untracked files move to the trash."
        );
        assert_eq!(
            discard_body("", true, 3, 2, 0, true),
            "3 files return to their staged versions and 2 untracked files move to the trash. \
             This cannot be undone."
        );
        assert_eq!(
            discard_body("", true, 0, 2, 1, true),
            "2 untracked files move to the trash. 1 nested repository is unchanged."
        );
    }

    /// A remote vault has no trash, so its untracked files are deleted, and the one question
    /// says so: nothing asks again.
    #[test]
    fn without_a_trash_the_discard_says_untracked_files_are_deleted() {
        assert_eq!(
            discard_body("new.md", false, 0, 1, 0, false),
            "new.md is not tracked, so it is deleted permanently. This cannot be undone."
        );
        assert_eq!(
            discard_body("src", true, 0, 1, 0, false),
            "In src, 1 untracked file is deleted permanently. This cannot be undone."
        );
        assert_eq!(
            discard_body("", true, 3, 2, 0, false),
            "3 files return to their staged versions and 2 untracked files are deleted \
             permanently. This cannot be undone."
        );
        assert_eq!(
            discard_body("a.md", false, 1, 0, 0, false),
            discard_body("a.md", false, 1, 0, 0, true)
        );
    }

    #[test]
    fn a_repository_sync_all_left_behind_is_said_in_a_few_words() {
        let rejected = "To example.org:r.git\n ! [rejected]        main -> main (fetch first)\n\
                        error: failed to push some refs to 'example.org:r.git'\n\
                        hint: Updates were rejected because the remote contains work";
        assert_eq!(
            why_not(rejected, "the push"),
            "failed to push some refs to 'example.org:r.git'"
        );
        // A pull stopped by conflicts: its stderr is the fetch alone.
        let conflicts = "From ../remote\n * branch            main       -> FETCH_HEAD";
        assert_eq!(why_not(conflicts, "the pull"), "the pull stopped");
        let timeout = "the pull did not finish within 60 seconds";
        assert_eq!(why_not(timeout, "the pull"), timeout);
    }

    #[test]
    fn only_a_link_lost_mid_call_may_still_finish_on_the_host() {
        let closed = || "the connection closed".to_string();
        assert!(lost(&Error::Lost(closed())));
        // Never asked: the host has nothing to finish.
        assert!(!lost(&Error::Offline(closed())));
        assert!(!lost(&Error::Core(Core::Git("rejected".to_string()))));
    }

    #[test]
    fn reason_is_gits_own_first_line() {
        assert_eq!(
            reason("error: Your local changes would be overwritten:\n\tnote.md\nAborting"),
            "Your local changes would be overwritten"
        );
        assert_eq!(
            reason("fatal: invalid reference"),
            "fatal: invalid reference"
        );
    }
}

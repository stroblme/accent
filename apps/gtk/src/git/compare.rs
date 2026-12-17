//! The comparisons a row opens, and keeping the open ones current.

use super::*;
use crate::diagram::files::At;
use crate::diff::OnLines;
use accent_api::git::{Comparison, Sides};
use accent_core::diff;

/// The comparisons the pane's rows ask for, and the open ones every refresh re-reads.
#[derive(Default)]
pub(super) struct Held {
    /// The comparisons open right now, re-read whenever a refresh lands, a commit's excepted: a
    /// diff tab is not a snapshot. And what the session keeps of them ([`Panel::kept`]). Weak, so
    /// a closed one falls out on the next pass.
    watches: RefCell<Vec<Watch>>,
    /// How many comparisons a row has asked for, so only the last one asked shows: see
    /// [`Panel::compare`].
    asked: Cell<u64>,
    /// The key of the tab the last row clicked put up ([`Panel::put_up`]), which the next click
    /// lets go of if the comparison never filled it.
    put: RefCell<Option<String>>,
    /// The keys of the `.xml` files whose working-tree comparison was last read as a diagram's,
    /// drawn in a tab of its own as a `.drawio`'s is ([`Panel::in_file_tab`]).
    drawings: RefCell<HashSet<String>>,
}

impl Held {
    /// Let go of the comparisons open and of any still being read, which a new source
    /// ([`Panel::set_source`]) has nothing to do with.
    pub(super) fn forget(&self) {
        self.asked.set(self.asked.get() + 1);
        self.watches.borrow_mut().clear();
    }
}

impl Panel {
    /// Read both comparison sides in one worker hop and open only the last clicked row. This
    /// avoids separate reads across file changes and out-of-order workers replacing a newer
    /// preview.
    pub(super) fn compare(self: &Rc<Self>, rel: &str, key: &str, sides: Sides) {
        let repo = {
            let state = self.state.borrow();
            match state.repos.get(state.selected) {
                Some(repo) => repo.clone(),
                None => return,
            }
        };
        self.compare_what(Comparison {
            repo,
            rel: rel.to_string(),
            key: key.to_string(),
            sides,
        });
    }

    /// [`Panel::compare`] of `what`, which a failed comparison's Retry asks again.
    fn compare_what(self: &Rc<Self>, what: Comparison) {
        let asked = self.compares.asked.get() + 1;
        self.compares.asked.set(asked);
        // Only its text says whether an `.xml` is a diagram, and so which tab it is compared in:
        // its tab is put up once its sides are read, but for the one it was last put up in, which
        // its Retry puts back on the loading page at once.
        let undecided = self.undecided(&what);
        let again = self.compares.put.borrow().as_deref() == Some(self.tab_key(&what).as_str());
        if !undecided || again {
            self.put_up(&what);
        }
        let generation = self.source_generation.get();
        let panel = self.clone();
        let vault = self.source();
        glib::spawn_future_local(async move {
            let read = {
                let what = what.clone();
                crate::work::off_thread("git", move || {
                    // A slow host, for `ACCENT_BENCH_SLOW_READ` under `ACCENT_BENCH_COMPARE=row:`,
                    // and a dropped link, for `ACCENT_BENCH_FAIL_GIT_READ`.
                    #[cfg(feature = "bench")]
                    {
                        use std::sync::atomic::Ordering::Relaxed;
                        crate::bench::hold(&crate::bench::SLOW_READ_MS);
                        if crate::bench::FAIL_GIT_READ.swap(false, Relaxed) {
                            return Err("the host did not answer".to_string());
                        }
                    }
                    read(&what, &vault)
                })
                .await
            };
            if panel.compares.asked.get() != asked {
                return;
            }
            if undecided && panel.source_generation.get() == generation {
                panel.choose(&what, &read);
                panel.put_up(&what);
            }
            let key = panel.tab_key(&what);
            // Read from a source the pane has left since, which keys its tabs otherwise.
            let shown = match read {
                _ if panel.source_generation.get() != generation => false,
                Some(Ok(read)) => panel.show(what, read, false),
                Some(Err(why)) => {
                    if !panel.fail(&key, &why, what) {
                        (panel.hooks.toast)(&why);
                    }
                    false
                }
                None => false,
            };
            if !shown {
                (panel.hooks.let_go)(&key);
            }
        });
    }

    /// Say in the tab keyed `key`, put up for `what`, that its sides could not be read for
    /// `why`, its Retry comparing again; whether a tab waited for it.
    fn fail(self: &Rc<Self>, key: &str, why: &str, what: Comparison) -> bool {
        let panel = Rc::downgrade(self);
        let retry = move || {
            if let Some(panel) = panel.upgrade() {
                panel.compare_what(what.clone());
            }
        };
        (self.hooks.fail)(key, why, Box::new(retry))
    }

    /// Put up the tab `what` is shown in before its sides are read, so a click on a slow host
    /// is answered at once (DESIGN.md, Loading), and let go of one an earlier click put up and
    /// its comparison, outrun by this one, never filled.
    fn put_up(&self, what: &Comparison) {
        let key = self.tab_key(what);
        let earlier = self.compares.put.replace(Some(key.clone()));
        if let Some(earlier) = earlier.filter(|earlier| *earlier != key) {
            (self.hooks.let_go)(&earlier);
        }
        if self.in_file_tab(what) {
            return (self.hooks.hold_file)(&key);
        }
        self.hold_diff(what, false);
    }

    /// Put up the tab of its own `what` is shown in, on the loading page until its sides are
    /// read, and keep it for the session meanwhile.
    fn hold_diff(&self, what: &Comparison, restored: bool) {
        let (left, right) = titles(what);
        let key = self.tab_key(what);
        if let Some(tab) = (self.hooks.hold_diff)(&key, &what.key, &right, &left, restored) {
            self.watch(what.clone(), Target::Diff(Rc::downgrade(&tab)));
        }
    }

    /// Whether `what` is compared in the file's own tab, its editor the working tree: a merge,
    /// and the working tree of a file on this machine or in the vault but a diagram's, whose tab
    /// is a drawing and holds no comparison. An `.xml` is a diagram once its read said so
    /// ([`Panel::choose`]).
    fn in_file_tab(&self, what: &Comparison) -> bool {
        let diagram = || {
            accent_core::path::is_diagram(&what.rel)
                || self.compares.drawings.borrow().contains(&what.key)
        };
        match what.sides {
            Sides::Worktree => !self.is_shell_remote() && !diagram(),
            Sides::Merge => !self.is_shell_remote(),
            _ => false,
        }
    }

    /// Whether `what` waits for its sides to be read before its tab is chosen: the working tree
    /// of an `.xml` its file's own tab could hold, which only its text says is a diagram.
    fn undecided(&self, what: &Comparison) -> bool {
        let rel = &what.rel;
        what.sides == Sides::Worktree
            && !self.is_shell_remote()
            && !accent_core::path::is_diagram(rel)
            && accent_core::path::may_be_diagram(rel)
    }

    /// Note whether `read`, `what`'s sides, draws as a diagram's comparison does, which sends it
    /// to a tab of its own: a deleted file's index side says so as well as its working tree. A
    /// read that failed says nothing, and leaves the tab the comparison was last put up in, whose
    /// Retry asks again.
    fn choose(&self, what: &Comparison, read: &Option<Result<(Blob, Blob), String>>) {
        let Some(Ok(sides)) = read else {
            return;
        };
        let drawn = match sides {
            (Blob::Text(old), Blob::Text(new)) => crate::difftab::draws(&what.rel, old, new),
            _ => false,
        };
        let mut drawings = self.compares.drawings.borrow_mut();
        match drawn {
            true => drawings.insert(what.key.clone()),
            false => drawings.remove(&what.key),
        };
    }

    /// The key of the tab `what` is shown in: its file's, or one of its own for two texts that
    /// are not files, so the comparisons of one file are a tab each and asking twice reveals the
    /// one already open.
    fn tab_key(&self, what: &Comparison) -> String {
        if self.in_file_tab(what) {
            return what.key.clone();
        }
        match self.source().as_ref() {
            Source::Remote { git, .. } => {
                format!("diff:{}:{}:{}", git.url(), tag(&what.sides), what.key)
            }
            _ => format!("diff:{}:{}", tag(&what.sides), what.key),
        }
    }

    /// Open the file at `rel`, keyed `key`, git left unmerged as a merge of its stages: a row's
    /// click, the last row clicked opening as a comparison's does.
    pub(super) fn open_merge(self: &Rc<Self>, rel: &str, key: &str) {
        let repo = {
            let state = self.state.borrow();
            match state.repos.get(state.selected) {
                Some(repo) => repo.clone(),
                None => return,
            }
        };
        let asked = self.compares.asked.get() + 1;
        self.compares.asked.set(asked);
        let what = Comparison {
            repo,
            rel: rel.to_string(),
            key: key.to_string(),
            sides: Sides::Merge,
        };
        match self.is_shell_remote() {
            false => self.put_up(&what),
            // Resolved in the host's terminal, so nothing is put up, and one an earlier click put
            // up goes as a newer click's would let it go.
            true => {
                if let Some(earlier) = self.compares.put.take() {
                    (self.hooks.let_go)(&earlier);
                }
            }
        }
        self.show_merge(what, Some(asked));
    }

    /// Open unmerged `what` from its Git stages in one worker hop.
    ///
    /// When `asked` comes from a row click ([`Panel::compare`]), open the file as the pane's
    /// preview. Otherwise use its existing tab, such as one restored from a session. Leave a
    /// file that is no longer unmerged alone. Binary conflicts and deleted sides cannot form
    /// a text merge; leave the file alone and explain why.
    fn show_merge(self: &Rc<Self>, what: Comparison, asked: Option<u64>) {
        if self.is_shell_remote() {
            if asked.is_some() {
                (self.hooks.toast)("Resolve this host's merge conflict in its terminal");
            }
            return;
        }
        let (panel, vault, generation) =
            (self.clone(), self.source(), self.source_generation.get());
        glib::spawn_future_local(async move {
            let read = {
                let (repo, rel) = (what.repo.clone(), what.rel.clone());
                crate::work::off_thread("git", move || {
                    [":1", ":2", ":3"].map(|stage| vault.git_show(&repo, stage, &rel))
                })
                .await
            };
            let fresh = panel.source_generation.get() == generation
                && asked.is_none_or(|asked| panel.compares.asked.get() == asked);
            let Some(read) = read.filter(|_| fresh) else {
                return;
            };
            let name = split_name(&what.rel).1.to_string();
            let [base, current, incoming] = match read {
                [Ok(base), Ok(current), Ok(incoming)] => [base, current, incoming],
                read => {
                    let why = read.into_iter().find_map(Result::err);
                    let why = why.map(|e| format!("{e:#}")).unwrap_or_default();
                    let why = format!("Cannot read {name}'s conflict: {why}");
                    let (weak, rel, key) = (Rc::downgrade(&panel), what.rel.clone(), what.key);
                    let retry = {
                        let key = key.clone();
                        move || {
                            if let Some(panel) = weak.upgrade() {
                                panel.open_merge(&rel, &key);
                            }
                        }
                    };
                    let failed = asked.is_some() && (panel.hooks.fail)(&key, &why, Box::new(retry));
                    if !failed {
                        (panel.hooks.toast)(&why);
                    }
                    return;
                }
            };
            let say = |why: &str| {
                (panel.hooks.toast)(&format!("{name} {why}"));
                match asked {
                    Some(_) => (panel.hooks.open)(&what.key),
                    None => (panel.hooks.leave)(&what.key),
                }
            };
            let (current, incoming) = match (current, incoming) {
                (Some(current), Some(incoming)) => (current, incoming),
                (None, None) if asked.is_none() => return,
                _ => return say("was deleted on one side: keep it with Stage, or delete it"),
            };
            let text = |blob: Option<Blob>| match blob {
                Some(Blob::Text(text)) => Some(text),
                Some(Blob::Binary) => None,
                None => Some(String::new()),
            };
            let [Some(base), Some(current), Some(incoming)] =
                [text(base), text(Some(current)), text(Some(incoming))]
            else {
                return say("is binary");
            };
            let (weak, key) = (Rc::downgrade(&panel), what.key.clone());
            let register = Box::new(move |merge: Weak<Merge>| {
                if let Some(panel) = weak.upgrade() {
                    panel.watch(what, Target::Merge(merge));
                }
            });
            (panel.hooks.merge_file)(&key, [base, current, incoming], asked.is_none(), register);
        });
    }

    /// Open `what` again as a session restore puts it back, kept under the tab key `kept`: into
    /// the pane the restore keeps for its tab, in front of nothing, and saying nothing where
    /// there is nothing left to show. A tab of its own is back at once, on the loading page until
    /// git answers, as a row's click puts it up; a file's own tab is back already. `done` runs
    /// once it is in its place or given up.
    pub fn restore(self: &Rc<Self>, what: Comparison, kept: &str, done: impl FnOnce() + 'static) {
        if what.sides == Sides::Merge {
            self.show_merge(what, None);
            return done();
        }
        // An `.xml`'s working tree was kept in a tab of its own as a diagram's, and is back as one.
        if kept != what.key && self.undecided(&what) {
            self.compares.drawings.borrow_mut().insert(what.key.clone());
        }
        let held = !self.in_file_tab(&what);
        let mut done = Some(done);
        if held {
            self.hold_diff(&what, true);
            if let Some(done) = done.take() {
                done();
            }
        }
        let (panel, vault, generation) =
            (self.clone(), self.source(), self.source_generation.get());
        let key = self.tab_key(&what);
        glib::spawn_future_local(async move {
            let read = {
                let what = what.clone();
                crate::work::off_thread("git", move || {
                    #[cfg(feature = "bench")]
                    crate::bench::hold(&crate::bench::SLOW_READ_MS);
                    read(&what, &vault)
                })
                .await
            };
            let shown = match read {
                Some(Ok(read)) if panel.source_generation.get() == generation => {
                    panel.show(what, read, true)
                }
                Some(Err(why)) if held => {
                    panel.fail(&key, &why, what);
                    false
                }
                Some(Err(why)) => {
                    tracing::debug!("{why}");
                    false
                }
                _ => false,
            };
            if held && !shown {
                (panel.hooks.let_go)(&key);
            }
            if let Some(done) = done {
                done();
            }
        });
    }

    /// The comparisons open, each under the key of the tab showing it: what a session keeps.
    pub fn kept(&self) -> Vec<(String, Comparison)> {
        let watches = self.compares.watches.borrow();
        let tab = |w: &Watch| match &w.target {
            Target::Tab(compare) => compare.upgrade().map(|_| w.what.key.clone()),
            Target::Diff(tab) => tab.upgrade().map(|tab| tab.key()),
            Target::Merge(merge) => merge.upgrade().map(|_| w.what.key.clone()),
        };
        watches
            .iter()
            .filter_map(|w| Some((tab(w)?, w.what.clone())))
            .collect()
    }

    /// Put a freshly read comparison on screen, and remember it for the refreshes to come and
    /// for the session, answering whether it went into the tab put up for it. A `restored` one
    /// says nothing where it shows nothing: the reader did not ask for it in this sitting.
    fn show(self: &Rc<Self>, what: Comparison, read: (Blob, Blob), restored: bool) -> bool {
        let name = split_name(&what.rel).1.to_string();
        let say = {
            let panel = Rc::downgrade(self);
            move |text: &str| {
                if let Some(panel) = panel.upgrade().filter(|_| !restored) {
                    (panel.hooks.toast)(text);
                }
            }
        };
        // The same test the tab opener uses: a diff of two binaries is noise, so the row shows
        // the file as it is now instead.
        let (Blob::Text(left), Blob::Text(right)) = read else {
            if !restored {
                self.open_current(&what);
            }
            return false;
        };
        let (left_title, right_title) = titles(&what);
        let nothing = nothing_to_show(&what.sides);
        let endings = line_endings_only(&left, &right);
        let unchanged = left == right;
        match what.sides.clone() {
            // The working tree is the file itself, so the comparison lives in its tab and the
            // refresh only ever has the index side to re-read.
            Sides::Worktree if self.in_file_tab(&what) => {
                let (panel, key) = (Rc::downgrade(self), what.key.clone());
                let register = move |compare: Weak<Compare>| {
                    let Some(panel) = panel.upgrade() else {
                        return false;
                    };
                    if let Some(compare) = compare.upgrade() {
                        // A row names a path; it does not hold what git said about it. By the
                        // time the comparison is read the file may have been staged, discarded
                        // or committed — from the pane itself, or from a terminal — and then the
                        // two sides carry the same text and the comparison shows nothing. Two
                        // identical columns are not an answer: say so and ask git again, so the
                        // row goes as well. Unless the file's line endings are all that changed,
                        // which git goes on listing however often it is asked. And unless the
                        // disk does differ from the index, and it is the tab that has not caught
                        // up with the disk yet: the tab reads it again as it opens (`compare_file`)
                        // and the comparison is laid again over what it reads.
                        if compare.counts().1 == 0 {
                            if endings {
                                say(&format!("{name} differs only in line endings"));
                                return false;
                            }
                            if unchanged {
                                say(&format!("{name} {nothing}"));
                                if !restored {
                                    panel.schedule_refresh(Depth::Everything);
                                }
                                return false;
                            }
                        }
                        panel.offer_lines(&compare, &what);
                    }
                    panel.watch(what, Target::Tab(compare));
                    true
                };
                (self.hooks.compare_file)(&key, &left_title, &left, restored, Box::new(register));
                true
            }
            // A host shell has no editable file tab on this machine, nor a diagram a text one; its
            // worktree comparison uses the same read-only diff as staged and historical changes.
            Sides::Worktree
            | Sides::Staged { .. }
            | Sides::Deleted
            | Sides::Commit { .. }
            | Sides::Merge => {
                // The same test, made where this side can make it: before the tab is opened
                // rather than once it holds a comparison. A Staged row the index has outgrown
                // and a file listed under a commit that did not change it both read the same
                // text twice, and a tab of two identical columns is not an answer.
                if left == right {
                    say(&format!("{name} {nothing}"));
                    if !restored {
                        self.schedule_refresh(Depth::Everything);
                    }
                    return false;
                }
                if endings {
                    say(&format!("{name} differs only in line endings"));
                    return false;
                }
                let key = self.tab_key(&what);
                let tab = (self.hooks.open_diff)(
                    &key,
                    &what.key,
                    &right_title,
                    (&left_title, &left),
                    (&right_title, &right),
                    restored,
                );
                let Some(tab) = tab else {
                    return false;
                };
                if shows_alone(&what.sides, &right) {
                    tab.offer_alone();
                }
                if let Some(drawing) = tab.drawing_face() {
                    drawing.set_revisions(revisions(&what, &self.source()));
                }
                self.offer_lines(tab.comparison(), &what);
                self.watch(what, Target::Diff(Rc::downgrade(&tab)));
                true
            }
        }
    }

    /// Open the binary file `what` names as it is now, as a click on it in the Files tree does: an
    /// image or a PDF in its viewer, anything else on the Binary File page. One gone from the disk
    /// — deleted, or moved since the commit that listed it — has nothing to show, which the pane
    /// says. A local file outside the vault is left to the open, which looks for it itself;
    /// a remote path must never be mistaken for a file on this machine.
    fn open_current(self: &Rc<Self>, what: &Comparison) {
        if matches!(self.source().as_ref(), Source::Remote { .. }) {
            return (self.hooks.toast)("Open this host's binary file in its terminal");
        }
        let key = vault_key(&self.source().key_root(), &what.repo, &what.rel);
        let name = split_name(&what.rel).1.to_string();
        let (panel, vault, asked) = (self.clone(), self.source(), self.compares.asked.get());
        glib::spawn_future_local(async move {
            let there = {
                let key = key.clone();
                crate::work::off_thread("git", move || {
                    Path::new(&key).is_absolute() || vault.exists(&key)
                })
                .await
            };
            if panel.compares.asked.get() != asked {
                return;
            }
            match there {
                Some(true) => (panel.hooks.open)(&key),
                Some(false) => {
                    (panel.hooks.toast)(&format!("{name} is binary and no longer on disk"))
                }
                None => {}
            }
        });
    }

    /// Stage Selected Lines and Revert Selected Lines on a comparison of the working tree with
    /// the index, with Stage and Revert on each of its hunks, Unstage Selected Lines on one of the
    /// index with HEAD, and nothing on the rest. What is staged or unstaged is the index's text
    /// with the selected changes made or undone, worked out from the two texts on screen, which
    /// are what the selection was made in.
    fn offer_lines(self: &Rc<Self>, compare: &Rc<Compare>, what: &Comparison) {
        let (name, label, unstage) = match what.sides {
            Sides::Worktree => ("stage", "Stage Selected Lines", false),
            Sides::Staged { .. } => ("unstage", "Unstage Selected Lines", true),
            Sides::Deleted | Sides::Commit { .. } | Sides::Merge => return,
        };
        let (panel, repo, rel, generation) = (
            Rc::downgrade(self),
            what.repo.clone(),
            what.rel.clone(),
            self.source_generation.get(),
        );
        let stage: OnLines = Rc::new(move |side, lines, old, new| {
            let Some(panel) = panel.upgrade() else {
                return;
            };
            if panel.source_generation.get() != generation {
                return (panel.hooks.toast)("Git source changed; reopen this comparison to stage");
            }
            // The index is the left side of the one and the right side of the other.
            let (text, index) = match unstage {
                false => (diff::apply_lines(old, new, side, lines), old),
                true => (diff::revert_lines(old, new, side, lines), new),
            };
            if text == index {
                return (panel.hooks.toast)("No changes in the selection");
            }
            panel.stage_text(repo.clone(), rel.clone(), text, unstage);
        });
        let mut entries = vec![(name, label, stage.clone())];
        // The working tree is the file's own tab, so its side of the comparison is the editor:
        // the selected lines go back to the index's there, as an edit Ctrl+Z takes back, and are
        // saved as any edit is. A tab of its own has no editor to take them back in.
        if !unstage && !self.in_file_tab(what) {
            compare.offer_hunks(vec![(
                "go-previous-symbolic",
                "Stage",
                "Stage this hunk",
                stage,
            )]);
        } else if !unstage {
            let (panel, weak) = (Rc::downgrade(self), Rc::downgrade(compare));
            let revert: OnLines = Rc::new(move |side, lines, old, new| {
                let (Some(panel), Some(compare)) = (panel.upgrade(), weak.upgrade()) else {
                    return;
                };
                if panel.source_generation.get() != generation {
                    return (panel.hooks.toast)("Git source changed; reopen this comparison");
                }
                let text = diff::revert_lines(old, new, side, lines);
                if text == new {
                    return (panel.hooks.toast)("No changes in the selection");
                }
                compare.rewrite_mine(&text);
            });
            entries.push(("revert", "Revert Selected Lines", revert.clone()));
            // Each arrow points where the lines go, from the half they come from.
            compare.offer_hunks(vec![
                (
                    "go-next-symbolic",
                    "Revert",
                    "Revert this hunk to the index",
                    revert,
                ),
                ("go-previous-symbolic", "Stage", "Stage this hunk", stage),
            ]);
        }
        compare.offer(entries);
    }

    /// The working-tree comparison of `key`, for the bench: the vault root is the repository,
    /// so the key is the path git knows.
    #[cfg(feature = "bench")]
    pub fn compare_worktree(self: &Rc<Self>, key: &str) {
        self.compare(key, key, Sides::Worktree);
    }

    /// The staged comparison of `key`, HEAD against the index, likewise.
    #[cfg(feature = "bench")]
    pub fn compare_staged(self: &Rc<Self>, key: &str) {
        self.compare(key, key, Sides::Staged { orig: None });
    }

    /// The comparison a file under a history row opens: `oid` against `parent`, likewise.
    #[cfg(feature = "bench")]
    pub fn compare_commit(self: &Rc<Self>, key: &str, oid: &str, parent: &str) {
        let sides = Sides::Commit {
            oid: oid.to_string(),
            parent: Some(parent.to_string()),
            orig: None,
        };
        self.compare(key, key, sides);
    }

    /// One watch per comparison: asking for the same one again replaces the old entry.
    fn watch(&self, what: Comparison, target: Target) {
        let mut watches = self.compares.watches.borrow_mut();
        watches.retain(|w| !(w.what.key == what.key && tag(&w.what.sides) == tag(&what.sides)));
        watches.push(Watch { what, target });
    }

    /// Re-read every comparison still open, now that what git says has moved under it. A commit
    /// never changes; the index does. A merge ends once git no longer lists its file as unmerged,
    /// and a working-tree comparison of a file a merge has since left unmerged becomes its merge:
    /// told from the status this refresh read, git refusing the index side of such a file.
    pub(super) fn reload_diffs(self: &Rc<Self>) {
        self.compares
            .watches
            .borrow_mut()
            .retain(|w| w.target.alive());
        let (open, mut watches) = (self.compares.watches.borrow().clone(), Vec::new());
        for w in open {
            match (&w.what.sides, self.unmerged(&w.what)) {
                (Sides::Merge, Some(false)) => (self.hooks.leave)(&w.what.key),
                (Sides::Worktree, Some(true)) => {
                    let sides = Sides::Merge;
                    self.show_merge(Comparison { sides, ..w.what }, None);
                }
                (Sides::Commit { .. } | Sides::Merge, _) => {}
                _ => watches.push(w),
            }
        }
        if watches.is_empty() {
            return;
        }
        let vault = self.source();
        let (weak, generation) = (Rc::downgrade(self), self.source_generation.get());
        glib::spawn_future_local(async move {
            let reads = {
                let whats: Vec<Comparison> = watches.iter().map(|w| w.what.clone()).collect();
                crate::work::off_thread("git", move || {
                    whats.iter().map(|w| read(w, &vault)).collect::<Vec<_>>()
                })
                .await
            };
            let Some(reads) = reads.filter(|_| {
                weak.upgrade()
                    .is_some_and(|panel| panel.source_generation.get() == generation)
            }) else {
                return;
            };
            for (watch, read) in watches.into_iter().zip(reads) {
                // What could not be read leaves the comparison showing what it had.
                let Ok((Blob::Text(left), Blob::Text(right))) =
                    read.inspect_err(|why| tracing::debug!("{why}"))
                else {
                    continue;
                };
                match watch.target {
                    Target::Tab(compare) => {
                        if let Some(compare) = compare.upgrade() {
                            compare.set_side(Side::Old, &left);
                        }
                    }
                    Target::Diff(tab) => {
                        if let Some(tab) = tab.upgrade() {
                            tab.set_texts(&left, &right);
                            if let Some(drawing) = tab.drawing_face() {
                                drawing.index_changed();
                            }
                        }
                    }
                    // Never re-read: the conflict's stages stay what they were until it ends.
                    Target::Merge(_) => {}
                }
            }
        });
    }

    /// Whether the last refresh found `what`'s file unmerged, `None` where it read nothing of its
    /// repository.
    fn unmerged(&self, what: &Comparison) -> Option<bool> {
        let state = self.state.borrow();
        let at = state.repos.iter().position(|repo| *repo == what.repo)?;
        let status = state.statuses.get(at)?;
        Some(status.conflicts().any(|entry| entry.path == what.rel))
    }

    /// The merge open on `key`, which Mark Resolved stages.
    pub(super) fn merge_on(&self, key: &str) -> Option<Comparison> {
        let watches = self.compares.watches.borrow();
        let open = watches.iter().filter(|w| w.target.alive());
        open.map(|w| &w.what)
            .find(|what| what.key == key && what.sides == Sides::Merge)
            .cloned()
    }
}

/// Both columns' titles, the left one first: each file's name and its side.
fn titles(what: &Comparison) -> (String, String) {
    let left = split_name(left_rel(what)).1;
    let right = split_name(&what.rel).1;
    (
        format!("{left} ({})", left_title(&what.sides)),
        format!("{right} ({})", right_title(&what.sides)),
    )
}

/// The revision the left pane reads, `None` meaning there is nothing on that side at all.
fn left_rev(sides: &Sides) -> Option<&str> {
    match sides {
        Sides::Staged { .. } => Some("HEAD"),
        Sides::Worktree | Sides::Deleted => Some(""),
        Sides::Commit { parent, .. } => parent.as_deref(),
        Sides::Merge => Some(":2"),
    }
}

fn left_title(sides: &Sides) -> String {
    match sides {
        Sides::Staged { .. } => "HEAD".to_string(),
        Sides::Worktree | Sides::Deleted => "Index".to_string(),
        Sides::Commit { parent, .. } => match parent {
            Some(parent) => short(parent),
            None => "Nothing".to_string(),
        },
        Sides::Merge => "Current".to_string(),
    }
}

fn right_title(sides: &Sides) -> String {
    match sides {
        Sides::Staged { .. } => "Index".to_string(),
        Sides::Worktree => "Working Tree".to_string(),
        Sides::Deleted => "Deleted".to_string(),
        Sides::Commit { oid, .. } => short(oid),
        Sides::Merge => "Incoming".to_string(),
    }
}

/// What a comparison whose two sides carry the same text says instead of showing them. A row
/// names a path; it does not hold what git said about it, and a commit's file list is read once
/// and stays where it is, so either can be older than the repository it describes.
fn nothing_to_show(sides: &Sides) -> &'static str {
    match sides {
        Sides::Staged { .. } => "has no staged changes",
        Sides::Worktree | Sides::Deleted => "has no unstaged changes",
        Sides::Commit { .. } => "is unchanged in this commit",
        Sides::Merge => "has no conflict",
    }
}

/// Whether a comparison's tab offers its right side alone, Show Changes let go: a file from the
/// history, as the commit left it, unless the commit deleted it and left nothing to show.
fn shows_alone(sides: &Sides, right: &str) -> bool {
    matches!(sides, Sides::Commit { .. }) && !right.is_empty()
}

/// What keys the tab, so the comparisons of one file are a tab each and asking twice reveals the
/// one already open.
fn tag(sides: &Sides) -> String {
    match sides {
        Sides::Staged { .. } => "index".to_string(),
        Sides::Worktree => "worktree".to_string(),
        Sides::Deleted => "deleted".to_string(),
        Sides::Commit { oid, .. } => format!("commit:{}", short(oid)),
        Sides::Merge => "merge".to_string(),
    }
}

/// Whether `left` and `right` differ in their line endings and in nothing else. The panes hold
/// `\n` endings whatever the file has, so such a comparison would open with nothing marked in it.
fn line_endings_only(left: &str, right: &str) -> bool {
    left != right && crate::diff::normalise(left) == crate::diff::normalise(right)
}

/// A comparison that is open: what it compares, the half the worker reads with, and where it
/// is on screen.
#[derive(Clone)]
struct Watch {
    what: Comparison,
    target: Target,
}

#[derive(Clone)]
enum Target {
    /// The file's own tab, comparing its buffer with the index.
    Tab(Weak<Compare>),
    /// A tab of its own over two blobs.
    Diff(Weak<DiffTab>),
    /// The file's own tab, merging it.
    Merge(Weak<Merge>),
}

impl Target {
    fn alive(&self) -> bool {
        match self {
            Target::Tab(w) => w.strong_count() > 0,
            Target::Diff(w) => w.strong_count() > 0,
            Target::Merge(w) => w.strong_count() > 0,
        }
    }
}

/// Both sides of `what`, on the worker, or the toast that says which one could not be read.
fn read(what: &Comparison, vault: &Source) -> Result<(Blob, Blob), String> {
    let left = match left_rev(&what.sides) {
        Some(rev) => side(what, vault, rev, left_rel(what))?,
        None => Blob::Text(String::new()),
    };
    let right = match &what.sides {
        Sides::Staged { .. } => side(what, vault, "", &what.rel)?,
        // The working tree side is the file itself, which on a remote vault is on the other
        // machine: reading it through the vault is what makes the diff work there as well
        // as here. It is read even though the tab shows its own buffer, so that the same
        // hop answers "is this binary" for both.
        Sides::Worktree => worktree(what, vault)?,
        Sides::Deleted => Blob::Text(String::new()),
        Sides::Commit { oid, .. } => side(what, vault, oid, &what.rel)?,
        Sides::Merge => side(what, vault, ":3", &what.rel)?,
    };
    Ok((left, right))
}

/// The path the left side is read at: the old one, where a commit or the index renamed the file.
fn left_rel(what: &Comparison) -> &str {
    match &what.sides {
        Sides::Staged { orig: Some(orig) }
        | Sides::Commit {
            orig: Some(orig), ..
        } => orig,
        _ => &what.rel,
    }
}

/// Each side of a diagram's comparison at its revision, which its pictures are read at, the old
/// one first: `None` for the working tree, whose pictures are today's files. A picture outside
/// the repository, which git has no revision of, is read as one that is not there.
fn revisions(what: &Comparison, source: &Arc<Source>) -> [Option<At>; 2] {
    let right = match &what.sides {
        Sides::Staged { .. } => Some(""),
        Sides::Worktree | Sides::Deleted => None,
        Sides::Commit { oid, .. } => Some(oid.as_str()),
        Sides::Merge => Some(":3"),
    };
    let left = left_rev(&what.sides).map(|rev| (rev, left_rel(what)));
    [left, right.map(|rev| (rev, what.rel.as_str()))].map(|side| {
        let (rev, rel) = side?;
        let (source, repo, at) = (source.clone(), what.repo.clone(), rev.to_string());
        Some(At {
            key: super::vault_key(&source.key_root(), &what.repo, rel),
            rev: rev.to_string(),
            read: Arc::new(move |key: &str| {
                let full = source.key_root().join(key);
                let rel = full.strip_prefix(&repo.root).ok()?.to_str()?;
                source.git_show_bytes(&repo, &at, rel).ok().flatten()
            }),
        })
    })
}

/// `rel` at `rev`. A file git has none of there is a new or deleted file, and an empty string is
/// exactly the right thing to diff against. A read that failed is not that: an empty side would
/// draw the whole file as added or deleted, so it is the toast instead.
fn side(what: &Comparison, vault: &Source, rev: &str, rel: &str) -> Result<Blob, String> {
    match vault.git_show(&what.repo, rev, rel) {
        Ok(blob) => Ok(blob.unwrap_or_else(|| Blob::Text(String::new()))),
        Err(e) => {
            let at = match rev {
                "" => "the index".to_string(),
                rev => short(rev),
            };
            Err(format!("Cannot read {} at {at}: {e:#}", split_name(rel).1))
        }
    }
}

/// Read the disk side of a comparison from its repository's machine.
fn worktree(what: &Comparison, vault: &Source) -> Result<Blob, String> {
    let read = vault.read_text(&what.repo, &what.rel);
    match read {
        // With the line endings the file has, each line its own, which reading it as text
        // takes away: a change of those alone is a change to git, and [`line_endings_only`]
        // has to see it. A file that is not UTF-8 cannot be read as it is, and has CRLF put
        // back on every line.
        Ok(accent_api::fs::Read::Text(t)) if t.crlf => {
            if t.lossy {
                return Ok(Blob::Text(accent_api::fs::for_disk(&t.text, true, false)));
            }
            match vault.read(&what.repo, &what.rel) {
                Ok((text, _)) => Ok(Blob::Text(text)),
                Err(e) => worktree_error(&what.rel, e),
            }
        }
        Ok(accent_api::fs::Read::Text(t)) => Ok(Blob::Text(t.text)),
        Ok(_) => Ok(Blob::Binary),
        Err(e) => worktree_error(&what.rel, e),
    }
}

/// A file that disappeared is a deletion; a failed read must stay an error.
fn worktree_error(rel: &str, error: accent_api::Error) -> Result<Blob, String> {
    match error {
        accent_api::Error::Core(accent_core::Error::NotFound(_)) => Ok(Blob::Text(String::new())),
        error => Err(format!(
            "Cannot read {} in the worktree: {error:#}",
            split_name(rel).1
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_of_line_endings_alone_is_told_from_no_change_and_from_an_edit() {
        assert!(line_endings_only("a\r\nb\r\n", "a\nb\n"));
        assert!(!line_endings_only("a\nb\n", "a\nb\n"), "no change at all");
        assert!(
            !line_endings_only("a\r\nb\r\n", "a\nc\n"),
            "an edit as well"
        );
    }

    #[test]
    fn a_comparison_with_nothing_in_it_names_the_side_the_row_came_from() {
        let commit = Sides::Commit {
            oid: "abc1234".to_string(),
            parent: None,
            orig: None,
        };
        assert_eq!(
            nothing_to_show(&Sides::Staged { orig: None }),
            "has no staged changes"
        );
        assert_eq!(nothing_to_show(&commit), "is unchanged in this commit");
        // A deleted file's row sits in the same section as a modified one, and says the same.
        assert_eq!(
            nothing_to_show(&Sides::Deleted),
            nothing_to_show(&Sides::Worktree)
        );
    }

    #[test]
    fn only_a_file_a_commit_left_behind_is_shown_alone() {
        let commit = Sides::Commit {
            oid: "abc1234".to_string(),
            parent: None,
            orig: None,
        };
        assert!(shows_alone(&commit, "# Note\n"));
        assert!(!shows_alone(&commit, ""), "the commit deleted it");
        assert!(!shows_alone(&Sides::Staged { orig: None }, "# Note\n"));
    }

    #[test]
    fn worktree_read_errors_only_look_empty_when_the_file_is_missing() {
        let missing = accent_core::Error::NotFound("/repo/a.md".into()).into();
        assert!(matches!(
            worktree_error("a.md", missing),
            Ok(Blob::Text(text)) if text.is_empty()
        ));
        let timeout = accent_api::Error::Remote("read timed out".into());
        assert_eq!(
            worktree_error("a.md", timeout).unwrap_err(),
            "Cannot read a.md in the worktree: read timed out"
        );
        let refused = accent_core::Error::Invalid("path leaves the repository".into()).into();
        assert!(
            worktree_error("a.md", refused)
                .unwrap_err()
                .contains("path leaves the repository")
        );
    }
}

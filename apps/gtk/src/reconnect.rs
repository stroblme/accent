//! Reconnect automatically after an established remote link drops.
//!
//! Quiet attempts wait 1, 2, 4, 8 and 16 seconds, then 30 seconds, and stop after ten minutes.
//! The banner counts down; Reconnect Now may prompt for a passphrase. Initial failures and
//! host refusals keep a manual Reconnect button because automatic retries cannot help.

use super::*;

/// How long after the drop the automatic attempts stop.
const GIVE_UP: Duration = Duration::from_secs(10 * 60);

/// The wait before the `n`th automatic attempt after a drop, counting from zero.
pub fn backoff(n: u32) -> Duration {
    Duration::from_secs(match n {
        0..=4 => 1 << n,
        _ => 30,
    })
}

/// Where a window's automatic reconnect has got to.
#[derive(Default)]
pub struct Retry {
    /// Whether the vault has ever answered: only a link that was up is worth waiting for.
    was_up: Cell<bool>,
    /// Drop time for [`GIVE_UP`], retained until reconnection so failed manual retries do not reset it.
    since: Cell<Option<Instant>>,
    /// What the banner says was lost, across the failed attempts that follow it.
    lost: RefCell<String>,
    /// Attempt count used to increase the next delay.
    attempts: Cell<u32>,
    /// The once-a-second tick counting down to the next attempt.
    tick: RefCell<Option<glib::SourceId>>,
}

impl Retry {
    fn stop(&self) {
        if let Some(tick) = self.tick.take() {
            tick.remove();
        }
    }
}

impl App {
    /// A remote vault is still coming up. It reads as the same wait as indexing, because
    /// that is what it is: the window is open and the files are not there yet.
    /// The bar carries the one step that can measure itself, the upload, and pulses
    /// through the rest; the text says which step it is.
    pub fn on_connecting(&self, what: &str, fraction: Option<f64>) {
        self.statusbar.set_progress(Some(&format!("{what}…")));
        self.connect.show(fraction);
        // A reconnect keeps its banner up while it works, so that banner says which step
        // it is on rather than sitting on one word through a 6.4 MB upload.
        if self.connection.is_revealed() {
            self.connection.set_title(&format!("{what}…"));
        }
    }

    /// The vault answers from here on. Everything asked while it did not was told so
    /// rather than made to wait, so all of it is asked again — and the tabs the session
    /// was holding are opened now that there is something to open them from.
    pub fn on_connected(self: &Rc<Self>) {
        // A new link, which says for itself whether it is slow.
        self.statusbar.set_slow(None);
        self.statusbar.set_progress(None);
        self.connect.hide();
        self.connection_up();
        // Before a file opens in a terminal editor there, which runs the program it has.
        self.probe_host();
        // A new server is a new worker on the host.
        self.unwatched.set_revealed(false);
        // A new server has each document as the tab last tried to send it, and an edit
        // refused while it was coming up is newer; the refresh sends that, and asks for
        // the symbols and folds of a server that has only just heard of the tab.
        for tab in self.open_tabs() {
            lang::resync(&tab);
        }
        for notebook in self.notebooks() {
            notebook.resync_language();
        }
        // Named again first, then listed afresh by a refresh of its own.
        self.rearm_outside();
        if let Some(tree) = self.tree.get() {
            tree.refresh();
        }
        if let Some(sidebar) = self.sidebar.get() {
            sidebar.mark_tags_dirty();
            sidebar.refresh_ports();
        }
        if let Some(git) = self.git.get() {
            // Nothing was discovered while the link was down, so this starts at the top.
            git.schedule_refresh(git::Depth::Discover);
        }
        self.refresh_corpus(false);
        self.refresh_symbols();
        // A file the host changed while the link was down is news to no tab: the new
        // server reports only what its own walk wrote, which the old one or another accent
        // on the host may have written first, and its report can land before this, when
        // no stat is answered. So every document open across the drop looks at its file
        // again, as a watcher's news makes it (a text reads only a file that moved), and a
        // PDF drawn on meanwhile sends what it holds instead. The session's are read fresh.
        for file in self.docs().iter().filter_map(Doc::file) {
            self.changed_on_disk(&file);
        }
        self.restore_session();
        self.sync_active();
        // What was drawn while the link was down in a tab closed since reached only the
        // file here, and the notes' page links into it were not rewritten.
        self.push_closed_pdfs();
        self.relink_all();
        // A remote shell the drop ended kept its tab, and starts again in it; one whose tab
        // was closed meanwhile is ended now.
        for term in self.terminals() {
            term.reopen();
        }
        if let Some(remote) = self.vault().and_then(|v| v.remote()) {
            terminal::end_orphans(remote.control_path());
        }
    }

    /// The vault answers: nothing left to count down to, and the next drop starts from one
    /// second again.
    pub fn connection_up(&self) {
        let retry = &self.retry;
        retry.stop();
        retry.was_up.set(true);
        retry.since.set(None);
        retry.attempts.set(0);
        self.hide_connection_banner();
    }

    /// The link went, or an attempt to bring it back failed.
    pub fn connection_down(self: &Rc<Self>, why: &str) {
        let retry = &self.retry;
        retry.stop();
        if !retry.was_up.get() {
            return self.show_connection_banner(why);
        }
        let since = match retry.since.get() {
            Some(since) => {
                tracing::info!("reconnecting to {}: {why}", self.host());
                since
            }
            None => {
                retry.lost.replace(why.to_string());
                retry.attempts.set(0);
                let now = Instant::now();
                retry.since.set(Some(now));
                now
            }
        };
        if since.elapsed() >= GIVE_UP {
            return self.show_connection_banner(why);
        }
        let n = retry.attempts.get();
        retry.attempts.set(n + 1);
        self.count_down(Instant::now() + backoff(n));
    }

    /// Stop automatic retries after a host refusal; keep manual Reconnect for host-side repairs.
    pub fn connection_refused(&self, why: &str) {
        self.retry.stop();
        self.show_connection_banner(why);
    }

    /// The banner's button: an attempt that may prompt, whatever was counting down.
    pub fn reconnect_now(&self) {
        self.retry.stop();
        self.say_reconnecting();
        if let Some(vault) = self.vault() {
            vault.reconnect();
        }
    }

    /// Update the reconnect countdown every second. Weak window ownership stops ticks after closure.
    fn count_down(self: &Rc<Self>, at: Instant) {
        self.say_count(at);
        self.connection.set_button_label(Some("Reconnect Now"));
        self.connection.set_revealed(true);
        let app = Rc::downgrade(self);
        let tick = glib::timeout_add_local(Duration::from_secs(1), move || {
            let Some(app) = app.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if Instant::now() < at {
                app.say_count(at);
                return glib::ControlFlow::Continue;
            }
            // Gone from the slot before it returns, so nothing removes it a second time.
            app.retry.tick.take();
            app.say_reconnecting();
            if let Some(remote) = app.vault().and_then(|v| v.remote()) {
                remote.reconnect_quietly();
            }
            glib::ControlFlow::Break
        });
        self.retry.tick.replace(Some(tick));
    }

    /// Say an attempt is under way, the button gone until it answers; a keyboard on the button
    /// goes back to the document.
    fn say_reconnecting(&self) {
        let focused = (self.connection.state_flags()).contains(gtk::StateFlags::FOCUS_WITHIN);
        self.connection.set_title("Reconnecting…");
        self.connection.set_button_label(None);
        if focused {
            self.focus_document(&self.pane());
        }
    }

    fn say_count(&self, at: Instant) {
        let left = at.saturating_duration_since(Instant::now()).as_secs_f64();
        self.connection.set_title(&format!(
            "{} · Reconnecting in {} s",
            self.retry.lost.borrow(),
            left.ceil().max(1.0) as u64
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wait_doubles_to_sixteen_seconds_and_then_holds_at_thirty() {
        let waits: Vec<u64> = (0..8).map(|n| backoff(n).as_secs()).collect();
        assert_eq!(waits, [1, 2, 4, 8, 16, 30, 30, 30]);
        assert_eq!(backoff(u32::MAX), Duration::from_secs(30));
    }
}

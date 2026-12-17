//! A remote vault's link as the window shows it: what is asked again once it answers, the banner
//! while it does not, and the automatic reconnect after an established link drops.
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

/// Where a window's automatic reconnect has got to, and the banner that says so.
pub struct Retry {
    /// Persistent reconnect banner for all tabs when a remote vault stops answering.
    /// Use a banner because the disconnected state needs a decision.
    banner: adw::Banner,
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
    pub fn new(banner: adw::Banner) -> Retry {
        Retry {
            banner,
            was_up: Cell::default(),
            since: Cell::default(),
            lost: RefCell::default(),
            attempts: Cell::default(),
            tick: RefCell::default(),
        }
    }

    fn stop(&self) {
        if let Some(tick) = self.tick.take() {
            tick.remove();
        }
    }

    /// Say `why` the vault does not answer, with a Reconnect button. The tabs stay as they are:
    /// unsaved edits live in their buffers, and a save that fails says so in a toast.
    pub fn show(&self, why: &str) {
        self.banner.set_title(why);
        self.banner.set_button_label(Some("Reconnect"));
        self.banner.set_revealed(true);
    }

    pub fn hide(&self) {
        self.banner.set_revealed(false);
    }

    /// Whether the banner is up.
    pub fn is_shown(&self) -> bool {
        self.banner.is_revealed()
    }

    /// Call `reconnect` on a press of the banner's one button.
    pub fn connect_reconnect(&self, reconnect: impl Fn() + 'static) {
        self.banner.connect_button_clicked(move |_| reconnect());
    }

    fn say(&self, title: &str) {
        self.banner.set_title(title);
    }

    /// Count down to the attempt at `at`, the button offering not to wait for it.
    fn count(&self, at: Instant) {
        self.say_count(at);
        self.banner.set_button_label(Some("Reconnect Now"));
        self.banner.set_revealed(true);
    }

    fn say_count(&self, at: Instant) {
        let left = at.saturating_duration_since(Instant::now()).as_secs_f64();
        self.banner.set_title(&format!(
            "{} · Reconnecting in {} s",
            self.lost.borrow(),
            left.ceil().max(1.0) as u64
        ));
    }

    /// Say an attempt is under way, the button gone until it answers, and whether the keyboard
    /// was on the button, which then goes back to the document.
    fn say_reconnecting(&self) -> bool {
        let focused = (self.banner.state_flags()).contains(gtk::StateFlags::FOCUS_WITHIN);
        self.banner.set_title("Reconnecting…");
        self.banner.set_button_label(None);
        focused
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
        if self.retry.is_shown() {
            self.retry.say(&format!("{what}…"));
        }
    }

    /// The vault answers from here on. Everything asked while it did not was told so
    /// rather than made to wait, so all of it is asked again — and the tabs the session
    /// was holding are opened now that there is something to open them from.
    pub fn on_connected(self: &Rc<Self>) {
        // A new link, which says for itself whether it is slow.
        self.link_settled();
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

    /// The link went, or the host `refused` the vault, which no automatic attempt can help. The
    /// banner speaks for a link that went, a slow one included.
    pub fn on_lost(self: &Rc<Self>, why: &str, refused: bool) {
        self.link_settled();
        if refused {
            return self.connection_refused(why);
        }
        self.connection_down(why);
        self.debug_lost();
        self.kernels_lost();
    }

    /// The link came up or went: the status bar's readouts of its speed and of its coming up go,
    /// and so does the bar above it.
    fn link_settled(&self) {
        self.statusbar.set_slow(None);
        self.statusbar.set_progress(None);
        self.connect.hide();
    }

    /// The vault answers: nothing left to count down to, and the next drop starts from one
    /// second again.
    pub fn connection_up(&self) {
        let retry = &self.retry;
        retry.stop();
        retry.was_up.set(true);
        retry.since.set(None);
        retry.attempts.set(0);
        retry.hide();
    }

    /// The link went, or an attempt to bring it back failed.
    pub fn connection_down(self: &Rc<Self>, why: &str) {
        let retry = &self.retry;
        retry.stop();
        if !retry.was_up.get() {
            return retry.show(why);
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
            return retry.show(why);
        }
        let n = retry.attempts.get();
        retry.attempts.set(n + 1);
        self.count_down(Instant::now() + backoff(n));
    }

    /// Stop automatic retries after a host refusal; keep manual Reconnect for host-side repairs.
    pub fn connection_refused(&self, why: &str) {
        self.retry.stop();
        self.retry.show(why);
    }

    /// The banner's button: an attempt that may prompt, whatever was counting down.
    pub fn reconnect_now(&self) {
        self.retry.stop();
        if self.retry.say_reconnecting() {
            self.focus_document(&self.pane());
        }
        if let Some(vault) = self.vault() {
            vault.reconnect();
        }
    }

    /// Update the reconnect countdown every second. Weak window ownership stops ticks after closure.
    fn count_down(self: &Rc<Self>, at: Instant) {
        self.retry.count(at);
        let app = Rc::downgrade(self);
        let tick = glib::timeout_add_local(Duration::from_secs(1), move || {
            let Some(app) = app.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if Instant::now() < at {
                app.retry.say_count(at);
                return glib::ControlFlow::Continue;
            }
            // Gone from the slot before it returns, so nothing removes it a second time.
            app.retry.tick.take();
            if app.retry.say_reconnecting() {
                app.focus_document(&app.pane());
            }
            if let Some(remote) = app.vault().and_then(|v| v.remote()) {
                remote.reconnect_quietly();
            }
            glib::ControlFlow::Break
        });
        self.retry.tick.replace(Some(tick));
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

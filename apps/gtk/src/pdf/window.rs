//! Window integration for PDF tabs: opening, remote saves, note highlights and commands.

use crate::*;
use accent_core::pdf::{Elsewhere, PageEdit, Remote};

use super::pictures::Incoming;

impl App {
    /// A PDF, in the reader.
    pub(crate) fn open_pdf(self: &Rc<Self>, key: &str, path: &Path, how: Opened) {
        let place = self
            .vault()
            .and_then(|v| v.session().pdf.get(key).copied())
            .unwrap_or_default();
        let pdf = pdftab::open(
            path,
            key,
            doc::file_name(key),
            &fileops::display_path(&self.root(), key),
            &self.tabs_for(key),
            place,
        );
        pdf.set_drawing_config(self.config.borrow().drawing.clone());
        // Out as the session left them, which a tab in another pane shows before it is in front.
        pdf.show_ring(pdf.drawing(), self.ring_at.get());
        pdf.connect_zoom(glib::clone!(
            #[weak(rename_to = app)]
            self,
            move |_| {
                app.refresh_zoom();
                app.save_session_soon();
            }
        ));
        // A page jump, a link followed, an outline row: the reader is leaving a place, and the
        // pane's history is where that goes. Fired before the view moves.
        pdf.connect_jump(glib::clone!(
            #[weak(rename_to = app)]
            self,
            move |pdf| app.mark_page(&pdf.page)
        ));
        pdf.connect_page(glib::clone!(
            #[weak(rename_to = app)]
            self,
            move |_| {
                // Edge-triggered: `PdfView` reports the page being read only when it changes,
                // so this is once per page boundary crossed, not once per scrolled pixel, and
                // needs no debounce of its own.
                app.sync_status();
                app.follow_outline();
                app.save_session_soon();
            }
        ));
        // Asked again after a page edit, which moves the page count too.
        pdf.connect_outline(glib::clone!(
            #[weak(rename_to = app)]
            self,
            move |_| {
                app.sync_outline();
                app.sync_details();
            }
        ));
        pdf.connect_opened(glib::clone!(
            #[weak(rename_to = app)]
            self,
            move |pdf| {
                app.sync_opening();
                app.sync_outline();
                // The page count is known now, so the readouts have something to say at last.
                app.sync_status();
                if let Some(pane) = app.pane_of(&pdf.page) {
                    pane.find.refresh_count();
                }
                // And the pages are there to paint the notes' highlights onto.
                app.sync_pdf_links(pdf);
                app.synctex_opened(pdf);
            }
        ));
        pdf.connect_mode(glib::clone!(
            #[weak(rename_to = app)]
            self,
            move |_| {
                app.sync_status();
                app.sync_history();
            }
        ));
        // What accent cannot do of a form is said once, as the form becomes known.
        pdf.connect_form(glib::clone!(
            #[weak(rename_to = app)]
            self,
            move |pdf| {
                if let Some(said) = pdf.form_notice() {
                    app.toast(said);
                }
                app.sync_form();
            }
        ));
        pdf.connect_picked(glib::clone!(
            #[weak(rename_to = app)]
            self,
            move |_| app.sync_recolour()
        ));
        // A stroke, an erase or a page edit keeps a preview, as typing keeps a note's: the next
        // click in the sidebar would otherwise take the tab, and its Undo with it.
        pdf.connect_history(glib::clone!(
            #[weak(rename_to = app)]
            self,
            move |pdf| {
                if pdf.history().0 {
                    app.promote(&pdf.page);
                }
                app.sync_history();
            }
        ));
        pdf.connect_note(glib::clone!(
            #[weak(rename_to = app)]
            self,
            // A zero-length range: the caret goes to the `[[`, nothing is selected.
            move |rel, at| app.open_note_at(rel, Some(sidebar::Target::Range(at..at, None)))
        ));
        pdf.connect_save_failed(glib::clone!(
            #[weak(rename_to = app)]
            self,
            move |pdf, why| {
                let name = doc::file_name(&pdf.key()).to_string();
                app.cannot(&format!("save {name}"), why);
            }
        ));
        pdf.connect_saved(glib::clone!(
            #[weak(rename_to = app)]
            self,
            move |pdf| {
                app.pdf_saved(pdf);
                app.synctex_written(pdf);
                app.pages_saved(&pdf.key());
                app.push_pdf(pdf);
                app.details_stale(&pdf.key());
            }
        ));
        pdf.connect_export(glib::clone!(
            #[weak(rename_to = app)]
            self,
            move |pdf, result| app.exported(pdf, result)
        ));
        // The notes name pages by number, and so do the pane's places: both follow a page edit.
        pdf.connect_repaged(glib::clone!(
            #[weak(rename_to = app)]
            self,
            move |pdf, edit, step| {
                app.synctex_repaged(pdf);
                app.repaged(pdf, edit, step);
            }
        ));
        pdf.connect_imported(glib::clone!(
            #[weak(rename_to = app)]
            self,
            move |_, name, pages| {
                let what = match pages {
                    Ok(1) => format!("Inserted 1 page from {name}"),
                    Ok(n) => format!("Inserted {n} pages from {name}"),
                    Err(why) => return app.cannot(&format!("insert the pages of {name}"), why),
                };
                app.toast(&what);
            }
        ));
        // What a drop put on the page is held by the Select tool, which it picks up there.
        pdf.connect_pictured(glib::clone!(
            #[weak(rename_to = app)]
            self,
            move |pdf, landed, unread| {
                if landed > 0 {
                    app.reveal_page(&pdf.page);
                    if pdf.mode() != pdfview::Mode::Select {
                        app.pdf_mode(pdfview::Mode::Select);
                    }
                }
                match unread {
                    0 => {}
                    1 => app.cannot("insert the picture", "it does not read as an image"),
                    n => app.cannot(
                        &format!("insert {n} pictures"),
                        "they do not read as images",
                    ),
                }
            }
        ));
        pdf.connect_choice(glib::clone!(
            #[weak(rename_to = app)]
            self,
            move |_, tool, choice| app.pdf_choice(tool, choice)
        ));
        // Wherever a ring is dragged is where the next one opens, in this tab or another.
        pdf.connect_ring_moved(glib::clone!(
            #[weak(rename_to = app)]
            self,
            move |at| app.ring_at.set(Some(at))
        ));
        pdf.connect_matches(glib::clone!(
            #[weak(rename_to = app)]
            self,
            move |pdf| {
                if let Some(pane) = app.pane_of(&pdf.page) {
                    pane.find.set_matches_text(&pdf.matches_label());
                }
            }
        ));
        pdf.connect_uri(glib::clone!(
            #[weak(rename_to = app)]
            self,
            move |uri| {
                let launcher = gtk::UriLauncher::new(uri);
                launcher.launch(Some(&app.window), gio::Cancellable::NONE, |_| {});
            }
        ));
        pdf.connect_file(glib::clone!(
            #[weak(rename_to = app)]
            self,
            move |pdf, to, link| app.follow_into(pdf, to, link)
        ));
        pdf.connect_locate(glib::clone!(
            #[weak(rename_to = app)]
            self,
            #[upgrade_or_default]
            move |pdf, file| app.linked_path(pdf, file)
        ));
        // As a diagram's link to a page it has not says so (DESIGN.md, Diagram).
        pdf.connect_nowhere(glib::clone!(
            #[weak(rename_to = app)]
            self,
            move |pdf, dest| {
                let what = match dest {
                    Remote::Page { page, .. } => format!("page {}", page + 1),
                    Remote::Named(name) => {
                        format!("destination {}", String::from_utf8_lossy(name))
                    }
                };
                app.toast(&format!("No {what} in {}", doc::file_name(&pdf.key())));
            }
        ));
        let page = pdf.page.clone();
        self.mark_loose(&page, key);
        *pdf.monitor.borrow_mut() = self.watch_loose(key, path);
        self.watch_folder_of(key);
        self.docs.borrow_mut().push(Doc::Pdf(pdf.clone()));
        self.select_new_page(&page, how);
        self.mark_opened(&page, how);
        self.save_session_soon();
        self.load_pdf(&pdf);
    }

    /// Hand `pdf` its bytes: the tab is up and says it is opening, and the bytes follow, which on
    /// a remote vault is a transfer of however long the file takes. One that fails says so in
    /// the tab, its Retry fetching again.
    pub(crate) fn load_pdf(self: &Rc<Self>, pdf: &Rc<pdftab::PdfTab>) {
        crate::loading::again(&pdf.stack);
        let reader = Rc::downgrade(pdf);
        self.local_copy(&pdf.key(), &pdf.path(), &pdf.page, move |app, copy| {
            let Some(pdf) = reader.upgrade() else { return };
            match copy {
                Ok(copy) => {
                    pdf.load(&copy);
                    app.push_pdf(&pdf);
                }
                Err(e) => {
                    let (retry, again) = (Rc::downgrade(app), Rc::downgrade(&pdf));
                    app.fetch_failed(&pdf.stack, &pdf.key(), &pdf.page, e, move || {
                        if let (Some(app), Some(pdf)) = (retry.upgrade(), again.upgrade()) {
                            app.load_pdf(&pdf);
                        }
                    });
                }
            }
        });
    }

    /// Follow a link or a bookmark of `from` into another PDF: in the tab showing that file, a
    /// `link`'s in another window too ([`App::land_elsewhere`]), or one opened for it as a
    /// followed link opens one, at the place it names, Back returning to `from`. A file that is
    /// not there, or not a PDF, is said in a toast and opens nothing.
    fn follow_into(self: &Rc<Self>, from: &Rc<pdftab::PdfTab>, to: &Elsewhere, link: bool) {
        let what = format!("open {}", doc::file_name(&to.file));
        let Some(key) = self.linked(&from.key(), &to.file) else {
            return self.cannot(&what, "not in this vault");
        };
        if doc::kind_of(&key) != Kind::Pdf {
            return self.cannot(&what, "not a PDF");
        }
        let there = |app: &Rc<App>, key: &str| app.show_destination_in(key, to.dest.clone());
        if link && self.land_elsewhere(&key, there) {
            return;
        }
        self.mark_page(&from.page);
        // Asked on a worker, a remote vault's of its host; a loose file's open looks for it.
        let vault = self.vault().filter(|_| !doc::is_loose_key(&key)).cloned();
        let (weak, dest) = (Rc::downgrade(self), to.dest.clone());
        glib::spawn_future_local(async move {
            let there = match vault {
                Some(vault) => {
                    let rel = key.clone();
                    let etag = crate::work::attempt(&what, move || vault.stat(&rel)).await;
                    etag.map(|etag| etag.is_some())
                }
                None => Ok(true),
            };
            let Some(app) = weak.upgrade() else { return };
            match there {
                Ok(true) => app.show_destination_in(&key, dest),
                Ok(false) => app.cannot(&what, "not in this vault"),
                Err(why) => app.toast(&why),
            }
        });
    }

    /// Open PDF `key` as a followed link opens one, at `dest`.
    fn show_destination_in(self: &Rc<Self>, key: &str, dest: Remote) {
        self.open_preview(key);
        if let Some(Doc::Pdf(pdf)) = self.doc_for(key) {
            pdf.show_destination(dest);
        }
    }

    /// The key of the file a link in the document `from` (its key) names as `file`
    /// ([`linked_key`]): a PDF's or a diagram's.
    pub(crate) fn linked(&self, from: &str, file: &str) -> Option<String> {
        let vault = self.vault().map(|v| (v.root(), v.is_remote()));
        let vault = vault
            .as_ref()
            .map(|(root, remote)| (root.as_path(), *remote));
        linked_key(vault, from, file)
    }

    /// The PDF on this machine a link of `from` names as `file`, for its preview to read: `None`
    /// on a remote vault, whose copy would have to come over first.
    fn linked_path(&self, from: &pdftab::PdfTab, file: &str) -> Option<PathBuf> {
        let key = self.linked(&from.key(), file)?;
        if doc::kind_of(&key) != Kind::Pdf {
            return None;
        }
        match doc::is_loose_key(&key) {
            true => Some(PathBuf::from(key)),
            false => self.vault().filter(|v| !v.is_remote())?.resolve(&key).ok(),
        }
    }

    /// Put the pages of the PDF `from`, a vault path or the absolute path of a file from outside,
    /// into `into` at page `at`, after its last page for `None`. A remote vault's file is fetched
    /// first, as one opened is.
    pub(crate) fn import_pdf(
        self: &Rc<Self>,
        into: &Rc<pdftab::PdfTab>,
        at: Option<usize>,
        from: &str,
    ) {
        let name = doc::file_name(from).to_string();
        let Some((key, path)) = self.locate(from) else {
            return self.cannot(&format!("insert the pages of {name}"), "not in this vault");
        };
        if key == into.key() {
            return;
        }
        let (page, into) = (into.page.clone(), Rc::downgrade(into));
        self.local_copy(&key, &path, &page, move |app, copy| {
            let Some(into) = into.upgrade() else { return };
            match copy {
                Ok(copy) => into.import_pages(at, copy, None, name),
                Err(e) => app.cannot(&format!("insert the pages of {name}"), e),
            }
        });
    }

    /// A PDF dropped onto another's row in the Files tree: its pages go after the other's last,
    /// in the other's tab, opened for it if it is not open, whose Undo takes them out again.
    pub(crate) fn append_pdf(self: &Rc<Self>, from: &str, onto: &str) {
        self.open_path(onto);
        if let Some(pdf) = self.doc_for(onto).and_then(|doc| doc.pdf().cloned()) {
            self.import_pdf(&pdf, None, from);
        }
    }

    /// A row dragged from the tree over `pane` at `(x, y)` of `target`'s sheet: the PDF in front
    /// there, the dragged PDF's path and the gap between pages a drop puts its pages into, when
    /// the row is another PDF. `value` is the drop's, once it has landed; until then the path is
    /// read off the drag.
    pub(crate) fn pdf_drop(
        &self,
        pane: &Pane,
        target: &gtk::DropTarget,
        value: Option<&glib::Value>,
        (x, y): (f64, f64),
    ) -> Option<(Rc<pdftab::PdfTab>, String, usize)> {
        let pdf = self.pdf_of(pane)?;
        let from = dragged(target, value)?;
        if doc::kind_of(&from) != Kind::Pdf || from == pdf.key() {
            return None;
        }
        let gap = pdf.drop_gap(&target.widget()?, x, y)?;
        Some((pdf, from, gap))
    }

    /// A row dragged from the tree over `pane` at `(x, y)` of `target`'s sheet, as
    /// [`App::pdf_drop`] reads one: the PDF in front there, the dragged image's path, and the page
    /// under the pointer and the point on it, where the image lands as a picture.
    pub(crate) fn picture_drop(
        &self,
        pane: &Pane,
        target: &gtk::DropTarget,
        value: Option<&glib::Value>,
        (x, y): (f64, f64),
    ) -> Option<(Rc<pdftab::PdfTab>, String, OnPage)> {
        let pdf = self.pdf_of(pane)?;
        let from = dragged(target, value).filter(|from| accent_core::markdown::is_image(from))?;
        let under = pdf.page_under(&target.widget()?, x, y)?;
        Some((pdf, from, under))
    }

    /// Put the image `from`, a vault path, on `page` of `into` centred at `at`, as a picture
    /// dropped there from another application lands. A remote vault's file is fetched first, as
    /// one opened is.
    pub(crate) fn insert_picture(
        self: &Rc<Self>,
        into: &Rc<pdftab::PdfTab>,
        from: &str,
        (page, at): OnPage,
    ) {
        let name = doc::file_name(from).to_string();
        let Some((key, path)) = self.locate(from) else {
            return self.cannot(&format!("insert {name}"), "not in this vault");
        };
        let (tab, into) = (into.page.clone(), Rc::downgrade(into));
        self.local_copy(&key, &path, &tab, move |app, copy| {
            let Some(into) = into.upgrade() else { return };
            match copy {
                Ok(copy) => into.drop_pictures(page, at, move || vec![Incoming::file(&copy)]),
                Err(e) => app.cannot(&format!("insert {name}"), e),
            }
        });
    }

    /// Show the line a dropped PDF's pages would go in at on the PDF in front of `pane`, or take
    /// it away.
    pub(crate) fn show_pdf_drop(&self, pane: &Pane, gap: Option<usize>) {
        if let Some(pdf) = self.pdf_of(pane) {
            pdf.show_drop(gap);
        }
    }

    /// The PDF in the active tab, for the actions that only mean something in one.
    pub fn active_pdf(&self) -> Option<Rc<pdftab::PdfTab>> {
        self.active_doc()?.pdf().cloned()
    }

    /// The render thread wrote `pdf`'s file: the vault hears it as its own write, so the watcher's
    /// news of it reads as no change rather than as a file to read again, and keeps the text it
    /// read of it unless a page edit went into the write.
    fn pdf_saved(&self, pdf: &pdftab::PdfTab) {
        let key = pdf.key();
        let same_text = !pdf.saved_paged.get();
        if let (Some(vault), Some(etag)) = (self.vault(), pdf.saved.get())
            && !doc::is_loose_key(&key)
            && let Err(e) = vault.saved(&key, etag, same_text)
        {
            tracing::debug!("telling the vault of {key}'s save: {e}");
        }
    }

    /// Upload a remote PDF's saved cache copy on a worker, one transfer at a time per tab.
    /// Coalesce saves during upload into one more pass. Also check newly opened tabs for unsent
    /// strokes from previous sessions. Retain the tab until completion so closing after the last
    /// stroke still processes its reply.
    pub(crate) fn push_pdf(self: &Rc<Self>, pdf: &Rc<pdftab::PdfTab>) {
        let key = pdf.key();
        let Some(remote) = self
            .vault()
            .filter(|_| !doc::is_loose_key(&key))
            .and_then(|v| v.remote())
            .cloned()
        else {
            return;
        };
        if !pdf.claim_upload() {
            return;
        }
        // The page edits in the file now are what this upload carries, so their notes follow once
        // it lands; one made meanwhile waits for the next.
        let (carried, same_text) = (self.pages_carried(&key), !self.carries_pages(&key));
        let base_len = pdf.saved_base_len.get();
        let (weak_app, pdf) = (Rc::downgrade(self), pdf.clone());
        glib::spawn_future_local(async move {
            let asked = key.clone();
            let push = move || remote.push(&asked, same_text, base_len);
            let sent = crate::work::off_thread("upload", push).await;
            let Some(app) = weak_app.upgrade() else {
                return;
            };
            let what = format!("save {}", doc::file_name(&key));
            // Renamed while it was out: the tab has followed, and what did not reach the host goes
            // again under the new name, below.
            let renamed = pdf.key() != key;
            match sent {
                Some(Ok(accent_api::remote::Pushed::Sent)) => {
                    pdf.clear_conflict();
                    app.pages_landed(&pdf.key(), carried);
                }
                // The host's copy moved while this one was being changed. Overwriting it would
                // lose whatever moved it, so the changes went beside it in the vault instead, and
                // the tab follows them there: what is drawn next goes into the copy it shows.
                Some(Ok(accent_api::remote::Pushed::Conflict(copy))) if !renamed => {
                    app.pages_refused(&key);
                    app.cannot(
                        &what,
                        format!(
                            "it changed on {}; your changes are saved as {}, which this tab now \
                             shows",
                            app.host(),
                            doc::file_name(&copy)
                        ),
                    );
                    app.move_onto_copy(&pdf, &copy);
                }
                // Renamed while it was out, so the tab is on another file: only say where.
                Some(Ok(accent_api::remote::Pushed::Conflict(copy))) => {
                    app.pages_refused(&pdf.key());
                    app.cannot(
                        &what,
                        format!(
                            "it changed on {}; your changes are saved as {}",
                            app.host(),
                            doc::file_name(&copy)
                        ),
                    );
                }
                // Not even the copy would go up. The changes are on this machine only, so say
                // where before anything else writes over it.
                Some(Ok(accent_api::remote::Pushed::Kept(at, why))) => {
                    pdf.lost_upload();
                    if pdf.told_conflict() {
                        app.retry_upload(
                            &pdf,
                            &format!(
                                "Cannot {what}: it changed on {} and the copy beside it would \
                                 not go either ({why}); your changes are kept at {}",
                                app.host(),
                                at.display()
                            ),
                        );
                    }
                }
                // The file was renamed while this was on its way, and it goes again below; or the
                // link went, which the banner says as it does for a note that cannot save, and it
                // goes again on `Event::Connected`.
                Some(Err(e)) if renamed || e.is_offline() => pdf.lost_upload(),
                // It did not reach the host at all. Said once, as a refusal is: every stroke after
                // it fails the same way until one lands, or Retry is pressed.
                Some(Err(e)) => {
                    if pdf.told_failure() {
                        app.retry_upload(&pdf, &format!("Cannot {what}: {e}"));
                    }
                }
                None => {
                    if pdf.told_failure() {
                        app.retry_upload(&pdf, &format!("Cannot {what}: the upload stopped"));
                    }
                }
            }
            // Drawn on while it was out: once more, however many saves landed meanwhile.
            if pdf.upload_done() || (renamed && pdf.unsent()) {
                app.push_pdf(&pdf);
            }
        });
    }

    /// Upload the cached copy of every remote PDF this window has sent, or tried to, and has no
    /// tab of now: one closed before its upload landed (the link down, the host refusing) has its
    /// changes only here, and its notes' page links wait on them. A copy with nothing new costs
    /// no round trip ([`Remote::push`](accent_api::remote::Remote::push)).
    pub(crate) fn push_closed_pdfs(self: &Rc<Self>) {
        let closed: Vec<String> = (self.relinks.borrow().keys())
            .filter(|key| self.doc_for(key).is_none())
            .cloned()
            .collect();
        for key in closed {
            self.push_closed_pdf(key);
        }
    }

    /// [`push_pdf`](Self::push_pdf) for a document with no tab: an `(edited)` copy has no tab to
    /// move onto, so the toast only names it.
    fn push_closed_pdf(self: &Rc<Self>, key: String) {
        let Some(remote) = self.vault().and_then(|v| v.remote()).cloned() else {
            return;
        };
        let (carried, same_text) = (self.pages_carried(&key), !self.carries_pages(&key));
        let weak_app = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let asked = key.clone();
            // No tab says what its file's save kept, so the copy goes whole.
            let push = move || remote.push(&asked, same_text, None);
            let sent = crate::work::off_thread("upload", push).await;
            let Some(app) = weak_app.upgrade() else {
                return;
            };
            // Renamed or deleted while it was out: a renamed copy goes under its new name with
            // the next reconnect or opening.
            if !app.relinks.borrow().contains_key(&key) {
                return;
            }
            let (what, host) = (format!("save {}", doc::file_name(&key)), app.host());
            let why = match sent {
                Some(Ok(accent_api::remote::Pushed::Sent)) => {
                    return app.pages_landed(&key, carried);
                }
                Some(Ok(accent_api::remote::Pushed::Conflict(copy))) => {
                    app.pages_refused(&key);
                    let copy = doc::file_name(&copy);
                    let why = format!("it changed on {host}; your changes are saved as {copy}");
                    return app.cannot(&what, why);
                }
                Some(Ok(accent_api::remote::Pushed::Kept(at, why))) => format!(
                    "it changed on {host} and the copy beside it would not go either ({why}); \
                     your changes are kept at {}",
                    at.display()
                ),
                // The link went again: the next reconnect sends it.
                Some(Err(e)) if e.is_offline() => return,
                Some(Err(e)) => e.to_string(),
                None => "the upload stopped".to_string(),
            };
            let retry = Rc::downgrade(&app);
            app.toast_with(&format!("Cannot {what}: {why}"), "Retry", move || {
                if let Some(app) = retry.upgrade() {
                    app.push_closed_pdf(key.clone());
                }
            });
        });
    }

    /// Point the tab of `pdf` at `copy`, where its changes went up and its cached copy has gone
    /// (`Pushed::Conflict`): as a rename moves a tab, and this tab alone, the original staying
    /// in the vault, the recent files and any other window as it was.
    fn move_onto_copy(self: &Rc<Self>, pdf: &pdftab::PdfTab, copy: &str) {
        pdf.retarget(&self.root(), copy);
        pdf.clear_conflict();
        self.sync_active();
        self.save_session_soon();
    }

    /// Report a failed upload with Retry, allowing recovery after drawing stops or host
    /// permissions change. Retry re-enables error reporting; the toast retains a closing tab
    /// until its strokes can be handled.
    fn retry_upload(self: &Rc<Self>, pdf: &Rc<pdftab::PdfTab>, message: &str) {
        let (app, pdf) = (Rc::downgrade(self), pdf.clone());
        self.toast_with(message, "Retry", move || {
            if let Some(app) = app.upgrade() {
                pdf.forget_told();
                app.push_pdf(&pdf);
            }
        });
    }

    /// Create a one-page PDF sketch beside its embedding note. Standard PDF lets other readers
    /// open it and reuses the existing pen tools. Vault writes also place remote sketches on the
    /// host.
    pub fn insert_sketch(self: &Rc<Self>) {
        let Some(tab) = self.active() else {
            return self.cannot("add a sketch", "no note is open");
        };
        let rel = tab.rel();
        if doc::is_loose_key(&rel) {
            return self.needs_vault("add a sketch");
        }
        let Some(vault) = self.vault().cloned() else {
            return;
        };
        // Beside the note, numbered from one: there is no attachments directory to put it in, and
        // inventing one would be a setting nobody asked for.
        let stem = Path::new(&rel)
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let dir = accent_core::path::parent_dir(&rel).to_string();
        let (app, tab) = (Rc::downgrade(self), Rc::downgrade(&tab));
        glib::spawn_future_local(async move {
            // A round trip per name tried on a remote vault, and pdfium work behind the
            // process-wide lock a render thread may be holding: a worker's, as New Drawing's is.
            let made = crate::work::off_thread("sketch", move || {
                let bytes = accent_core::pdf::blank_pdf(accent_core::pdf::A4)
                    .map_err(|e| ("make a sketch".to_string(), format!("{e:#}")))?;
                let mut n = 1;
                loop {
                    let key = match dir.is_empty() {
                        true => format!("{stem}-sketch-{n}.pdf"),
                        false => format!("{dir}/{stem}-sketch-{n}.pdf"),
                    };
                    n += 1;
                    // A name the vault cannot answer for is not taken as free, and one taken
                    // between the asking and the write is passed over as one taken before.
                    match vault.stat(&key) {
                        Ok(None) => {}
                        Ok(Some(_)) => continue,
                        Err(e) => return Err(("make a sketch".to_string(), e.to_string())),
                    }
                    match vault.write_file(&key, &bytes) {
                        Ok(()) => return Ok(key),
                        Err(accent_api::Error::Core(accent_core::Error::AlreadyExists(_))) => {}
                        Err(e) => return Err((format!("write {key}"), e.to_string())),
                    }
                }
            })
            .await
            .unwrap_or_else(|| Err(("make a sketch".to_string(), "it stopped".to_string())));
            let (Some(app), Some(tab)) = (app.upgrade(), tab.upgrade()) else {
                return;
            };
            let key = match made {
                Ok(key) => key,
                Err((what, why)) => return app.cannot(&what, why),
            };
            tab.buffer.insert_at_cursor(&format!("![[{key}]]"));
            let at = app.pane_of(&tab.page).unwrap_or_else(|| app.pane());
            app.open_beside(&at, Side::Right, &key);
            if let Some(Doc::Pdf(pdf)) = app.doc_for(&key) {
                pdf.set_mode(pdfview::Mode::Pen);
            }
        });
    }

    /// Open a new drawing and arm the pen through `win.pdf-pen`, sharing the normal ring, tool
    /// state and status behaviour. The newly opened tab is active.
    pub fn open_drawing(self: &Rc<Self>, key: &str) {
        self.open_as(key, Opened::Kept);
        if self.active_pdf().is_some_and(|pdf| pdf.key() == key) {
            self.pdf_mode(pdfview::Mode::Pen);
        }
    }

    /// A blank page before or `after` the one the page's menu was opened on in the open PDF, else
    /// the one being read.
    ///
    /// Explicit rather than automatic: a stroke cannot reach past the last page to ask for one —
    /// the view clamps a drag to the page under it — so a drawing runs on with Add Page After on
    /// its last page.
    pub fn pdf_add_page(self: &Rc<Self>, after: bool) {
        let Some(pdf) = self.active_pdf() else { return };
        pdf.add_page(after);
    }

    /// Take out the page the page's menu was opened on, else the page being read, at once: Undo
    /// puts it back. Never the last one.
    pub fn pdf_delete_page(self: &Rc<Self>) {
        let Some(pdf) = self.active_pdf() else { return };
        let page = pdf.command_page();
        if pdf.page_count() < 2 {
            return self.cannot("delete the page", "a PDF keeps at least one page");
        }
        pdf.edit_pages([PageEdit::delete(page)]);
    }

    /// Insert Picture…: an image file chosen in a dialog lands on the page the page's menu was
    /// opened on, else the page being read, as a paste of it would land there. Under Xvfb, which
    /// has no portal, the dialog does nothing.
    pub fn pdf_insert_picture(self: &Rc<Self>) {
        let Some(pdf) = self.active_pdf() else { return };
        // Now: the menu lets go of its page once it has closed, before the dialog answers.
        let page = pdf.command_page();
        let filter = gtk::FileFilter::new();
        filter.set_name(Some("Pictures"));
        filter.add_mime_type("image/*");
        let filters = gio::ListStore::new::<gtk::FileFilter>();
        filters.append(&filter);
        let dialog = gtk::FileDialog::builder()
            .title("Insert Picture")
            .accept_label("Insert")
            .filters(&filters)
            .modal(true)
            .build();
        let pdf = Rc::downgrade(&pdf);
        dialog.open(Some(&self.window), gio::Cancellable::NONE, move |picked| {
            let path = picked.ok().and_then(|file| file.path());
            if let (Some(pdf), Some(path)) = (pdf.upgrade(), path) {
                pdf.insert_picture_file(path, page);
            }
        });
    }

    /// Move the page being read one place towards the end (`down`) or the start of the document.
    /// The reader goes with it.
    pub fn pdf_move_page(self: &Rc<Self>, down: bool) {
        let Some(pdf) = self.active_pdf() else { return };
        let from = pdf.current_page();
        let to = match down {
            true => Some(from + 1).filter(|to| *to < pdf.page_count()),
            false => from.checked_sub(1),
        };
        match to {
            Some(to) => pdf.edit_pages([PageEdit::Move { from, to }]),
            None if down => self.cannot("move the page down", "it is the last page"),
            None => self.cannot("move the page up", "it is the first page"),
        }
    }

    /// Show or hide the ring of drawing tools over the page.
    ///
    /// The tab's state rather than the window's: each PDF keeps its tools out or away, with its
    /// page in the session, and the header's button follows the tab in front.
    pub fn set_drawing(self: &Rc<Self>, showing: bool) {
        // A diagram keeps its own: its ring is out by default, and one diagram's choice must not
        // arm a PDF's pen.
        if let Some(d) = self.active_diagram() {
            d.show_ring(showing, self.ring_at.get());
            self.drawing_button.set_active(showing);
            return self.sync_status();
        }
        let Some(pdf) = self.active_pdf() else { return };
        self.drawing_button.set_active(showing);
        // Putting the tools away puts the pen down with them; taking them out arms the last tool.
        let tool = match showing {
            true => self.tool.get(),
            false => pdfview::Mode::Read,
        };
        pdf.set_drawing(showing, self.ring_at.get());
        pdf.set_mode(tool);
        self.sync_status();
        self.save_session_soon();
    }

    /// Pick up one of the tools. The same one twice goes back to reading, the tools staying out.
    pub fn pdf_mode(self: &Rc<Self>, mode: pdfview::Mode) {
        let Some(pdf) = self.active_pdf() else { return };
        let wanted = match pdf.mode() == mode {
            true => pdfview::Mode::Read,
            false => mode,
        };
        // Remembered even when it is put down, so the ring coming back offers the same tool.
        if wanted != pdfview::Mode::Read {
            self.tool.set(wanted);
        }
        // Reaching a tool from the palette with the ring away is what takes it out.
        if wanted != pdfview::Mode::Read && !pdf.drawing() {
            self.drawing_button.set_active(true);
            pdf.set_drawing(true, self.ring_at.get());
            self.save_session_soon();
        }
        pdf.set_mode(wanted);
        self.sync_status();
    }

    /// A width or a colour picked on the ring: into the config, to every open PDF in every window,
    /// and onto disk a second later (`App::config_changed`).
    fn pdf_choice(&self, tool: pdfview::Mode, choice: pdfview::Choice) {
        choice.apply(tool, &mut self.config.borrow_mut().drawing);
        self.config_changed();
    }

    /// Put every pane's PDF or diagram tools out or away as its tab has them, where this window
    /// last left a ring, so a pane that is not the active one shows its ring as the active one
    /// does, after a restore too.
    pub fn sync_drawing(&self) {
        // A presentation shows the active pane alone, and the others keep their rings for its end.
        let presenting = self.presenting.get().is_some();
        let active = self.pane();
        let panes = self.panes.borrow().clone();
        let shown = |p: &&Rc<Pane>| !presenting || Rc::ptr_eq(p, &active);
        for pane in panes.iter().filter(shown) {
            if let Some(pdf) = self.pdf_of(pane) {
                // Presenting puts the tools away and the tool in hand down, so nothing draws on
                // what is presented; the tab still knows they were out.
                let showing = pdf.drawing() && !presenting;
                // A ring already on the page keeps the tool it shows, so a press on one in another
                // pane, which brings that pane to the front first, picks against what it showed;
                // a ring coming out takes the window's last tool.
                let tool = match showing {
                    true if pdf.ring_visible() => pdf.mode(),
                    true => self.tool.get(),
                    false => pdfview::Mode::Read,
                };
                pdf.show_ring(showing, self.ring_at.get());
                pdf.set_mode(tool);
            }
            if let Some(d) = self.diagram_of(pane) {
                d.show_ring(d.ring_shown(), self.ring_at.get());
            }
        }
        let diagram = self.active_diagram();
        self.sync_export();
        self.sync_recolour();
        self.sync_form();
        // Only a PDF or a diagram can be drawn on, so the button goes with the tab.
        self.drawing_button
            .set_visible(self.active_pdf().is_some() || diagram.is_some());
        self.drawing_button.set_active(match &diagram {
            Some(d) => d.ring_shown(),
            None => self.active_pdf().is_some_and(|pdf| pdf.drawing()),
        });
        self.sync_diagram_tools();
        self.sync_history();
    }

    /// A PDF brought to the front of `pane` with its tools out takes the window's last tool, which
    /// follows the reader from tab to tab; one already in front keeps the tool its ring shows
    /// when its pane becomes the active one (`App::sync_drawing`).
    pub fn pdf_fronted(&self, pane: &Pane) {
        if let Some(pdf) = self.pdf_of(pane)
            && pdf.drawing()
            && self.presenting.get().is_none()
        {
            pdf.set_mode(self.tool.get());
        }
    }

    /// Show Undo and Redo together when the active PDF or diagram has history, disabling
    /// unavailable actions. Keeping the pair together prevents an appearing Redo button from
    /// shifting Undo under the pointer.
    pub fn sync_history(&self) {
        let (undo, redo) = match self.active_doc() {
            Some(Doc::Pdf(pdf)) => pdf.history(),
            Some(Doc::Diagram(d)) => d.history(),
            Some(Doc::Notebook(n)) => n.history(),
            _ => (false, false),
        };
        // The same two buttons, named for what they walk.
        let names = match self.active_doc() {
            Some(Doc::Diagram(_)) => ["win.diagram-undo", "win.diagram-redo"],
            Some(Doc::Notebook(_)) => ["win.notebook-undo", "win.notebook-redo"],
            _ => ["win.pdf-undo", "win.pdf-redo"],
        };
        for (button, action) in [(&self.undo_button, names[0]), (&self.redo_button, names[1])] {
            button.set_tooltip_text(Some(crate::actions::label_of(action)));
        }
        for (button, walks) in [(&self.undo_button, undo), (&self.redo_button, redo)] {
            button.set_visible(undo || redo);
            button.set_sensitive(walks);
        }
    }

    /// Write the note links that highlight the open PDF into the file, as real annotations.
    pub fn export_highlights(self: &Rc<Self>) {
        let Some(pdf) = self.active_pdf() else { return };
        pdf.export_highlights(theme::accent_rgb());
    }

    /// What an export came back with.
    fn exported(self: &Rc<Self>, pdf: &Rc<pdftab::PdfTab>, result: Result<usize, String>) {
        match result {
            Err(e) => self.cannot("export", e),
            Ok(0) => self.toast("Nothing new to export"),
            Ok(n) => {
                let name = doc::file_name(&pdf.key()).to_string();
                let plural = if n == 1 { "highlight" } else { "highlights" };
                self.toast(&format!("Exported {n} {plural} into {name}"));
                // Ask again: the ones now in the file drop out of the painted overlay, because
                // the page's own pixels carry them.
                self.sync_pdf_links(pdf);
            }
        }
    }

    /// Tell a PDF tab which note links highlight it. The index is asked on a worker: this runs
    /// after every save while a PDF is open, and on a remote vault the asking is a round trip.
    fn sync_pdf_links(self: &Rc<Self>, pdf: &Rc<pdftab::PdfTab>) {
        let key = pdf.key();
        // A file outside every vault has no index to ask.
        if doc::is_loose_key(&key) {
            return;
        }
        let Some(vault) = self.vault().cloned() else {
            return;
        };
        let (app, reader) = (Rc::downgrade(self), Rc::downgrade(pdf));
        glib::spawn_future_local(async move {
            let asked = key.clone();
            let links = crate::work::off_thread("pdf links", move || vault.pdf_links(&asked)).await;
            let (Some(app), Some(pdf)) = (app.upgrade(), reader.upgrade()) else {
                return;
            };
            // Renamed while the index was asked: the answer is about a name it no longer has.
            if pdf.key() != key {
                return;
            }
            match links {
                Some(Ok(links)) => pdf.set_note_links(links),
                Some(Err(e)) => tracing::warn!("pdf links for {key}: {e:#}"),
                None => {}
            }
            app.sync_export();
            // A print or an export from a file's menu that waited for the document and its
            // highlights (`App::make`).
            let then = app.pending.take_then(&key);
            if let Some(run) = then {
                run(&app, &Doc::Pdf(pdf));
            }
        });
    }

    /// Export Highlights is offered only where there is a highlight to export: over a PDF no note
    /// links to, the page's menu and the palette leave the command out, where it would answer
    /// "Nothing new to export".
    pub fn sync_export(&self) {
        let offered = self.active_pdf().is_some_and(|pdf| pdf.has_note_links());
        if let Some(action) = self
            .window
            .lookup_action("pdf-export-highlights")
            .and_downcast::<gio::SimpleAction>()
        {
            action.set_enabled(offered);
        }
    }

    /// Reset Form is offered only over a PDF with a form, left out of the palette otherwise as
    /// Export Highlights is.
    pub fn sync_form(&self) {
        let offered = self.active_pdf().is_some_and(|pdf| pdf.has_form());
        if let Some(action) = self
            .window
            .lookup_action("pdf-reset-form")
            .and_downcast::<gio::SimpleAction>()
        {
            action.set_enabled(offered);
        }
    }

    /// Recolour Selection is offered only while the PDF in front's Select tool holds something a
    /// recolour reaches, left out of the palette otherwise as Export Highlights is.
    pub fn sync_recolour(&self) {
        let offered = self.active_pdf().is_some_and(|pdf| pdf.recolourable());
        let names =
            (crate::actions::ACTIONS.iter()).filter_map(|(name, ..)| name.strip_prefix("win."));
        for name in names.filter(|name| name.starts_with("pdf-recolour-")) {
            let action = self.window.lookup_action(name);
            if let Some(action) = action.and_downcast::<gio::SimpleAction>() {
                action.set_enabled(offered);
            }
        }
    }

    /// Refresh highlights after changed notes reach the index. Delay until the worker resolves
    /// links at batch end; file-change events occur earlier and own saves emit no event.
    // ponytail: a timer, because there is no event for "the index is current now". The ceiling
    // is a highlight that appears a third of a second after the note is written; an
    // `Event::Indexed` from the worker is the upgrade.
    pub fn sync_pdf_links_soon(self: &Rc<Self>) {
        if self.pdfs().is_empty() {
            return;
        }
        // One timer, restarted: a burst of watcher events is one query per PDF, not one per event.
        self.pdf_links.call(glib::clone!(
            #[weak(rename_to = app)]
            self,
            move || app.sync_all_pdf_links()
        ));
    }

    /// The same for every open PDF, after something changed the notes.
    fn sync_all_pdf_links(self: &Rc<Self>) {
        for pdf in self.pdfs() {
            self.sync_pdf_links(&pdf);
        }
    }
}

/// A page, and a point on it in its own points.
type OnPage = (usize, (f32, f32));

/// The path a row dragged from the tree carries: off the drop's `value` once it has landed, off
/// the drag until then.
fn dragged(target: &gtk::DropTarget, value: Option<&glib::Value>) -> Option<String> {
    let carried = match value {
        Some(value) => value.clone(),
        None => {
            let content = target.current_drop()?.drag()?.content();
            content.value(String::static_type()).ok()?
        }
    };
    carried.get::<String>().ok()
}

/// The key of the file a link in the document `from` names as `file`, relative to `from`'s folder
/// unless absolute: its path in the vault, `vault` being its root and whether it is remote, or
/// outside it its absolute path, a loose file, which a remote vault has no way to open.
fn linked_key(vault: Option<(&Path, bool)>, from: &str, file: &str) -> Option<String> {
    let dir = match (doc::is_loose_key(from), vault) {
        (false, Some((root, _))) => root.join(accent_core::path::parent_dir(from)),
        _ => Path::new(from).parent()?.to_path_buf(),
    };
    let resolved = accent_core::path::resolve(dir.to_str()?, file);
    let path = PathBuf::from(format!("/{resolved}"));
    let inside = vault.and_then(|(root, _)| path.strip_prefix(root).ok());
    match (inside, vault) {
        (Some(rel), _) => rel.to_str().map(str::to_string),
        (None, Some((_, true))) => None,
        (None, _) => path.to_str().map(str::to_string),
    }
}

#[cfg(test)]
mod tests {
    use super::linked_key;
    use std::path::Path;

    /// A link names its file from the linking PDF's folder, or absolutely: by its vault path
    /// inside the vault, and outside it by the absolute path only a local vault opens.
    #[test]
    fn a_linked_file_is_named_from_the_linking_folder() {
        let local = Some((Path::new("/v"), false));
        let remote = Some((Path::new("/v"), true));
        for (vault, from, file, key) in [
            (local, "doc/index.pdf", "etc/a.pdf", Some("doc/etc/a.pdf")),
            (local, "doc/index.pdf", "../b.pdf", Some("b.pdf")),
            (remote, "doc/index.pdf", "/v/c.pdf", Some("c.pdf")),
            (local, "index.pdf", "../out.pdf", Some("/out.pdf")),
            (remote, "index.pdf", "../out.pdf", None),
            (None, "/home/me/index.pdf", "a.pdf", Some("/home/me/a.pdf")),
        ] {
            assert_eq!(
                linked_key(vault, from, file).as_deref(),
                key,
                "{file} from {from}"
            );
        }
    }
}

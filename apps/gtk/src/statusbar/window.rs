//! Window integration for the status bar: what it says of the tab in front, and what its
//! controls do to the window.

use crate::*;

impl App {
    /// The file's own facts in the status bar: what it is, whether it is saved, and its one
    /// count — a note's words, a code tab's diagnostics, a PDF's page.
    pub(crate) fn sync_status(&self) {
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
    pub(crate) fn sync_selection(&self) {
        let chars = match self.active_doc() {
            Some(Doc::Text(tab)) => tab.selected_chars(),
            _ => 0,
        };
        let text = (chars > 0).then(|| statusbar::characters_label(chars));
        self.statusbar.set_selected(text.as_deref());
    }

    /// Show the active file's repository branch, including nested repositories, dimmed while that
    /// repository is fetched; comparisons retain the prior readout.
    pub(crate) fn sync_branch(&self) {
        let Some(git) = self.git.get() else {
            return;
        };
        let key = self.active_doc().and_then(|d| d.file());
        self.statusbar
            .set_branch(git.branch_label(key.as_deref()).as_deref());
        self.statusbar.set_fetching(git.fetching(key.as_deref()));
    }

    /// Tell the status bar whether the active tab is a PDF still being opened: not one whose bytes
    /// are on their way, which the status bar counts, nor one whose fetch failed.
    pub(crate) fn sync_opening(self: &Rc<Self>) {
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
}

/// The status bar's presses: the window menu its handle would open, the indexing and PDF text
/// Stops, the facts and zoom readouts' menus, and a press aimed past the bar while presenting.
pub(crate) fn wire_statusbar(app: &Rc<App>) {
    // The bottom bar of an `AdwToolbarView` is a `GtkWindowHandle`, so a secondary press anywhere
    // in it asks the shell for the window menu — Restore / Minimize / Maximize / Close under a
    // footer that is one line of the document's own facts. Claim the press and do nothing with it.
    // Only button 3: dragging the window by the bar is button 1 and is left alone.
    let quiet = gtk::GestureClick::new();
    quiet.set_button(gdk::BUTTON_SECONDARY);
    quiet.connect_pressed(|gesture, _, _, _| {
        gesture.set_state(gtk::EventSequenceState::Claimed);
    });
    app.statusbar.widget().add_controller(quiet);

    // Stop / Resume beside the indexing readout. Both are round trips on a remote vault, whose
    // walk runs on the host, so neither is made on the main loop.
    //
    // Resume says so at once — a walk is starting, and a second press would post a second one.
    // Stop does not: the walk runs until the batch it is on commits, and it is still Stop until
    // the worker answers with a reconcile that says it stopped.
    app.statusbar.index_control().connect_clicked(glib::clone!(
        #[weak]
        app,
        move |_| {
            let (Some(vault), weak) = (app.vault().cloned(), Rc::downgrade(&app)) else {
                return;
            };
            let resume = app.statusbar.indexing() == statusbar::Indexing::Paused;
            if resume {
                app.statusbar.set_indexing(statusbar::Indexing::Running);
            }
            glib::spawn_future_local(async move {
                let asked = crate::work::attempt("reach the vault", move || match resume {
                    true => vault.resume_indexing(),
                    false => vault.stop_indexing(),
                })
                .await;
                if let (Err(why), Some(app)) = (asked, weak.upgrade()) {
                    app.toast(&why);
                }
            });
        }
    ));

    // The PDF text line's Stop, a round trip on a remote vault too. The line goes at once: the
    // pass ends with the page it is on, and says so.
    app.statusbar
        .pdf_text_control()
        .connect_clicked(glib::clone!(
            #[weak]
            app,
            move |_| {
                let (Some(vault), weak) = (app.vault().cloned(), Rc::downgrade(&app)) else {
                    return;
                };
                app.statusbar.set_pdf_text(None);
                glib::spawn_future_local(async move {
                    let asked =
                        crate::work::attempt("reach the vault", move || vault.stop_pdf_text())
                            .await;
                    if let (Err(why), Some(app)) = (asked, weak.upgrade()) {
                        app.toast(&why);
                    }
                });
            }
        ));

    // The diagnostic count is also the switch that keeps what it counts out of the text: the
    // squiggles, the gutter marks and the messages at the ends of the lines all go, while the
    // count itself and the hover stay, so a diagnostic that is in the way is still readable by
    // pointing at its line. Per tab, as everything else in that corner of the bar is.
    //
    // A PDF's page count opens the page commands instead, acting on the page it names: the same
    // three the page's own menu offers. Parented on the button, as the zoom's menu is below, and
    // opening upwards, the bar being the window's bottom edge.
    app.statusbar.facts_control().connect_clicked(glib::clone!(
        #[weak]
        app,
        move |button| {
            if app.active_pdf().is_some() {
                let menu = gio::Menu::new();
                for action in pdftab::PAGE_ACTIONS {
                    menu.append(Some(label_of(action)), Some(action));
                }
                bar_menu(&app, button, &menu);
                return;
            }
            // A diagram's goes to a page too, which its `Ctrl+G` (Group) does not.
            if app.active_diagram().is_some() {
                let menu = gio::Menu::new();
                let go = "win.diagram-go-to-page";
                menu.append(Some(label_of(go)), Some(go));
                let pages = gio::Menu::new();
                for action in [
                    "win.diagram-add-page-before",
                    "win.diagram-add-page-after",
                    "win.diagram-delete-page",
                ] {
                    pages.append(Some(label_of(action)), Some(action));
                }
                menu.append_section(None, &pages);
                bar_menu(&app, button, &menu);
                return;
            }
            if let Some(notebook) = app.active_notebook() {
                notebook.hide_diagnostics(!notebook.diagnostics_hidden());
                return app.sync_status();
            }
            let Some(tab) = app.active() else {
                return;
            };
            tab.hide_diagnostics(!tab.diagnostics_hidden());
            // For the tooltip, which now offers the other half.
            app.sync_status();
        }
    ));

    // Right-click over the zoom readout: a PDF's two fitting modes, which otherwise live only in
    // the palette. Parented on the status bar's own button rather than in a header bar, so the
    // popover has a plain widget to hang off, and opening upwards as the page count's does.
    //
    // The claim comes before anything else and happens whatever the tab is. `GtkButton`'s own
    // gesture is primary-only, so without it the press bubbled past the readout into the window
    // handle above and the shell's window menu took the pointer over our popover.
    let fit = gtk::GestureClick::new();
    fit.set_button(gdk::BUTTON_SECONDARY);
    fit.connect_pressed(glib::clone!(
        #[weak]
        app,
        move |gesture, _, _, _| {
            gesture.set_state(gtk::EventSequenceState::Claimed);
            fit_menu(&app);
        }
    ));
    app.statusbar.zoom().add_controller(fit);

    // While presenting, a press GTK aims at the document although the status bar is up where
    // it lands (`App::bar_widget_at` says when) goes to the bar instead: a click activates the
    // control there, a right-click on the zoom readout opens its menu. On the content, in the
    // capture phase, so it sees only presses aimed past the bar, and before the document does.
    let stray = gtk::GestureClick::builder()
        .button(0)
        .propagation_phase(gtk::PropagationPhase::Capture)
        .build();
    stray.connect_pressed(glib::clone!(
        #[weak]
        app,
        move |gesture, _, x, y| {
            let Some(picked) = gesture
                .widget()
                .and_then(|content| app.bar_widget_at(&content, x, y))
            else {
                return;
            };
            gesture.set_state(gtk::EventSequenceState::Claimed);
            let zoom = app.statusbar.zoom();
            match gesture.current_button() {
                // The label under the pointer has no activation; the button around it has.
                gdk::BUTTON_PRIMARY => {
                    let bar = app.statusbar.widget();
                    let _ = std::iter::successors(Some(picked), |w| w.parent())
                        .take_while(|w| w != bar)
                        .find(|w| w.activate());
                }
                gdk::BUTTON_SECONDARY if picked == *zoom || picked.is_ancestor(zoom) => {
                    fit_menu(&app)
                }
                _ => {}
            }
        }
    ));
    if let Some(content) = app.toolbar.content() {
        content.add_controller(stray);
    }
}

/// A PDF's and a diagram's two fitting modes, off the zoom readout; nothing for any other tab.
fn fit_menu(app: &Rc<App>) {
    let actions = match (app.active_pdf(), app.active_diagram()) {
        (Some(_), _) => ["win.pdf-fit-width", "win.pdf-fit-page"],
        (None, Some(_)) => ["win.diagram-fit-width", "win.diagram-fit-height"],
        (None, None) => return,
    };
    let menu = gio::Menu::new();
    for action in actions {
        menu.append(Some(label_of(action)), Some(action));
    }
    bar_menu(app, app.statusbar.zoom(), &menu);
}

/// Open status menus upward. Keep the presentation status bar visible while open;
/// recheck pointer hover on close (`App::hover_status`), and give the keyboard back to where it
/// was.
fn bar_menu(app: &Rc<App>, host: &impl IsA<gtk::Widget>, menu: &gio::Menu) {
    let had = app.focused().map(|w| w.downgrade());
    let popover = crate::widgets::popup_menu(host, menu, None);
    popover.set_position(gtk::PositionType::Top);
    popover.connect_closed(glib::clone!(
        #[weak]
        app,
        move |_| {
            app.hover_status(app.pointer());
            // GTK hands the keyboard to the button the menu hangs from once `closed` is over,
            // past `popup_menu`'s giving it back, and under F5 the button goes with the bar.
            let (app, had) = (Rc::downgrade(&app), had.clone());
            glib::idle_add_local_once(move || {
                let Some(app) = app.upgrade() else { return };
                let bar = app.statusbar.widget();
                if app.focused().is_some_and(|f| f.is_ancestor(bar))
                    && let Some(had) = had.and_then(|w| w.upgrade())
                {
                    had.grab_focus();
                }
            });
        }
    ));
}

//! Window integration for the find bar: the document each pane's bar searches, and what it
//! does over one that is no buffer.

use crate::*;

impl App {
    /// Retarget Find to the pane's document; hide it over shells because VTE owns their scrollback.
    pub(crate) fn retarget_find(&self, pane: &Pane) {
        pane.find.retarget(self.tab_of(pane), self.finder_of(pane));
        let graph = self.graph_of(pane);
        if self.notebook_of(pane).is_some() || self.rendered_in(pane).is_some() || graph.is_some() {
            pane.find.research();
        }
        // A query its pane's bar was put away on while another tab was in front leaves it whole,
        // and a diagram's hits painted no more.
        if let Some(graph) = graph.filter(|_| !pane.find.is_open()) {
            graph.find_clear();
        }
        if let Some(diagram) = self.diagram_of(pane).filter(|_| !pane.find.is_open()) {
            diagram.find_clear();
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
    pub(crate) fn open_find(&self, mode: find::Mode) {
        let pane = self.pane();
        if self.shows_shell(&pane) {
            return;
        }
        pane.find.open(mode);
    }

    /// What `pane` shows selected where its find bar searches no buffer, one line of it, as the
    /// query the bar opens with: a PDF's selection, a diagram's label being edited, a notebook
    /// cell's or output's, or the rendered preview's.
    pub fn selected_query(&self, pane: &Pane) -> Option<String> {
        if let Some(pdf) = self.pdf_of(pane) {
            // Only from the page: a find selects nothing there, so from the bar's own box the
            // selection would put back a query typed over since.
            return crate::widgets::find_query(&pdf.selection_in(&self.focused()?)?);
        }
        if let Some(diagram) = self.diagram_of(pane) {
            return diagram.selected_query();
        }
        if let Some(nb) = self.notebook_of(pane) {
            // An output's selection while it has the keyboard, as Search takes it, else the
            // selected cell's.
            let page = nb.page.child();
            let focus = self.focused().filter(|focus| focus.is_ancestor(&page));
            return match focus.and_then(|focus| crate::widgets::selected_text(&focus)) {
                Some(text) => crate::widgets::find_query(&text),
                None => nb.selected_query(),
            };
        }
        // The window's preview is the pane's only while it presents it there, and what a find
        // over it left selected says nothing to the image or the graph the pane shows meanwhile.
        let rendered = self.rendered_in(pane);
        let preview = match &rendered {
            Some(rendered) => rendered.preview(),
            None if self.presents_rendered(pane) => self.preview.borrow(),
            None => return None,
        };
        preview.as_ref()?.selected_query()
    }

    /// A pane's find bar addressing the rendered preview, which is what it does over a preview
    /// tab and while presenting a note.
    pub fn preview_find(self: &Rc<Self>, pane: &Pane, op: find::PreviewOp) {
        // A PDF gets first refusal: it is what the user is looking at, and it counts its own
        // matches rather than letting the bar count them.
        if let Some(pdf) = self.pdf_of(pane) {
            match op {
                find::PreviewOp::Find(text, options) => pdf.find(&text, options, true),
                find::PreviewOp::Next => pdf.step_match(true),
                find::PreviewOp::Previous => pdf.step_match(false),
                find::PreviewOp::Clear => pdf.find_clear(),
                // Only the Return moves a PDF. A live preview under a half-typed page number
                // renders pages nobody asked to read, and it has already left the page Back is
                // supposed to return to, so the committed jump would have nothing to remember.
                find::PreviewOp::Line { line, commit: true } => {
                    pdf.goto_page((line as usize).saturating_sub(1))
                }
                find::PreviewOp::Line { commit: false, .. } | find::PreviewOp::Replace { .. } => {}
            }
            return;
        }
        // A diagram finds its labels and goes to a page as a PDF does, and takes the keyboard
        // back as the bar closes.
        if let Some(diagram) = self.diagram_of(pane) {
            match op {
                find::PreviewOp::Find(text, options) => diagram.find(&text, options),
                find::PreviewOp::Next => diagram.step_match(true),
                find::PreviewOp::Previous => diagram.step_match(false),
                find::PreviewOp::Line { line, commit: true } => {
                    diagram.goto_page((line as usize).saturating_sub(1))
                }
                find::PreviewOp::Clear => {
                    diagram.find_clear();
                    diagram.key_target().grab_focus();
                }
                find::PreviewOp::Line { commit: false, .. } | find::PreviewOp::Replace { .. } => {}
            }
            return;
        }
        // The graph reads the Search pane's query and hides what it does not answer, a step
        // putting the keyboard on the node found, and takes the keyboard back as the bar closes,
        // on the node found.
        if let Some(graph) = self.graph_of(pane) {
            // An Enter within the box's search delay steps through what was typed, not the
            // query before it.
            let step = |forward| {
                if pane.find.is_open() {
                    self.graph_find(&graph, &pane.find.query_text());
                }
                self.graph_step(&graph, forward);
            };
            match op {
                // A query typed over is empty for a moment as it is replaced, which the box says
                // at once: the graph is shown whole only if it is still empty once that is done.
                find::PreviewOp::Find(text, _) if text.is_empty() => {
                    let (app, graph) = (Rc::downgrade(self), Rc::downgrade(&graph));
                    glib::idle_add_local_once(move || {
                        let (Some(app), Some(graph)) = (app.upgrade(), graph.upgrade()) else {
                            return;
                        };
                        let pane = app.pane_of(&graph.page);
                        if pane.is_some_and(|pane| pane.find.query_text().is_empty()) {
                            app.graph_find(&graph, "");
                            app.graph_find_readout(&graph);
                        }
                    });
                }
                find::PreviewOp::Find(text, _) => self.graph_find(&graph, &text),
                find::PreviewOp::Next => step(true),
                find::PreviewOp::Previous => step(false),
                find::PreviewOp::Clear => {
                    graph.find_clear();
                    graph.key_target().grab_focus();
                }
                find::PreviewOp::Line { .. } | find::PreviewOp::Replace { .. } => {}
            }
            self.graph_find_readout(&graph);
            return;
        }
        // A notebook is matched as a buffer is, a cell at a time, and goes to cells.
        if let Some(nb) = self.notebook_of(pane) {
            match op {
                find::PreviewOp::Find(text, options) => nb.find(&text, options),
                find::PreviewOp::Next => nb.step_match(true),
                find::PreviewOp::Previous => nb.step_match(false),
                find::PreviewOp::Clear => {
                    nb.find_clear();
                    nb.key_target().grab_focus();
                }
                find::PreviewOp::Line { line, commit: true } => {
                    nb.goto_cell((line as usize).saturating_sub(1))
                }
                find::PreviewOp::Line { commit: false, .. } => {}
                find::PreviewOp::Replace { with, all } => nb.replace(&with, all),
            }
            return;
        }
        let rendered = self.rendered_in(pane);
        let preview = match &rendered {
            Some(rendered) => rendered.preview(),
            None => self.preview.borrow(),
        };
        let Some(preview) = preview.as_ref() else {
            return;
        };
        match op {
            find::PreviewOp::Find(text, options) => preview.find(&text, options),
            find::PreviewOp::Next => preview.find_next(),
            find::PreviewOp::Previous => preview.find_previous(),
            find::PreviewOp::Clear => preview.find_clear(),
            find::PreviewOp::Line { line, .. } => preview.scroll_to_line(line),
            find::PreviewOp::Replace { .. } => {}
        }
    }

    /// Wire `pane`'s find bar to the window, which tells it what it searches and where the
    /// keyboard goes back.
    pub(crate) fn wire_find(self: &Rc<Self>, pane: &Rc<Pane>) {
        let app = self;
        // While a note is presented, or its preview tab is in front, there is no editor on screen, so
        // find and go to line address the rendered preview instead. Closures rather than a
        // back-reference, so `find/mod.rs` never sees `App`, and each of them answers for *this* pane:
        // the other pane's PDF must not decide whether this bar counts in pages.
        pane.find.wire(find::Wiring {
            presenting: Box::new(glib::clone!(
                #[weak]
                app,
                #[weak]
                pane,
                #[upgrade_or]
                false,
                // A PDF and a notebook answer find and go-to themselves, whether or not anything is
                // being presented, a diagram go-to, and the graph find.
                move || {
                    app.presents_rendered(&pane)
                        || app.rendered_in(&pane).is_some()
                        || app.pdf_of(&pane).is_some()
                        || app.notebook_of(&pane).is_some()
                        || app.diagram_of(&pane).is_some()
                        || app.graph_of(&pane).is_some()
                }
            )),
            notebook: Box::new(glib::clone!(
                #[weak]
                app,
                #[weak]
                pane,
                #[upgrade_or]
                None,
                move || app.notebook_of(&pane).map(|nb| nb.rewritable())
            )),
            selected: Box::new(glib::clone!(
                #[weak]
                app,
                #[weak]
                pane,
                #[upgrade_or]
                None,
                move || app.selected_query(&pane)
            )),
            preview: Box::new(glib::clone!(
                #[weak]
                app,
                #[weak]
                pane,
                move |op| app.preview_find(&pane, op)
            )),
            pages: Box::new(glib::clone!(
                #[weak]
                app,
                #[weak]
                pane,
                #[upgrade_or]
                None,
                move || {
                    app.pdf_of(&pane)
                        .map(|pdf| pdf.page_count())
                        .or_else(|| app.diagram_of(&pane).map(|d| d.page_count()))
                        .or_else(|| app.notebook_of(&pane).map(|nb| nb.cell_count()))
                }
            )),
            pdf: Box::new(glib::clone!(
                #[weak]
                app,
                #[weak]
                pane,
                #[upgrade_or]
                false,
                move || app.pdf_of(&pane).is_some()
            )),
            ranked: Box::new(glib::clone!(
                #[weak]
                app,
                #[weak]
                pane,
                #[upgrade_or]
                false,
                move || app.graph_of(&pane).is_some()
            )),
            mark: Box::new(glib::clone!(
                #[weak]
                app,
                #[weak]
                pane,
                move || {
                    if let Some(here) = app.here(&pane) {
                        app.record(here);
                    }
                }
            )),
            keyboard: Box::new(glib::clone!(
                #[weak]
                app,
                #[weak]
                pane,
                #[upgrade_or]
                None,
                move || keyboard_of(&app, &pane)
            )),
        });
    }
}

/// Point a pane's find bar at the column of its document the keyboard moves into.
pub(crate) fn wire_find_focus(app: &Rc<App>) {
    // Find searches the column the keyboard is in (user decision 2026-11-06): the keyboard moved
    // into another column of a comparison, a merge or a staged change points its pane's bar there.
    app.window.connect_focus_widget_notify(glib::clone!(
        #[weak]
        app,
        move |_| {
            let Some(pane) = app.keyboard_pane() else {
                return;
            };
            let moved = app
                .focused()
                .is_some_and(|focus| focus.is::<sourceview5::View>())
                && app.finder_of(&pane).is_some_and(|finder| {
                    !pane
                        .find
                        .finder()
                        .is_some_and(|mine| Rc::ptr_eq(&mine, &finder))
                });
            if moved {
                app.retarget_find(&pane);
            }
        }
    ));
}

/// What takes the keyboard back in `pane` once what was over it lets go: the rendered note
/// presented over it, else the document it shows.
pub(crate) fn keyboard_of(app: &App, pane: &Pane) -> Option<gtk::Widget> {
    match app.presents_rendered(pane) {
        true => Some(app.preview.borrow().as_ref()?.focus_target().clone()),
        false => app.key_target(pane),
    }
}

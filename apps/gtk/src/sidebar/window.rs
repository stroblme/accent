//! Window integration for the sidebar: the Info and Outline panes following the tab in front,
//! Search seeded from a selection, and a pane or an Info section brought up.

use crate::*;

impl App {
    /// Select Info sections by active document: file details, note tags, shell details or an empty state.
    pub(crate) fn sync_info(&self) {
        let Some(sidebar) = self.sidebar.get() else {
            return;
        };
        let doc = self.side_doc();
        let key = doc.as_ref().map(Doc::key).unwrap_or_default();
        // A terminal editor's tab stands for its file, whose links it shows as a text tab does.
        let file = doc.as_ref().is_some_and(|doc| doc.file().is_some());
        let shell = !file && matches!(doc, Some(Doc::Terminal(_)));
        let note = doc.as_ref().and_then(rendered::Note::of).is_some();
        sidebar.sync_info(&key, file, shell, note);
    }

    /// Fill the Outline pane from the active tab: a note's headings, or a sentence saying why
    /// there are none.
    pub(crate) fn sync_outline(self: &Rc<Self>) {
        let Some(sidebar) = self.sidebar.get() else {
            return;
        };
        let Some(doc) = self.side_doc() else {
            return sidebar.set_outline(None);
        };
        // A PDF's outline is its bookmarks, with the page thumbnails under them, or the
        // thumbnails alone where it has neither bookmarks nor comments.
        if let Some(pdf) = doc.pdf() {
            // Still being opened on the render thread, so there is nothing to say yet and the
            // thumbnails alone would be a guess; or it never opened, and has no pages to list.
            if pdf.page_count() == 0 {
                let (title, body) = match pdf.opening() {
                    true => ("Opening…", "Reading the document."),
                    false => ("No Outline", "This PDF could not be opened."),
                };
                return sidebar.set_outline(Some(&sidebar::outline_note(title, body)));
            }
            // A bookmark's row goes where it leads, a comment's to the comment, which it pins.
            let outline = pdf.outline();
            let mut rows: Vec<(sidebar::Line, pdftab::Row)> = outline
                .iter()
                .enumerate()
                .map(|(at, entry)| {
                    let line = sidebar::Line::new(entry.depth as u8 + 1, entry.title.clone());
                    (line, pdftab::Row::Bookmark(at))
                })
                .collect();
            rows.extend(pdf.comment_rows());
            if rows.is_empty() {
                return sidebar.set_outline_strip(&pdf.thumbnails());
            }
            let jump = self.side_jump(glib::clone!(
                #[weak]
                pdf,
                move |row| pdf.go_to_row(row)
            ));
            // A bookmark shows the page it leads to here; a comment's rows are under their page's.
            let pages: Vec<Option<usize>> = outline.iter().map(|entry| entry.page).collect();
            let number = move |row| match row {
                pdftab::Row::Bookmark(at) => pages.get(at).copied().flatten().map(|p| p + 1),
                pdftab::Row::Page(_) | pdftab::Row::Comment(..) => None,
            };
            sidebar.set_outline_rows(&doc.key(), &rows, jump, number, Some(&pdf.thumbnails()));
            // The bookmarks are new, or a page edit moved them: either way the one the page being
            // read is under may be another.
            return self.follow_outline();
        }
        // A diagram's outline is its pages, as a PDF's is its bookmarks, with their thumbnails
        // under them.
        if let Some(d) = doc.diagram() {
            let rows: Vec<(sidebar::Line, usize)> = d
                .page_names()
                .into_iter()
                .enumerate()
                .map(|(i, name)| (sidebar::Line::new(1, name), i))
                .collect();
            let jump = self.side_jump(glib::clone!(
                #[weak]
                d,
                move |page| d.goto_page(page)
            ));
            let number = |page: usize| Some(page + 1);
            sidebar.set_outline_rows(&doc.key(), &rows, jump, number, Some(&d.thumbnails()));
            return self.follow_outline();
        }
        // A notebook's is its markdown cells' headings.
        if let Some(nb) = doc.notebook() {
            let rows: Vec<_> = nb
                .outline()
                .into_iter()
                .map(|(level, text, at)| (sidebar::Line::new(level, text), at))
                .collect();
            if rows.is_empty() {
                let body = "Add headings to Markdown cells to build an outline.";
                let none = sidebar::outline_note("No Headings", body);
                return sidebar.set_outline(Some(&none));
            }
            let jump = self.side_jump(glib::clone!(
                #[weak(rename_to = app)]
                self,
                #[weak]
                nb,
                move |at| app.notebook_outline_jump(&nb, at)
            ));
            // A heading's place is a cell and a character in it, which no single number says.
            if sidebar.set_outline_rows(&doc.key(), &rows, jump, |_| None, None) {
                self.follow_outline();
            }
            return;
        }
        // A terminal editor's is its file's, as last saved.
        if let Some(term) = doc.terminal().filter(|term| term.file().is_some()) {
            return self.outline_saved(sidebar, term);
        }
        let Some(tab) = doc.tab() else {
            // A shell and a comparison are no file, and take the pane's own "Open a file…".
            let none = match doc {
                Doc::Image(_) => Some("An image has no headings or bookmarks."),
                Doc::Status(_) | Doc::Loading(_) => Some("This file has nothing to outline."),
                _ => None,
            };
            let note = none.map(|body| sidebar::outline_note("No Outline", body));
            return sidebar.set_outline(note.as_ref());
        };
        // The same list whatever the tab holds: a note's headings and a source file's functions
        // are both what the language layer calls symbols.
        let rows = tab.lang.outline();
        if rows.is_empty() {
            let language = tab.language().unwrap_or_else(|| "this file".to_string());
            let (title, body) = match tab.lang.support().and_then(|s| s.missing.clone()) {
                Some(_) => (
                    "No Language Server",
                    format!("Symbols need a language server for {language}."),
                ),
                None if tab.flavour().is_note() => (
                    "No Headings",
                    "Add headings to build an outline.".to_string(),
                ),
                None => ("No Symbols", "No symbols found in this file.".to_string()),
            };
            return sidebar.set_outline(Some(&sidebar::outline_note(title, &body)));
        }
        let rows: Vec<_> = rows
            .into_iter()
            .map(|(level, text, at)| (sidebar::Line::new(level, text), at))
            .collect();
        let fresh = sidebar.set_outline_rows(
            &doc.key(),
            &rows,
            self.side_jump(glib::clone!(
                #[weak(rename_to = app)]
                self,
                #[weak]
                tab,
                move |at| app.outline_jump(&rendered::Note::Tab(tab), at)
            )),
            sidebar::line_number,
            None,
        );
        // A new list opens on the caret's section, and a refill catches up with a caret moved
        // since the last edit, which was followed against the rows of the text before it. One
        // refilled after an edit stays as it was.
        if fresh || tab.caret_moved() {
            self.follow_outline();
        }
    }

    /// Whether Outline already shows No Language Server for `tab`, so Go to Definition
    /// can avoid a duplicate message. Match [`App::sync_outline`]'s empty/missing-server state.
    pub(crate) fn outline_says_missing(&self, tab: &Rc<Tab>) -> bool {
        self.sidebar_column.is_visible()
            && self.sidebar.get().is_some_and(|s| s.is_showing("outline"))
            && self.is_active(tab)
            && tab.lang.outline().is_empty()
    }

    /// Follow the caret's heading/symbol, PDF bookmark, diagram page or notebook heading and
    /// scroll it into view. Skip hidden Outline; showing it catches up.
    pub(crate) fn follow_outline(&self) {
        let Some(sidebar) = self.sidebar.get() else {
            return;
        };
        if !self.sidebar_column.is_visible() || !sidebar.is_showing("outline") {
            return;
        }
        let tab = match self.side_doc() {
            Some(Doc::Text(tab)) => tab,
            // Above the first bookmark the list goes back to its top, as above a note's first
            // heading.
            Some(Doc::Pdf(pdf)) => {
                let row = pdf.bookmark_row();
                return sidebar.follow_outline(&pdf.key(), row, row.or(Some(0)));
            }
            Some(Doc::Diagram(d)) => {
                let row = Some(d.page_index());
                return sidebar.follow_outline(&d.key(), row, row);
            }
            Some(Doc::Notebook(nb)) => {
                let (row, above) = nb.outline_row();
                return sidebar.follow_outline(&nb.key(), row, row.or(above.then_some(0)));
            }
            _ => return,
        };
        let line = lang::pos_of(&tab.buffer.iter_at_mark(&tab.buffer.get_insert())).line;
        let row = tab.lang.outline_row(line);
        // Above the first heading nothing is selected and the list goes back to its top, rather
        // than showing a part of the file the caret is not in. A gap between two functions keeps
        // the list where it is, or it would jump to the top and back as the caret crossed one.
        let shown = row.or(tab.lang.above_outline(line).then_some(0));
        sidebar.follow_outline(&tab.rel(), row, shown);
    }

    /// Seed Search from the first line of the text selected in the focused widget, whatever it
    /// is. Without a selection the box keeps its query: neither the caret's word nor a find bar's
    /// query stands in.
    pub(crate) fn seed_search(&self) {
        let Some(sidebar) = self.sidebar.get() else {
            return;
        };
        let Some(focus) = gtk::prelude::GtkWindowExt::focus(&self.window) else {
            return;
        };
        if sidebar.holds_search(&focus) {
            return;
        }
        let selected = widgets::selected_text(&focus).or_else(|| {
            let docs = self.docs();
            docs.iter()
                .filter_map(Doc::pdf)
                .find_map(|pdf| pdf.selection_in(&focus))
        });
        if let Some(text) = selected.as_deref().and_then(widgets::search_query) {
            sidebar.set_search_text(&text);
        }
    }

    pub(crate) fn show_pane(&self, name: &str) {
        // A window with no vault has only Info and the outline, and asking for a pane it does
        // not have must not open an empty column.
        if !self.sidebar.get().is_some_and(|s| s.has_pane(name)) {
            return;
        }
        self.sidebar_column.set_visible(true);
        if let Some(sidebar) = self.sidebar.get() {
            sidebar.show_pane(name);
        }
    }

    /// The Info pane with its section `name` open, the keyboard left where it is.
    pub(crate) fn show_section(&self, name: &str) {
        if !self.sidebar.get().is_some_and(|s| s.has_pane("info")) {
            return;
        }
        self.sidebar_column.set_visible(true);
        if let Some(sidebar) = self.sidebar.get() {
            sidebar.show_section(name);
        }
    }
}

//! Following the caret to other places: the References section, Go to Definition, and a jump
//! into a note or a PDF at a location the index or a language server named.

use super::*;
use crate::open::Reveal;
use accent_api::OutLink;
use accent_core::markdown;

/// DESIGN.md, Motion: the References section follows the caret by 300 ms.
const REFERENCES: Duration = Duration::from_millis(300);

impl App {
    /// Fill References with a note's links either way, code-symbol references or links to the
    /// active file.
    ///
    /// The title distinguishes symbol references from links. Debounce caret-driven requests and
    /// drop superseded ones to cancel server work.
    pub fn refresh_references(self: &Rc<Self>) {
        if let Some(handle) = self.references.borrow_mut().take() {
            handle.abort();
        }
        let Some(sidebar) = self.sidebar.get() else {
            return;
        };
        let doc = self.side_doc();
        let empty = references_empty(doc.as_ref());
        let code = matches!(&doc, Some(Doc::Text(tab)) if !tab.flavour().is_note());
        // Whatever code asks, the answer is links; a code tab's says which once it lands.
        let title = (!code).then_some("Links");
        // A diff, a shell and a file from outside the vault are nothing the index links to, and
        // only a dependency's server has references in one. A terminal editor's tab speaks for
        // its file.
        let in_vault = |doc: &Doc| doc.file().is_some_and(|file| !doc::is_loose_key(&file));
        let (Some(doc), Some(vault)) = (
            doc.filter(|doc| in_vault(doc) || is_dependency(doc)),
            self.vault().cloned(),
        ) else {
            sidebar.show_links_direction(false);
            return sidebar.set_references(title, Some(&[]), &[], empty);
        };
        let (key, tab) = (doc.file().unwrap_or_default(), doc.tab().cloned());
        let note = match &tab {
            Some(tab) => tab.flavour().is_note(),
            None => doc::kind_of(&key) == Kind::Note,
        };
        // Only a note's links go both ways: the index holds no other file's way out.
        let links = note && !doc::is_loose_key(&key);
        sidebar.show_links_direction(links);
        if links && sidebar.links_outgoing() {
            return self.refresh_links_out(key, vault);
        }
        // Emptied at once, so the section never shows the last file's answer while this one's is
        // still coming.
        sidebar.set_references(title, None, &[], empty);
        let language_key = tab
            .as_ref()
            .map(|tab| tab.language_key())
            .unwrap_or_else(|| key.clone());
        let pos = tab
            .as_ref()
            .map(|tab| lang::pos_of(&tab.buffer.iter_at_mark(&tab.buffer.get_insert())));
        let weak = Rc::downgrade(self);
        let handle = glib::spawn_future_local(async move {
            glib::timeout_future(REFERENCES).await;
            let mut found = Vec::new();
            let asked = tab.is_some();
            if let (Some(tab), Some(pos)) = (tab, pos) {
                lang::flush(tab.clone()).await;
                found = crate::work::or_empty(
                    "finding the references",
                    vault.references(&language_key, pos).await,
                );
            }
            // A note's answer is its backlinks already, but for one no tab of accent's holds, and
            // nothing links to a dependency.
            let backlinks = found.is_empty() && !(note && asked) && !doc::is_loose_key(&key);
            if backlinks {
                let asked = key.clone();
                found =
                    crate::work::off_thread("backlinks", move || vault.backlink_locations(&asked))
                        .await
                        .map(|found| crate::work::or_empty("listing the backlinks", found))
                        .unwrap_or_default();
            }
            let Some(app) = weak.upgrade() else { return };
            // The user may have moved on while we were asking; a stale answer must not replace
            // the rows the current tab put there.
            if app.side_doc().and_then(|doc| doc.file()).as_deref() != Some(&key) {
                return;
            }
            if let Some(sidebar) = app.sidebar.get() {
                let title = match note || backlinks {
                    true => "Links",
                    false => "References",
                };
                let rows = reference_rows(&found, note || backlinks);
                sidebar.set_references(Some(title), Some(&rows), &[], empty);
            }
        });
        *self.references.borrow_mut() = Some(handle);
    }

    /// Fill References with the files the note `key` links to, as the index last read it.
    fn refresh_links_out(self: &Rc<Self>, key: String, vault: Arc<Vault>) {
        let Some(sidebar) = self.sidebar.get() else {
            return;
        };
        const EMPTY: &str = "This note links to no file yet.";
        sidebar.set_references(Some("Links"), None, &[], EMPTY);
        let weak = Rc::downgrade(self);
        let handle = glib::spawn_future_local(async move {
            let asked = key.clone();
            let found = crate::work::off_thread("outgoing links", move || vault.links_from(&asked))
                .await
                .map(|found| crate::work::or_empty("listing the outgoing links", found))
                .unwrap_or_default();
            let Some(app) = weak.upgrade() else { return };
            // As for the links coming in: the reader may have moved on meanwhile.
            if app.side_doc().and_then(|doc| doc.file()).as_deref() != Some(&key) {
                return;
            }
            if let Some(sidebar) = app.sidebar.get() {
                let (rows, missing) = link_rows(&found);
                sidebar.set_references(Some("Links"), Some(&rows), &missing, EMPTY);
            }
        });
        *self.references.borrow_mut() = Some(handle);
    }

    /// Refresh caret-based references only while visible; reopening catches up with hidden caret moves.
    pub fn follow_references(self: &Rc<Self>) {
        let code = matches!(self.active_doc(), Some(Doc::Text(tab)) if !tab.flavour().is_note());
        let live = self.sidebar_column.is_visible()
            && self
                .sidebar
                .get()
                .is_some_and(|s| s.section_live("references"));
        if code && live {
            self.refresh_references();
        }
    }

    /// Show multiple definition targets in References instead of choosing one implicitly.
    fn show_locations(self: &Rc<Self>, found: &[Location]) {
        // First: opening a shut section asks for its rows, which these then replace.
        self.show_section("references");
        if let Some(handle) = self.references.borrow_mut().take() {
            handle.abort();
        }
        if let Some(sidebar) = self.sidebar.get() {
            let rows = reference_rows(found, false);
            sidebar.show_links_direction(false);
            sidebar.set_references(
                Some("Definitions"),
                Some(&rows),
                &[],
                references_empty(None),
            );
        }
    }

    /// Handle Go to Definition from shortcuts, F12 and Ctrl+click.
    ///
    /// Open bare URLs before querying a provider. Notes query the index against current text,
    /// returning a file, a New File destination or an external URL; cached link tables may lag typing.
    pub fn go_to_definition(self: &Rc<Self>) {
        if let Some(notebook) = self.active_notebook() {
            return self.notebook_definition(&notebook);
        }
        let Some(tab) = self.active() else {
            return;
        };
        if let Some(url) = tab.url_at_cursor() {
            return self.launch(&url);
        }
        let Some(vault) = tab.lang.vault() else {
            // Nobody answers for a tab outside every vault, but a link out to the web needs nobody.
            if let Some(link) = tab
                .link_at_cursor()
                .filter(|l| l.kind == LinkKind::External)
            {
                return self.launch(&link.target);
            }
            // One too long for its host's language layer said so as it opened or grew so.
            if tab.lang.doc.too_long() {
                return;
            }
            return self.needs_vault("go to a definition");
        };
        // Said once per tab: a file whose server is not installed would otherwise toast on every
        // Ctrl+click, and the answer does not change while the tab is open. And not said at all
        // while the Outline pane is on screen saying it — the claim is left unspent there, so
        // the same chord with the sidebar hidden still explains itself.
        if let Some(server) = tab.lang.support().and_then(|s| s.missing.clone()) {
            if !self.outline_says_missing(&tab) && tab.lang.claim_toast() {
                let language = tab.language().unwrap_or_else(|| "this file".to_string());
                self.toast(&format!(
                    "No language server for {language} ({server} not found)"
                ));
            }
            return;
        }
        let pos = lang::pos_of(&tab.buffer.iter_at_mark(&tab.buffer.get_insert()));
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            lang::flush(tab.clone()).await;
            // Dropped by that flush as too long for its host, which said so.
            if tab.lang.doc.too_long() {
                return;
            }
            let found = vault.definition(&tab.language_key(), pos).await;
            tracing::debug!(
                "definition for {} at {pos:?}: {found:?}",
                tab.language_key()
            );
            if let Some(app) = weak.upgrade() {
                // A note's definition is where its link leads.
                app.land_definition(found, tab.flavour().is_note());
            }
        });
    }

    /// Go to Definition in the selected code cell of `notebook`, asked of the notebook's program
    /// at the cell's lines.
    fn notebook_definition(self: &Rc<Self>, notebook: &Rc<crate::notebook::NotebookTab>) {
        if let Some(link) = notebook.link_at_caret() {
            return self.follow_cell_link(notebook, &link);
        }
        let Some(cell) = notebook
            .language_editor()
            .filter(|c| !c.flavour().is_note())
        else {
            // A markdown cell's bare URL, which no language answers for.
            if let Some(view) = notebook.editing_view()
                && let Some((_, url)) = editor::url_under(&editor::caret(&view.buffer()))
            {
                self.launch(&url);
            }
            return;
        };
        let caret = editor::caret(&cell.view().buffer());
        if let Some((_, url)) = editor::url_under(&caret) {
            return self.launch(&url);
        }
        let doc = cell.document();
        let Some(vault) = doc.vault() else {
            // Cells too long for the host's language layer said so as they opened or grew so.
            if doc.too_long() {
                return;
            }
            return self.needs_vault("go to a definition");
        };
        // Said once per notebook, as a code tab says it once.
        if let Some(server) = doc.support().and_then(|s| s.missing.clone()) {
            if doc.claim_toast() {
                self.toast(&format!(
                    "No language server for this notebook ({server} not found)"
                ));
            }
            return;
        }
        let pos = lang::pos_of(&caret);
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            cell.clone().flush().await;
            // Dropped by that flush as too long for its host, which said so.
            let (Some(at), false) = (cell.to_document(pos), doc.too_long()) else {
                return;
            };
            let found = vault.definition(&doc.key(), at).await;
            tracing::debug!("definition for {} at {at:?}: {found:?}", doc.key());
            if let Some(app) = weak.upgrade() {
                app.land_definition(found, false);
            }
        });
    }

    /// Follow a markdown cell's `link` as a note's Ctrl+click does: out to the system, to a
    /// heading of the notebook's own, or to the file it names, a markdown path read from the
    /// notebook's folder, and one climbing out of the vault left unresolved for
    /// [`App::open_elsewhere`] as the preview leaves it.
    fn follow_cell_link(
        self: &Rc<Self>,
        notebook: &Rc<crate::notebook::NotebookTab>,
        link: &accent_core::markdown::Link,
    ) {
        use accent_core::markdown::{LinkKind, outside_href};
        use accent_core::path;
        let anchor = link.anchor.as_deref().unwrap_or_default();
        if link.kind == LinkKind::External {
            return self.launch(&link.target);
        }
        if link.target.is_empty() {
            if !notebook.goto_heading(anchor) {
                self.toast(&format!(
                    "No heading {anchor} in {}",
                    doc::file_name(&notebook.key())
                ));
            }
            return;
        }
        let key = notebook.key();
        let target = match link.kind {
            LinkKind::Markdown => outside_href(&key, &link.target)
                .unwrap_or_else(|| path::resolve(path::parent_dir(&key), &link.target)),
            _ => link.target.clone(),
        };
        match anchor.is_empty() {
            true => self.open_target(&target, true),
            false => self.open_target(&format!("{target}#{anchor}"), true),
        }
    }

    /// Where a definition request lands: the one place answering, or the places listed. A
    /// `link`'s one place may be in another window ([`App::land_elsewhere`]).
    fn land_definition(self: &Rc<Self>, found: accent_api::Result<Vec<Location>>, link: bool) {
        // A request that failed found nothing either, and saying so would hide why: a host that
        // stopped answering, a server that crashed.
        let found = match found {
            Ok(found) => found,
            Err(e) => return self.cannot("go to the definition", e),
        };
        match found.as_slice() {
            [] => self.toast("No definition found"),
            [one]
                if link
                    && !one.is_url()
                    && !one.missing
                    && self.land_elsewhere(&one.path, |app, key| {
                        app.open_key_at(key.to_string(), one.range.start, one.anchor.clone())
                    }) => {}
            [one] => self.open_at(one),
            // More than one place answers to the name — an overload, a trait method, a note
            // title two files share — so the pane lists them instead of the window guessing.
            many => self.show_locations(many),
        }
    }

    /// Open a location and put the caret on it: a URL in the browser, a path in a tab, and a file
    /// nothing is at yet in New File, with the path typed in.
    pub fn open_at(self: &Rc<Self>, loc: &Location) {
        // A folder outside the vault, named by a note's link: shown in the Files pane.
        if let Some(dir) =
            crate::outside::linked_folder(&loc.path, self.vault().is_some_and(|v| v.is_remote()))
        {
            return self.open_outside_folder(&dir);
        }
        if loc.is_url() {
            return self.launch(&loc.path);
        }
        // Where the caret was, so Back returns to it.
        self.mark();
        // A notebook's program is its code cells: the place is in one of them.
        let notebook = self
            .notebooks()
            .into_iter()
            .find(|n| n.document_key().as_deref() == Some(loc.path.as_str()));
        if let Some(notebook) = notebook {
            self.reveal_page(&notebook.page);
            notebook.go_to(loc.range.start);
            return;
        }
        if loc.missing {
            // Cancelling says nothing: the reader followed a link and changed their mind.
            if let Some(ops) = self.ops() {
                fileops::new_linked_note(ops, &loc.path);
            }
            return;
        }
        let key = if self.vault().is_some_and(|v| v.is_remote())
            && Path::new(&loc.path).is_absolute()
            && matches!(doc::kind_of(&loc.path), Kind::Note | Kind::Text)
        {
            doc::host_file_key(&loc.path).unwrap()
        } else {
            loc.path.clone()
        };
        self.open_key_at(key, loc.range.start, loc.anchor.clone());
    }

    /// Open the file a link in a shell's output names, at its line and column: as the vault's
    /// file where it is in the vault, else as a file from outside it on this machine, as Open
    /// File opens one, or on a remote vault's host, read there as a language server's dependency
    /// is. A folder is shown in the Files pane, or opened as a vault where the window has none.
    pub fn open_terminal_link(self: &Rc<Self>, link: terminal::FileLink) {
        if link.dir {
            if let Some(path) = link.path.to_str() {
                self.open_outside_folder(path);
            }
            return;
        }
        let vault = self.vault().filter(|v| v.is_remote() == link.host);
        let rel = vault.and_then(|v| link.path.strip_prefix(v.root()).ok());
        let key = match rel.and_then(Path::to_str) {
            Some(rel) => Some(rel.to_string()),
            None if !link.host => Some(link.path.to_string_lossy().into_owned()),
            None => link.path.to_str().and_then(doc::host_file_key),
        };
        let Some(key) = key else { return };
        let at = accent_api::Pos {
            line: link.line.unwrap_or(1).saturating_sub(1),
            character: link.column.unwrap_or(1).saturating_sub(1),
        };
        self.mark();
        self.open_key_at(key, at, None);
    }

    /// Land a followed link to `key` in the other window with a tab on its file, through `land`
    /// there, where Follow Links into Other Windows is on and this window has no tab on it: that
    /// window comes to the front, its place marked for Back. Whether it did. A remote vault's
    /// file is not compared, its key naming no file on this machine.
    pub(crate) fn land_elsewhere(&self, key: &str, land: impl FnOnce(&Rc<App>, &str)) -> bool {
        if !self.config.borrow().follow_links_into_windows
            || self.doc_for(key).is_some()
            || self.editing(key).is_some()
        {
            return false;
        }
        let path = match doc::is_loose_key(key) {
            true if doc::host_file_path(key).is_none() => PathBuf::from(key),
            false if !self.vault().is_some_and(|v| v.is_remote()) => self.root().join(key),
            _ => return false,
        };
        let Some((app, key)) = self.shell.upgrade().and_then(|s| s.showing(self, &path)) else {
            return false;
        };
        app.window.present();
        app.mark();
        land(&app, &key);
        true
    }

    /// [`open_at`](Self::open_at) once the location is a tab key: the caret on `at`, or on the
    /// heading or the PDF selection `anchor` names.
    fn open_key_at(self: &Rc<Self>, key: String, at: accent_api::Pos, anchor: Option<String>) {
        // Outside the vault: join the session that named the file once the tab opens.
        let how = match doc::is_loose_key(&key) {
            true => Opened::Kept,
            false => Opened::Preview,
        };
        // Only text has a caret to put anywhere; a PDF lands on the page its anchor names.
        let page = anchor.as_deref().and_then(markdown::pdf_anchor);
        if page.is_some() || !matches!(doc::kind_of(&key), Kind::Note | Kind::Text) {
            self.open_as(&key, how);
            return self.show_pdf_anchor(&key, page);
        }
        // In the terminal editor picked, at the place, where the file opens in one.
        let place = (at.line + 1, Some(at.character + 1));
        if anchor.is_none() && self.edit_at(&key, place, how) {
            return;
        }
        // Any other anchor is a heading the note does not have.
        let missed = anchor;
        if missed.is_none()
            && accent_core::path::may_be_notebook(&key)
            && self.doc_for(&key).is_none()
        {
            self.pending.reveal(&key, Reveal::NotebookFilePos(at));
            self.open_as(&key, how);
            return;
        }
        self.with_tab(&key, how, "go to", move |app, tab| {
            // A loose tab opened before a server named its file, a restored one say, joins it now.
            if doc::is_loose_key(&tab.rel())
                && let Some(vault) = app.language_vault(tab)
            {
                lang::join(tab, vault);
            }
            match missed {
                Some(anchor) => app.no_heading(tab, &anchor),
                None => tab.goto_pos(at),
            }
        });
    }
}

/// List server locations as one-based `path:line` rows. `per_path` deduplicates
/// note backlinks by file; code references retain every occurrence.
fn reference_rows(found: &[Location], per_path: bool) -> Vec<String> {
    let mut rows: Vec<String> = Vec::new();
    let mut paths: Vec<&str> = Vec::new();
    for loc in found {
        if per_path {
            if paths.contains(&loc.path.as_str()) {
                continue;
            }
            paths.push(&loc.path);
        }
        let row = format!("{}:{}", loc.path, loc.range.start.line + 1);
        if !rows.contains(&row) {
            rows.push(row);
        }
    }
    rows
}

/// A References row read back: the path and the line it names. An outgoing link's row names no
/// line, and is followed as the link is ([`App::open_target`]).
pub fn reference_target(row: &str) -> Option<Location> {
    let (path, line) = row.rsplit_once(':')?;
    let line: u32 = line.parse().ok()?;
    let at = accent_api::Pos {
        line: line.saturating_sub(1),
        character: 0,
    };
    Some(Location {
        path: path.to_string(),
        range: accent_api::Range { start: at, end: at },
        ..Location::default()
    })
}

/// The file a References row names: the path before its `:line`, or the whole row for an
/// outgoing link's, which names a file and no line.
pub fn reference_path(row: &str) -> &str {
    match row.rsplit_once(':') {
        Some((path, line)) if line.parse::<u32>().is_ok() => path,
        _ => row,
    }
}

/// The icon a References row leads with: its file's.
pub fn reference_icon(row: &str) -> &'static str {
    crate::doc::icon_for(reference_path(row))
}

/// A note's outgoing links as rows, one per file in the order the note first names each, with
/// those nothing in the vault answers to: such a link's row is the file New File would write
/// for it. Web links and links to the note's own headings name no file.
fn link_rows(found: &[OutLink]) -> (Vec<String>, Vec<String>) {
    let (mut rows, mut missing) = (Vec::new(), Vec::new());
    for link in found {
        if link.kind == LinkKind::External || link.target.is_empty() {
            continue;
        }
        let row = link
            .path
            .clone()
            .unwrap_or_else(|| accent_core::path::linked_path(&link.target));
        if !rows.contains(&row) {
            if link.path.is_none() {
                missing.push(row.clone());
            }
            rows.push(row);
        }
    }
    (rows, missing)
}

/// Empty-state text distinguishing file backlinks from text-symbol references.
fn references_empty(doc: Option<&Doc>) -> &'static str {
    match doc {
        Some(doc) if is_dependency(doc) => "No references to this symbol.",
        Some(doc) if doc.file().is_none_or(|file| doc::is_loose_key(&file)) => {
            "Open a file from this vault to see what links to it."
        }
        Some(Doc::Text(tab)) if !tab.flavour().is_note() => {
            "No references to this symbol or backlinks to this file."
        }
        Some(_) => "No notes link to this file yet.",
        // Nothing open at all.
        None => "Open a file from this vault to see what links to it.",
    }
}

/// A dependency outside the vault, answered by the server that named it.
fn is_dependency(doc: &Doc) -> bool {
    doc.tab().is_some_and(|tab| tab.lang.is_dependency())
}

/// A place in a PDF a link names: the page, and the selection on it if it names one.
pub type PdfAnchor = (usize, Option<[usize; 4]>);

/// Convert byte range `bytes` in `text` to a character range, or `None`.
///
/// Reject out-of-bounds and mid-character offsets because disk text may differ from the
/// index; leaving the caret is safer than guessing a stale location.
pub fn char_range(text: &str, bytes: Range<usize>) -> Option<Range<usize>> {
    let start = text.get(..bytes.start)?.chars().count();
    Some(start..start + text.get(bytes)?.chars().count())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(path: &str, line: u32) -> Location {
        let pos = accent_api::Pos { line, character: 0 };
        Location {
            path: path.to_string(),
            range: accent_api::Range {
                start: pos,
                end: pos,
            },
            ..Location::default()
        }
    }

    /// A note's pane lists the notes that link to it, once each; a code tab's lists every place
    /// the symbol turns up.
    #[test]
    fn a_notes_rows_are_one_per_file_and_a_code_tabs_are_one_per_use() {
        let found = [at("a.md", 0), at("a.md", 4), at("b.md", 2)];
        assert_eq!(reference_rows(&found, true), ["a.md:1", "b.md:3"]);
        assert_eq!(
            reference_rows(&found, false),
            ["a.md:1", "a.md:5", "b.md:3"]
        );
    }

    /// The row is the only thing the pane hands back, so it has to read as a location again.
    #[test]
    fn a_row_reads_back_as_the_place_it_names() {
        let target = reference_target("src/main.rs:12").unwrap();
        assert_eq!(target.path, "src/main.rs");
        assert_eq!(target.range.start.line, 11);
        assert!(reference_target("no-line-here").is_none());
        // The icon is the file's, not the line number's.
        assert_eq!(reference_icon("notes/a.md:3"), crate::doc::icon_for("a.md"));
        // An outgoing link's row is the file alone, a colon in its name included.
        assert_eq!(reference_path("notes/a.md:3"), "notes/a.md");
        assert_eq!(reference_path("notes/at 10:30.md"), "notes/at 10:30.md");
    }

    /// A note's way out lists each file once, in the order the note first names it, and a link
    /// nothing answers to as the file New File would write; web links and the note's own
    /// headings name no file.
    #[test]
    fn outgoing_rows_are_one_per_file_with_the_missing_ones_named() {
        let link = |target: &str, path: Option<&str>, kind| accent_api::OutLink {
            target: target.to_string(),
            path: path.map(str::to_string),
            kind,
            anchor: None,
            byte_start: 0,
        };
        let found = [
            link("Beta", Some("Beta.md"), LinkKind::Wiki),
            link("https://example.org", None, LinkKind::External),
            link("", None, LinkKind::Wiki),
            link("Missing idea", None, LinkKind::Wiki),
            link("Beta", Some("Beta.md"), LinkKind::Wiki),
            link("diagram.png", Some("diagram.png"), LinkKind::Embed),
            link("Missing idea", None, LinkKind::Wiki),
        ];
        let (rows, missing) = link_rows(&found);
        assert_eq!(rows, ["Beta.md", "Missing idea.md", "diagram.png"]);
        assert_eq!(missing, ["Missing idea.md"]);
    }

    #[test]
    fn a_search_hit_counts_across_to_the_characters_the_buffer_addresses() {
        // Two bytes a character, so the byte range and the character range differ.
        let text = "αβγ match δε";
        assert_eq!(&text[7..12], "match");
        assert_eq!(char_range(text, 7..12), Some(4..9));
        // ASCII is the identity.
        assert_eq!(char_range("hello world", 6..11), Some(6..11));
        // The file has changed since it was indexed: past the end, or mid-character.
        assert_eq!(char_range("short", 4..99), None);
        assert_eq!(char_range("αβγ", 1..3), None);
    }
}

//! A common document model for every open tab.
//!
//! [`Doc`] gives session, rename, close and theme handling one list to traverse, including
//! images and other non-text documents.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use accent_core::path::{FileType, file_type};
use gtk::gio;

use crate::difftab::DiffTab;
use crate::editor::{Finder, Tab};
use crate::fileops;
use crate::look::{Decoded, Look};
use crate::pdftab::PdfTab;
use crate::terminal::Term;

/// A tab with nothing to edit: an image, or a status page standing in for a file we decline to
/// open. It keeps only what the tab machinery needs from every document.
pub struct Viewer {
    key: RefCell<String>,
    pub page: adw::TabPage,
    /// How far the document is zoomed, `None` while it is fitted to the window. Only an image
    /// has one: a status page draws at a size nobody chose.
    pub zoom: Cell<Option<f64>>,
    /// Cached raster file and its decoding, whole, for restyling without rereading. SVGs use
    /// `look::Shown`. `None` while loading or for a status page.
    pub image: RefCell<Option<(PathBuf, Option<Decoded>)>>,
    /// The look, inversion, display scale and drawn zoom (`look::drawn_zoom`) the image was last
    /// asked to be shown under, so a restyle that changes none of them does nothing.
    pub look: Cell<Option<(Look, bool, i32, f64)>>,
    /// Counts the times the image was sent to be shown, so only the last one's answer lands.
    pub shows: Cell<u32>,
    /// Intrinsic image size in pixels, using rendered SVG size or EXIF-oriented raster dimensions.
    pub size: Cell<Option<(i32, i32)>>,
    /// The monitor on a loose image, which nothing else watches (`App::watch_loose`).
    pub monitor: RefCell<Option<gio::FileMonitor>>,
}

impl Viewer {
    pub fn new(key: &str, page: adw::TabPage) -> Rc<Viewer> {
        Rc::new(Viewer {
            key: RefCell::new(key.to_string()),
            page,
            zoom: Cell::new(None),
            image: RefCell::new(None),
            look: Cell::new(None),
            shows: Cell::new(0),
            size: Cell::new(None),
            monitor: RefCell::default(),
        })
    }

    pub fn key(&self) -> String {
        self.key.borrow().clone()
    }
}

/// One open document. Text flavour stays on the tab because notes and code share etag, autosave, find and zoom.
#[derive(Clone)]
pub enum Doc {
    Text(Rc<Tab>),
    Image(Rc<Viewer>),
    Pdf(Rc<PdfTab>),
    Status(Rc<Viewer>),
    /// A comparison of two texts that are not files: a staged change, a commit against its
    /// parent. A comparison that involves a file happens inside that file's own `Text` tab.
    Diff(Rc<DiffTab>),
    /// A shell. A document like any other, so it splits and drags with the rest.
    Terminal(Rc<Term>),
    /// A draw.io diagram.
    Diagram(Rc<crate::diagram::DiagramTab>),
    /// A Jupyter or marimo notebook.
    Notebook(Rc<crate::notebook::NotebookTab>),
    /// A note's rendered preview, which goes with the note's own tab.
    Rendered(Rc<crate::rendered::Rendered>),
    /// A file's tab whose document is still being read, or whose read failed (`loading`).
    Loading(Rc<crate::loading::Held>),
    /// The vault's files and their links, around the file in front.
    Graph(Rc<crate::graph::GraphTab>),
}

impl Doc {
    /// Vault-relative for a file inside the vault, absolute for a loose one. See [`Doc::is_loose`].
    pub fn key(&self) -> String {
        match self {
            Doc::Text(tab) => tab.rel(),
            Doc::Pdf(pdf) => pdf.key(),
            Doc::Image(v) | Doc::Status(v) => v.key(),
            Doc::Diff(d) => d.key(),
            Doc::Terminal(t) => t.key(),
            Doc::Diagram(d) => d.key(),
            Doc::Notebook(n) => n.key(),
            Doc::Rendered(r) => r.key(),
            Doc::Loading(held) => held.key(),
            Doc::Graph(_) => crate::graph::KEY.to_string(),
        }
    }

    /// Whether the document has no file: diffs, shells, previews, the graph and a text over no
    /// file (a diagram cell's style) cannot be renamed or recorded as recent notes.
    pub fn is_transient(&self) -> bool {
        match self {
            Doc::Text(tab) => tab.is_scratch(),
            doc => matches!(
                doc,
                Doc::Diff(_) | Doc::Terminal(_) | Doc::Rendered(_) | Doc::Graph(_)
            ),
        }
    }

    /// The file the tab stands for: its own, or the one a terminal editor in it edits; none for
    /// a shell, a comparison or a preview.
    pub fn file(&self) -> Option<String> {
        match self {
            Doc::Terminal(term) => term.file(),
            doc if doc.is_transient() => None,
            doc => Some(doc.key()),
        }
    }

    /// Whether the session keeps it: a debugged program's terminal and the Debug Console are a
    /// debug session's alone, and a text over no file its owner's, and none is put back.
    pub fn is_kept(&self) -> bool {
        !self
            .terminal()
            .is_some_and(|term| term.is_program() || term.is_console())
            && !self.tab().is_some_and(|tab| tab.is_scratch())
    }

    pub fn page(&self) -> &adw::TabPage {
        match self {
            Doc::Text(tab) => &tab.page,
            Doc::Pdf(pdf) => &pdf.page,
            Doc::Image(v) | Doc::Status(v) => &v.page,
            Doc::Diff(d) => &d.page,
            Doc::Terminal(t) => &t.page,
            Doc::Diagram(d) => &d.page,
            Doc::Notebook(n) => &n.page,
            Doc::Rendered(r) => &r.page,
            Doc::Loading(held) => &held.page,
            Doc::Graph(g) => &g.page,
        }
    }

    pub fn tab(&self) -> Option<&Rc<Tab>> {
        match self {
            Doc::Text(tab) => Some(tab),
            _ => None,
        }
    }

    /// What the find bar searches here: the column of a comparison `focused` is, or the
    /// document's own text. None for what answers find itself or has no text of ours.
    pub fn finder(&self, focused: Option<&sourceview5::View>) -> Option<Rc<Finder>> {
        match self {
            Doc::Text(tab) => Some(tab.finder(focused)),
            Doc::Diff(diff) => diff.finder(focused),
            _ => None,
        }
    }

    pub fn diff(&self) -> Option<&Rc<DiffTab>> {
        match self {
            Doc::Diff(d) => Some(d),
            _ => None,
        }
    }

    pub fn terminal(&self) -> Option<&Rc<Term>> {
        match self {
            Doc::Terminal(term) => Some(term),
            _ => None,
        }
    }

    pub fn image(&self) -> Option<&Rc<Viewer>> {
        match self {
            Doc::Image(image) => Some(image),
            _ => None,
        }
    }

    pub fn pdf(&self) -> Option<&Rc<PdfTab>> {
        match self {
            Doc::Pdf(pdf) => Some(pdf),
            _ => None,
        }
    }

    pub fn diagram(&self) -> Option<&Rc<crate::diagram::DiagramTab>> {
        match self {
            Doc::Diagram(d) => Some(d),
            _ => None,
        }
    }

    pub fn notebook(&self) -> Option<&Rc<crate::notebook::NotebookTab>> {
        match self {
            Doc::Notebook(n) => Some(n),
            _ => None,
        }
    }

    pub fn rendered(&self) -> Option<&Rc<crate::rendered::Rendered>> {
        match self {
            Doc::Rendered(r) => Some(r),
            _ => None,
        }
    }

    pub fn graph(&self) -> Option<&Rc<crate::graph::GraphTab>> {
        match self {
            Doc::Graph(g) => Some(g),
            _ => None,
        }
    }

    /// What the document keeps on the language layer: a text tab's file, a notebook's program.
    pub fn language_document(&self) -> Option<Rc<crate::lang::Document>> {
        match self {
            Doc::Text(tab) => Some(tab.lang.doc.clone()),
            Doc::Notebook(n) => Some(n.language_document()),
            _ => None,
        }
    }

    /// A file from outside the vault, local or on the remote host. Neither has an index entry;
    /// local files have their own file monitor, while host files read through the vault.
    pub fn is_loose(&self) -> bool {
        is_loose_key(&self.key())
    }

    /// A rename landed on this document: point it at the new path and relabel the tab.
    pub fn retarget(&self, root: &Path, key: &str) {
        match self {
            Doc::Text(tab) => tab.retarget(root, key),
            Doc::Pdf(pdf) => pdf.retarget(root, key),
            Doc::Diagram(d) => d.retarget(root, key),
            Doc::Notebook(n) => n.retarget(root, key),
            // Neither a diff, a shell nor the graph is a file, so a rename has nothing to point
            // them at; a preview follows its note's tab, whose key it takes its own from.
            Doc::Diff(_) | Doc::Terminal(_) | Doc::Rendered(_) | Doc::Graph(_) => {}
            Doc::Image(v) | Doc::Status(v) => {
                *v.key.borrow_mut() = key.to_string();
                v.page.set_title(file_name(key));
                v.page.set_tooltip(&fileops::display_path(root, key));
            }
            Doc::Loading(held) => {
                held.retarget(key);
                held.page.set_title(file_name(key));
                held.page.set_tooltip(&fileops::display_path(root, key));
            }
        }
        // The icon is the file's type, which a new extension can change; a file that would not
        // open keeps its warning.
        if matches!(
            self,
            Doc::Text(_)
                | Doc::Pdf(_)
                | Doc::Diagram(_)
                | Doc::Notebook(_)
                | Doc::Image(_)
                | Doc::Loading(_)
        ) {
            set_file_icon(self.page(), key);
        }
    }
}

pub fn is_loose_key(key: &str) -> bool {
    Path::new(key).is_absolute() || key.starts_with("host-file:")
}

/// A remote host dependency has a tab identity distinct from a local file at the same path.
pub fn host_file_key(path: &str) -> Option<String> {
    Path::new(path)
        .is_absolute()
        .then(|| format!("host-file:{path}"))
}

pub fn host_file_path(key: &str) -> Option<&str> {
    let path = key.strip_prefix("host-file:")?;
    Path::new(path).is_absolute().then_some(path)
}

/// Return the final path segment used as the tab title.
pub fn file_name(key: &str) -> &str {
    accent_core::path::basename(key)
}

/// Document kind from the path name; the opener still checks text candidates by their bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Note,
    Image,
    Pdf,
    Diagram,
    /// An `.ipynb`; a marimo notebook is a `.py`, known as one by its bytes.
    Notebook,
    Text,
}

pub fn kind_of(key: &str) -> Kind {
    match file_type(key) {
        FileType::Note => Kind::Note,
        FileType::Pdf => Kind::Pdf,
        FileType::Image => Kind::Image,
        FileType::Diagram => Kind::Diagram,
        _ if accent_core::path::is_notebook(key) => Kind::Notebook,
        // A table, a source file, LICENSE and anything unknown open as text, if the bytes agree.
        _ => Kind::Text,
    }
}

/// Whether saving `from` as `to` changes kind, flavour or language and requires a new tab.
pub fn opens_differently(from: &str, to: &str) -> bool {
    let extension = |key: &str| Path::new(key).extension().map(|e| e.to_ascii_lowercase());
    extension(from) != extension(to)
}

/// The icon every file list leads a directory's row with.
pub const FOLDER_ICON: &str = "filetype-folder-symbolic";

/// The icon every file list and a file's tab lead `key` with. The `filetype-*` set is shipped in
/// the app's GResource (`data/accent.gresource.xml`).
pub fn icon_for(key: &str) -> &'static str {
    match file_type(key) {
        FileType::Note => "filetype-markdown-symbolic",
        FileType::Pdf => "filetype-pdf-symbolic",
        FileType::Diagram => "filetype-diagram-symbolic",
        FileType::Table => "filetype-table-symbolic",
        FileType::Image => "filetype-image-symbolic",
        FileType::Code => "filetype-code-symbolic",
        FileType::Config => "filetype-config-symbolic",
        FileType::Text => "filetype-text-symbolic",
        FileType::Other if accent_core::path::is_notebook(key) => "filetype-notebook-symbolic",
        FileType::Other => "filetype-file-symbolic",
    }
}

/// Lead a file's tab with the icon its row has in the file lists, so the two look alike.
pub fn set_file_icon(page: &adw::TabPage, key: &str) {
    page.set_icon(Some(&gio::ThemedIcon::new(icon_for(key))));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_of_classifies_by_extension_and_case() {
        assert_eq!(kind_of("Notes/A.MD"), Kind::Note);
        assert_eq!(kind_of("a.markdown"), Kind::Note);
        assert_eq!(kind_of("Attachments/paper.pdf"), Kind::Pdf);
        assert_eq!(kind_of("Figures/flow.drawio"), Kind::Diagram);
        assert_eq!(kind_of("logo.svg"), Kind::Image);
        assert_eq!(kind_of("Notebooks/a.IPYNB"), Kind::Notebook);
        assert_eq!(kind_of("shot.JPG"), Kind::Image);
        assert_eq!(kind_of("src/main.rs"), Kind::Text);
        assert_eq!(kind_of("LICENSE"), Kind::Text);
        // The dot belongs to the directory, so the file has no extension.
        assert_eq!(kind_of("v1.2/README"), Kind::Text);
    }

    /// An icon name the theme cannot resolve draws nothing and says nothing, so every name a file
    /// list can ask for has to be in the GResource.
    #[test]
    fn every_file_icon_is_shipped() {
        let xml = include_str!("../data/accent.gresource.xml");
        let keys = [
            "a.md", "a.pdf", "a.drawio", "a.csv", "a.png", "a.rs", "a.toml", "a.txt", "a.zip",
            "a.ipynb",
        ];
        let mut names: Vec<&str> = keys.into_iter().map(icon_for).collect();
        names.push(FOLDER_ICON);
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), 11, "one name per file type, and the folder");
        for name in names {
            assert!(
                xml.contains(&format!("icons/scalable/actions/{name}.svg")),
                "{name} is not in the GResource"
            );
        }
    }

    #[test]
    fn a_new_extension_opens_differently() {
        assert!(!opens_differently("Inbox/note.md", "Archive/other.md"));
        assert!(
            !opens_differently("note.md", "note.MD"),
            "case is not a new kind"
        );
        assert!(opens_differently("note.md", "note.txt"));
        assert!(
            opens_differently("main.rs", "main.py"),
            "the language follows it"
        );
        assert!(opens_differently("LICENSE", "LICENSE.md"));
    }

    #[test]
    fn a_loose_key_is_an_absolute_path() {
        assert!(is_loose_key("/etc/hosts"));
        assert!(!is_loose_key("Inbox/note.md"));
        // A diff key names a comparison, not a path, so it is never loose whatever it compares.
        assert!(!is_loose_key("diff:worktree:/etc/hosts"));
    }

    #[test]
    fn a_host_file_has_a_distinct_key_from_the_same_local_path() {
        let local = "/home/user/.cargo/registry/src/lib.rs";
        let host = host_file_key(local).unwrap();
        assert_ne!(host, local);
        assert_eq!(host_file_path(&host), Some(local));
        assert!(is_loose_key(&host));
        assert!(host_file_key("src/lib.rs").is_none());
        assert!(host_file_path("host-file:src/lib.rs").is_none());
    }
}

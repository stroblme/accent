//! Folders outside the vault, listed for the window's session under a heading of their own below
//! the vault's rows: read off the disk where the files are, watched while listed and never
//! indexed. A row there carries its absolute path, the tab key of a file opened from it.

use super::listing::{Asked, encode};
use super::*;
use std::sync::Mutex;

/// The kind of the heading row over the folders outside the vault, which names no path.
pub const HEADER: char = 'h';

/// What the heading row says.
const HEADING: &str = "Outside the Vault";

/// The encoded rows of a listing outside the vault that `show_hidden` shows. A row search reaches
/// is `i`, as a vault row the index holds: the Search pane greps those folders as the vault's own
/// walk would read them.
pub(super) fn items(rows: Vec<accent_api::OutsideRow>, show_hidden: bool) -> Vec<String> {
    rows.into_iter()
        .filter(|r| {
            let plain = !(r.ignored || r.dependency || r.dangling);
            !(plain && !show_hidden && basename(&r.path).starts_with('.'))
        })
        .map(|r| {
            let searched = !(r.ignored || r.dependency || r.dangling);
            encode(r.kind, &r.path, searched, r.dependency, r.dangling, false)
        })
        .collect()
}

/// The folders outside the vault the tree lists, and what keeps their listings.
#[derive(Clone)]
pub(super) struct Outside {
    /// The heading, then each folder's row, in the order they were added.
    pub(super) store: gio::ListStore,
    /// The folders listed, which the Search pane greps from its worker thread.
    pub(super) roots: Arc<Mutex<Vec<String>>>,
    /// The folders asked to be watched, so each is asked once.
    watched: Rc<RefCell<HashSet<String>>>,
    vault: Arc<Vault>,
}

/// Whether `path` is `root` or inside it.
fn within(path: &str, root: &str) -> bool {
    Path::new(path).starts_with(root)
}

impl Outside {
    pub(super) fn new(vault: &Arc<Vault>) -> Outside {
        Outside {
            store: gio::ListStore::new::<gtk::StringObject>(),
            roots: Arc::default(),
            watched: Rc::default(),
            vault: vault.clone(),
        }
    }

    /// The listed folder `path` is in, if it is in one.
    pub(super) fn root_of(&self, path: &str) -> Option<String> {
        let roots = self.roots.lock().unwrap_or_else(|e| e.into_inner());
        roots.iter().find(|root| within(path, root)).cloned()
    }

    /// Watch `dir`, a folder listed outside the vault, once.
    pub(super) fn watch(&self, dir: &str) {
        if !self.watched.borrow_mut().insert(dir.to_string()) {
            return;
        }
        let (vault, dirs) = (self.vault.clone(), vec![dir.to_string()]);
        gio::spawn_blocking(move || {
            if let Err(e) = vault.watch_outside(&dirs, true) {
                tracing::debug!("watching a folder outside the vault: {e:#}");
            }
        });
    }

    /// Take the folder `root` out of the tree, with every listing and watch under it.
    pub(super) fn remove(&self, root: &str, cache: &Cache, asked: &Asked) {
        let mut roots = self.roots.lock().unwrap_or_else(|e| e.into_inner());
        let Some(at) = roots.iter().position(|r| r == root) else {
            return;
        };
        roots.remove(at);
        // Below the heading, at store position 0.
        self.store.remove(at as u32 + 1);
        if roots.is_empty() {
            self.store.remove_all();
        }
        cache.borrow_mut().retain(|dir, _| !within(dir, root));
        asked.borrow_mut().retain(|dir, _| !within(dir, root));
        self.watched.borrow_mut().retain(|dir| !within(dir, root));
        let (vault, dirs) = (self.vault.clone(), vec![root.to_string()]);
        gio::spawn_blocking(move || {
            if let Err(e) = vault.watch_outside(&dirs, false) {
                tracing::debug!("unwatching a folder outside the vault: {e:#}");
            }
        });
    }
}

/// The listings the tree keeps, by folder.
pub(super) type Cache = Rc<RefCell<HashMap<String, gio::ListStore>>>;

impl Tree {
    /// List the folder `dir`, outside the vault and canonical, under the heading, unless a folder
    /// listed already holds it. A listed folder `dir` holds gives way to it.
    pub fn add_outside(&self, dir: &str) {
        if self.outside.root_of(dir).is_some() {
            return;
        }
        let held: Vec<String> = {
            let roots = self.outside.roots.lock().unwrap_or_else(|e| e.into_inner());
            roots.iter().filter(|r| within(r, dir)).cloned().collect()
        };
        for root in held {
            self.outside.remove(&root, &self.cache, &self.asked);
        }
        if self.outside.store.n_items() == 0 {
            let heading = format!("{HEADER}g");
            self.outside.store.append(&gtk::StringObject::new(&heading));
        }
        let row = encode(FileKind::Dir, dir, true, false, false, false);
        self.outside.store.append(&gtk::StringObject::new(&row));
        let mut roots = self.outside.roots.lock().unwrap_or_else(|e| e.into_inner());
        roots.push(dir.to_string());
    }

    /// Take the folder `root` out of the tree.
    pub fn remove_outside(&self, root: &str) {
        self.outside.remove(root, &self.cache, &self.asked);
    }

    /// The folders outside the vault the tree lists, shared with the Search pane's worker thread.
    pub fn outside_roots(&self) -> Arc<Mutex<Vec<String>>> {
        self.outside.roots.clone()
    }

    /// The folders listed outside the vault, and those under them asked to be watched: what a
    /// host's new `serve` is told again after a reconnect.
    pub fn outside_listed(&self) -> (Vec<String>, Vec<String>) {
        let roots = self.outside.roots.lock().unwrap_or_else(|e| e.into_inner());
        let watched = self.outside.watched.borrow().iter().cloned().collect();
        (roots.clone(), watched)
    }

    /// The listed folder outside the vault `path` is in, if it is in one.
    pub fn outside_root_of(&self, path: &str) -> Option<String> {
        self.outside.root_of(path)
    }

    /// Open the folder row `rel`, where it is listed.
    pub fn expand(&self, rel: &str) {
        if let Some(row) = find_row(&self.model, rel) {
            row.set_expanded(true);
        }
    }
}

/// The heading's look, which [`bind_row`](super::bind_row) sets on its row and takes off any other,
/// rows being recycled: a dimmed title among the rows that the keyboard and a click pass over.
pub(super) fn bind(item: &gtk::ListItem, found: &Row, label: &gtk::Label) {
    let header = found.kind == HEADER;
    item.set_selectable(!header);
    item.set_activatable(!header);
    item.set_focusable(!header);
    // Dimmed as a row search does not reach is: it is no file.
    set_class(label, "heading", header);
    if header {
        label.set_text(HEADING);
    }
}

/// Walk the arrow keys over the heading, which takes no keyboard: from the row before it to the
/// row after it, and back, as the list itself would step from row to row.
pub(super) fn step_over_heading(view: &gtk::ListView, model: &gtk::TreeListModel) {
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let model = model.clone();
    keys.connect_key_pressed(move |keys, key, _, state| {
        let step: i64 = match key {
            gdk::Key::Down if state.is_empty() => 1,
            gdk::Key::Up if state.is_empty() => -1,
            _ => return glib::Propagation::Proceed,
        };
        let Some(view) = keys.widget().and_downcast::<gtk::ListView>() else {
            return glib::Propagation::Proceed;
        };
        let at = view
            .model()
            .and_downcast::<gtk::SingleSelection>()
            .map(|s| s.selected())
            .filter(|&at| at != gtk::INVALID_LIST_POSITION);
        let heading = |at: i64| {
            u32::try_from(at)
                .ok()
                .and_then(|at| model.item(at).and_downcast::<gtk::TreeListRow>())
                .and_then(|row| row.item())
                .as_ref()
                .and_then(decode)
                .is_some_and(|row| row.kind == HEADER)
        };
        let Some(at) = at.map(i64::from) else {
            return glib::Propagation::Proceed;
        };
        let to = at + 2 * step;
        if !heading(at + step) || to < 0 || to >= i64::from(model.n_items()) {
            return glib::Propagation::Proceed;
        }
        let flags = gtk::ListScrollFlags::SELECT | gtk::ListScrollFlags::FOCUS;
        view.scroll_to(to as u32, flags, None);
        glib::Propagation::Stop
    });
    view.add_controller(keys);
}

/// Whether the folder row `found`, bound to `row`, is a folder listed outside the vault itself,
/// which has a link after its name and a ×.
pub(super) fn is_root(row: &gtk::TreeListRow, found: &Row) -> bool {
    found.outside && found.is_dir() && row.depth() == 0
}

/// Whether `found`, a row outside the vault bound to `row`, is dot-named below its folder.
pub(super) fn dot_named_within(row: &gtk::TreeListRow, found: &Row) -> bool {
    let mut top = row.clone();
    while let Some(parent) = top.parent() {
        top = parent;
    }
    let root = top.item().as_ref().and_then(decode).map(|r| r.rel);
    let below = root
        .as_deref()
        .and_then(|root| found.rel.strip_prefix(root))
        .unwrap_or_default();
    dot_named(below.trim_start_matches('/'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use accent_api::OutsideRow;

    #[test]
    fn a_row_outside_the_vault_says_whether_search_reaches_it() {
        let row = |path: &str, ignored, dependency| OutsideRow {
            path: path.to_string(),
            kind: FileKind::Markdown,
            dependency,
            ignored,
            dangling: false,
        };
        let rows = vec![
            row("/x/a.md", false, false),
            row("/x/.hidden.md", false, false),
            row("/x/build", true, false),
            row("/x/.venv", false, true),
        ];
        let decoded = |show_hidden| {
            items(rows.clone(), show_hidden)
                .iter()
                .map(|s| listing::decode_str(s).unwrap())
                .map(|r| (r.rel, r.indexed, r.outside))
                .collect::<Vec<_>>()
        };
        // A dot-named row search reaches hides with Show Hidden Files off, as a vault's does.
        assert_eq!(
            decoded(false),
            [
                ("/x/a.md".into(), true, true),
                ("/x/build".into(), false, true),
                ("/x/.venv".into(), false, true),
            ]
        );
        assert_eq!(decoded(true).len(), 4);
    }
}

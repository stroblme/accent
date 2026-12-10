//! Folders outside the vault in the Files pane, for this session only: shown when a shell's
//! output, a note's link or the palette names one, and listed under a heading of their own below
//! the vault's rows (`tree::outside`), never indexed.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gio, glib};

use crate::App;
use crate::doc::{self, Kind};

/// The tab a row outside the vault opens as: the file itself here, and on a remote vault the
/// host's file read from the host, which only text is; `None` for any other file there.
pub fn tab_key(rel: &str, remote: bool) -> Option<String> {
    match remote {
        false => Some(rel.to_string()),
        true => matches!(doc::kind_of(rel), Kind::Note | Kind::Text)
            .then(|| doc::host_file_key(rel))
            .flatten(),
    }
}

/// The folder a place names, where it is one outside the vault: a path ending in `/`, as Go to
/// Definition answers a note's link to a folder, or a `file:` URL of a folder on this machine,
/// which on a remote vault names nothing of the host's.
pub fn linked_folder(place: &str, remote: bool) -> Option<String> {
    if let Some(dir) = place.strip_suffix('/').filter(|dir| dir.starts_with('/')) {
        return Some(dir.to_string());
    }
    if remote || !place.starts_with("file:") {
        return None;
    }
    let (path, _) = glib::filename_from_uri(place).ok()?;
    path.is_dir().then(|| path.to_str().map(str::to_string))?
}

/// `path` with its `.` and `..` read as written, as a link spells them.
fn normal(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            part => out.push(part),
        }
    }
    out
}

impl App {
    /// Show the folder `path`, absolute or from home (`~/`), where the files are, in the Files
    /// pane: a folder of this vault revealed and opened, one another window's vault holds shown
    /// there, one holding this vault refused, and any other listed below the vault's rows. A
    /// window with no vault has no Files pane, and opens the folder as a vault of its own.
    pub(crate) fn open_outside_folder(self: &Rc<Self>, path: &str) {
        let Some(vault) = self.vault().cloned() else {
            return self.open_folder_as_vault(path);
        };
        let (asked, weak) = (path.to_string(), Rc::downgrade(self));
        glib::spawn_future_local(async move {
            let what = format!("show {asked}");
            let found = crate::work::attempt(&what, {
                let (vault, asked) = (vault.clone(), asked.clone());
                move || vault.outside_folder(&asked)
            })
            .await;
            let Some(app) = weak.upgrade() else { return };
            match found {
                Ok(Some(dir)) => app.show_folder(&vault.root(), vault.is_remote(), &dir),
                Ok(None) => app.cannot(&what, "it is not a folder"),
                Err(why) => app.toast(&why),
            }
        });
    }

    /// [`open_outside_folder`](Self::open_outside_folder) once the folder `dir` is found where the
    /// vault at `root` is.
    fn show_folder(self: &Rc<Self>, root: &Path, remote: bool, dir: &str) {
        let path = Path::new(dir);
        if let Some(rel) = path.strip_prefix(root).ok().and_then(Path::to_str) {
            return self.reveal_folder(rel);
        }
        if root.starts_with(path) {
            return self.cannot(&format!("show {dir}"), "it holds this vault");
        }
        let elsewhere = (!remote)
            .then(|| self.shell.upgrade()?.holding(self, path))
            .flatten();
        if let Some((app, rel)) = elsewhere {
            app.window.present();
            return app.reveal_folder(&rel);
        }
        let Some(tree) = self.tree.get() else { return };
        tree.add_outside(dir);
        self.reveal_folder(dir);
    }

    /// The Files pane, scrolled to the folder row `rel` once it is listed, which is outlined for a
    /// moment and opened; the vault's root is the pane itself.
    fn reveal_folder(self: &Rc<Self>, rel: &str) {
        self.show_pane("files");
        let Some(tree) = self.tree.get() else { return };
        if rel.is_empty() {
            return;
        }
        let (app, shown) = (Rc::downgrade(self), rel.to_string());
        tree.reveal_when_listed(rel, true, move |found| {
            let Some(app) = app.upgrade() else { return };
            match (found, app.tree.get()) {
                (true, Some(tree)) => {
                    tree.expand(&shown);
                    tree.flash(&shown);
                }
                _ => app.toast(&format!("{shown} is not in the sidebar")),
            }
        });
    }

    /// The row of the tab `key` in a folder the Files pane lists outside the vault: a file of this
    /// machine's, or on a remote vault the host's file a `host-file:` tab reads. `None` for a file
    /// of the vault and one no listed folder holds.
    pub(crate) fn listed_row(&self, key: &str) -> Option<String> {
        let path = match doc::host_file_path(key) {
            Some(path) => path,
            None if self.vault().is_some_and(|v| v.is_remote()) => return None,
            None => key,
        };
        let tree = self.tree.get()?;
        (doc::is_loose_key(key) && tree.outside_root_of(path).is_some()).then(|| path.to_string())
    }

    /// Remove from Sidebar on the folder `root` listed outside the vault.
    pub(crate) fn remove_outside_folder(&self, root: &str) {
        if let Some(tree) = self.tree.get() {
            tree.remove_outside(root);
        }
    }

    /// Open as Vault: a window of its own on the folder `path`, on this machine or, from a remote
    /// vault's window, on its host.
    pub(crate) fn open_folder_as_vault(self: &Rc<Self>, path: &str) {
        let key = match self.vault().and_then(|v| v.remote()) {
            Some(remote) => {
                let mut at = remote.url().clone();
                at.path = PathBuf::from(path);
                PathBuf::from(at.to_string())
            }
            None => PathBuf::from(path),
        };
        let gtk_app = self.window.application().and_downcast::<adw::Application>();
        if let (Some(shell), Some(gtk_app)) = (self.shell.upgrade(), gtk_app) {
            shell.open_vault(&gtk_app, key, None);
        }
    }

    /// Name the folders listed outside the vault to a host's new `serve` and watch them again, as
    /// a reconnect has left it knowing none of them, then list them afresh.
    pub(crate) fn rearm_outside(self: &Rc<Self>) {
        let (Some(tree), Some(vault)) = (self.tree.get(), self.vault().cloned()) else {
            return;
        };
        let (roots, watched) = tree.outside_listed();
        if roots.is_empty() {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let what = "show the folders outside the vault again";
            let named = crate::work::attempt(what, move || {
                for root in &roots {
                    vault.outside_folder(root)?;
                }
                vault.watch_outside(&watched, true)
            });
            let named = named.await;
            let Some(app) = weak.upgrade() else { return };
            match (named, app.tree.get()) {
                (Ok(()), Some(tree)) => tree.refresh(),
                (Err(why), _) => app.toast(&why),
                _ => {}
            }
        });
    }

    /// Follow a link's `target` that names a place outside the vault, as Go to Definition does
    /// (`Notes::elsewhere`): a `file:` URL, a folder shown and anything else handed to the system,
    /// a path from home (`~/`), one climbing out of the vault as the preview hands it on
    /// (`markdown::outside_href`), and with `absolute`, once nothing in the vault answered, an
    /// absolute path. A folder is shown in the Files pane and a file opened from outside the
    /// vault. Whether `target` was one.
    pub(crate) fn open_elsewhere(self: &Rc<Self>, target: &str, absolute: bool) -> bool {
        let remote = self.vault().is_some_and(|v| v.is_remote());
        if target.starts_with("file:") {
            match linked_folder(target, remote) {
                Some(dir) => self.open_outside_folder(&dir),
                None => self.launch(target),
            }
            return true;
        }
        let path = target.split_once('#').map_or(target, |(path, _)| path);
        let named = match path {
            _ if path.starts_with("~/") => path.to_string(),
            _ if path.starts_with('/') && absolute => path.to_string(),
            _ if !path.starts_with('/') && !accent_core::path::stays_inside("", path) => {
                let joined = self.root().join(path);
                normal(&joined).to_string_lossy().into_owned()
            }
            _ => return false,
        };
        let Some(vault) = self.vault().cloned() else {
            return false;
        };
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let what = format!("open {named}");
            let found = crate::work::attempt(&what, {
                let named = named.clone();
                move || -> accent_api::Result<_> {
                    Ok(match vault.outside_folder(&named)? {
                        Some(dir) => Some((dir, true)),
                        None => vault.shell_file(&named)?.map(|file| (file, false)),
                    })
                }
            });
            let found = found.await;
            let Some(app) = weak.upgrade() else { return };
            match found {
                Ok(Some((dir, true))) => app.open_outside_folder(&dir),
                Ok(Some((file, false))) => match tab_key(&file, remote) {
                    Some(key) => app.open_preview(&key),
                    None => app.cannot(&what, "only text opens from the host"),
                },
                Ok(None) => app.cannot(&what, "nothing is there"),
                Err(why) => app.toast(&why),
            }
        });
        true
    }

    /// Add Folder to Sidebar…: this machine's folder chooser, its pick listed outside the vault.
    pub(crate) fn choose_outside_folder(self: &Rc<Self>) {
        let dialog = gtk::FileDialog::builder()
            .title("Add Folder to Sidebar")
            .build();
        let weak = Rc::downgrade(self);
        dialog.select_folder(Some(&self.window), gio::Cancellable::NONE, move |picked| {
            let (Some(app), Ok(folder)) = (weak.upgrade(), picked) else {
                return;
            };
            if let Some(path) = folder.path().as_deref().and_then(Path::to_str) {
                app.open_outside_folder(path);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hosts_file_outside_the_vault_opens_as_its_tab_when_it_is_text() {
        assert_eq!(tab_key("/x/a.md", false).as_deref(), Some("/x/a.md"));
        assert_eq!(tab_key("/x/a.pdf", false).as_deref(), Some("/x/a.pdf"));
        assert_eq!(
            tab_key("/x/a.md", true).as_deref(),
            Some("host-file:/x/a.md")
        );
        assert_eq!(tab_key("/x/a.pdf", true), None);
    }

    #[test]
    fn a_file_url_to_a_folder_is_followed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_str().unwrap();
        let url = glib::filename_to_uri(dir.path(), None).unwrap();
        assert_eq!(linked_folder(&url, false).as_deref(), Some(path));
        // A host's vault: the URL names nothing there.
        assert_eq!(linked_folder(&url, true), None);
        let file = dir.path().join("a.md");
        std::fs::write(&file, "a").unwrap();
        let url = glib::filename_to_uri(&file, None).unwrap();
        assert_eq!(linked_folder(&url, false), None);
        assert_eq!(
            linked_folder("/srv/data/", true).as_deref(),
            Some("/srv/data")
        );
        assert_eq!(linked_folder("notes/a.md", false), None);
        assert_eq!(linked_folder("https://example.org/", false), None);
    }
}

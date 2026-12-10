//! Folders outside the vault in the Files pane, for this session only: shown when a shell's
//! output, a note's link or the palette names one, and listed under a heading of their own below
//! the vault's rows (`tree::outside`), never indexed.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk::prelude::*;
use gtk::glib;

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

    /// Remove from Sidebar on the folder `root` listed outside the vault.
    pub(crate) fn remove_outside_folder(&self, root: &str) {
        if let Some(tree) = self.tree.get() {
            tree.remove_outside(root);
        }
    }

    /// Open as Vault: a window of its own on the folder `path` on this machine.
    pub(crate) fn open_folder_as_vault(self: &Rc<Self>, path: &str) {
        let gtk_app = self.window.application().and_downcast::<adw::Application>();
        if let (Some(shell), Some(gtk_app)) = (self.shell.upgrade(), gtk_app) {
            shell.open_vault(&gtk_app, PathBuf::from(path), None);
        }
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
}

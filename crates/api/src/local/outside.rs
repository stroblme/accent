//! Folders outside the vault that the file tree lists for a while, never indexed: what a caller
//! named is all that may be listed, watched, read or searched here, so a host's `serve` reads no
//! path a window merely typed.

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::sync::mpsc::Sender;

use accent_core::order::Order;
use accent_core::search;
use accent_core::walk::{self, FileKind, Unindexed};
use accent_core::watch::{VaultEvent, Watcher};
use serde::{Deserialize, Serialize};

use super::Local;
use super::index::grep_walk;
use crate::{Etag, Event, FileRow, Match, Options, Result, locked};

/// One child of a folder outside the vault ([`Local::list_outside`]), by its absolute path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutsideRow {
    pub path: String,
    pub kind: FileKind,
    /// In one of the dependency trees the walk refuses: listed, never changed.
    pub dependency: bool,
    /// In a folder the outside folder's own `.gitignore` names, which search leaves out.
    pub ignored: bool,
    /// A link to nothing.
    pub dangling: bool,
}

/// The folders outside the vault a caller named, and what watches them.
pub(crate) struct Outside {
    /// Each folder [`Local::outside_folder`] answered, canonical.
    named: Mutex<HashSet<PathBuf>>,
    /// One watcher per named folder the tree lists, over it and the folders under it it lists.
    watchers: Mutex<HashMap<PathBuf, (Watcher, HashSet<PathBuf>)>>,
    /// Where a watcher's news goes: the vault's own events.
    events: Sender<Event>,
}

impl Outside {
    pub(crate) fn new(events: Sender<Event>) -> Outside {
        Outside {
            named: Mutex::default(),
            watchers: Mutex::default(),
            events,
        }
    }

    /// The outermost named folder holding the absolute `path`, or a refusal: a relative path, a
    /// `..` in it, or one under no folder a caller named. Outermost, so a folder inside one named
    /// first, a shell's link into it say, lists under the first's `.gitignore` and watch.
    fn root_of(&self, path: &str) -> Result<PathBuf> {
        let p = Path::new(path);
        let plain = p.is_absolute()
            && p.components()
                .all(|c| matches!(c, Component::RootDir | Component::Normal(_)));
        let root = (locked(&self.named).iter())
            .filter(|root| plain && p.starts_with(root))
            .min_by_key(|root| root.as_os_str().len())
            .cloned();
        root.ok_or_else(|| {
            accent_core::Error::Invalid(format!("{path} is in no folder opened outside the vault"))
                .into()
        })
    }

    /// Whether `path` is a file under a named folder, which [`Local::read_named`] may read.
    pub(crate) fn holds(&self, path: &str) -> bool {
        self.root_of(path).is_ok()
    }
}

impl Local {
    /// See [`Vault::outside_folder`](crate::Vault::outside_folder).
    pub fn outside_folder(&self, path: &str) -> Result<Option<String>> {
        let path = match path.strip_prefix("~/") {
            Some(rest) => match std::env::var_os("HOME") {
                Some(home) => Path::new(&home).join(rest),
                None => return Ok(None),
            },
            None => PathBuf::from(path),
        };
        if !path.is_absolute() {
            return Err(
                accent_core::Error::Invalid(format!("{} is relative", path.display())).into(),
            );
        }
        let Some(dir) = path.canonicalize().ok().filter(|dir| dir.is_dir()) else {
            return Ok(None);
        };
        let answer = dir.to_str().map(str::to_string);
        if answer.is_some() {
            locked(&self.outside.named).insert(dir);
        }
        Ok(answer)
    }

    /// See [`Vault::save_named`](crate::Vault::save_named).
    pub fn save_named(&self, path: &str, text: &str, expected: Option<Etag>) -> Result<Etag> {
        self.outside.root_of(path)?;
        Ok(accent_core::fs::write_note(
            Path::new(path),
            text,
            expected,
        )?)
    }

    /// See [`Vault::list_outside`](crate::Vault::list_outside).
    pub fn list_outside(&self, dir: &str, order: Order) -> Result<Vec<OutsideRow>> {
        let root = self.outside.root_of(dir)?;
        let rel = Path::new(dir).strip_prefix(&root).unwrap_or(Path::new(""));
        let rel = rel.to_str().unwrap_or_default();
        let children = walk::outside_children(&root, rel).map_err(|e| match e {
            accent_core::Error::NotFound(_) => accent_core::Error::NotFound(dir.to_string()),
            e => e,
        })?;
        let mut why = HashMap::new();
        let mut rows: Vec<FileRow> = Vec::new();
        for (rel, kind, left_out) in children {
            let path = root.join(&rel).to_string_lossy().into_owned();
            rows.push(FileRow {
                id: 0,
                rel_path: path.clone(),
                kind,
                title: None,
                size: 0,
                mtime_ns: 0,
                dependency: false,
                dangling: false,
                alias: false,
            });
            why.insert(path, left_out);
        }
        // Absolute paths, which the root they are joined to leaves as they are.
        order.sort(&root, &mut rows);
        Ok(rows
            .into_iter()
            .map(|row| {
                let left_out = why.remove(&row.rel_path).flatten();
                OutsideRow {
                    path: row.rel_path,
                    kind: row.kind,
                    dependency: left_out == Some(Unindexed::Dependency),
                    ignored: left_out == Some(Unindexed::Ignored),
                    dangling: left_out == Some(Unindexed::Dangling),
                }
            })
            .collect())
    }

    /// See [`Vault::watch_outside`](crate::Vault::watch_outside).
    pub fn watch_outside(&self, dirs: &[String], on: bool) -> Result<()> {
        let mut watchers = locked(&self.outside.watchers);
        for dir in dirs {
            let root = self.outside.root_of(dir)?;
            let dir = PathBuf::from(dir);
            match (on, watchers.get_mut(&root)) {
                (false, _) if dir == root => {
                    watchers.remove(&root);
                }
                (false, Some((watcher, under))) => {
                    under.remove(&dir);
                    watcher.set_dirs(&under.iter().cloned().collect::<Vec<_>>());
                }
                (false, None) => {}
                (true, Some(_)) if dir == root => {}
                (true, Some((watcher, under))) => {
                    if under.insert(dir) {
                        watcher.set_dirs(&under.iter().cloned().collect::<Vec<_>>());
                    }
                }
                (true, None) => {
                    let under: HashSet<PathBuf> =
                        (dir != root).then_some(dir).into_iter().collect();
                    let dirs: Vec<PathBuf> = under.iter().cloned().collect();
                    let events = self.outside.events.clone();
                    let watcher = Watcher::new(&root, &dirs, {
                        let root = root.clone();
                        move |news| {
                            let dirs = changed_dirs(&root, &news);
                            if !dirs.is_empty() {
                                let _ = events.send(Event::UnindexedChanged(dirs));
                            }
                        }
                    })?;
                    watchers.insert(root, (watcher, under));
                }
            }
        }
        Ok(())
    }

    /// See [`Vault::grep_outside`](crate::Vault::grep_outside).
    pub fn grep_outside(
        &self,
        roots: &[String],
        query: &str,
        options: Options,
        limit: usize,
        stop: &(dyn Fn() -> bool + Sync),
    ) -> Result<Vec<Match>> {
        let re = &search::pattern(query, options)?;
        let mut out = Vec::new();
        for root in roots {
            if out.len() >= limit || stop() {
                break;
            }
            self.outside.root_of(root)?;
            let base = PathBuf::from(root);
            // What the vault's own walk reads: its `.gitignore`d folders and dependency trees
            // left out, as the tree dims them.
            let opts = walk::ScanOptions {
                follow_links: false,
                ..walk::ScanOptions::default()
            };
            let name = |f: &walk::FileMeta| Some(base.join(&f.rel_path).to_string_lossy().into());
            out.extend(grep_walk(&base, &opts, re, limit - out.len(), stop, &name)?);
        }
        Ok(out)
    }
}

/// The folders whose listings `news` from the watch on `root` changed: each path's folder, and
/// the path itself, which is a listed folder's own going.
fn changed_dirs(root: &Path, news: &[VaultEvent]) -> Vec<String> {
    let mut dirs: Vec<String> = Vec::new();
    let mut add = |path: &Path| {
        for dir in [path.parent(), Some(path)].into_iter().flatten() {
            let dir = dir.to_string_lossy().into_owned();
            if dir.starts_with(&*root.to_string_lossy()) && !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
    };
    for event in news {
        match event {
            VaultEvent::Changed(p) | VaultEvent::Removed(p) | VaultEvent::ConflictAppeared(p) => {
                add(p)
            }
            VaultEvent::Renamed { from, to } => {
                add(from);
                add(to);
            }
            VaultEvent::Rescan => add(root),
            VaultEvent::Git(_) => {}
        }
    }
    dirs
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::VaultConfig;

    /// Nothing is listed, watched or searched outside the vault but under a folder named first,
    /// and a `..` cannot climb out of one.
    #[test]
    fn only_a_named_folder_is_listed() {
        let vault = tempfile::tempdir().unwrap();
        let db = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir(outside.path().join("sub")).unwrap();
        std::fs::write(outside.path().join("sub/a.md"), "zorblat\n").unwrap();
        std::fs::write(outside.path().join("b.md"), "b\n").unwrap();
        let (local, _events) = Local::open_with(
            vault.path(),
            &db.path().join("i.db"),
            VaultConfig::default(),
            false,
        )
        .unwrap();
        let dir = outside.path().canonicalize().unwrap();
        let dir = dir.to_str().unwrap();
        let order = Order::default();
        assert!(local.list_outside(dir, order).is_err());
        assert_eq!(local.outside_folder(dir).unwrap().as_deref(), Some(dir));
        assert_eq!(local.outside_folder(&format!("{dir}/b.md")).unwrap(), None);
        assert!(local.outside_folder("relative").is_err());
        let rows = local.list_outside(dir, order).unwrap();
        let paths: Vec<&str> = rows.iter().map(|r| r.path.as_str()).collect();
        assert_eq!(paths, [format!("{dir}/sub"), format!("{dir}/b.md")]);
        assert!(local.list_outside(&format!("{dir}/sub/.."), order).is_err());
        assert!(local.list_outside("/", order).is_err());
        let found = local
            .grep_outside(
                &[dir.to_string()],
                "zorblat",
                Options::default(),
                10,
                &|| false,
            )
            .unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].rel_path, format!("{dir}/sub/a.md"));
        assert!(local.read_named(&format!("{dir}/sub/a.md")).is_ok());
        // Written only there, and only over what was read.
        let a = format!("{dir}/sub/a.md");
        let etag = accent_core::fs::Etag::of(Path::new(&a)).unwrap();
        assert!(local.save_named(&a, "new\n", Some(etag)).is_ok());
        assert!(matches!(
            local.save_named(&a, "newer\n", Some(etag)),
            Err(crate::Error::Core(accent_core::Error::ChangedOnDisk { .. }))
        ));
        let other = tempfile::tempdir().unwrap();
        let stray = other.path().join("x.md").display().to_string();
        assert!(local.save_named(&stray, "x", None).is_err());
        assert!(!Path::new(&stray).exists());
    }

    /// A folder named inside one named first, a shell's link into it say, lists under the first's
    /// `.gitignore`.
    #[test]
    fn a_folder_named_inside_another_keeps_its_ignore_rules() {
        let vault = tempfile::tempdir().unwrap();
        let db = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join(".gitignore"), "build/\n").unwrap();
        std::fs::create_dir(outside.path().join("build")).unwrap();
        std::fs::write(outside.path().join("build/b.md"), "b\n").unwrap();
        let (local, _events) = Local::open_with(
            vault.path(),
            &db.path().join("i.db"),
            VaultConfig::default(),
            false,
        )
        .unwrap();
        let dir = outside.path().canonicalize().unwrap();
        let dir = dir.to_str().unwrap();
        let build = format!("{dir}/build");
        local.outside_folder(dir).unwrap();
        local.outside_folder(&build).unwrap();
        let rows = local.list_outside(&build, Order::default()).unwrap();
        assert!(rows.len() == 1 && rows[0].ignored, "{rows:?}");
    }

    /// A host answers the same over the wire, and refuses the same.
    #[test]
    fn a_host_lists_only_a_named_folder() {
        use serde_json::json;
        let vault = tempfile::tempdir().unwrap();
        let db = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("a.md"), "zorblat\n").unwrap();
        let (local, _events) = Local::open_with(
            vault.path(),
            &db.path().join("i.db"),
            VaultConfig::default(),
            false,
        )
        .unwrap();
        let dir = outside.path().canonicalize().unwrap();
        let dir = dir.to_str().unwrap();
        let ask = |method, args| crate::rpc::dispatch(&local, method, &args);
        let order = Order::default();
        assert!(ask("list_outside", json!([dir, order])).is_err());
        assert_eq!(ask("outside_folder", json!([dir])).unwrap(), json!(dir));
        let rows: Vec<OutsideRow> =
            serde_json::from_value(ask("list_outside", json!([dir, order])).unwrap()).unwrap();
        assert_eq!(rows.len(), 1);
        let found: Vec<Match> = serde_json::from_value(
            ask(
                "grep_outside",
                json!([[dir], "zorblat", Options::default(), 10]),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(found.len(), 1);
        assert!(
            ask(
                "grep_outside",
                json!([["/"], "zorblat", Options::default(), 10])
            )
            .is_err()
        );
    }
}

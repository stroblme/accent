//! Android vault handle retained for the vault lifetime. Wrap the façade
//! without git, language servers or remote access; add a blocking event drain.

use std::path::Path;
use std::sync::Mutex;
use std::sync::mpsc::Receiver;
use std::time::Duration;

use accent_core::config::VaultConfig;
use accent_core::fs::Etag;
use accent_core::index::{Backlink, FileRow, OutLink};
use accent_core::markdown::LinkKind;
use accent_core::order::Order;

use crate::ffi::convert::{self, LinkedFile, Note, NoteAlias, PdfLink, SearchHit, TagCount};
use crate::ffi::error::Answer;
use crate::ffi::event::{self, Event};

#[derive(uniffi::Object)]
pub struct Vault {
    inner: crate::Vault,
    /// The receiver is `Send` but not `Sync`, and one caller drains it. See [`Vault::next_events`].
    events: Mutex<Receiver<crate::Event>>,
}

#[uniffi::export]
impl Vault {
    /// Open `root` without a filesystem watcher, returning once the index opens.
    /// The worker scans asynchronously and emits [`Event::Progress`] and
    /// [`Event::Reconciled`]. Call [`Vault::rescan`] on foregrounding because
    /// inotify on emulated Android storage drops events.
    #[uniffi::constructor]
    pub fn open(root: String) -> Answer<Self> {
        let (inner, events) =
            crate::Vault::open_unwatched(Path::new(&root), VaultConfig::default())?;
        Ok(Vault {
            inner,
            events: Mutex::new(events),
        })
    }

    /// The vault root, as the walk canonicalised it.
    pub fn root(&self) -> String {
        self.inner.root().to_string_lossy().into_owned()
    }

    /// Walk the files again and bring the index level with them.
    pub fn rescan(&self) -> Answer<()> {
        Ok(self.inner.rescan()?)
    }

    /// Stop the walk that is running, keeping every file it has already indexed.
    ///
    /// The [`Event::Reconciled`] that ends it says `stopped`, and the vault then ignores
    /// [`Vault::rescan`] until [`Vault::resume_indexing`]. Opening it again resumes too.
    pub fn stop_indexing(&self) -> Answer<()> {
        Ok(self.inner.stop_indexing()?)
    }

    /// Walk again after [`Vault::stop_indexing`], indexing what the stopped walk had not reached.
    pub fn resume_indexing(&self) -> Answer<()> {
        Ok(self.inner.resume_indexing()?)
    }

    /// Drain events, waiting up to `timeout_ms` for the first. Blocks: call
    /// off the main thread. An empty result means the timeout expired.
    pub fn next_events(&self, timeout_ms: u64) -> Vec<Event> {
        let events = self.events.lock().unwrap_or_else(|e| e.into_inner());
        let first = match events.recv_timeout(Duration::from_millis(timeout_ms)) {
            Ok(e) => e,
            Err(_) => return Vec::new(),
        };
        std::iter::once(first)
            .chain(events.try_iter())
            .filter_map(event::narrow)
            .collect()
    }

    // ------------------------------------------------------------------------------- one file

    /// A note's text and the stamp a save has to be made against.
    pub fn read(&self, rel: String) -> Answer<Note> {
        let (text, etag) = self.inner.read(&rel)?;
        Ok(Note { text, etag })
    }

    /// Save `text` at `rel`, requiring the `expected` etag. Use `None` only
    /// when creating a file. [`crate::ffi::AccentError::ChangedOnDisk`] carries the
    /// current disk etag after refusal.
    pub fn save(&self, rel: String, text: String, expected: Option<Etag>) -> Answer<Etag> {
        Ok(self.inner.save(&rel, &text, expected)?)
    }

    pub fn exists(&self, rel: String) -> bool {
        self.inner.exists(&rel)
    }

    /// The file's stamp, or `None` if it is not there.
    pub fn stat(&self, rel: String) -> Answer<Option<Etag>> {
        Ok(self.inner.stat(&rel)?)
    }

    /// Create a note, optionally from a template.
    pub fn create_note(&self, rel: String, template: Option<String>) -> Answer<()> {
        self.inner.create_note(&rel, template.as_deref())?;
        Ok(())
    }

    /// Delete a file. There is no trash here: Android has none to put it in.
    pub fn delete(&self, rel: String) -> Answer<()> {
        Ok(self.inner.delete(&rel)?)
    }

    pub fn create_dir(&self, rel: String) -> Answer<()> {
        Ok(self.inner.create_dir(&rel, true)?)
    }

    /// The vault-relative path an embed names, resolved through the index when it is written as
    /// a bare file name.
    pub fn asset(&self, rel: String) -> Option<String> {
        self.inner.asset(&rel)
    }

    /// Return an absolute device path for PDF or image byte readers,
    /// resolved within the local vault.
    pub fn path_of(&self, rel: String) -> Answer<String> {
        Ok(self.inner.fetch(&rel)?.to_string_lossy().into_owned())
    }

    // ------------------------------------------------------------------------------- the index

    /// Keep an opened file in search even when its folder is not walked.
    pub fn keep_opened(&self, rel: String) -> Answer<()> {
        Ok(self.inner.keep_opened(&rel)?)
    }

    /// The direct children of a vault-relative directory (`""` is the root) in the tree's
    /// `order`, a time order reading each row's time off the disk.
    pub fn list_dir_sorted(&self, rel: String, order: Order) -> Answer<Vec<FileRow>> {
        Ok(self.inner.list_dir_sorted(&rel, order)?)
    }

    /// Full-text search over the indexed notes, best first.
    pub fn search(
        &self,
        query: String,
        limit: u32,
        include_ignored: bool,
    ) -> Answer<Vec<SearchHit>> {
        let hits = self.inner.search(&query, limit as usize, include_ignored)?;
        Ok(convert::all(hits))
    }

    /// Every tag in the vault with how many files carry it, most used first.
    pub fn tags(&self) -> Answer<Vec<TagCount>> {
        Ok(self
            .inner
            .tags()?
            .into_iter()
            .map(|(name, count)| TagCount { name, count })
            .collect())
    }

    pub fn files_with_tag(&self, tag: String) -> Answer<Vec<FileRow>> {
        Ok(self.inner.files_with_tag(&tag)?)
    }

    /// The notes that link to this one, with where in each the link sits.
    pub fn backlinks(&self, rel: String) -> Answer<Vec<Backlink>> {
        Ok(self.inner.backlinks(&rel)?)
    }

    /// The files the note at `rel` links to, as the index last read it ([`linked_files`]).
    pub fn links_from(&self, rel: String) -> Answer<Vec<LinkedFile>> {
        Ok(linked_files(self.inner.links_from(&rel)?))
    }

    /// Every note link that points into a page of this PDF: what paints as a highlight over it.
    pub fn pdf_links(&self, rel: String) -> Answer<Vec<PdfLink>> {
        Ok(convert::all(self.inner.pdf_links(&rel)?))
    }

    /// The files the filesystem touched most recently, which is what an empty switcher shows.
    pub fn recent_files(&self, limit: u32) -> Answer<Vec<String>> {
        Ok(self.inner.recent_files(limit as usize)?)
    }

    pub fn file_paths(&self, include_ignored: bool) -> Answer<Vec<String>> {
        Ok(self.inner.file_paths(include_ignored)?)
    }

    /// Missing linked notes by their creation paths, listed after existing
    /// files in the switcher.
    pub fn missing_notes(&self) -> Answer<Vec<String>> {
        Ok(self.inner.missing_notes()?)
    }

    /// Ignored-folder notes listed after indexed files. Walk again if `fresh`;
    /// otherwise reuse the cached listing.
    pub fn ignored_notes(&self, fresh: bool) -> Answer<Vec<String>> {
        Ok(self.inner.ignored_notes(fresh)?)
    }

    /// The other names the switcher finds a file by: a note's frontmatter
    /// aliases, which no link names, and each second path to a file, which
    /// links name it by too.
    pub fn note_aliases(&self) -> Answer<Vec<NoteAlias>> {
        Ok(self
            .inner
            .note_aliases()?
            .into_iter()
            .map(|(name, rel_path)| NoteAlias { name, rel_path })
            .collect())
    }

    /// What a link target resolves to, or `None` when nothing in the vault answers to it.
    pub fn resolve_link(&self, target: String) -> Answer<Option<String>> {
        Ok(self.inner.resolve_link(&target)?)
    }

    /// Resolve `target`, falling back from [`Vault::resolve_link`] to its
    /// creation path on disk in unindexed trees, such as ignored `build/` or
    /// `node_modules`. `None` means the file is absent.
    pub fn follow(&self, target: String) -> Answer<Option<String>> {
        Ok(self.inner.follow(&target)?)
    }

    // --------------------------------------------------------------------------- sync conflicts

    /// The conflict copies Syncthing left beside this note.
    pub fn conflicts_of(&self, rel: String) -> Answer<Vec<String>> {
        Ok(self.inner.conflicts_of(&rel)?)
    }

    /// Take the conflict copy as the note: its text replaces the original's, whose own text is
    /// kept beside it as a `*.sync-conflict-…-accent.md` copy. The incoming copy stays: removing
    /// it is the caller's job, through `delete`.
    pub fn adopt_conflict(&self, original: String, conflict: String) -> Answer<Etag> {
        let cap = Some(accent_core::fs::MAX_TEXT);
        Ok(self.inner.adopt_conflict(&original, &conflict, cap)?)
    }

    // ------------------------------------------------------------------------------- templates

    pub fn templates(&self) -> Answer<Vec<String>> {
        Ok(self.inner.templates()?)
    }

    /// The templates that name their own destination, which is what a daily note is.
    pub fn template_targets(&self) -> Answer<Vec<String>> {
        Ok(self.inner.template_targets()?)
    }

    /// Create or find a template's `accent-target:` and return its path.
    /// `None` means the template has no destination.
    pub fn note_from_template(&self, template: String) -> Answer<Option<String>> {
        Ok(self
            .inner
            .note_from_template(&template)?
            .map(|(rel, _)| rel))
    }

    /// The folder the templates are read from, which is where a reader is told to look.
    pub fn templates_dir(&self) -> String {
        self.inner.config().templates_dir
    }

    /// Where the note a template would make goes, without making it.
    pub fn template_target(&self, template: String) -> Answer<Option<String>> {
        Ok(self.inner.template_target(&template)?)
    }

    /// Read unexpanded `accent-target:` (for example, `Daily/{{date}}.md`)
    /// to distinguish dated from fixed destinations. `None` if absent.
    pub fn template_raw_target(&self, template: String) -> Answer<Option<String>> {
        let (text, _) = self.inner.read(&template)?;
        Ok(accent_core::template::parse(&text).target)
    }
}

/// A note's links as the files they lead to, once each in the order the note first names them,
/// as the desktop's Links section lists them going out. Web links and links to the note's own
/// headings name no file.
fn linked_files(links: Vec<OutLink>) -> Vec<LinkedFile> {
    let mut files: Vec<LinkedFile> = Vec::new();
    for link in links {
        if link.kind == LinkKind::External || link.target.is_empty() {
            continue;
        }
        let missing = link.path.is_none();
        let rel_path = link
            .path
            .unwrap_or_else(|| accent_core::path::linked_path(&link.target));
        if !files.iter().any(|f| f.rel_path == rel_path) {
            files.push(LinkedFile { rel_path, missing });
        }
    }
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opened_ignored_note_is_searchable_through_android_vault() {
        let root = tempfile::tempdir().unwrap();
        let index = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join(".gitignore"), "build/\n").unwrap();
        std::fs::create_dir(root.path().join("build")).unwrap();
        std::fs::write(root.path().join("build/out.md"), "zorblat\n").unwrap();
        let (inner, events) = crate::Vault::open_unwatched_at(
            root.path(),
            &index.path().join("index.db"),
            VaultConfig::default(),
        )
        .unwrap();
        let v = Vault {
            inner,
            events: Mutex::new(events),
        };
        assert!(
            v.search("zorblat".to_string(), 10, false)
                .unwrap()
                .is_empty()
        );
        v.keep_opened("build/out.md".to_string()).unwrap();
        assert!(crate::tests::poll_until(
            || !v
                .search("zorblat".to_string(), 10, false)
                .unwrap()
                .is_empty(),
            crate::tests::BUDGET,
        ));
    }

    /// A file a resume's rescan finds, synced while the app was away, counts as used once the
    /// burst of files it added has ended, a phone having no watcher to hear of it sooner.
    #[test]
    fn a_file_a_rescan_finds_counts_as_used() {
        let root = tempfile::tempdir().unwrap();
        let index = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("old.md"), "a").unwrap();
        let (inner, events) = crate::Vault::open_unwatched_at(
            root.path(),
            &index.path().join("index.db"),
            VaultConfig::default(),
        )
        .unwrap();
        let v = Vault {
            inner,
            events: Mutex::new(events),
        };
        let heard = |wanted: &dyn Fn(&Event) -> bool| {
            let end = std::time::Instant::now() + crate::tests::BUDGET;
            while std::time::Instant::now() < end {
                if v.next_events(100).iter().any(wanted) {
                    return true;
                }
            }
            false
        };
        assert!(heard(&|e| matches!(e, Event::Reconciled { .. })));
        std::fs::write(root.path().join("synced.md"), "b").unwrap();
        v.rescan().unwrap();
        assert!(heard(
            &|e| matches!(e, Event::FilesUsed { rels } if rels == &["synced.md"])
        ));
    }

    /// Browse's tree comes in the order picked, the times read off the disk.
    #[test]
    fn a_folder_lists_in_the_order_picked() {
        use accent_core::order::Sort;
        let root = tempfile::tempdir().unwrap();
        let index = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("old.md"), "a").unwrap();
        std::fs::write(root.path().join("new.md"), "b").unwrap();
        std::fs::create_dir(root.path().join("Folder")).unwrap();
        for (rel, secs) in [("old.md", 1_000), ("Folder", 2_000), ("new.md", 3_000)] {
            let at = std::time::UNIX_EPOCH + Duration::from_secs(secs);
            let file = std::fs::File::open(root.path().join(rel)).unwrap();
            file.set_modified(at).unwrap();
        }
        let (inner, events) = crate::Vault::open_unwatched_at(
            root.path(),
            &index.path().join("index.db"),
            VaultConfig::default(),
        )
        .unwrap();
        let v = Vault {
            inner,
            events: Mutex::new(events),
        };
        let listed = |sort, folders_among_files| {
            let order = Order {
                sort,
                folders_among_files,
            };
            let rows = v.list_dir_sorted(String::new(), order).unwrap();
            rows.into_iter().map(|r| r.rel_path).collect::<Vec<_>>()
        };
        // The index lists them once the walk has written them.
        assert!(crate::tests::poll_until(
            || listed(Sort::NameAsc, false).len() == 3,
            crate::tests::BUDGET,
        ));
        assert_eq!(listed(Sort::NameAsc, false), ["Folder", "new.md", "old.md"]);
        assert_eq!(
            listed(Sort::ModifiedOld, false),
            ["Folder", "old.md", "new.md"]
        );
        assert_eq!(
            listed(Sort::ModifiedNew, true),
            ["new.md", "Folder", "old.md"]
        );
    }

    /// Verify template creation returns the same path on repeated requests,
    /// preserving daily-note behavior.
    #[test]
    fn a_template_hands_back_the_note_it_made() {
        let root = tempfile::tempdir().unwrap();
        let index = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("Templates")).unwrap();
        std::fs::write(
            root.path().join("Templates/Log.md"),
            "---\naccent-target: Logs/{{title}}.md\n---\n# Log\n",
        )
        .unwrap();
        let (inner, events) = crate::Vault::open_unwatched_at(
            root.path(),
            &index.path().join("index.db"),
            VaultConfig::default(),
        )
        .unwrap();
        let v = Vault {
            inner,
            events: Mutex::new(events),
        };
        let made = || {
            v.note_from_template("Templates/Log.md".to_string())
                .unwrap()
        };
        assert_eq!(made().as_deref(), Some("Logs/Log.md"));
        assert_eq!(
            std::fs::read_to_string(root.path().join("Logs/Log.md")).unwrap(),
            "# Log\n"
        );
        assert_eq!(made().as_deref(), Some("Logs/Log.md"));
        assert_eq!(v.templates_dir(), "Templates");
        // The target as written, which is what tells a dated one, the daily note's, apart.
        let raw = v
            .template_raw_target("Templates/Log.md".to_string())
            .unwrap();
        assert_eq!(raw.as_deref(), Some("Logs/{{title}}.md"));
    }

    /// Browse's Links going out lists each file once, in the order the note first names it, a
    /// link nothing answers to as the file New File would write; web links and the note's own
    /// headings name no file.
    #[test]
    fn a_notes_way_out_is_one_row_per_file() {
        let link = |target: &str, path: Option<&str>, kind| OutLink {
            target: target.to_string(),
            path: path.map(str::to_string),
            kind,
            anchor: None,
            byte_start: 0,
        };
        let rows = linked_files(vec![
            link("Beta", Some("Beta.md"), LinkKind::Wiki),
            link("https://example.org", None, LinkKind::External),
            link("", None, LinkKind::Wiki),
            link("Missing idea", None, LinkKind::Wiki),
            link("Beta", Some("Beta.md"), LinkKind::Wiki),
            link("diagram.png", Some("diagram.png"), LinkKind::Embed),
        ]);
        let rows: Vec<(&str, bool)> = rows
            .iter()
            .map(|f| (f.rel_path.as_str(), f.missing))
            .collect();
        assert_eq!(
            rows,
            [
                ("Beta.md", false),
                ("Missing idea.md", true),
                ("diagram.png", false)
            ]
        );
    }
}

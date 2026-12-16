//! Listing what the index holds: the lazy tree, the switcher's paths, tags, stats, exclusions.

use super::{FileRow, HeadingHit, Index, Stats};
use crate::Result;
use crate::path;
use crate::walk::FileKind;
use rusqlite::{OptionalExtension, params};
use std::path::Path;

impl Index {
    /// Replace search exclusions with git-ignored entries and `[search] exclude` paths in one
    /// transaction. Clearing first restores paths no longer excluded; an empty set includes
    /// everything.
    ///
    /// Trailing-slash directory entries cover their descendants. Indexed `rel_path` ranges avoid
    /// the full scans a case-insensitive `LIKE` would require.
    pub fn set_excluded(&mut self, entries: &[String]) -> Result<()> {
        let tx = self.write_tx()?;
        tx.execute(
            "UPDATE files SET git_ignored = 0 WHERE git_ignored <> 0",
            [],
        )?;
        {
            // An opened file is searched whatever ignores it (`Index::keep_opened`).
            let mut st = tx.prepare_cached(
                "UPDATE files SET git_ignored = 1
                  WHERE (rel_path = ?1 OR (rel_path >= ?2 AND rel_path < ?3))
                    AND rel_path NOT IN (SELECT rel_path FROM opened)",
            )?;
            for entry in entries {
                let base = entry.trim_end_matches('/');
                if base.is_empty() {
                    continue;
                }
                let (lo, hi) = path::subtree_range(base);
                st.execute(params![base, lo, hi])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Every `*.sync-conflict-*` copy in the vault, for the resolve UI.
    pub fn conflicts(&self) -> Result<Vec<String>> {
        let mut st = self
            .conn
            .prepare_cached("SELECT rel_path FROM files WHERE kind = ?1 ORDER BY rel_path")?;
        let rows = st.query_map([FileKind::Conflict.as_i64()], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Every directory the walk kept, as an absolute vault path: the watcher's watch set.
    ///
    /// A tree the walk skipped — `.git`, a `.venv`, a cargo `target/` — never got a row here, so
    /// watching this list instead of the root recursively is what keeps those trees out of the
    /// kernel's inotify budget as well as out of the index. The root itself is not a row and is
    /// the watcher's own responsibility.
    pub fn dirs(&self, root: &Path) -> Result<Vec<std::path::PathBuf>> {
        let mut st = self
            .conn
            .prepare_cached("SELECT rel_path FROM files WHERE kind = 0 ORDER BY rel_path")?;
        let rows = st.query_map([], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for rel in rows {
            out.push(root.join(rel?));
        }
        Ok(out)
    }

    /// Every file that is a symlink of its own, `(rel_path, canonical target)`: one whose
    /// canonical path is not its folder's and its name. A write to the target is news in the
    /// target's folder, not in the link's. `canonical_root` stands for the root's folder, which
    /// has no row.
    pub fn symlinked_files(
        &self,
        canonical_root: &Path,
    ) -> Result<Vec<(String, std::path::PathBuf)>> {
        let mut st = self.conn.prepare_cached(
            "SELECT f.rel_path, f.canonical FROM files f
               LEFT JOIN files d ON d.rel_path = f.parent_dir AND f.parent_dir <> ''
              WHERE f.kind <> ?1
                AND f.canonical <> COALESCE(d.canonical, ?2) || '/'
                    || substr(f.rel_path, length(f.parent_dir) + (f.parent_dir <> '') + 1)",
        )?;
        let rows = st.query_map(
            params![FileKind::Dir.as_i64(), canonical_root.to_string_lossy()],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )?;
        let mut out = Vec::new();
        for row in rows {
            let (rel, canonical) = row?;
            out.push((rel, canonical.into()));
        }
        Ok(out)
    }

    /// The canonical path of every indexed folder, which differs from its vault path in a folder
    /// linked in from outside.
    pub fn dir_canonicals(&self) -> Result<std::collections::HashSet<std::path::PathBuf>> {
        let mut st = self
            .conn
            .prepare_cached("SELECT canonical FROM files WHERE kind = ?1")?;
        let rows = st.query_map([FileKind::Dir.as_i64()], |r| r.get::<_, String>(0))?;
        let mut out = std::collections::HashSet::new();
        for canonical in rows {
            out.insert(canonical?.into());
        }
        Ok(out)
    }

    /// The row other than `rel` whose file is `(dev, ino)`: the path the index keeps a file under
    /// that `rel` is a second path to.
    pub fn holder(&self, dev: u64, ino: u64, rel: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT rel_path FROM files
                  WHERE dev = ?1 AND ino = ?2 AND rel_path <> ?3 AND kind <> ?4 LIMIT 1",
            )?
            .query_row(
                params![dev as i64, ino as i64, rel, FileKind::Dir.as_i64()],
                |r| r.get(0),
            )
            .optional()?)
    }

    /// The vault paths of `real`, a file outside the vault, under each folder linked in that holds
    /// it, by the canonical path the folders' rows keep.
    pub fn linked_paths(&self, real: &Path) -> Result<Vec<String>> {
        let mut st = self
            .conn
            .prepare_cached("SELECT rel_path, canonical FROM files WHERE kind = ?1")?;
        let rows = st.query_map([FileKind::Dir.as_i64()], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        let mut paths = Vec::new();
        for row in rows {
            let (rel, canonical) = row?;
            if let Ok(held) = real.strip_prefix(&canonical)
                && let Some(path) = Path::new(&rel).join(held).to_str()
            {
                paths.push(path.to_string());
            }
        }
        Ok(paths)
    }

    /// The aliases of the rows at `rel` or under it, which those rows take with them as they go.
    pub fn aliases_under(&self, rel: &str) -> Result<Vec<String>> {
        let (lo, hi) = path::subtree_range(rel);
        let mut st = self.conn.prepare_cached(
            "SELECT a.rel_path FROM aliases a JOIN files f ON f.id = a.file_id
              WHERE f.rel_path = ?1 OR (f.rel_path >= ?2 AND f.rel_path < ?3)",
        )?;
        let rows = st.query_map(params![rel, lo, hi], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Every alias as `(row, alias)`: a second vault path to a row's file, a symlink or a hard
    /// link the walk kept out of the rows. A handful in a vault.
    pub fn aliases(&self) -> Result<Vec<(String, String)>> {
        let mut st = self.conn.prepare_cached(
            "SELECT f.rel_path, a.rel_path FROM aliases a JOIN files f ON f.id = a.file_id
              ORDER BY a.rel_path",
        )?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Direct children of `prefix` (`""` for vault root), one lazy-tree level per call. The
    /// indexed `parent_dir` lookup keeps cost proportional to returned children.
    pub fn list_files(&self, prefix: &str) -> Result<Vec<FileRow>> {
        let mut st = self.conn.prepare_cached(
            "SELECT id, rel_path, kind, title, size, mtime_ns FROM files
             WHERE parent_dir = ?1
             ORDER BY kind <> 0, rel_path COLLATE NOCASE",
        )?;
        let rows = st.query_map([prefix.trim_matches('/')], file_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Every file at `rel` or under it, without the folders: what moving `rel` takes along, one
    /// by one. `rel` itself when it is a file.
    pub fn files_under(&self, rel: &str) -> Result<Vec<String>> {
        let (lo, hi) = path::subtree_range(rel);
        let mut st = self.conn.prepare_cached(
            "SELECT rel_path FROM files
              WHERE kind <> 0 AND (rel_path = ?1 OR (rel_path >= ?2 AND rel_path < ?3))",
        )?;
        let rows = st.query_map(params![rel, lo, hi], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Every note's and PDF's rel_path, notes first and then the PDFs by path: what `[[` offers.
    ///
    /// A wikilink points at something to read, which is a note or a PDF; anything else is reached
    /// with `![[embed]]` or a markdown link, and those take [`file_paths`](Self::file_paths).
    /// Git-ignored PDFs are left out the way `file_paths` leaves them out, so a build directory's
    /// output is offered by neither, and a note is listed whatever git says about it.
    pub fn note_and_pdf_paths(&self) -> Result<Vec<String>> {
        let mut st = self.conn.prepare_cached(
            "SELECT rel_path FROM files
              WHERE kind IN (?1, ?2) AND (git_ignored = 0 OR kind = ?1)
              ORDER BY kind <> ?1, rel_path COLLATE NOCASE",
        )?;
        let rows = st.query_map(
            params![FileKind::Markdown.as_i64(), FileKind::Pdf.as_i64()],
            |r| r.get(0),
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// List openable vault paths, notes first and then other files by path.
    ///
    /// Include files opened by the switcher or links; exclude directories and conflict copies.
    ///
    /// Exclude git-ignored non-note files unless `include_ignored`. Notes remain listed even when
    /// ignored.
    pub fn file_paths(&self, include_ignored: bool) -> Result<Vec<String>> {
        let mut st = self.conn.prepare_cached(
            "SELECT rel_path FROM files
              WHERE kind IN (?1, ?2, ?3) AND (?4 OR git_ignored = 0 OR kind = ?1)
              ORDER BY kind <> ?1, rel_path COLLATE NOCASE",
        )?;
        let rows = st.query_map(
            params![
                FileKind::Markdown.as_i64(),
                FileKind::Pdf.as_i64(),
                FileKind::Other.as_i64(),
                include_ignored,
            ],
            |r| r.get(0),
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The `limit` most recently modified files: what the switcher lists before the user types.
    /// The files [`file_paths`](Self::file_paths) offers, so a script edited in another editor
    /// is there as readily as a note, and a git-ignored build output is not.
    pub fn recent_files(&self, limit: usize) -> Result<Vec<String>> {
        let mut st = self.conn.prepare_cached(
            "SELECT rel_path FROM files
              WHERE kind IN (?1, ?2, ?3) AND (git_ignored = 0 OR kind = ?1)
              ORDER BY mtime_ns DESC LIMIT ?4",
        )?;
        let rows = st.query_map(
            params![
                FileKind::Markdown.as_i64(),
                FileKind::Pdf.as_i64(),
                FileKind::Other.as_i64(),
                limit as i64,
            ],
            |r| r.get(0),
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn get_file(&self, rel_path: &str) -> Result<Option<FileRow>> {
        let mut st = self.conn.prepare_cached(
            "SELECT id, rel_path, kind, title, size, mtime_ns FROM files WHERE rel_path = ?1",
        )?;
        Ok(st.query_row([rel_path], file_row).optional()?)
    }

    /// `(alias, note rel_path)` for every frontmatter alias, by alias: the names Go to File and
    /// `[[` completion also find a note by. A link still resolves by the name of a path to it alone.
    pub fn note_aliases(&self) -> Result<Vec<(String, String)>> {
        let mut st = self.conn.prepare_cached(
            "SELECT a.name, f.rel_path FROM note_aliases a JOIN files f ON f.id = a.file_id
             ORDER BY a.name COLLATE NOCASE, f.rel_path",
        )?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn tags(&self) -> Result<Vec<(String, i64)>> {
        let mut st = self.conn.prepare_cached(
            "SELECT name, COUNT(*) c FROM tags GROUP BY name ORDER BY c DESC, name",
        )?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// `(tag, file, uses)` for every tag each file carries: [`tags`](Self::tags) by file, for a
    /// count that leaves some files out (MCP's external symlink targets).
    pub fn tag_uses(&self) -> Result<Vec<(String, String, i64)>> {
        let mut st = self.conn.prepare_cached(
            "SELECT t.name, f.rel_path, COUNT(*) FROM tags t JOIN files f ON f.id = t.file_id
             GROUP BY t.name, f.id",
        )?;
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The tags the files `rels` carry, each once, the first file's first in the order it writes
    /// them: what `#` completion offers first for the notes used lately.
    pub fn tags_of(&self, rels: &[String]) -> Result<Vec<String>> {
        let mut st = self.conn.prepare_cached(
            "SELECT t.name FROM tags t JOIN files f ON f.id = t.file_id
              WHERE f.rel_path = ?1 ORDER BY t.byte_start",
        )?;
        let mut tags: Vec<String> = Vec::new();
        for rel in rels {
            for name in st.query_map([rel], |r| r.get::<_, String>(0))? {
                let name = name?;
                if !tags.contains(&name) {
                    tags.push(name);
                }
            }
        }
        Ok(tags)
    }

    /// The headings holding any of `words`, folded as search folds them, those holding the most
    /// first, at most `limit`: the sections a question names in so many words.
    ///
    /// Every heading is read and compared here rather than matched in SQL, whose `LIKE` folds
    /// ASCII alone: 25 000 rows on the generated vault.
    pub fn headings_matching(&self, words: &[String], limit: usize) -> Result<Vec<HeadingHit>> {
        let words: Vec<String> = words.iter().map(|w| super::search::fold(w)).collect();
        let mut st = self.conn.prepare_cached(
            "SELECT f.rel_path, h.level, h.text, h.byte_start FROM headings h
             JOIN files f ON f.id = h.file_id ORDER BY f.rel_path, h.byte_start",
        )?;
        let mut hits = Vec::new();
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let text: String = r.get(2)?;
            let folded = super::search::fold(&text);
            let found = words.iter().filter(|w| folded.contains(w.as_str())).count();
            if found > 0 {
                hits.push(HeadingHit {
                    rel_path: r.get(0)?,
                    level: r.get(1)?,
                    text,
                    byte_start: r.get(3)?,
                    words: found,
                });
            }
        }
        // Stable: the vault's order among equals.
        hits.sort_by_key(|h| std::cmp::Reverse(h.words));
        hits.truncate(limit);
        Ok(hits)
    }

    pub fn files_with_tag(&self, name: &str) -> Result<Vec<FileRow>> {
        let mut st = self.conn.prepare_cached(
            "SELECT DISTINCT f.id, f.rel_path, f.kind, f.title, f.size, f.mtime_ns
             FROM tags t JOIN files f ON f.id = t.file_id
             WHERE t.name = ?1 ORDER BY f.rel_path",
        )?;
        let rows = st.query_map([name], file_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn stats(&self) -> Result<Stats> {
        let one = |sql: &str| -> Result<i64> { Ok(self.conn.query_row(sql, [], |r| r.get(0))?) };
        Ok(Stats {
            files: one("SELECT COUNT(*) FROM files WHERE kind <> 0")?,
            dirs: one("SELECT COUNT(*) FROM files WHERE kind = 0")?,
            notes: one("SELECT COUNT(*) FROM notes")?,
            links: one("SELECT COUNT(*) FROM links")?,
            tags: one("SELECT COUNT(DISTINCT name) FROM tags")?,
            conflicts: one("SELECT COUNT(*) FROM files WHERE kind = 4")?,
            aliases: one("SELECT COUNT(*) FROM aliases")?,
            unresolved: one(
                "SELECT COUNT(*) FROM links l JOIN files s ON s.id = l.src_file
                 WHERE l.resolved_file IS NULL AND l.kind <> 3",
            )?,
        })
    }
}

fn file_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<FileRow> {
    Ok(FileRow {
        id: r.get(0)?,
        rel_path: r.get(1)?,
        kind: FileKind::from_i64(r.get(2)?),
        title: r.get(3)?,
        size: r.get(4)?,
        mtime_ns: r.get(5)?,
        dependency: false,
        dangling: false,
        alias: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::testing::{fixture, open};
    use std::fs;

    #[test]
    fn lazy_tree_lists_one_level() {
        let (vault, db) = fixture();
        let mut ix = open(&db);
        ix.reconcile(vault.path(), |_| {}).unwrap();

        let top: Vec<_> = ix
            .list_files("")
            .unwrap()
            .into_iter()
            .map(|f| f.rel_path)
            .collect();
        assert_eq!(
            top,
            vec![
                "sub",
                "a.md",
                "a.sync-conflict-20240101-120000-ABCDEFG.md",
                "c.pdf"
            ]
        );
        let sub: Vec<_> = ix
            .list_files("sub")
            .unwrap()
            .into_iter()
            .map(|f| f.rel_path)
            .collect();
        assert_eq!(sub, vec!["sub/Beta.md"]);
    }

    #[test]
    fn conflicts_lists_conflict_copies() {
        let (vault, db) = fixture();
        let mut ix = open(&db);
        ix.reconcile(vault.path(), |_| {}).unwrap();
        assert_eq!(
            ix.conflicts().unwrap(),
            vec!["a.sync-conflict-20240101-120000-ABCDEFG.md".to_string()]
        );
    }

    #[test]
    fn dirs_lists_a_linked_directory_beside_a_plain_one() {
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("ext.md"), "ext").unwrap();
        let vault = tempfile::tempdir().unwrap();
        fs::create_dir(vault.path().join("plain")).unwrap();
        std::os::unix::fs::symlink(outside.path(), vault.path().join("linked")).unwrap();
        let db = tempfile::tempdir().unwrap();
        let mut ix = open(&db);
        ix.reconcile(vault.path(), |_| {}).unwrap();

        assert_eq!(
            ix.dirs(vault.path()).unwrap(),
            vec![vault.path().join("linked"), vault.path().join("plain")]
        );
        assert_eq!(ix.stats().unwrap().dirs, 2);
    }

    /// `list_files` is one directory level: the root must not report grandchildren, and a
    /// subdirectory must report its own children whatever the prefix's slashes look like.
    #[test]
    fn list_files_returns_direct_children_only() {
        let (vault, db) = fixture();
        fs::create_dir(vault.path().join("sub/deep")).unwrap();
        fs::write(vault.path().join("sub/deep/d.md"), "# D").unwrap();
        let mut ix = open(&db);
        ix.reconcile(vault.path(), |_| {}).unwrap();

        let root: Vec<String> = ix
            .list_files("")
            .unwrap()
            .into_iter()
            .map(|f| f.rel_path)
            .collect();
        assert!(root.contains(&"sub".to_string()), "{root:?}");
        assert!(root.contains(&"a.md".to_string()), "{root:?}");
        assert!(
            !root.iter().any(|r| r.contains('/')),
            "root level leaked a grandchild: {root:?}"
        );
        // Directories sort before files.
        assert_eq!(root[0], "sub", "{root:?}");

        for prefix in ["sub", "/sub/", "sub/"] {
            let kids: Vec<String> = ix
                .list_files(prefix)
                .unwrap()
                .into_iter()
                .map(|f| f.rel_path)
                .collect();
            assert_eq!(kids, vec!["sub/deep", "sub/Beta.md"], "prefix {prefix:?}");
        }

        assert_eq!(ix.list_files("nope").unwrap().len(), 0);
    }

    /// What Go to File shows before anything is typed: the files touched last, of any kind it
    /// opens, and never a conflict copy or a directory.
    #[test]
    fn recent_files_are_any_openable_file_newest_first() {
        let (vault, db) = fixture();
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
        fs::write(vault.path().join("tool.py"), "print('hi')\n").unwrap();
        fs::File::options()
            .write(true)
            .open(vault.path().join("tool.py"))
            .unwrap()
            .set_modified(later)
            .unwrap();
        let mut ix = open(&db);
        ix.reconcile(vault.path(), |_| {}).unwrap();

        let recent = ix.recent_files(50).unwrap();
        assert_eq!(recent[0], "tool.py");
        let mut sorted = recent.clone();
        sorted.sort();
        assert_eq!(sorted, ["a.md", "c.pdf", "sub/Beta.md", "tool.py"]);
        assert_eq!(ix.recent_files(1).unwrap().len(), 1, "limit is honoured");
    }

    /// A heading holding more of the words comes first, folded as search folds them.
    #[test]
    fn headings_matching_ranks_by_words_held() {
        let (vault, db) = fixture();
        fs::write(
            vault.path().join("d.md"),
            "# Café notes\n## Link Résolution\n## Other\n",
        )
        .unwrap();
        let mut ix = open(&db);
        ix.reconcile(vault.path(), |_| {}).unwrap();

        let words = ["resolution".to_string(), "link".to_string()];
        let hits: Vec<_> = ix
            .headings_matching(&words, 10)
            .unwrap()
            .into_iter()
            .map(|h| (h.rel_path, h.level, h.text, h.byte_start, h.words))
            .collect();
        assert_eq!(hits, [("d.md".into(), 2, "Link Résolution".into(), 14, 2)]);
        assert_eq!(ix.headings_matching(&["CAFE".into()], 10).unwrap().len(), 1);
        assert!(
            ix.headings_matching(&["nope".into()], 10)
                .unwrap()
                .is_empty()
        );
    }

    /// `[[` completes against notes and PDFs; a source file is `![[`'s and a markdown link's.
    #[test]
    fn note_and_pdf_paths_lists_notes_first_then_pdfs() {
        let (vault, db) = fixture();
        fs::write(vault.path().join("tool.py"), "print('hi')\n").unwrap();
        let mut ix = open(&db);
        ix.reconcile(vault.path(), |_| {}).unwrap();

        assert_eq!(
            ix.note_and_pdf_paths().unwrap(),
            vec!["a.md", "sub/Beta.md", "c.pdf"]
        );
    }

    /// Obsidian's three spellings: a list under `aliases:`, a single string, and the singular
    /// `alias:`, and a list flush with its key. An edit that drops an alias takes its row with it.
    #[test]
    fn front_matter_aliases_are_listed_with_their_note() {
        let (vault, db) = fixture();
        let list = "---\naliases:\n  - Ada\n  - \"Bea\"\n---\n# List\n";
        fs::write(vault.path().join("list.md"), list).unwrap();
        fs::write(
            vault.path().join("flow.md"),
            "---\naliases: [Cy, Dee]\n---\n",
        )
        .unwrap();
        fs::write(vault.path().join("one.md"), "---\naliases: Eve\n---\n").unwrap();
        fs::write(vault.path().join("old.md"), "---\nalias: 'Fay'\n---\n").unwrap();
        fs::write(vault.path().join("flush.md"), "---\naliases:\n- Gus\n---\n").unwrap();
        let mut ix = open(&db);
        ix.reconcile(vault.path(), |_| {}).unwrap();

        let pairs = |ix: &Index| -> Vec<(String, String)> { ix.note_aliases().unwrap() };
        let want = |rows: &[(&str, &str)]| -> Vec<(String, String)> {
            rows.iter()
                .map(|(a, rel)| (a.to_string(), rel.to_string()))
                .collect()
        };
        assert_eq!(
            pairs(&ix),
            want(&[
                ("Ada", "list.md"),
                ("Bea", "list.md"),
                ("Cy", "flow.md"),
                ("Dee", "flow.md"),
                ("Eve", "one.md"),
                ("Fay", "old.md"),
                ("Gus", "flush.md"),
            ])
        );

        fs::write(
            vault.path().join("list.md"),
            "---\naliases:\n  - Bea\n---\n",
        )
        .unwrap();
        ix.update_file(vault.path(), "list.md").unwrap();
        assert_eq!(
            pairs(&ix),
            want(&[
                ("Bea", "list.md"),
                ("Cy", "flow.md"),
                ("Dee", "flow.md"),
                ("Eve", "one.md"),
                ("Fay", "old.md"),
                ("Gus", "flush.md"),
            ])
        );
    }

    #[test]
    fn file_paths_lists_notes_first_then_the_other_kinds() {
        let (vault, db) = fixture();
        fs::write(vault.path().join("tool.py"), "print('hi')\n").unwrap();
        let mut ix = open(&db);
        ix.reconcile(vault.path(), |_| {}).unwrap();

        // Notes first, then everything else by path. The `sub` directory and the conflict copy
        // are in neither list.
        assert_eq!(
            ix.file_paths(false).unwrap(),
            vec!["a.md", "sub/Beta.md", "c.pdf", "tool.py"]
        );
    }

    /// A vault of one note, one source file and one build artefact, all holding the same token.
    fn ignore_fixture() -> (tempfile::TempDir, tempfile::TempDir) {
        let vault = tempfile::tempdir().unwrap();
        fs::create_dir(vault.path().join("notes")).unwrap();
        fs::create_dir(vault.path().join("paper")).unwrap();
        fs::write(vault.path().join("notes/a.md"), "# A\nzorblat\n").unwrap();
        fs::write(vault.path().join("paper/main.tex"), "\\title{zorblat}\n").unwrap();
        fs::write(vault.path().join("paper/main.aux"), "\\relax zorblat\n").unwrap();
        (vault, tempfile::tempdir().unwrap())
    }

    fn hits(ix: &Index, include_ignored: bool) -> Vec<String> {
        let mut out: Vec<String> = ix
            .search("zorblat", 10, include_ignored)
            .unwrap()
            .into_iter()
            .map(|h| h.rel_path)
            .collect();
        out.sort();
        out
    }

    /// One ignored file is left out of both query paths, and put back on request.
    #[test]
    fn git_ignored_files_are_left_out_of_search_and_grep() {
        let (vault, db) = ignore_fixture();
        let mut ix = open(&db);
        ix.reconcile(vault.path(), |_| {}).unwrap();
        ix.set_excluded(&["paper/main.aux".to_string()]).unwrap();

        assert_eq!(hits(&ix, false), ["notes/a.md", "paper/main.tex"]);
        assert_eq!(
            hits(&ix, true),
            ["notes/a.md", "paper/main.aux", "paper/main.tex"]
        );

        let re = crate::search::pattern("zorblat", crate::search::Options::default()).unwrap();
        // The rows are what the exclusion moves, and the count and the files a Replace All
        // rewrites move with them.
        assert_eq!(ix.grep(&re, 10, false).unwrap().0.len(), 2);
        assert_eq!(ix.grep(&re, 10, true).unwrap().0.len(), 3);
        assert_eq!(ix.grep(&re, 10, false).unwrap().1, 2);
        assert_eq!(ix.grep(&re, 10, true).unwrap().1, 3);
        assert_eq!(
            ix.grep_paths(&re, false).unwrap(),
            ["notes/a.md", "paper/main.tex"]
        );
        assert_eq!(ix.grep_paths(&re, true).unwrap().len(), 3);

        // Go to File follows the default; the tree is the escape hatch, not a toggle here.
        assert_eq!(
            ix.file_paths(false).unwrap(),
            ["notes/a.md", "paper/main.tex"]
        );
        assert_eq!(ix.file_paths(true).unwrap().len(), 3);
    }

    /// An opened file is searched whatever git ignores, the next refresh too.
    #[test]
    fn an_opened_file_is_never_excluded() {
        let (vault, db) = ignore_fixture();
        let mut ix = open(&db);
        ix.reconcile(vault.path(), |_| {}).unwrap();
        let excluded = ["paper/main.aux".to_string()];
        ix.set_excluded(&excluded).unwrap();
        ix.keep_opened(vault.path(), "paper/main.aux").unwrap();
        assert_eq!(
            hits(&ix, false),
            ["notes/a.md", "paper/main.aux", "paper/main.tex"]
        );
        ix.set_excluded(&excluded).unwrap();
        assert_eq!(hits(&ix, false).len(), 3);
    }

    /// Git reports a wholly ignored tree as one trailing-slash entry, and the note under it must
    /// survive: `walk.rs`'s rule that hiding the user's notes is never right, one layer down.
    #[test]
    fn a_wholly_ignored_directory_hides_everything_under_it_but_the_notes() {
        let (vault, db) = ignore_fixture();
        fs::write(vault.path().join("notes/b.tex"), "zorblat\n").unwrap();
        let mut ix = open(&db);
        ix.reconcile(vault.path(), |_| {}).unwrap();
        ix.set_excluded(&["notes/".to_string()]).unwrap();

        assert_eq!(
            hits(&ix, false),
            ["notes/a.md", "paper/main.aux", "paper/main.tex"],
            "the note under the ignored directory stays, the .tex beside it goes"
        );
        assert_eq!(hits(&ix, true).len(), 4);
    }

    /// New files inside an already-excluded directory must inherit exclusion during indexing;
    /// the unchanged exclusion set will not trigger another [`Index::set_excluded`].
    #[test]
    fn a_file_added_under_an_ignored_directory_is_excluded_as_it_is_indexed() {
        let (vault, db) = ignore_fixture();
        let mut ix = open(&db);
        ix.reconcile(vault.path(), |_| {}).unwrap();
        ix.set_excluded(&["paper/".to_string()]).unwrap();
        assert_eq!(hits(&ix, false), ["notes/a.md"]);

        fs::write(vault.path().join("paper/main.log"), "zorblat\n").unwrap();
        ix.update_file(vault.path(), "paper/main.log").unwrap();
        assert_eq!(
            hits(&ix, false),
            ["notes/a.md"],
            "the new artefact is inside `paper/`, which the set already names"
        );

        // And a directory made under it hands the exclusion on to what lands inside.
        fs::create_dir(vault.path().join("paper/out")).unwrap();
        fs::write(vault.path().join("paper/out/deep.log"), "zorblat\n").unwrap();
        ix.update_file(vault.path(), "paper/out").unwrap();
        ix.update_file(vault.path(), "paper/out/deep.log").unwrap();
        assert_eq!(hits(&ix, false), ["notes/a.md"]);

        // A row already in the index keeps whatever the set last said about it.
        assert_eq!(hits(&ix, true).len(), 5);
    }

    /// A vault with no repository at all: nothing is ignored, so nothing is filtered.
    #[test]
    fn an_empty_ignore_set_filters_nothing() {
        let (vault, db) = ignore_fixture();
        let mut ix = open(&db);
        ix.reconcile(vault.path(), |_| {}).unwrap();

        assert_eq!(hits(&ix, false).len(), 3);
        ix.set_excluded(&["paper/main.aux".to_string()]).unwrap();
        assert_eq!(hits(&ix, false).len(), 2);
        // The set is replaced, not merged: a file that stopped being ignored comes back.
        ix.set_excluded(&[]).unwrap();
        assert_eq!(hits(&ix, false).len(), 3);
    }
}

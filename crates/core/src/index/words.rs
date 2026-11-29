//! A question asked in words rather than as one text, as GNOME's search asks it: a file answers
//! that holds each of its terms anywhere and in any order, where the Search pane finds its text as
//! one ([`Index::search`]).

use super::search::{Needle, fts_term, phrase_hits, windows};
use super::{Index, SearchHit};
use crate::Result;
use crate::walk::FileKind;
use rusqlite::types::Value;
use rusqlite::{OptionalExtension, params_from_iter};

impl Index {
    /// The files holding every one of `terms` anywhere, a word's middle included, in any order,
    /// each folded as [`search`](Self::search) folds its text, at most `limit` of them (user
    /// decision 2026-11-29). Best first: those any term starts a word in, by `bm25` with the title
    /// weighted as `search` weights it, then the rest, smallest first. A file is one row, on the
    /// first term its body holds, or with no line where its title alone holds them all. What git
    /// ignores is left out, a note never.
    ///
    /// The terms go to the indexes as typed, as `search`'s text does, and are folded only to be
    /// checked against a body: the indexes fold by SQLite's own tables.
    pub fn files_holding_all(&self, terms: &[String], limit: usize) -> Result<Vec<SearchHit>> {
        let terms: Vec<&str> = (terms.iter().map(|t| t.trim()))
            .filter(|t| !t.is_empty())
            .collect();
        let needles: Vec<Needle> = terms.iter().map(|t| Needle::new(t)).collect();
        let words: Vec<String> = (terms.iter())
            .filter(|t| t.chars().any(char::is_alphanumeric))
            .map(|t| fts_term(t, true))
            .collect();
        let words = (!words.is_empty()).then(|| Value::Text(words.join(" OR ")));
        // Every three characters of each term that long, which a file holding them all holds.
        let narrow = windows(&terms.join(" ")).map(Value::Text);

        let mut body = self
            .conn
            .prepare_cached("SELECT body FROM notes WHERE file_id = ?1")?;
        let mut out = Vec::new();
        for ranked in [true, false] {
            if out.len() >= limit || terms.is_empty() || (ranked && words.is_none()) {
                break;
            }
            let mut args = vec![Value::Integer(FileKind::Markdown.as_i64())];
            let mut sql = match ranked {
                true => {
                    args.extend(words.clone());
                    "SELECT g.id, g.rel_path, g.title FROM notes_fts JOIN files g
                     ON g.id = notes_fts.rowid WHERE notes_fts MATCH ?2"
                        .to_string()
                }
                false => "SELECT g.id, g.rel_path, g.title FROM files g
                          WHERE g.id IN (SELECT file_id FROM notes)"
                    .to_string(),
            };
            sql.push_str(" AND (g.git_ignored = 0 OR g.kind = ?1)");
            if let Some(narrow) = &narrow {
                args.push(narrow.clone());
                sql.push_str(&format!(
                    " AND g.id IN (SELECT rowid FROM notes_tri WHERE notes_tri MATCH ?{})",
                    args.len()
                ));
            }
            match (ranked, &words) {
                (true, _) => sql.push_str(" ORDER BY bm25(notes_fts, 1.0, 10.0)"),
                (false, Some(words)) => {
                    args.push(words.clone());
                    sql.push_str(&format!(
                        " AND g.id NOT IN (SELECT rowid FROM notes_fts WHERE notes_fts MATCH ?{})
                         ORDER BY g.size",
                        args.len()
                    ));
                }
                (false, None) => sql.push_str(" ORDER BY g.size"),
            }
            let mut st = self.conn.prepare_cached(&sql)?;
            let mut rows = st.query(params_from_iter(args))?;
            while out.len() < limit
                && let Some(row) = rows.next()?
            {
                let (id, rel, title): (i64, String, Option<String>) =
                    (row.get(0)?, row.get(1)?, row.get(2)?);
                let Some(text) = body.query_row([id], |r| r.get::<_, String>(0)).optional()? else {
                    continue;
                };
                let held = |needle: &Needle| {
                    let found = |t: &str| needle.find(t, 0).is_some();
                    found(&text) || title.as_deref().is_some_and(found)
                };
                if !needles.iter().all(held) {
                    continue;
                }
                // On the first term the body holds, found as the check above found it.
                let row = (needles.iter())
                    .find_map(|needle| phrase_hits(&rel, None, &text, needle, 0, 1).pop());
                out.push(SearchHit {
                    title: title.clone(),
                    ..row.unwrap_or(SearchHit {
                        rel_path: rel,
                        title: None,
                        snippet: String::new(),
                        at: None,
                        line: None,
                        page: None,
                        more: 0,
                    })
                });
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn vault() -> (tempfile::TempDir, tempfile::TempDir, Index) {
        let (vault, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        fs::write(
            vault.path().join("a.md"),
            "# Alpha\nThe zebrafish swims\nin the Café's water.\n",
        )
        .unwrap();
        fs::write(vault.path().join("b.md"), "# Beta\nzebrafish again\n").unwrap();
        fs::write(vault.path().join("gamma.md"), "nothing here\n").unwrap();
        let mut ix = Index::open(&db.path().join("i.db")).unwrap();
        ix.reconcile(vault.path(), |_| {}).unwrap();
        (vault, db, ix)
    }

    fn files(ix: &Index, terms: &[&str], limit: usize) -> Vec<String> {
        let terms: Vec<String> = terms.iter().map(|t| t.to_string()).collect();
        let hits = ix.files_holding_all(&terms, limit).unwrap();
        hits.into_iter().map(|hit| hit.rel_path).collect()
    }

    /// Each term anywhere, in any order: a text no file holds as typed is still answered by the
    /// file holding its words, a word's middle and another case or accent included.
    #[test]
    fn a_file_holding_every_term_anywhere_in_any_order_answers() {
        let (_vault, _db, ix) = vault();
        assert_eq!(files(&ix, &["swims", "zebrafish"], 10), ["a.md"]);
        assert_eq!(files(&ix, &["EBRAFI", "cafe"], 10), ["a.md"]);
        assert_eq!(
            files(&ix, &["wims", "ebrafi"], 10),
            ["a.md"],
            "no word starts with either"
        );
        assert_eq!(
            files(&ix, &["zebrafish", "nowhere"], 10),
            Vec::<String>::new()
        );
        let mut both = files(&ix, &["zebrafish"], 10);
        both.sort();
        assert_eq!(both, ["a.md", "b.md"]);
        assert_eq!(files(&ix, &["zebrafish"], 1).len(), 1, "the limit");
    }

    /// A file's row is on the first term its body holds; one whose title alone holds the terms is
    /// a row with no line.
    #[test]
    fn a_row_is_on_the_first_term_the_body_holds() {
        let (_vault, _db, ix) = vault();
        let terms = ["water".to_string(), "alpha".to_string()];
        let hit = &ix.files_holding_all(&terms, 10).unwrap()[0];
        assert_eq!((hit.rel_path.as_str(), hit.line), ("a.md", Some(3)));
        assert_eq!(hit.title.as_deref(), Some("Alpha"));

        let hits = ix.files_holding_all(&["gamma".to_string()], 10).unwrap();
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(
            (hits[0].rel_path.as_str(), hits[0].line),
            ("gamma.md", None)
        );
    }
}

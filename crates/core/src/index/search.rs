//! Full-text and regex search over the indexed bodies, and the pure text functions that cut
//! and mark a snippet the way the FTS tokenizer folds it.

use super::{Index, Match, SearchHit, filter};
use crate::Result;
use crate::path::{FileType, file_type};
use crate::query::{self, Query};
use crate::search::Regex;
use crate::walk::FileKind;
use rusqlite::types::{Type, Value};
use rusqlite::{OptionalExtension, params, params_from_iter};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::OnceLock;

/// Bytes of a matched line [`Index::grep`] keeps before and after the match. A note can hold a
/// single line megabytes long (an embedded data URI), and a sidebar row must not carry all of it.
const CLIP_BEFORE: usize = 40;

const CLIP_AFTER: usize = 200;

/// The trigram index's window: a word shorter than it gives the index nothing to look up.
const MIN_INFIX: usize = 3;

/// Maximum grep rows per file, preventing one file from filling the result list.
pub(super) const PER_FILE: usize = 5;

impl Index {
    /// Search indexed titles and bodies for a query ([`crate::query`]): its text as one, case and
    /// Latin diacritics folded and a space matching any run of whitespace ([`folded_find`]), in
    /// the files its qualifiers leave (user decisions 2026-11-29). A row is one occurrence of it,
    /// with its line and byte range; a PDF's rows are its pages ([`SearchHit::page`]), and a file
    /// whose title alone holds the text is one row quoting the file's start. Directories, conflict
    /// copies, binaries and a PDF whose text is not read yet have no searchable body. A query of
    /// qualifiers alone lists their files, newest first ([`listed`](Self::listed)). A qualifier
    /// that cannot be read is [`crate::Error::Invalid`].
    ///
    /// Exclude ignored non-note files unless `include_ignored`. At most `limit` rows and
    /// [`PER_FILE`] of them a file, the occurrences past that counted onto its last row.
    ///
    /// The files come best first ([`candidates`](Self::candidates)), and their bodies are read in
    /// that order only until the rows are listed.
    pub fn search(
        &self,
        query: &str,
        limit: usize,
        include_ignored: bool,
    ) -> Result<Vec<SearchHit>> {
        self.search_hiding(query, limit, include_ignored, &[])
    }

    /// [`search`](Self::search) as a caller that shows only some files asks it: the links the
    /// `hidden` files write count for no qualifier ([`qualifier_sources`](Self::qualifier_sources)
    /// names those that would).
    pub fn search_hiding(
        &self,
        query: &str,
        limit: usize,
        include_ignored: bool,
        hidden: &[String],
    ) -> Result<Vec<SearchHit>> {
        let q = query::parse(query, &chrono::Local::now())?;
        if q.text.is_empty() {
            return match q.filters.is_empty() {
                true => Ok(Vec::new()),
                false => self.listed(&q, limit, include_ignored, hidden),
            };
        }
        let needle = Needle::new(&q.text);
        let mut out: Vec<SearchHit> = Vec::new();
        self.candidates(
            &q,
            include_ignored,
            hidden,
            &|_| true,
            &mut |rel, title, body| {
                let room = limit.saturating_sub(out.len());
                if room == 0 {
                    return false;
                }
                let rows = phrase_hits(rel, title, body, &needle, 0, room.min(PER_FILE));
                if !rows.is_empty() {
                    out.extend(rows);
                } else if title.is_some_and(|t| needle.find(t, 0).is_some()) {
                    out.push(SearchHit {
                        rel_path: rel.to_string(),
                        title: title.map(str::to_string),
                        snippet: head(body),
                        at: None,
                        line: None,
                        page: None,
                        more: 0,
                    });
                }
                out.len() < limit
            },
        )?;
        Ok(out)
    }

    /// The files holding any of `words`, each matched as the start of a word, best first by
    /// `bm25` with the title weighted as [`search`](Self::search) weights it, at most `limit`:
    /// one row per file, `(rel_path, title)`, for a question asked in words rather than as a
    /// phrase. What git ignores is left out, a note never.
    pub fn rank_files(
        &self,
        words: &[String],
        limit: usize,
    ) -> Result<Vec<(String, Option<String>)>> {
        let q: Vec<String> = words
            .iter()
            .filter(|w| !w.trim().is_empty())
            .map(|w| fts_term(w, true))
            .collect();
        if q.is_empty() {
            return Ok(Vec::new());
        }
        let mut st = self.conn.prepare_cached(
            "SELECT f.rel_path, f.title FROM notes_fts JOIN files f ON f.id = notes_fts.rowid
             WHERE notes_fts MATCH ?1 AND (f.git_ignored = 0 OR f.kind = ?2)
             ORDER BY bm25(notes_fts, 1.0, 10.0) LIMIT ?3",
        )?;
        let rows = st.query_map(
            params![q.join(" OR "), FileKind::Markdown.as_i64(), limit as i64],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The files `query` answers, best first as [`search`](Self::search) ranks them, each once and
    /// with no row made for it, and no cap: what the Graph tab's find bar keeps of the graph. With
    /// `within`, only those of these files, in the same order, and only their bodies read. A query
    /// of qualifiers alone lists their files newest first. What git ignores is left out, a note
    /// never.
    pub fn search_files(&self, query: &str, within: Option<&[String]>) -> Result<Vec<String>> {
        let q = query::parse(query, &chrono::Local::now())?;
        let within: Option<HashSet<&str>> = within.map(|w| w.iter().map(String::as_str).collect());
        let wanted = |rel: &str| within.as_ref().is_none_or(|w| w.contains(rel));
        if q.text.is_empty() {
            if q.filters.is_empty() {
                return Ok(Vec::new());
            }
            let rows = self.listed(&q, EVERY, false, &[])?;
            return Ok(rows
                .into_iter()
                .map(|h| h.rel_path)
                .filter(|r| wanted(r))
                .collect());
        }
        let needle = Needle::new(&q.text);
        let mut out = Vec::new();
        self.candidates(&q, false, &[], &wanted, &mut |rel, title, body| {
            if [Some(body), title]
                .into_iter()
                .flatten()
                .any(|t| needle.find(t, 0).is_some())
            {
                out.push(rel.to_string());
            }
            true
        })?;
        Ok(out)
    }

    /// The files that may hold `q`'s text, among those its qualifiers leave, best first, each
    /// handed to `each` with its title and body until `each` returns false; `wanted` says before a
    /// body is read whether a file is asked about at all. `each` is what tells whether the text is
    /// in it.
    ///
    /// First the files the prefix index finds the text's words in as one phrase, its last word as
    /// the start of one ([`ranked_sql`]): an exact title first, then `bm25` with the title weighted
    /// 10 and the body 1. Then the rest, those the text starts mid-word in or holds no word of, by
    /// a title holding it and then by size, smallest first: the files holding every three
    /// characters of each of its words where one is that long ([`windows`]), and every body where
    /// none is, a text that short being in most files, which the list fills from the first few
    /// of; the prefix index narrows them to those holding the text past its first word as a
    /// phrase. Neither half is capped, so a common text costs the ranking of every file holding
    /// its words and a rare one the reading of every candidate.
    fn candidates(
        &self,
        q: &Query,
        include_ignored: bool,
        hidden: &[String],
        wanted: &dyn Fn(&str) -> bool,
        each: &mut dyn FnMut(&str, Option<&str>, &str) -> bool,
    ) -> Result<()> {
        let mut body = self
            .conn
            .prepare_cached("SELECT body FROM notes WHERE file_id = ?1")?;
        let mut visit = |row: &rusqlite::Row<'_>| -> Result<bool> {
            let rel: String = row.get(1)?;
            if !wanted(&rel) {
                return Ok(true);
            }
            let title: Option<String> = row.get(2)?;
            let id: i64 = row.get(0)?;
            // Read where SQLite holds it, with no copy made: copying took a fifth of the time
            // reading every body `a` ranks took (generated vault, 2026-11-29).
            let asked = body.query_row([id], |r| {
                let text = r.get_ref(0)?.as_str().map_err(|e| {
                    rusqlite::Error::FromSqlConversionFailure(0, Type::Text, Box::new(e))
                })?;
                Ok(each(&rel, title.as_deref(), text))
            });
            Ok(asked.optional()?.unwrap_or(true))
        };
        let shown = |args: &mut Vec<Value>| {
            let all = bind(args, Value::Integer(include_ignored.into()));
            let note = bind(args, Value::Integer(FileKind::Markdown.as_i64()));
            format!("({all} OR g.git_ignored = 0 OR g.kind = {note})")
        };
        let phrase = q
            .text
            .chars()
            .any(char::is_alphanumeric)
            .then(|| fts_term(&q.text, true));
        if let Some(phrase) = &phrase {
            let mut args = vec![Value::Text(phrase.clone()), Value::Text(q.text.clone())];
            let shown = shown(&mut args);
            let (filter, values) = filter::sql(&q.filters, hidden, "g", args.len() + 1);
            args.extend(values);
            let mut st = self.conn.prepare_cached(&ranked_sql(&shown, &filter))?;
            let mut rows = st.query(params_from_iter(args))?;
            while let Some(row) = rows.next()? {
                if !visit(row)? {
                    return Ok(());
                }
            }
        }
        // A text that opens with punctuation starts a word wherever a file holds it, so the first
        // half has listed every such file already.
        if phrase.is_some() && q.text.starts_with(|c: char| c.is_ascii_punctuation()) {
            return Ok(());
        }
        let mut args = Vec::new();
        let from = match windows(&q.text) {
            Some(w) => {
                let w = bind(&mut args, Value::Text(w));
                format!("notes_tri t JOIN files g ON g.id = t.rowid WHERE notes_tri MATCH {w}")
            }
            None => "files g WHERE g.id IN (SELECT file_id FROM notes)".to_string(),
        };
        let ranked = match phrase {
            Some(phrase) => format!(
                " AND g.id NOT IN (SELECT rowid FROM notes_fts WHERE notes_fts MATCH {})",
                bind(&mut args, Value::Text(phrase))
            ),
            None => String::new(),
        };
        // What follows the text's first word starts a word wherever a file holds the text, so a
        // file the text starts mid-word in holds that as a phrase the prefix index answers.
        let rest = (q.text.split_once(' ').map(|(_, rest)| rest))
            .filter(|rest| rest.chars().any(char::is_alphanumeric));
        let whole = match rest {
            Some(rest) => format!(
                " AND g.id IN (SELECT rowid FROM notes_fts WHERE notes_fts MATCH {})",
                bind(&mut args, Value::Text(fts_term(rest, true)))
            ),
            None => String::new(),
        };
        let title = bind(&mut args, Value::Text(fold(&q.text)));
        let shown = shown(&mut args);
        let (filter, values) = filter::sql(&q.filters, hidden, "g", args.len() + 1);
        args.extend(values);
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT g.id, g.rel_path, g.title FROM {from} AND {shown}{ranked}{whole}{filter}
             ORDER BY holds(ifnull(g.title, ''), {title}) DESC, g.size"
        ))?;
        let mut rows = st.query(params_from_iter(args))?;
        while let Some(row) = rows.next()? {
            if !visit(row)? {
                return Ok(());
            }
        }
        Ok(())
    }

    /// A query of qualifiers alone: the files they leave, newest first, at most `limit`, one
    /// row each with no snippet and no place in the file. Every kind of file but a folder and a
    /// conflict copy, and what git ignores only as [`search`](Self::search) takes it.
    fn listed(
        &self,
        q: &Query,
        limit: usize,
        include_ignored: bool,
        hidden: &[String],
    ) -> Result<Vec<SearchHit>> {
        let (filter, values) = filter::sql(&q.filters, hidden, "f", 4);
        let kinds = [FileKind::Markdown, FileKind::Pdf, FileKind::Other].map(|k| k.as_i64());
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT f.rel_path, f.title FROM files f
             WHERE f.kind IN ({}, {}, {}) AND (?1 OR f.git_ignored = 0 OR f.kind = ?2){filter}
             ORDER BY f.mtime_ns DESC LIMIT ?3",
            kinds[0], kinds[1], kinds[2]
        ))?;
        let mut args = vec![
            Value::Integer(include_ignored.into()),
            Value::Integer(FileKind::Markdown.as_i64()),
            Value::Integer(limit as i64),
        ];
        args.extend(values);
        let rows = st.query_map(params_from_iter(args), |r| {
            Ok(SearchHit {
                rel_path: r.get(0)?,
                title: r.get(1)?,
                snippet: String::new(),
                at: None,
                line: None,
                page: None,
                more: 0,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// List up to `limit` regex matches in `rel_path` order and count all matches, including
    /// those omitted, that Replace All would rewrite: a PDF's rows are listed, one a page, and
    /// never counted. [`grep_paths`](Self::grep_paths) visits the same bodies for Replace All.
    ///
    /// Bodies stream from the index without disk reads or materialising the vault. Ignored-file
    /// handling matches [`search`](Self::search), always retaining markdown notes.
    pub fn grep(
        &self,
        re: &Regex,
        limit: usize,
        include_ignored: bool,
    ) -> Result<(Vec<Match>, usize)> {
        let mut st = self.conn.prepare_cached(GREP_SQL)?;
        let mut rows = st.query(params![include_ignored, FileKind::Markdown.as_i64()])?;
        let (mut out, mut total) = (Vec::new(), 0usize);
        while let Some(row) = rows.next()? {
            let body: String = row.get(2)?;
            // Tested before the other columns are fetched: most notes do not match, and their
            // path and title would be allocated for nothing.
            if !re.is_match(&body) {
                continue;
            }
            let (rel_path, title): (String, Option<String>) = (row.get(0)?, row.get(1)?);
            let mut listed = 0;
            let counted = match row.get::<_, i64>(3)? == FileKind::Pdf.as_i64() {
                true => &mut listed,
                false => &mut total,
            };
            Self::matches_in(
                &rel_path,
                title.as_deref(),
                &body,
                re,
                limit,
                &mut out,
                counted,
            );
        }
        Ok((out, total))
    }

    /// Append matches from one supplied body to `out` and count them in `total`, without reading
    /// disk or the index. This also supports unindexed files.
    ///
    /// `limit` caps the combined output; `total` continues counting. [`PER_FILE`] leaves room
    /// for other files, with omitted matches recorded in [`Match::more`] on the last listed row.
    pub fn matches_in(
        rel: &str,
        title: Option<&str>,
        body: &str,
        re: &Regex,
        limit: usize,
        out: &mut Vec<Match>,
        total: &mut usize,
    ) {
        let cap = limit.saturating_sub(out.len()).min(PER_FILE);
        let (rows, found) = Self::matches_from(rel, title, body, re, 0, cap);
        *total += found;
        out.extend(rows);
    }

    /// The matches of `re` in one body that start at byte `from` or later: at most `cap` rows,
    /// the rest counted into the last one's [`Match::more`], and how many there are in all.
    /// [`matches_in`](Self::matches_in) lists a file's first few through it, and the sidebar the
    /// rest once the reader opens that file's "+N more" row.
    ///
    /// The regex still runs from the top of the body, so `^` and `\b` read the text before `from`
    /// as the first pass did and the matches are the ones it counted.
    ///
    /// A PDF's body is matched a page at a time: its first match on a page is the page's row, the
    /// rest of that page counts for nothing, and a `from` inside a page goes on from the next.
    pub fn matches_from(
        rel: &str,
        title: Option<&str>,
        body: &str,
        re: &Regex,
        from: usize,
        cap: usize,
    ) -> (Vec<Match>, usize) {
        // `find_iter` walks forward, so the line number follows it instead of being counted
        // from the start of the note for every hit.
        let pdf = file_type(rel) == FileType::Pdf;
        let from = match pdf && from > 0 {
            true => next_page(body, from),
            false => from,
        };
        let mut lines = Lines::new(body, pdf);
        let (mut out, mut total): (Vec<Match>, usize) = (Vec::new(), 0);
        let mut page = None;
        for m in re.find_iter(body).skip_while(|m| m.start() < from) {
            if pdf {
                lines.advance(m.start());
                if page.replace(lines.page) == Some(lines.page) {
                    continue;
                }
            }
            total += 1;
            if out.len() >= cap {
                if let Some(last) = out.last_mut() {
                    last.more += 1;
                }
                continue;
            }
            let (line, line_text, range) = lines.at(m.start(), m.end());
            out.push(Match {
                rel_path: rel.to_string(),
                title: title.map(str::to_string),
                line,
                line_text,
                range,
                offset: m.start(),
                page: pdf.then_some(lines.page),
                more: 0,
            });
        }
        (out, total)
    }

    /// [`matches_from`](Self::matches_from) for the rows [`search`](Self::search) lists: the
    /// query's occurrences in one body from byte `from` on, one row each, at most `cap` and the
    /// rest counted onto the last. Its text is folded as `search` folds it, so the rows go on
    /// where that file's listed ones stopped.
    pub fn phrase_hits_from(
        rel: &str,
        body: &str,
        query: &str,
        from: usize,
        cap: usize,
    ) -> Vec<SearchHit> {
        let needle = Needle::new(&query::free_text(query));
        phrase_hits(rel, None, body, &needle, from, cap)
    }

    /// The files whose indexed body matches at all, in `rel_path` order: the bodies
    /// [`grep`](Self::grep) reads under the same `include_ignored`, so a Replace All rewrites
    /// exactly what that count promised, which leaves the PDFs out. Uncapped on purpose: a global
    /// replace has to visit every file, not only the ones the sidebar had room to list.
    pub fn grep_paths(&self, re: &Regex, include_ignored: bool) -> Result<Vec<String>> {
        let mut st = self.conn.prepare_cached(GREP_SQL)?;
        let mut rows = st.query(params![include_ignored, FileKind::Markdown.as_i64()])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            if row.get::<_, i64>(3)? == FileKind::Pdf.as_i64() {
                continue;
            }
            let body: String = row.get(2)?;
            if re.is_match(&body) {
                out.push(row.get(0)?);
            }
        }
        Ok(out)
    }
}

/// [`Index::candidates`]' first half: the files the prefix index finds the text's words in as one
/// phrase (`?1`), an exact title (`?2`) first and then `bm25`, `shown` leaving out what git
/// ignores and `filter` narrowing them (`filter::sql` on `g`).
///
/// The files are ranked once and their bodies then read by key. A second `MATCH` beside
/// `rowid IN (…)` ran the full-text query again for each ranked file, and `quantum circuit noise`
/// took 396 ms that way against 29 ms (generated vault, 2026-11-05).
fn ranked_sql(shown: &str, filter: &str) -> String {
    format!(
        "SELECT g.id, g.rel_path, g.title FROM notes_fts JOIN files g ON g.id = notes_fts.rowid
         WHERE notes_fts MATCH ?1 AND {shown}{filter}
         ORDER BY lower(ifnull(g.title, '')) = lower(?2) DESC, bm25(notes_fts, 1.0, 10.0)"
    )
}

/// `value` as the next of a statement's `args`, and the parameter that names it.
fn bind(args: &mut Vec<Value>, value: Value) -> String {
    args.push(value);
    format!("?{}", args.len())
}

/// The `notes_tri` query a file holding `text` answers: every three characters of each of its
/// words that has as many, quoted and ANDed, so whatever whitespace the file writes between the
/// words it still answers, as [`folded_find`] reads a space. `None` where no word is that long.
pub(super) fn windows(text: &str) -> Option<String> {
    let windows: Vec<String> = text
        .split_whitespace()
        .flat_map(|word| {
            let chars: Vec<char> = word.chars().collect();
            let windows: Vec<String> = chars
                .windows(MIN_INFIX)
                .map(|w| format!("\"{}\"", String::from_iter(w).replace('"', "\"\"")))
                .collect();
            windows
        })
        .collect();
    (!windows.is_empty()).then(|| windows.join(" AND "))
}

/// No cap on how many files a query lists: SQLite reads a `LIMIT` of `i64::MAX` as none.
const EVERY: usize = i64::MAX as usize;

/// Every indexed path, title and text, for the sidebar's regex scan. Ordered so a capped list
/// and an uncapped one agree on which matches they drop.
///
/// `?1` drops the git-ignored exclusion, `?2` is [`FileKind::Markdown`] — the escape that keeps a
/// note in the results whatever ignores it.
const GREP_SQL: &str = "SELECT f.rel_path, f.title, n.body, f.kind
     FROM notes n JOIN files f ON f.id = n.file_id
     WHERE ?1 OR f.git_ignored = 0 OR f.kind = ?2
     ORDER BY f.rel_path";

/// A walk down a body's matches, handing each one the line it starts on. Both searches walk their
/// matches forward, so the line number follows the walk instead of being counted from the top of
/// the note for every one of them.
///
/// In a PDF's body a form feed ends a page as well as a line, and the line is counted on its page.
struct Lines<'a> {
    body: &'a str,
    pdf: bool,
    /// How far the line counter has read. Matches arrive in order, so it never reads twice.
    cursor: usize,
    line: u32,
    line_start: usize,
    /// The 1-based page the cursor is on, in a PDF's body.
    page: u32,
}

impl<'a> Lines<'a> {
    fn new(body: &'a str, pdf: bool) -> Self {
        Self {
            body,
            pdf,
            cursor: 0,
            line: 1,
            line_start: 0,
            page: 1,
        }
    }

    /// The 1-based line the match at `start..end` begins on, that line clipped to what a sidebar
    /// row can show, and where the match sits in the clipped text. A match running past the end
    /// of its line — a phrase the note wrote across two — is marked to the end of the line, and
    /// one that starts in the `\r\n` the row trims is an empty mark at its end.
    fn at(&mut self, start: usize, end: usize) -> (u32, String, Range<usize>) {
        self.advance(start);
        let rest = &self.body[self.line_start..];
        let stop = match self.pdf {
            true => rest.find(['\n', '\x0c']),
            false => rest.find('\n'),
        };
        let line_text = rest[..stop.unwrap_or(rest.len())].trim_end_matches('\r');
        let from = (start - self.line_start).min(line_text.len());
        let to = (end - self.line_start).min(line_text.len());
        let (text, range) = clip(line_text, from..to);
        (self.line, text, range)
    }

    /// Read on to byte `start`, counting the lines and pages passed.
    fn advance(&mut self, start: usize) {
        while self.cursor < start {
            match self.body.as_bytes()[self.cursor] {
                b'\n' => {
                    self.line += 1;
                    self.line_start = self.cursor + 1;
                }
                b'\x0c' if self.pdf => {
                    (self.line, self.page) = (1, self.page + 1);
                    self.line_start = self.cursor + 1;
                }
                _ => {}
            }
            self.cursor += 1;
        }
    }
}

/// Every occurrence of `needle` in `body` from byte `from` on as a hit of its own: the
/// line it sits on, clipped the way an exact search clips one, with that occurrence marked in it.
/// At most `cap` rows, the occurrences past that counted onto the last row. Empty where the body
/// holds none, and the caller keeps a row for a title that holds it then.
///
/// A PDF's rows are its pages: the first occurrence on a page is its row, the next row is on a
/// later page, and a `from` inside a page goes on from the next.
pub(super) fn phrase_hits(
    rel: &str,
    title: Option<&str>,
    body: &str,
    needle: &Needle,
    from: usize,
    cap: usize,
) -> Vec<SearchHit> {
    let mut out: Vec<SearchHit> = Vec::new();
    let pdf = file_type(rel) == FileType::Pdf;
    let mut lines = Lines::new(body, pdf);
    // A place read off an earlier copy of the file may be past its end or inside a character.
    let mut from = from.min(body.len());
    while !body.is_char_boundary(from) {
        from += 1;
    }
    if pdf && from > 0 {
        from = next_page(body, from);
    }
    // A zero-length match would never advance, so an empty query lists nothing rather than looping.
    while let Some((start, len)) = needle.find(body, from).filter(|&(_, len)| len > 0) {
        from = match pdf {
            true => next_page(body, start),
            false => start + len,
        };
        if out.len() >= cap {
            if let Some(last) = out.last_mut() {
                last.more += 1;
            }
            continue;
        }
        let (line, text, range) = lines.at(start, start + len);
        out.push(SearchHit {
            rel_path: rel.to_string(),
            title: title.map(str::to_string),
            // The guillemets the UI turns into bold, around this occurrence and not around every
            // one on the line: two matches on one line are two rows, and each says which it is.
            snippet: format!(
                "{}«{}»{}",
                &text[..range.start],
                &text[range.clone()],
                &text[range.end..]
            ),
            at: Some(start..start + len),
            line: (!pdf).then_some(line),
            page: pdf.then_some(lines.page),
            more: 0,
        });
    }
    out
}

/// Where the page after the one holding byte `at` of a PDF's body starts, or the body's end.
fn next_page(body: &str, at: usize) -> usize {
    body[at..].find('\x0c').map_or(body.len(), |i| at + i + 1)
}

/// The slice of a matched line worth putting in a sidebar row, and where the match sits in it.
/// An elided end is marked with an ellipsis, so a clipped line does not read as the whole line.
fn clip(line: &str, range: Range<usize>) -> (String, Range<usize>) {
    let mut start = range.start.saturating_sub(CLIP_BEFORE);
    while start > 0 && !line.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = range.end.saturating_add(CLIP_AFTER).min(line.len());
    while end < line.len() && !line.is_char_boundary(end) {
        end += 1;
    }
    let lead = match start {
        0 => "",
        _ => "…",
    };
    let tail = match end < line.len() {
        true => "…",
        false => "",
    };
    let text = format!("{lead}{}{tail}", &line[start..end]);
    // `start` is never past the match, so the shift back onto the clipped text cannot underflow.
    let at = |i: usize| i - start + lead.len();
    (text, at(range.start)..at(range.end))
}

/// How much of a file the row of a hit on its title alone quotes.
const SNIPPET_CHARS: usize = 240;

/// U+00C0..U+017F (Latin-1 Supplement and Latin Extended-A) folded to their unaccented ASCII
/// base, in code-point order; `_` means the character keeps itself, because nothing in ASCII
/// stands for it (æ, ð, ø, ß, ł and the two multiplication signs). Generated from Unicode NFD by
/// dropping the combining marks, which is what `remove_diacritics=2` does.
const LATIN_BASE: &[u8; 192] = b"aaaaaa_ceeeeiiii_nooooo__uuuuy__aaaaaa_ceeeeiiii_nooooo__uuuuy_y\
                                 aaaaaaccccccccdd__eeeeeeeeeegggggggghh__iiiiiiiii___jjkk_llllll_\
                                 ___nnnnnn___oooooo__rrrrrrsssssssstttt__uuuuuuuuuuuuwwyyyzzzzzz_";

/// Fold a character as search matches it: lowercase, and Latin diacritics removed.
///
/// Approximates SQLite's unexposed `unicode61 remove_diacritics 2` table for Latin ranges, using
/// lowercase elsewhere.
fn fold_char(c: char) -> char {
    let c = c.to_lowercase().next().unwrap_or(c);
    match u32::from(c).checked_sub(0xC0).map(|i| i as usize) {
        Some(i) if i < LATIN_BASE.len() && LATIN_BASE[i] != b'_' => char::from(LATIN_BASE[i]),
        _ => c,
    }
}

pub(crate) fn fold(s: &str) -> String {
    s.chars().map(fold_char).collect()
}

/// How many bytes of `hay` the folded `needle` matches at its start, or `None` if it does not.
/// `needle` is folded already; folding `hay` lazily is what keeps the byte offsets those of the
/// original text, which a fold that shortens `café` to `cafe` would otherwise lose.
///
/// A space in `needle` matches any run of whitespace, so a text a note wrapped across two lines is
/// still found there, as the prefix index finds it, its tokens adjacent whatever separates them.
fn folded_prefix(hay: &str, needle: &str) -> Option<usize> {
    let mut hay = hay.chars().peekable();
    let mut used = 0;
    for w in needle.chars() {
        if w == ' ' {
            let before = used;
            while hay.peek().is_some_and(|c| c.is_whitespace()) {
                used += hay.next().expect("peeked").len_utf8();
            }
            if used == before {
                return None;
            }
            continue;
        }
        let c = hay.next()?;
        if fold_char(c) != w {
            return None;
        }
        used += c.len_utf8();
    }
    Some(used)
}

/// First folded match in `hay`, as its byte offset and source-byte length. Folding and
/// whitespace runs can change length relative to `needle`. An ASCII first-character check avoids
/// full folding at most positions.
pub(super) fn folded_find(hay: &str, needle: &str) -> Option<(usize, usize)> {
    let first = needle.chars().next().filter(|&w| w != ' ');
    hay.char_indices()
        .filter(|&(_, c)| first.is_none_or(|w| !c.is_ascii() || c.to_ascii_lowercase() == w))
        .find_map(|(i, _)| folded_prefix(&hay[i..], needle).map(|n| (i, n)))
}

/// Whether `hay` holds the folded `needle`, as [`folded_find`] finds it.
pub(super) fn holds(hay: &str, needle: &str) -> bool {
    folded_find(hay, needle).is_some()
}

/// A query's text, folded, as the bodies it is looked for in find it: what [`folded_find`]
/// finds, found at the regex crate's speed. `folded_find` reads a body a character at a time
/// and folds each; a regex whose every character is the class of those folding to it skips to
/// the places an occurrence may start, as an exact search does. `zq`, which no body of the
/// generated vault holds, took 200 ms to look for in all of them where folding took 515 ms
/// (AMCOMP release, 2026-11-29); the first needle of a process takes 11 ms more, folding every
/// character once ([`folding_to`]).
pub(super) struct Needle {
    /// The text as [`fold`] folds it.
    text: String,
    /// Where an occurrence may start: each character of `text` as the characters that fold to
    /// it, a space as a run of whitespace. `None` for a text too long for the regex crate's size
    /// limit, which is then found as `folded_find` finds it.
    starts: Option<Regex>,
}

impl Needle {
    pub(super) fn new(text: &str) -> Needle {
        let text = fold(text);
        let mut pattern = String::new();
        for w in text.chars() {
            if w == ' ' {
                pattern.push_str(r"\s+");
                continue;
            }
            let chars: Vec<String> = (folding_to(w).iter())
                .map(|c| regex::escape(&c.to_string()))
                .collect();
            pattern.push_str(&format!("(?:{})", chars.join("|")));
        }
        // Every character is escaped, so only the size limit can refuse the pattern.
        let starts = Regex::new(&pattern).ok();
        Needle { text, starts }
    }

    /// The first occurrence at byte `from` or after, its start and its length in bytes, as
    /// [`folded_find`] finds it in `hay[from..]`. Where the regex starts a match, the occurrence
    /// is read again by [`folded_prefix`], so the regex only says where to look.
    pub(super) fn find(&self, hay: &str, from: usize) -> Option<(usize, usize)> {
        let Some(starts) = &self.starts else {
            let found = folded_find(&hay[from..], &self.text);
            return found.map(|(at, len)| (from + at, len));
        };
        let mut from = from;
        while let Some(m) = starts.find_at(hay, from) {
            let at = m.start();
            if let Some(len) = folded_prefix(&hay[at..], &self.text) {
                return Some((at, len));
            }
            from = at + hay[at..].chars().next().map_or(1, char::len_utf8);
        }
        None
    }
}

/// `w` and every character [`fold_char`] folds to it, found once by folding every character.
fn folding_to(w: char) -> Vec<char> {
    static FOLDED: OnceLock<HashMap<char, Vec<char>>> = OnceLock::new();
    let folded = FOLDED.get_or_init(|| {
        let mut folded: HashMap<char, Vec<char>> = HashMap::new();
        for c in (0..=char::MAX as u32).filter_map(char::from_u32) {
            let to = fold_char(c);
            if to != c {
                folded.entry(to).or_default().push(c);
            }
        }
        folded
    });
    let mut out = vec![w];
    out.extend(folded.get(&w).into_iter().flatten());
    out
}

/// The start of a body, as much as a row quotes, for a file whose title alone holds the text: an
/// elided end is marked with an ellipsis.
fn head(body: &str) -> String {
    let mut chars = body.chars();
    let mut out: String = chars.by_ref().take(SNIPPET_CHARS).collect();
    if chars.next().is_some() {
        out.push('…');
    }
    out
}

/// `text` as one FTS5 phrase, `*` after it for a prefix.
pub(super) fn fts_term(text: &str, prefix: bool) -> String {
    let star = if prefix { "*" } else { "" };
    format!("\"{}\"{star}", text.replace('"', "\"\""))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::Change;
    use crate::index::testing::{fixture, open};
    use std::fs;

    /// Any of the words finds a file, each as the start of a word, and one row per file.
    #[test]
    fn rank_files_finds_any_word_once_per_file() {
        let (vault, db) = fixture();
        let mut ix = open(&db);
        ix.reconcile(vault.path(), |_| {}).unwrap();

        let words = |w: &[&str]| w.iter().map(|w| w.to_string()).collect::<Vec<_>>();
        assert_eq!(
            ix.rank_files(&words(&["ferr"]), 10).unwrap(),
            [("sub/Beta.md".to_string(), Some("Beta".to_string()))]
        );
        let both = ix
            .rank_files(&words(&["ferris", "alpha", "body"]), 10)
            .unwrap();
        let mut paths: Vec<&str> = both.iter().map(|(p, _)| p.as_str()).collect();
        paths.sort();
        assert_eq!(paths, ["a.md", "sub/Beta.md"]);
        assert!(ix.rank_files(&words(&[" "]), 10).unwrap().is_empty());
    }

    #[test]
    fn fts_search_finds_note_bodies() {
        let (vault, db) = fixture();
        let mut ix = open(&db);
        ix.reconcile(vault.path(), |_| {}).unwrap();

        let hits = ix.search("ferris", 10, false).unwrap();
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(hits[0].rel_path, "sub/Beta.md");
        assert!(hits[0].snippet.contains("ferris"), "{:?}", hits[0].snippet);

        // Conflicts are stored but never searchable.
        assert!(ix.search("conflicted", 10, false).unwrap().is_empty());
        // Garbage in must not be a SQL/FTS syntax error.
        assert!(
            ix.search("\"unbalanced AND *", 10, false)
                .unwrap()
                .is_empty()
        );
        assert!(ix.search("", 10, false).unwrap().is_empty());
    }

    /// The query's text is found as one, whatever case and accents the file writes it in and
    /// whatever whitespace it puts between its words.
    #[test]
    fn the_text_is_found_whole_case_accents_and_line_breaks_aside() {
        let phrase = fold("Ferris the crab");
        assert_eq!(
            folded_find("a FERRIS THE CRAB here", &phrase),
            Some((2, 15))
        );
        // Its words on their own are not the text.
        assert_eq!(folded_find("a crab, and Ferris too", &phrase), None);
        // A text the note wrapped across two lines is found where it is.
        assert_eq!(
            folded_find("a ferris\nthe  crab here", &phrase),
            Some((2, 16))
        );
        assert_eq!(
            folded_find("un café au coin", &fold("cafe au")),
            Some((3, 8))
        );
        assert_eq!(folded_find("ÄHNLICH", &fold("ahnlich")), Some((0, 8)));
    }

    /// The regex a text is looked for by finds what [`folded_find`] finds, from every place in a
    /// text full of what folding tells apart: accents inside and outside the Latin ranges it
    /// folds, letters whose lowercase is no simple case fold of theirs (`İ`, the Kelvin and
    /// Ångström signs, `ẞ`, `ſ`), runs of every kind of whitespace, and punctuation.
    #[test]
    fn a_needle_finds_what_folding_finds() {
        let hay = "İstanbul KELVIN \u{212a}elvin \u{212b} Ångström Straße STRASSE ẞ ſ s ș ț ǎ Ố \
                   a\u{2003}b a\r\nb a\t\tb a  b ab café CAFÉ cafe\u{301} 50% [[x]] -- -> end";
        let texts = [
            "i",
            "k",
            "kelvin",
            "a",
            "s",
            "ss",
            "ß",
            "cafe",
            "café",
            "a b",
            "50%",
            "[[x",
            "-",
            "->",
            "e",
            "o",
            "istanbul",
            "strasse",
            "Ångström",
            "end",
        ];
        for text in texts {
            let needle = Needle::new(text);
            let folded = fold(text);
            for from in (0..=hay.len()).filter(|&i| hay.is_char_boundary(i)) {
                let want = folded_find(&hay[from..], &folded).map(|(at, len)| (from + at, len));
                assert_eq!(needle.find(hay, from), want, "{text:?} from {from}");
            }
        }
    }

    /// Every character folding takes to a letter or a digit is found by it: among all the
    /// characters below U+3000, a letter's or a digit's occurrences are the ones folding finds.
    #[test]
    fn every_character_folding_to_a_letter_is_found_by_it() {
        let hay: String = (0..0x3000u32)
            .filter_map(char::from_u32)
            .filter(|c| !c.is_whitespace())
            .collect();
        let all = |find: &dyn Fn(usize) -> Option<(usize, usize)>| {
            let (mut at, mut out) = (0, Vec::new());
            while let Some((start, len)) = find(at) {
                out.push(start);
                at = start + len.max(1);
            }
            out
        };
        for w in ('a'..='z').chain('0'..='9') {
            let needle = Needle::new(&w.to_string());
            let found = all(&|at| needle.find(&hay, at));
            let folded = all(&|at| {
                folded_find(&hay[at..], &w.to_string()).map(|(start, len)| (at + start, len))
            });
            assert!(!found.is_empty());
            assert_eq!(found, folded, "{w}");
        }
    }

    /// A space in the text is any run of whitespace, of every kind there is (all below U+3100),
    /// and nothing else.
    #[test]
    fn a_needles_space_is_any_run_of_whitespace() {
        let needle = Needle::new("a b");
        for ws in (0..0x3100).filter_map(char::from_u32) {
            let hay = format!("a{ws}b a{ws}{ws}b");
            let want = folded_find(&hay, "a b");
            assert_eq!(needle.find(&hay, 0), want, "{:?}", ws);
            assert_eq!(want.is_some(), ws.is_whitespace(), "{:?}", ws);
        }
    }

    /// A text too long for a regex is still found, as folding finds it.
    #[test]
    fn a_text_past_the_regex_size_limit_is_still_found() {
        let text = "ab".repeat(50_000);
        let needle = Needle::new(&text);
        assert!(needle.starts.is_none(), "the regex took it");
        let hay = format!("x {} y", text.to_uppercase());
        assert_eq!(needle.find(&hay, 0), Some((2, text.len())));
    }

    /// The query is one text (user decision 2026-11-29): a note holding its words apart is no
    /// answer, one that wraps it across a line break is.
    #[test]
    fn a_query_is_one_text_found_as_it_is_typed() {
        let vault = tempfile::tempdir().unwrap();
        fs::write(
            vault.path().join("shortcuts.md"),
            "# Shortcuts\nUse Toggle Split View to open a second pane.\n",
        )
        .unwrap();
        fs::write(
            vault.path().join("scattered.md"),
            "# Notes\nToggle the sidebar. Split the day in two. A view of the lake.\n",
        )
        .unwrap();
        fs::write(
            vault.path().join("wrapped.md"),
            "# Wrapped\nfirst Toggle Split\nView here\n",
        )
        .unwrap();
        let db = tempfile::tempdir().unwrap();
        let mut ix = open(&db);
        ix.reconcile(vault.path(), |_| {}).unwrap();

        let hits = ix.search("toggle split vie", 10, false).unwrap();
        let mut found = files(&hits);
        found.sort();
        assert_eq!(found, ["shortcuts.md", "wrapped.md"], "{hits:?}");
        let row = hits.iter().find(|h| h.rel_path == "shortcuts.md").unwrap();
        assert_eq!(
            row.snippet,
            "Use «Toggle Split Vie»w to open a second pane."
        );
        // The hit opens where the text is, not at the top of the note.
        let body = fs::read_to_string(vault.path().join("shortcuts.md")).unwrap();
        assert_eq!(&body[row.at.clone().unwrap()], "Toggle Split Vie");

        // A quote around it changes nothing, and the words in another order are another text.
        assert_eq!(ix.search("\"Toggle Split Vie", 10, false).unwrap().len(), 2);
        assert!(ix.search("vie split Toggle", 10, false).unwrap().is_empty());
        // A one-word query is what it always was.
        assert_eq!(ix.search("split", 10, false).unwrap().len(), 3);
    }

    #[test]
    fn folding_is_lower_case_without_the_latin_diacritics() {
        assert_eq!(fold("Café ÎLE Straße łódź"), "cafe ile straße łodz");
        // One character in, one out: the window is cut by character position, not by byte.
        assert_eq!(fold("Ünïcode").chars().count(), "Ünïcode".chars().count());
    }

    /// The row of a file whose title alone holds the text quotes its start, and says where it cut.
    #[test]
    fn a_title_rows_quote_says_where_it_ends() {
        assert_eq!(head("a café here"), "a café here");
        let long: String = "wide ".repeat(200);
        let quoted = head(&long);
        assert!(
            !quoted.starts_with('…') && quoted.ends_with('…'),
            "{quoted}"
        );
        assert_eq!(quoted.chars().count(), SNIPPET_CHARS + 1);
    }

    /// The whole of the diacritic path, through SQLite: the tokenizer finds the note through the
    /// fold, so the window has to be cut around the word that was found and the word marked.
    #[test]
    fn a_hit_found_by_folding_is_quoted_around_the_word_it_found() {
        let vault = tempfile::tempdir().unwrap();
        fs::write(
            vault.path().join("Paris.md"),
            format!("# Paris\n{}\nun café au coin\n", "filler prose ".repeat(60)),
        )
        .unwrap();
        let db = tempfile::tempdir().unwrap();
        let mut ix = open(&db);
        ix.reconcile(vault.path(), |_| {}).unwrap();

        let hits = ix.search("cafe", 10, false).unwrap();
        assert_eq!(hits.len(), 1, "the fold has to find it: {hits:?}");
        // The row is the line the word sits on, with the word marked as the note spells it.
        assert_eq!(
            hits[0].snippet, "un «café» au coin",
            "{:?}",
            hits[0].snippet
        );
        assert_eq!(hits[0].line, Some(3));
    }

    /// The ranked search lists what an exact one lists: a row per occurrence, not a row per file.
    #[test]
    fn a_ranked_search_lists_one_row_per_occurrence() {
        let vault = tempfile::tempdir().unwrap();
        fs::write(
            vault.path().join("a.md"),
            "# Alpha\nferris and ferris\nlater ferris\n",
        )
        .unwrap();
        // A title nothing in the body repeats, which is the hit that stays one row per file.
        fs::write(vault.path().join("b.md"), "# Ferris\nnothing else here\n").unwrap();
        let db = tempfile::tempdir().unwrap();
        let mut ix = open(&db);
        ix.reconcile(vault.path(), |_| {}).unwrap();

        let hits = ix.search("ferris", 10, false).unwrap();
        let rows: Vec<_> = hits
            .iter()
            .map(|h| (h.rel_path.as_str(), h.line, h.snippet.as_str()))
            .collect();
        assert_eq!(
            rows,
            [
                ("b.md", Some(1), "# «Ferris»"),
                ("a.md", Some(2), "«ferris» and ferris"),
                ("a.md", Some(2), "ferris and «ferris»"),
                ("a.md", Some(3), "later «ferris»"),
            ],
            "{hits:?}"
        );
        // The range still addresses the note, so each row opens on its own occurrence.
        let body = fs::read_to_string(vault.path().join("a.md")).unwrap();
        for hit in hits.iter().filter(|h| h.rel_path == "a.md") {
            let at = hit.at.clone().expect("a row is a place in the body");
            assert_eq!(&body[at], "ferris");
        }

        // The list's own cap counts rows, not files.
        let few = ix.search("ferris", 2, false).unwrap();
        assert_eq!(few.len(), 2, "{few:?}");
    }

    /// One file saying the query a hundred times is [`PER_FILE`] rows and a count, the way an
    /// exact search caps one: the rest of the ranking has to have room left.
    #[test]
    fn one_ranked_file_cannot_fill_the_list_on_its_own() {
        let vault = tempfile::tempdir().unwrap();
        fs::write(
            vault.path().join("generated.md"),
            "ferris\n".repeat(100).as_str(),
        )
        .unwrap();
        let db = tempfile::tempdir().unwrap();
        let mut ix = open(&db);
        ix.reconcile(vault.path(), |_| {}).unwrap();

        let hits = ix.search("ferris", 100, false).unwrap();
        assert_eq!(hits.len(), PER_FILE, "{hits:?}");
        assert_eq!(hits.last().map(|h| h.more), Some(100 - PER_FILE));
    }

    /// A file's "+N more" row, opened: the matches past its last listed row, found again in its
    /// text the way the listed ones were, at most as many as asked and the rest counted onto the
    /// last of them.
    #[test]
    fn the_rest_of_a_file_picks_up_where_its_rows_stopped() {
        let body = "ferris\n".repeat(12);
        let re = crate::search::pattern("ferris", crate::search::Options::default()).unwrap();
        let (listed, total) = Index::matches_from("a.md", None, &body, &re, 0, PER_FILE);
        assert_eq!((listed.len(), total, listed[4].more), (PER_FILE, 12, 7));
        let from = listed[4].offset + 1;
        let (rest, _) = Index::matches_from("a.md", None, &body, &re, from, 100);
        let lines: Vec<u32> = rest.iter().map(|m| m.line).collect();
        assert_eq!(lines, (6..=12).collect::<Vec<_>>());
        let (step, _) = Index::matches_from("a.md", None, &body, &re, from, 3);
        assert_eq!((step.len(), step[2].more), (3, 4));

        // The ranked phrase picks up where its last listed occurrence ends.
        let hits = Index::phrase_hits_from("a.md", &body, "Ferris", 0, PER_FILE);
        assert_eq!(hits[4].more, 7);
        let from = hits[4].at.clone().unwrap().end;
        let rest = Index::phrase_hits_from("a.md", &body, "Ferris", from, 100);
        let lines: Vec<Option<u32>> = rest.iter().map(|h| h.line).collect();
        assert_eq!(lines, (6..=12).map(Some).collect::<Vec<_>>());
        // A file changed since may put the place inside a character; that is no panic.
        assert_eq!(
            Index::phrase_hits_from("a.md", "é ferris", "ferris", 1, 9).len(),
            1
        );
    }

    #[test]
    fn grep_lists_one_row_per_match_with_its_line() {
        let (vault, db) = fixture();
        let mut ix = open(&db);
        ix.reconcile(vault.path(), |_| {}).unwrap();
        fs::write(
            vault.path().join("a.md"),
            "# Alpha\nferris and ferris\nlater ferris\n",
        )
        .unwrap();
        ix.reconcile(vault.path(), |_| {}).unwrap();

        let re = crate::search::pattern("ferris", crate::search::Options::default()).unwrap();
        let (hits, total) = ix.grep(&re, 10, false).unwrap();
        assert_eq!(total, 4, "three in a.md, one in sub/Beta.md: {hits:?}");
        assert_eq!(hits.len(), 4);
        assert_eq!(hits[0].rel_path, "a.md");
        assert_eq!((hits[0].line, hits[1].line, hits[2].line), (2, 2, 3));
        assert_eq!(&hits[0].line_text[hits[0].range.clone()], "ferris");
        assert_eq!(&hits[1].line_text[hits[1].range.clone()], "ferris");
        // The offset addresses the note, not the line, so opening it can place the caret.
        let body = fs::read_to_string(vault.path().join("a.md")).unwrap();
        assert_eq!(&body[hits[2].offset..hits[2].offset + 6], "ferris");

        // The cap truncates the list but not the count a Replace All is measured against.
        let (few, total) = ix.grep(&re, 2, false).unwrap();
        assert_eq!((few.len(), total), (2, 4));
        assert_eq!(ix.grep_paths(&re, false).unwrap(), ["a.md", "sub/Beta.md"]);
    }

    /// Per-file caps must leave room for other files and later unindexed results, while
    /// reporting omitted matches.
    #[test]
    fn one_file_cannot_fill_the_list_on_its_own() {
        let (vault, db) = fixture();
        let mut ix = open(&db);
        fs::write(
            vault.path().join("generated.md"),
            "ferris\n".repeat(100).as_str(),
        )
        .unwrap();
        ix.reconcile(vault.path(), |_| {}).unwrap();

        let re = crate::search::pattern("ferris", crate::search::Options::default()).unwrap();
        let (hits, total) = ix.grep(&re, 100, false).unwrap();
        let listed = |rel: &str| hits.iter().filter(|m| m.rel_path == rel).count();
        assert_eq!(listed("generated.md"), PER_FILE);
        assert_eq!(
            listed("sub/Beta.md"),
            1,
            "the other file still fits: {hits:?}"
        );
        assert_eq!(total, 101, "the count a Replace All is measured against");
        // The rows the cap left out are named on the file's last row, not dropped in silence.
        let tail: Vec<usize> = hits
            .iter()
            .filter(|m| m.rel_path == "generated.md")
            .map(|m| m.more)
            .collect();
        assert_eq!(tail, [0, 0, 0, 0, 95]);

        // The list's own cap still holds, and it is shared: a file that fills it leaves the tail
        // count on whatever row it reached.
        let (few, _) = ix.grep(&re, 3, false).unwrap();
        assert_eq!(few.len(), 3);
        assert_eq!(few[2].more, 97);
    }

    /// Matches beginning in trimmed CRLF bytes must produce a valid empty range instead of
    /// panicking when sliced.
    #[test]
    fn a_match_in_a_crlf_line_ending_stays_inside_its_row() {
        let re = crate::search::pattern(
            r"\n",
            crate::search::Options {
                regex: true,
                ..Default::default()
            },
        )
        .unwrap();
        let (mut out, mut total) = (Vec::new(), 0);
        Index::matches_in(
            "crlf.md",
            None,
            "one\r\ntwo\r\n",
            &re,
            10,
            &mut out,
            &mut total,
        );
        assert_eq!(out.len(), 2);
        for m in &out {
            assert_eq!(m.line_text.get(m.range.clone()), Some(""), "{m:?}");
        }
    }

    #[test]
    fn clip_keeps_the_match_visible_in_a_long_line() {
        let line = format!("{}MATCH{}", "ä".repeat(500), "b".repeat(500));
        let at = line.find("MATCH").unwrap();
        let (text, range) = clip(&line, at..at + 5);
        assert_eq!(&text[range], "MATCH");
        assert!(text.starts_with('…') && text.ends_with('…'), "{text}");
        assert!(text.len() < 300, "{}", text.len());

        // A short line is passed through untouched.
        let (text, range) = clip("a MATCH b", 2..7);
        assert_eq!((text.as_str(), &text[range]), ("a MATCH b", "MATCH"));
    }

    /// Two notes for the ranking tests: the query is `target.md`'s title, and also a phrase
    /// `spam.md` repeats. Ranking on the body alone sorts these the wrong way round. `target.md`
    /// also carries the one phrase only the trigram index can find the middle of.
    fn ranking_vault() -> (tempfile::TempDir, tempfile::TempDir) {
        let vault = tempfile::tempdir().unwrap();
        fs::write(
            vault.path().join("target.md"),
            "# Quantum Coherence Ledger\nA short paragraph on where the numbers come from.\n\
             The toggle split view keeps both panes in step.\n",
        )
        .unwrap();
        // A long note that says the words a handful of times, which is what beat the note the
        // user was looking for before the title was indexed.
        fs::write(
            vault.path().join("spam.md"),
            format!(
                "# Meeting Notes\n{}",
                "quantum coherence ledger, plus a sentence of unrelated meeting prose. ".repeat(5)
            ),
        )
        .unwrap();
        (vault, tempfile::tempdir().unwrap())
    }

    #[test]
    fn exact_title_outranks_a_body_that_repeats_the_words() {
        let (vault, db) = ranking_vault();
        let mut ix = open(&db);
        ix.reconcile(vault.path(), |_| {}).unwrap();

        // Ranking is over files; the rows are the matches in them, so the files are read off the
        // rows without their repeats.
        let hits = ix.search("Quantum Coherence Ledger", 10, false).unwrap();
        assert_eq!(files(&hits), ["target.md", "spam.md"], "{hits:?}");

        // Case and stray whitespace must not lose the exact-title match.
        let hits = ix.search("  quantum COHERENCE ledger ", 10, false).unwrap();
        assert_eq!(hits[0].rel_path, "target.md", "{hits:?}");
    }

    #[test]
    fn partial_title_match_outranks_a_body_match() {
        let (vault, db) = ranking_vault();
        let mut ix = open(&db);
        ix.reconcile(vault.path(), |_| {}).unwrap();

        // Not the whole title, so only the bm25 title weight can decide this one.
        let hits = ix.search("coherence ledger", 10, false).unwrap();
        assert_eq!(files(&hits), ["target.md", "spam.md"], "{hits:?}");
    }

    /// The ranked query asks the full-text index once, not again for each file it ranked.
    #[test]
    fn a_ranked_query_asks_the_full_text_index_once() {
        let (_vault, db) = ranking_vault();
        let ix = open(&db);
        let shown = "(?3 OR g.git_ignored = 0 OR g.kind = ?4)";
        let mut st = ix
            .conn
            .prepare(&format!("EXPLAIN QUERY PLAN {}", ranked_sql(shown, "")))
            .unwrap();
        let plan: Vec<String> = st
            .query_map(params_from_iter(vec![Value::Null; 4]), |r| r.get(3))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let asked = plan
            .iter()
            .filter(|step| step.contains("notes_fts"))
            .count();
        assert_eq!(asked, 1, "{plan:?}");
    }

    /// The files a search answered with, in the order it ranked them and without the repeats the
    /// per-match rows make of one file.
    fn files(hits: &[SearchHit]) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for hit in hits {
            if out.last() != Some(&hit.rel_path.as_str()) {
                out.push(&hit.rel_path);
            }
        }
        out
    }

    /// The `notes_tri` half of the schema: a term index answers "starts with", so `oggle split`
    /// found nothing where `toggle split` found the note.
    #[test]
    fn a_query_that_starts_mid_word_finds_the_note_a_whole_word_finds() {
        let (vault, db) = ranking_vault();
        let mut ix = open(&db);
        ix.reconcile(vault.path(), |_| {}).unwrap();

        let word = ix.search("toggle split", 10, false).unwrap();
        assert_eq!(files(&word), ["target.md"], "{word:?}");
        let mid = ix.search("oggle split", 10, false).unwrap();
        assert_eq!(files(&mid), ["target.md"], "{mid:?}");
        // Trigrams reach inside a word from either end, which a reversed-token column would not.
        assert_eq!(
            files(&ix.search("ggle spl", 10, false).unwrap()),
            ["target.md"]
        );

        // The hit is still a hit: the snippet marks what was found and the row opens on it.
        assert!(mid[0].snippet.contains('\u{ab}'), "{:?}", mid[0].snippet);
        let body = fs::read_to_string(vault.path().join("target.md")).unwrap();
        let at = mid[0].at.clone().expect("the body holds it");
        assert_eq!(&body[at], "oggle split");

        // A vault that does not hold the text is still no result, and one shorter than a trigram
        // is looked for in every body.
        assert!(ix.search("zqxjv split", 10, false).unwrap().is_empty());
        assert_eq!(files(&ix.search("gg", 10, false).unwrap()), ["target.md"]);
    }

    /// The mid-word path folds as the ranked one does, case and Latin diacritics, and takes the
    /// query as it is written: `%` and `_` are characters, not `LIKE` wildcards.
    #[test]
    fn a_mid_word_query_folds_and_is_literal() {
        let vault = tempfile::tempdir().unwrap();
        for (name, body) in [
            ("u.md", "the Unicafé opens\n"),
            ("mini.md", "a minicafeteria\n"),
            ("share.md", "a 50% share\n"),
            ("five.md", "a 500 share\n"),
            ("dot.md", "see notes.md and a superquantum circuit noise\n"),
        ] {
            fs::write(vault.path().join(name), body).unwrap();
        }
        let db = tempfile::tempdir().unwrap();
        let mut ix = open(&db);
        ix.reconcile(vault.path(), |_| {}).unwrap();

        let hits = ix.search("CAFE", 10, false).unwrap();
        assert_eq!(files(&hits), ["mini.md", "u.md"], "shortest first");
        assert!(hits[1].snippet.contains("Uni«café»"), "{:?}", hits[1]);
        assert_eq!(files(&ix.search("50%", 10, false).unwrap()), ["share.md"]);
        // Mid-word at both ends and across a space, accents folded.
        assert_eq!(files(&ix.search("icafe op", 10, false).unwrap()), ["u.md"]);
        assert!(ix.search("afe un", 10, false).unwrap().is_empty());
        // Punctuation first starts a word, and a text starting mid-word goes on in whole ones.
        assert_eq!(files(&ix.search(".md", 10, false).unwrap()), ["dot.md"]);
        let hits = ix.search("quantum circuit noi", 10, false).unwrap();
        assert_eq!(files(&hits), ["dot.md"]);
    }

    /// `toggle` is a ranked hit in `target.md` and a mid-word one in `retoggle.md`: the ranked hit
    /// comes first, the mid-word one below it, and neither twice.
    #[test]
    fn mid_word_hits_come_below_the_ranked_ones_and_never_repeat_them() {
        let (vault, db) = ranking_vault();
        fs::write(vault.path().join("retoggle.md"), "Retoggle the pane.\n").unwrap();
        let mut ix = open(&db);
        ix.reconcile(vault.path(), |_| {}).unwrap();

        let hits = ix.search("toggle", 10, false).unwrap();
        assert_eq!(files(&hits), ["target.md", "retoggle.md"], "{hits:?}");
        assert_eq!(hits.len(), 2, "{hits:?}");
        assert_eq!(&hits[1].snippet, "Re«toggle» the pane.");
    }

    /// The delete half of the FTS triggers, which is the half that fails silently: a stale title
    /// row would keep answering searches for a name the note no longer has.
    #[test]
    fn retitling_a_note_leaves_no_stale_title_in_the_index() {
        let (vault, db) = ranking_vault();
        let mut ix = open(&db);
        ix.reconcile(vault.path(), |_| {}).unwrap();

        fs::write(
            vault.path().join("target.md"),
            "# Photon Budget\nA short paragraph on where the numbers come from.\n",
        )
        .unwrap();
        assert_eq!(
            ix.update_file(vault.path(), "target.md").unwrap(),
            Change::Updated(FileKind::Markdown)
        );

        assert_eq!(
            ix.search("Photon Budget", 10, false).unwrap()[0].rel_path,
            "target.md"
        );
        let hits = ix.search("Quantum Coherence Ledger", 10, false).unwrap();
        assert_eq!(
            files(&hits),
            ["spam.md"],
            "the old title is still in the index"
        );
        // And no stale trigram either, which is what would answer the old title mid-word.
        let mid = ix.search("oherence Ledger", 10, false).unwrap();
        assert_eq!(
            files(&mid),
            ["spam.md"],
            "the old title is still in the trigram index"
        );
        for t in ["notes_fts", "notes_tri"] {
            ix.conn
                .execute(
                    &format!("INSERT INTO {t}({t}) VALUES('integrity-check')"),
                    [],
                )
                .unwrap();
        }
    }

    #[test]
    fn snippet_comes_from_the_body_not_the_title() {
        let vault = tempfile::tempdir().unwrap();
        // No H1 and no frontmatter, so the title is the file stem and lives only in the title
        // column: a hit on it can only quote the body.
        fs::write(
            vault.path().join("Kryptonite Ledger.md"),
            "plain prose about a lattice, never naming the file\n",
        )
        .unwrap();
        let db = tempfile::tempdir().unwrap();
        let mut ix = open(&db);
        ix.reconcile(vault.path(), |_| {}).unwrap();

        let hits = ix.search("kryptonite", 10, false).unwrap();
        assert_eq!(hits.len(), 1, "the title must be searchable: {hits:?}");
        assert!(
            hits[0].snippet.starts_with("plain prose"),
            "{:?}",
            hits[0].snippet
        );
        assert!(
            !hits[0].snippet.contains("Kryptonite"),
            "the snippet must quote the body, not the title: {:?}",
            hits[0].snippet
        );
        // And a hit the body does not hold names no place to open at, so it opens at the top.
        assert_eq!(hits[0].at, None);

        // The trigram index carries the title column as well, so the same title is reachable
        // from its middle — the body it would otherwise be found through never spells it.
        let hits = ix.search("ryptonite Ledg", 10, false).unwrap();
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(hits[0].rel_path, "Kryptonite Ledger.md");
    }

    /// A small vault for the qualifiers: tags, links, a highlight, kinds and a folder.
    fn qualified_vault() -> (tempfile::TempDir, tempfile::TempDir) {
        let vault = tempfile::tempdir().unwrap();
        let at = |rel: &str| vault.path().join(rel);
        fs::create_dir_all(at("Reading/Old")).unwrap();
        fs::write(
            at("Reading/paper notes.md"),
            "# Paper notes\nAbout ferris, #Reading/papers too.\n\
             See [[paper.pdf#page=1&selection=0,1,0,5|quoted]] and [[Missing]].\n",
        )
        .unwrap();
        fs::write(
            at("Reading/Old/draft.md"),
            "# Draft\nferris draft #reading\n",
        )
        .unwrap();
        fs::write(at("plain.md"), "# Plain\nferris and [[paper notes]]\n").unwrap();
        fs::write(at("paper.pdf"), b"%PDF-1.4 not really").unwrap();
        fs::write(
            at("flow.xml"),
            r#"<mxfile><diagram name="P"><mxGraphModel><root><mxCell id="0"/></root></mxGraphModel></diagram></mxfile>"#,
        )
        .unwrap();
        fs::write(at("data.xml"), "<data/>\n").unwrap();
        fs::write(
            at("nb.py"),
            "import marimo\napp = marimo.App()\n\n\n@app.cell\ndef _():\n    x = 1\n    return\n",
        )
        .unwrap();
        fs::write(at("tool.py"), "print('ferris')\n").unwrap();
        fs::write(at("table.csv"), "a,b\n").unwrap();
        (vault, tempfile::tempdir().unwrap())
    }

    /// The files a query lists, sorted, whatever their order.
    fn listed(ix: &Index, query: &str) -> Vec<String> {
        let mut out: Vec<String> = ix
            .search(query, 100, false)
            .unwrap()
            .into_iter()
            .map(|h| h.rel_path)
            .collect();
        out.dedup();
        out.sort();
        out
    }

    #[test]
    fn qualifiers_narrow_the_files_the_words_are_found_in() {
        let (vault, db) = qualified_vault();
        let mut ix = open(&db);
        ix.reconcile(vault.path(), |_| {}).unwrap();

        // A tag takes the tags nested under it, in any case; a word beside it is looked for in
        // what it leaves.
        let reading = ["Reading/Old/draft.md", "Reading/paper notes.md"];
        assert_eq!(listed(&ix, "#reading"), reading);
        assert_eq!(
            listed(&ix, "tag:READING/Papers"),
            ["Reading/paper notes.md"]
        );
        assert_eq!(listed(&ix, "ferris tag:reading"), reading);
        assert_eq!(listed(&ix, "ferris -#reading"), ["plain.md", "tool.py"]);
        // A quoted text leaves out the files holding it; unquoted, `-draft` is the text's own.
        assert_eq!(
            listed(&ix, "ferris -\"draft\""),
            ["Reading/paper notes.md", "plain.md", "tool.py"]
        );
        assert!(listed(&ix, "ferris -draft").is_empty());
        assert_eq!(listed(&ix, "path:old"), ["Reading/Old/draft.md"]);
        assert_eq!(
            listed(&ix, "path:\"paper notes\""),
            ["Reading/paper notes.md"]
        );

        assert_eq!(listed(&ix, "kind:diagram"), ["flow.xml"]);
        assert_eq!(listed(&ix, "kind:notebook"), ["nb.py"]);
        assert_eq!(listed(&ix, "kind:code"), ["tool.py"]);
        assert_eq!(listed(&ix, "kind:text"), ["data.xml", "table.csv"]);
        assert_eq!(listed(&ix, "kind:pdf"), ["paper.pdf"]);
        assert_eq!(
            listed(&ix, "ferris kind:note"),
            [reading[0], reading[1], "plain.md"]
        );

        assert_eq!(
            listed(&ix, "has:highlights"),
            ["Reading/paper notes.md", "paper.pdf"]
        );
        assert_eq!(listed(&ix, "links:paper.pdf"), ["Reading/paper notes.md"]);
        assert_eq!(listed(&ix, "links:[[paper notes]]"), ["plain.md"]);
        // Nothing answers to it, so the note waiting for it is what links to it.
        assert_eq!(listed(&ix, "links:missing"), ["Reading/paper notes.md"]);
        assert_eq!(listed(&ix, "linked-from:plain"), ["Reading/paper notes.md"]);
        assert_eq!(
            listed(&ix, "-has:highlights kind:note"),
            ["Reading/Old/draft.md", "plain.md"]
        );

        assert_eq!(listed(&ix, "ferris modified:>1d").len(), 4);
        assert!(listed(&ix, "ferris modified:<1d").is_empty());
        assert!(matches!(
            ix.search("kind:pfd", 10, false),
            Err(crate::Error::Invalid(_))
        ));
    }

    #[test]
    fn qualifiers_alone_list_their_files_newest_first_without_a_place() {
        let (vault, db) = qualified_vault();
        let older = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        let file = fs::File::options()
            .write(true)
            .open(vault.path().join("plain.md"))
            .unwrap();
        file.set_modified(older).unwrap();
        let mut ix = open(&db);
        ix.reconcile(vault.path(), |_| {}).unwrap();

        let hits = ix.search("kind:note", 10, false).unwrap();
        assert_eq!(hits.last().map(|h| h.rel_path.as_str()), Some("plain.md"));
        assert!(
            hits.iter()
                .all(|h| h.snippet.is_empty() && h.at.is_none() && h.line.is_none()),
            "{hits:?}"
        );
        assert_eq!(ix.search("kind:note", 1, false).unwrap().len(), 1);
        // A query of punctuation is text like any other, which nothing here holds.
        assert!(ix.search("# -", 10, false).unwrap().is_empty());
    }

    /// The files a query answers, ranked as the Search pane ranks them, each once: an exact title
    /// first, then `bm25`, the files it is in mid-word after them, and qualifiers alone newest
    /// first. `within` keeps the files it names in that order.
    #[test]
    fn search_files_lists_each_file_once_as_search_ranks_them() {
        let (vault, db) = ranking_vault();
        let mut ix = open(&db);
        ix.reconcile(vault.path(), |_| {}).unwrap();
        let found =
            |query: &str, within: Option<&[String]>| ix.search_files(query, within).unwrap();
        assert_eq!(
            found("Quantum Coherence Ledger", None),
            ["target.md", "spam.md"]
        );
        let both = ["spam.md".to_string(), "target.md".to_string()];
        assert_eq!(
            found("quantum", Some(&both)),
            files(&ix.search("quantum", 10, false).unwrap())
        );
        assert_eq!(found("coherence ledger", Some(&both[..1])), ["spam.md"]);
        assert_eq!(found("oggle", None), ["target.md"]);
        assert!(found("", None).is_empty() && found("zqxjv", None).is_empty());

        let (vault, db) = qualified_vault();
        let older = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        let file = fs::File::options()
            .write(true)
            .open(vault.path().join("plain.md"))
            .unwrap();
        file.set_modified(older).unwrap();
        let mut ix = open(&db);
        ix.reconcile(vault.path(), |_| {}).unwrap();
        let notes = ix.search_files("kind:note", None).unwrap();
        assert_eq!(notes.len(), 3);
        assert_eq!(notes.last().map(String::as_str), Some("plain.md"));
        assert_eq!(ix.search_files("ferris #reading", None).unwrap().len(), 2);
        assert!(matches!(
            ix.search_files("modified:x", None),
            Err(crate::Error::Invalid(_))
        ));
    }

    /// The mid-word half's qualifiers narrow as the ranked half's do.
    #[test]
    fn a_mid_word_query_is_narrowed_as_a_ranked_one() {
        let (vault, db) = qualified_vault();
        let mut ix = open(&db);
        ix.reconcile(vault.path(), |_| {}).unwrap();

        // `erris` starts no word, so the trigram index answers it, where `ferris` is ranked.
        assert_eq!(listed(&ix, "erris").len(), 4);
        for qualifier in [
            "kind:note",
            "-kind:note",
            "-#reading",
            "tag:reading",
            "path:old",
        ] {
            assert_eq!(
                listed(&ix, &format!("erris {qualifier}")),
                listed(&ix, &format!("ferris {qualifier}")),
                "{qualifier}"
            );
        }
    }

    /// `ACCENT_GRAPH_VAULT=/tmp/<scratch> cargo test --release -p accent-core -- --ignored
    /// search_files_cost --nocapture`: what the Graph tab's find bar asks of a generated vault
    /// over the whole graph, its orphans left out and shown, kept to the graph's files and unkept,
    /// the two asked in turn five times and the median taken, and the size of the JSON a remote
    /// vault sends for it and back. Kept, it finds what it found unkept among the graph's files,
    /// in the same order.
    #[test]
    #[ignore = "needs ACCENT_GRAPH_VAULT, a generated vault (never the real one)"]
    fn search_files_cost() {
        let vault = std::env::var_os("ACCENT_GRAPH_VAULT").expect("ACCENT_GRAPH_VAULT");
        let db = tempfile::tempdir().unwrap();
        let mut ix = open(&db);
        ix.reconcile(std::path::Path::new(&vault), |_| {}).unwrap();
        let json = |files: &[String]| serde_json::to_vec(files).unwrap().len();
        for orphans in [false, true] {
            let shown = crate::graph::Shown {
                orphans,
                ..Default::default()
            };
            let nodes = ix.graph_all(shown).unwrap().nodes;
            let started = std::time::Instant::now();
            let files: Vec<String> = (nodes.iter())
                .filter(|n| matches!(n.kind, crate::graph::NodeKind::File(_)))
                .map(|n| n.key.clone())
                .collect();
            println!(
                "orphans={orphans}: {} files, collected in {:?}, {} bytes of JSON sent",
                files.len(),
                started.elapsed(),
                json(&files)
            );
            let graph: HashSet<&str> = files.iter().map(String::as_str).collect();
            for query in ["the", "a", "lattice", "quantum circuit", "kind:note"] {
                let timed = |within: Option<&[String]>| {
                    let started = std::time::Instant::now();
                    let found = ix.search_files(query, within).unwrap();
                    (started.elapsed(), found)
                };
                // The first needle of a process folds every character once.
                timed(None);
                let mut runs: Vec<_> = (0..5).map(|_| (timed(None), timed(Some(&files)))).collect();
                let median = |mut took: Vec<std::time::Duration>| {
                    took.sort();
                    took[2]
                };
                let unkept = median(runs.iter().map(|run| run.0.0).collect());
                let kept = median(runs.iter().map(|run| run.1.0).collect());
                let ((_, mut all), (_, found)) = runs.pop().unwrap();
                let back = json(&all);
                all.retain(|rel| graph.contains(rel.as_str()));
                assert_eq!(found, all, "{query:?} orphans={orphans}");
                println!(
                    "search_files {query:?}: kept {} files in {kept:?}, {} bytes of JSON back; \
                     unkept in {unkept:?}, {back} bytes",
                    found.len(),
                    json(&found),
                );
            }
        }
    }
}

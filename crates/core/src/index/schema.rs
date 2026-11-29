//! The tables, and the knobs that shape how they are filled.

/// Bump on any schema change: `Index::open_or_rebuild` then deletes the cache and starts a new one.
pub(super) const SCHEMA_VERSION: i64 = 24;

/// Maximum indexed body size for non-markdown files. Stricter than [`crate::fs::MAX_TEXT`]
/// because indexing repeatedly consumes database space and FTS query work, whereas opening a
/// large file is explicit. Markdown notes are exempt; a PDF's text is held to it too (`pdf_text`).
pub(crate) const MAX_INDEXED_BODY: u64 = 1024 * 1024;

/// Files per write transaction. Big enough to amortise the WAL commit, small enough that a
/// killed process loses little work and progress reporting stays lively.
pub(super) const BATCH: usize = 500;

/// Opened files the walk leaves out that the index keeps (`Index::keep_opened`), oldest out.
// ponytail: fixed, a `config.toml` key if anyone needs another number.
pub(super) const OPENED_CAP: usize = 100;

pub(super) const SCHEMA: &str = r#"
CREATE TABLE files(
    id           INTEGER PRIMARY KEY,
    rel_path     TEXT UNIQUE NOT NULL,
    parent_dir   TEXT NOT NULL,
    canonical    TEXT NOT NULL,
    dev          INTEGER NOT NULL,
    ino          INTEGER NOT NULL,
    mtime_ns     INTEGER NOT NULL,
    size         INTEGER NOT NULL,
    kind         INTEGER NOT NULL,
    -- What `kind:` calls it (`query::Doc`): a note, a PDF, a diagram, a notebook, code, text or an
    -- image, 0 for none of them. Kept rather than worked out from the name at query time, because
    -- an `.xml` diagram and a marimo notebook are known by their bytes alone.
    doc          INTEGER NOT NULL DEFAULT 0,
    title        TEXT,
    content_hash BLOB,
    -- Written by the git refresh, not by the walk: the vault tree is walked whatever the
    -- ignore files say (hiding the user's notes is never right), and this is what lets a
    -- query leave the build output out again without the walk having to guess.
    git_ignored  INTEGER NOT NULL DEFAULT 0,
    -- A PDF's text, read after the walk by a pass of its own (`Index::claim_pdfs`): NULL until it
    -- is read, -1 while a reader has it, then how many pages were read. Back to NULL whenever
    -- the walk writes the row again, the file having changed.
    text_pages   INTEGER,
    -- What an import finds the file by (`code::imports::module_key`), NULL for a folder and a
    -- conflict copy: `math` for `math.py` and for `math/__init__.py`.
    module_key   TEXT
);
CREATE TABLE aliases(rel_path TEXT PRIMARY KEY, file_id INTEGER NOT NULL);
-- The files the walk leaves out (a gitignored folder's, a dependency tree's) or search excludes
-- that were opened, kept in the index anyway: the last `OPENED_CAP`, `seq` counting up.
CREATE TABLE opened(rel_path TEXT PRIMARY KEY, seq INTEGER NOT NULL);
-- Every name a file answers a link by (`markdown::path_keys`, lower-cased), one row each, so
-- resolving a link is an index lookup rather than a pass over every path. Directories have none.
-- `alias` is the second path (an `aliases` row) a key names the file by, NULL for the row's own
-- path: such a key goes with that path, and a link resolves by the length of the path answering.
CREATE TABLE file_keys(file_id INTEGER NOT NULL, key TEXT NOT NULL, alias TEXT);
CREATE TABLE links(
    src_file      INTEGER NOT NULL,
    target        TEXT NOT NULL,
    -- `markdown::link_key(target)`: what is compared against `file_keys.key`. Stored because
    -- the fold is Unicode-aware and SQLite's `lower()` is not.
    key           TEXT NOT NULL,
    resolved_file INTEGER,
    kind          INTEGER NOT NULL,
    anchor        TEXT,
    -- The link's `|alias`, kept for one reader: a PDF highlight re-anchors by the text it quotes
    -- when the selection numbers no longer fit the document's lines.
    alias         TEXT,
    byte_start    INTEGER NOT NULL,
    byte_end      INTEGER NOT NULL
);
CREATE TABLE tags(file_id INTEGER NOT NULL, name TEXT NOT NULL, byte_start INTEGER NOT NULL);
CREATE TABLE headings(file_id INTEGER NOT NULL, level INTEGER NOT NULL, text TEXT NOT NULL, byte_start INTEGER NOT NULL);
-- A note's frontmatter `aliases:`, the names Go to File and `[[` completion find it by. Not the
-- `aliases` table above, which is the filesystem's: a second path to the same file.
CREATE TABLE note_aliases(file_id INTEGER NOT NULL, name TEXT NOT NULL);
CREATE TABLE notes(file_id INTEGER PRIMARY KEY, body TEXT NOT NULL, title TEXT NOT NULL);
-- A code file's declarations as `code::symbols` finds them: what an outline, a caller and a
-- callee are answered from without a language server. Only a file `code::lang_of` reads has any.
-- Lines are kept beside the bytes so an outline needs no file read. What a type implements or
-- extends is a row too (`SymbolKind::Impl`), named by the supertype, which only `subtypes` reads.
CREATE TABLE symbols(
    file_id    INTEGER NOT NULL,
    kind       INTEGER NOT NULL,
    name       TEXT NOT NULL,
    container  TEXT,
    byte_start INTEGER NOT NULL,
    byte_end   INTEGER NOT NULL,
    line       INTEGER NOT NULL,
    end_line   INTEGER NOT NULL,
    signature  TEXT NOT NULL,
    test       INTEGER NOT NULL
);
-- What each code file imports (`code::imports`), and the file it resolves to (`imports.rs`'s
-- `BEST_IMPORT`), NULL while nothing in the vault answers. Not a `links` kind: backlinks, dangling
-- links and missing notes, the rewrites a move makes and a PDF's highlights all read `links`, and
-- none of them is about imports. `near` says `target` is a path any folder may end in; `up_key`
-- is the key of the module above, where the last name may be an item of it, and `up2_key` the
-- one above that, where the last two may be a module written inline and its item. `crate` names
-- the crate of another `Cargo.toml` a Rust `use` reaches, whose folder (`crates`) `target` is in.
CREATE TABLE imports(
    src_file      INTEGER NOT NULL,
    target        TEXT NOT NULL,
    near          INTEGER NOT NULL,
    key           TEXT NOT NULL,
    up_key        TEXT,
    up2_key       TEXT,
    crate         TEXT,
    resolved_file INTEGER
);
-- The library crate each `Cargo.toml` makes, by the name a `use` gives it
-- (`code::imports::crate_name`), and the manifest's folder.
CREATE TABLE crates(file_id INTEGER NOT NULL, name TEXT NOT NULL, dir TEXT NOT NULL);

-- `body` stays column 0 so `snippet(notes_fts, 0, ...)` keeps quoting the note text, and so the
-- bm25 weights below read in the same order: body first, title second.
--
-- `prefix` is what makes the sidebar usable: every query ends in a prefix term
-- (`Index::candidates`), and without a prefix index FTS5 answers `t*` by expanding it over the
-- term index once per row the snippet is cut for. Measured on the 3.6k-note testvault, a one-character query took 5.1 s
-- without it and 41 ms with it; the index file grew from 106 to 134 MiB, which a disposable cache
-- can afford.
CREATE VIRTUAL TABLE notes_fts USING fts5(
    body, title, content='notes', content_rowid='file_id',
    tokenize="unicode61 remove_diacritics 2", prefix='1 2 3'
);

-- The other half of that query. A term index answers "starts with", and no number of prefixes
-- makes it answer "contains": `oggle split` is not a term `notes_fts` holds, so the ranked path
-- found nothing where `toggle split` found the note. The trigram tokenizer indexes every
-- three-character window instead, which is what turns a substring query into an index lookup
-- rather than a pass over every stored body (`Index::candidates`).
--
-- `detail='none', columnsize=0` is what makes it affordable, and it costs nothing that is read:
-- a query asks for the files holding each of its trigrams and reads every one for the query
-- itself (`Index::candidates`), so the token positions and per-column sizes a phrase query would
-- need are dead weight — and the snippet is cut in Rust here anyway, as it is for `notes_fts`.
-- `remove_diacritics 1` folds the trigrams as `unicode61 remove_diacritics 2` folds the terms
-- above, for Latin letters, so `cafe` finds `Unicafé` mid-word as it finds `café` whole; on the
-- generated vault, which holds no diacritics, the index and the first index are the same size and
-- time with it (259.6 MiB, 17.5 MiB of it this table, 2026-09-30), and a mid-word query of a
-- common needle listing 100 rows takes 58–108 ms where its `LIKE` took 85–155 ms.
--
-- Three candidates, sized on the testvault this comment already measures, now 41 684 entries and
-- 21 360 bodies over 110 MB of text (2026-09-13):
--
--     trigram, detail='none'                   +17.4 MiB   what shipped
--     trigram, detail='full'                  +214.8 MiB   positions nobody reads
--     reversed-token column, prefix='1 2 3'    +75.4 MiB   suffixes only
--
-- The reversed column was the entry's other candidate and the measurement is what dropped it: at
-- four times the size it buys suffix matching alone — `oggle` would find `toggle`, `ggle` would
-- find nothing — so the cheaper index is also the more general one.
--
-- What the vault pays for it, before against after over four interleaved runs on a warm page
-- cache; the ranked path is what the sidebar takes on every keystroke, and it had to stay put:
--
--     index file                                  241.0 → 258.5 MiB
--     first index, whole vault                      7.5 → 12.1 s    (13.6 → 31.3 s, note by note)
--     reconcile with nothing changed                172 → 187 ms
--     ranked query, 1 / 2 / 5 characters        38/30/32 → 38/30/34 ms
--     ranked query, two words                        62 → 61 ms
--     mid-word query, 20 hits                         — → 65 ms
--     mid-word query, a needle in 331 bodies          — → 142 ms
--     a query nothing holds at all                    0 → 2 ms
--
-- The 4.6 s is CPU, not IO: 110 MB of body tokenized a second time, three characters at a step.
-- It was 18 s while every note's body was a statement of its own, FTS5 writing a segment per
-- note at each statement savepoint and merging them back; a batch's bodies are one statement now
-- (`reconcile::write_bodies`, 2026-09-30). Neither the transaction size (500 files a batch
-- measures the same as 250), the page cache (64 MiB of it measures the same as the 2 MiB
-- default), nor FTS5's `hashsize` or `automerge` moves what is left. Growth is bounded by the
-- text and not by the vocabulary, which is why the index grows 7% where a term index of the same
-- bodies grows 30%.
CREATE VIRTUAL TABLE notes_tri USING fts5(
    body, title, content='notes', content_rowid='file_id',
    tokenize='trigram remove_diacritics 1', detail='none', columnsize=0
);
CREATE TRIGGER notes_ai AFTER INSERT ON notes BEGIN
    INSERT INTO notes_fts(rowid, body, title) VALUES (new.file_id, new.body, new.title);
    INSERT INTO notes_tri(rowid, body, title) VALUES (new.file_id, new.body, new.title);
END;
CREATE TRIGGER notes_ad AFTER DELETE ON notes BEGIN
    INSERT INTO notes_fts(notes_fts, rowid, body, title)
    VALUES ('delete', old.file_id, old.body, old.title);
    INSERT INTO notes_tri(notes_tri, rowid, body, title)
    VALUES ('delete', old.file_id, old.body, old.title);
END;
CREATE TRIGGER notes_au AFTER UPDATE ON notes BEGIN
    INSERT INTO notes_fts(notes_fts, rowid, body, title)
    VALUES ('delete', old.file_id, old.body, old.title);
    INSERT INTO notes_tri(notes_tri, rowid, body, title)
    VALUES ('delete', old.file_id, old.body, old.title);
    INSERT INTO notes_fts(rowid, body, title) VALUES (new.file_id, new.body, new.title);
    INSERT INTO notes_tri(rowid, body, title) VALUES (new.file_id, new.body, new.title);
END;

CREATE INDEX idx_links_key      ON links(key);
CREATE INDEX idx_file_keys_key  ON file_keys(key);
CREATE INDEX idx_file_keys_file ON file_keys(file_id);
CREATE INDEX idx_file_keys_alias ON file_keys(alias) WHERE alias IS NOT NULL;
CREATE INDEX idx_links_resolved ON links(resolved_file);
CREATE INDEX idx_links_src      ON links(src_file);
CREATE INDEX idx_tags_name      ON tags(name);
CREATE INDEX idx_tags_file      ON tags(file_id);
CREATE INDEX idx_headings_file  ON headings(file_id);
CREATE INDEX idx_note_aliases_file ON note_aliases(file_id);
CREATE INDEX idx_files_devino   ON files(dev, ino);
CREATE INDEX idx_files_parent   ON files(parent_dir);
CREATE INDEX idx_files_kind_mt  ON files(kind, mtime_ns DESC);
CREATE INDEX idx_symbols_name   ON symbols(name COLLATE NOCASE);
CREATE INDEX idx_symbols_file   ON symbols(file_id);
CREATE INDEX idx_aliases_file   ON aliases(file_id);
CREATE INDEX idx_files_module   ON files(module_key);
CREATE INDEX idx_imports_src    ON imports(src_file);
CREATE INDEX idx_imports_key    ON imports(key);
CREATE INDEX idx_imports_up     ON imports(up_key);
CREATE INDEX idx_imports_up2    ON imports(up2_key);
CREATE INDEX idx_imports_crate  ON imports(crate);
CREATE INDEX idx_crates_name    ON crates(name);
CREATE INDEX idx_crates_file    ON crates(file_id);
CREATE INDEX idx_imports_resolved ON imports(resolved_file);
-- The PDFs whose text is still to be read, newest first: a claim is a lookup rather than a pass
-- over every PDF already read, which `idx_files_kind_mt` would be, and the planner picks that one
-- unless told (`INDEXED BY`). `2` is `FileKind::Pdf`, written out because SQLite uses a partial
-- index only for a query whose own `WHERE` says the same.
CREATE INDEX idx_files_unread   ON files(mtime_ns DESC) WHERE kind = 2 AND text_pages IS NULL;
"#;

/// The `notes` rows a transaction rewrites, waiting to be written together
/// (`reconcile::write_bodies`): each file's new body, or `NULL` where it has none now. A temp
/// table, so it is the connection's own and never in the file.
pub(super) const BODIES: &str = r#"
CREATE TEMP TABLE bodies(file_id INTEGER PRIMARY KEY, body TEXT, title TEXT);
"#;

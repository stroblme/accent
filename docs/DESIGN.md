# accent design guidelines

These rules cover the GTK4 + libadwaita desktop app; [MOBILE_DESIGN.md](MOBILE_DESIGN.md) covers Android.
Keep the document central and chrome unobtrusive, following Apostrophe, GNOME Text Editor and the [GNOME Human Interface Guidelines](https://developer.gnome.org/hig/) where this document is silent.

## Principles

1. Keep the note central; show supporting chrome only when useful.
2. Use the system accent without a second brand colour.
3. Every action is reachable from the keyboard, and the palette is the discoverable index of them.
4. Keep the layout and behaviour consistent across light, dark and system accents.
5. Let the system control fonts, colours, animation and scaling.

## Architecture

Shared decisions are here; Android-specific decisions are in [MOBILE_DESIGN.md](MOBILE_DESIGN.md).

- **Stack**: GTK4 + libadwaita in Rust on Linux and Kotlin + Compose on Android share one Rust core.
  The desktop links it directly; Android uses UniFFI.
- **One optional part**: the `termprops` cargo feature, on by default, holds what VTE 0.78 brings (a program's OSC 52 copy, the shell's commands and prompts), so accent builds where only VTE 0.76 is packaged, as on macOS 12.
  The desktop app carries no web engine: the preview is accent's own (Preview), and so is a note's and a notebook's paper, its printout and its PDF (user decisions 2026-11-29 and 2026-12-07).
- **What ships** is built with Cargo's `dist` profile, full LTO with the serialization and command-handling crates built for size, and every build a developer checks with stays on `release`, thin LTO, since full LTO takes about half as long again to build (user decision 2026-11-13).
- **Crates**: `crates/core` has no UI types; `crates/api` exposes `Vault` for local and remote backends, JSON-RPC for `accent-cli`, and UniFFI behind the `android` feature.
  `crates/drawio` is independent; core reads diagram labels through it for indexing.
  `crates/math` (from formulary) lays out the MathML core writes in a math font the system HarfBuzz reads; only the desktop app links it.
  `crates/pdf` reads a PDF's objects itself, lazily through its xref chain, and writes an editing session's objects as one incremental update after the file, in its own xref style, an encrypted file's encrypted as it is (the standard handler, RC4 and AES, under the empty user password pdfium opens it with), all in pure Rust: it makes every PDF write, pdfium only reading.
  It reads what a document says of itself and where it leads too, its outline, information dictionary and links, a damaged file's through an xref rebuilt from its objects as pdfium repairs one, so the host's `accent-cli` reads them without pdfium.
  Keep client bindings in the API façade.
- **Errors**: one enum a layer, plain data that crosses a process whole: `accent_core::Error` (`NotFound` and `AlreadyExists` naming the vault path, `ChangedOnDisk` with the etag on disk, `NotMerged`, `Cancelled`, and a message variant per subsystem) and `accent_api::Error`, which holds a core error as it is beside what only a link or a language server meets (`Offline`, `Lost`, `Refused`, `Remote`, `UnknownMethod`, `Protocol`, `Language`, `NotYet`).
  Each reads as the end of "Cannot <what>: <why>", its context formatted where it is made, and callers match on the kind: a substring or an io kind read off a message matched one way locally and another over ssh.
  On the wire an error is `{code, message, data}` with the error itself as `data`: −32601 for a method the server lacks (an `accent-cli` older than the window, said once per method), −32602 for arguments that do not read, −32000 for the rest.
  A reader that can do without an answer logs why it went without, unless the call was cancelled; Android sees the save conflict and a sentence (`ffi::AccentError`).
- **Plain files are the truth**: the index is a disposable cache, rebuilt on any schema bump without a word but the log's and built anew when SQLite cannot read it (said once), and nothing but the user's own files is written into a vault — config in `~/.config/accent/config.toml`, sessions in `~/.local/state/accent/<hash>.json` — so Syncthing never carries UI state between devices.
- **Never block the UI** on the index, a save or the network: a vault's index and watcher run on one worker thread and report through events, and the window paints from the stored index while the reconcile runs behind it — which is why startup does not depend on vault size.
  A worker that panics says so on its way out (`Event::WorkerGone`, its reason an error before it), and the apps end the walk on screen and keep a banner up until a new worker runs (States): the language providers keep the event channel open, so its end would otherwise go unheard.
- **Index**: use bundled SQLite with FTS5 and WAL so large vaults open from a persistent cache.
  A schema bump deletes the index file and starts a new one, as damage does, which costs the same however large the file is.
  Dropping a 15 GB index's tables instead read all of it under the write lock for minutes, and a second open failed meanwhile with "database is locked".
- **A walk reads on a pool and writes on one thread**: each file's read, hash and parse (its markdown, its declarations) run on a thread per core, and the vault's worker writes the rows in the walk's order — SQLite takes one writer, and the walk's order is what writes a folder's row before its children's.
  The writer never waits on the pool (generated vault, 2026-10-14), so a first index costs what its writes cost, about half of it the full-text insert.
  A file named as a binary format (a picture, an archive, an office document) is never opened: a NUL byte said the same of it, but only once a 200 KB picture had been read whole.
  A first index's commits do not wait for the disk (`synchronous=OFF` on the writer until the walk ends), which writes about a third of the bytes: a power cut can then damage the half-built index anywhere, so the walk holds a marker beside it locked, naming the boot it began in.
  An open that finds the marker unlocked keeps the index when that boot is this one, since a crash of the process loses no write, and otherwise deletes it unread (checking every page of a 2.2 GB index took 93 s).
- **Code declarations**: `accent_core::code` scans supported languages without shipping tree-sitter grammars to remote hosts.
  It indexes declarations with their files; call relationships are resolved by name on demand, while MCP's `precise` mode asks a language server.
  Lean's static declarations give a file an outline before `lake serve` answers; namespace spans nest their members, and comments and strings are masked before scanning.
  Typst's are its `=` headings, each spanning its section, which give a `.typ` file an outline and a sticky title without tinymist and in a terminal editor (user decision 2026-11-07).
  One pass tells its markup from code, math, raw text and comments as Typst's own lexer does, and against tinymist's outline of the 928 files in tinymist's sources it missed only the headings that open a content block (`[= Title]`).
- **Graph** (user decisions 2026-11-21): the Graph tab's nodes and edges come from the index, `graph_around` answering the files around a few keys and `graph_all` the whole vault, each one `Vault` call that a remote vault answers on its host.
  Links, embeds and tags are read from `links` and `tags`, and a note that links name but nobody wrote is a ghost keyed by the path New File would give it.
  A code file's imports have a table of their own, `imports`, so backlinks, missing notes, move rewrites and PDF highlights never see them.
  `code::imports` reads Rust's `mod` and `use`, Python's `import` and `from`, a script's relative `import` and `require`, C's `#include` and the imports of Go, Java, Kotlin, Lean and Typst from the masked text, and leaves out the standard library's crates, a script package's and a Typst package's, which name no file of the vault.
  Each import finds its file through `files.module_key`, a file's name or, for a `mod.rs`, a crate root (`lib.rs`, `main.rs`), an `__init__.py`, an `index.ts` and a Go file, its folder's, and `import_rank` then takes the exact path where the import names one (Rust, a relative Python import, a script's `./x`, a relative Typst path) and otherwise the nearest file whose path ends in the import's, so each of many projects in one vault gets its own `utils.py`.
  A Rust `use` of another crate is read in the folder of the `Cargo.toml` whose `[lib]` or `[package]` gives that name (`crates`, `accent-core` read as `accent_core`), so a workspace's crates find each other and one from crates.io finds nothing.
  A Rust path's last two names may be an item, or a module written inline and its item, so it falls back to the module above and the one above that, a crate root among them, and a `#[path = "…"]` module is read where the attribute puts it.
  `use super::Item` and `use super::*` name the module above, but where that is the crate root, which every module uses, they are left out as `crate::Item` is, so the root is no hub of the graph (user decision 2026-11-24).
  On this repository the rows within a crate went from 70 of 2004 unresolved (2026-11-23) to none of 2943, a module the file declares (`use log::same_head` beside `mod log;`) now read as well, and the 601 to its other crates all resolve (2026-11-24).
  What stays unresolved is the 900 to crates.io's crates, among them 8 to a module a glob brings into scope (`use super::*`, then `use attach::InsertAt`) and a macro re-exported by `use`, which read as crates.
  An import nothing in the vault answers is never drawn, and a Go import names a package, so it is an edge to each file of that folder but its tests.
  The force layout (`graph::layout`, d3-force's model over a Barnes–Hut quadtree) lives in core as plain data that a worker thread steps, so Android can draw the same graph later.
  The Graph tab's find bar asks `search_files`, the files a query's text is in, best first and with no row made for them, kept on the host to the graph's own files, so only their bodies are read and a remote vault sends back no more than the graph holds.
  Over the 3,762 files the whole vault's graph of the generated vault shows by default that took `the` from 205 to 124 ms and `a` from 245 to 169 ms, while a remote vault sends the list, 211 KB, with each query (AMCOMP release, 2026-11-29).
  With its orphans the whole vault's graph holds nearly every file, so it asks of all of them, which reads no more and sends no list.
  It runs on the graph's own connection, so it neither cancels the Search pane's query nor is cancelled by it.
- **Mid-word search**: a second FTS5 table, `notes_tri` (trigram tokenizer, `detail='none'`), names the files a text sits inside a word in, since a term index answers "starts with" and never "contains".
  It folds case and Latin diacritics as the prefix index does (`remove_diacritics 1`, so `cafe` finds `Unicafé`), and every three characters of each word of the text name its candidates, which are then read for the text itself and never matched with a `LIKE`, whose `%` and `_` are wildcards.
  A text with no word that long gives it nothing to look up, so every body is a candidate then, and a text that short is in so many files that the first few fill the list.
- **A query is one text and qualifiers** (user decisions 2026-11-03, 2026-11-29). `accent_core::query` reads it where the index is, the host for a remote vault, and `index::filter` turns each qualifier into a condition on the file the rows come from.
  Every token that is no qualifier is part of the text, punctuation included, in the order typed with one space between them, so a query is found whole as VS Code finds one.
  The text is found as typed, inside words too, with case and Latin diacritics folded and a space standing for any run of whitespace, so a sentence a note wraps across two lines is still found.
  A body is searched for it with a regex in which each of its characters stands for every character folding takes to it, so a scan costs what an exact search's does, and each place the regex finds is read again by folding itself (`Needle`).
  A row is one occurrence of it, marked in its line.
  Its files come best first, and those the prefix index holds the text's words in as one phrase, its last word as the start of one, lead by an exact title and then by `bm25`, the title weighted 10 and the body 1.
  The rest follow with a title holding the text first and then the smallest file, being those the text starts mid-word in or holds no word of (`- [ ]`), and the prefix index narrows them to the files holding what follows the text's first word as a phrase, since that starts a word wherever the text is.
  Their bodies are read in that order and only until the list is full (`Index::candidates`), so a common text costs the ranking of every file holding its words and a rare one the reading of every candidate.
  `#tag` and `tag:a,b` take a tag or one nested under it, case aside, and `path:` takes a piece of the vault path.
  `kind:` names one of seven kinds kept in `files.doc` (schema 18), which are note (markdown and org), pdf, diagram, notebook, code, text and image. Tables and configuration files count as text, and a draw.io `.xml` or a marimo `.py` is known by its bytes.
  `links:` and `linked-from:` follow the links the index resolved, and a dangling `links:` finds the notes waiting for its note. `has:highlights` is a note quoting a PDF's highlight or the PDF it quotes.
  `modified:` takes a day (`2026-10-01`), a span of days (`a..b`) or an age (`12h`, `7d`, `2w`), and a later time is greater, so `>7d` and a bare `7d` are the last seven days.
  A `-` before any of them leaves out what it names, and so does one before a quoted text (`-"foo bar"`), while before anything else it is text (`--force`).
  A comma list takes either of its values, and everything else is ANDed, with no `OR` and no parentheses.
  A name the language does not know is text (`std::vec`, `TODO:`) and a known one with nothing after it yet is passed over.
  One with a value it cannot read is an error that says what it takes.
  A quoted token is text whatever it says, its quotes taken off, which is how `"#include"` is looked for.
  A relative date follows the host's clock and a day its zone.
  Qualifiers alone list their files, newest first, with no line quoted.
- **PDF text** (user decision 2026-10-24): a PDF's text is the body of its row, as any other file's is, its pages joined by form feeds, so every kind of search finds it and the page of a match is the form feeds before it; a row of its own per page in a second pair of FTS tables would have been a second ranked, mid-word and exact path, whose scores do not compare with the first's.
  A pass of its own reads it behind the walk (`accent_api` `local::pdf_text`): a thread and an index connection of its own at the lowest priority (nice 19 on Linux, utility QoS on macOS), started once a walk has finished and again for a PDF the watcher saw change, taking 16 PDFs at a time (`text_pages` -1) newest first, its writes short transactions of at most 256 KiB of text, a PDF's text kept only where its row still has the stat it was taken at — a save's reindex waits for one of those at most.
  Locally pdfium reads it, a page at a time, the text its find searches (2 ms a page on a 383-page manual, where `pdftotext` took 18 s), in a process a PDF: the app run again under `ACCENT_PDF_TEXT` (`pdf_text::set_reader`), as limited as `pdftotext` is, because one page of millions of glyphs costs pdfium hundreds of megabytes and an in-process read is the likeliest way the app grew to 10 GB and took the desktop with it (2026-10-27); that process sets its limits itself, so the app spawns it rather than forking itself for a `pre_exec`, which copied the app's page tables for every PDF (25–35 ms at 1 GB, seconds under load) and stalled the pen mid-stroke; a remote vault's static server has no pdfium, so its host reads with poppler's `pdftotext`; each reader is killed on a stop or after 60 s and limited to 1 GiB of data, and a host without `pdftotext` leaves its PDFs as size and date, saying so once and taking none, so poppler installed later reads them at the next open.
  A PDF holds at most 1 MiB of text, whole pages, and its first 2000 pages; there is no cap on the vault, whose PDFs are the reader's library. A changed stat drops the text and reads it again, except after the app's own write of ink, highlights or typed text with no page edited, which keeps it (`Index::restat_pdf`): reading a 384-page PDF again took 0.6 s of CPU a save, once a second while drawing; a scanned PDF holds its page count and no text, a broken or encrypted one nothing, and one whose reading ended its process (a pdfium crash) is not read again until it changes, so a crash is no crash loop.
  Only a vault that stays open reads (the app, `serve`, `mcp`; not a one-shot `accent-cli` query, not Android), and a second process sharing the index takes the PDFs the first has not; the generated vault's 12 975 one-page PDFs took 13.5 s after its 10 s first walk in-process, and take about 15 minutes at 70 ms a reading process (2026-10-27).
- **Index writes**: every write transaction is `BEGIN IMMEDIATE` (`Index::write_tx`) — a deferred one that reads before it writes gets SQLITE_BUSY without the busy handler ever running, which is the "database is locked" an autosave's reindex raised against the git refresh's write.
- **A shared index**: the app, `accent-cli` and `accent-cli mcp` open a vault's one index file together, each with a worker and a watcher of its own — a second file would be a second cold index of the vault.
  A row is written as the transaction writing it finds it, never as the walk's diff saw it, so a note the other process indexed in between is rewritten rather than added twice; and the watcher's news of a file whose row is already up to date reaches the window unless the file is as this process's own last write left it (`Worker::mine`), the other process having taken the change in first.
  A save hands the worker the etag it left, which the worker holds before it reads anything else in the batch: a late echo of an earlier change, read after the save landed, finds the save and is no news either.
  Which of a new or an edited file it was the index cannot say, so its folder's listing is news as well.
  An index a newer build wrote is refused and never deleted under it.
  An older build still holding an index a newer one has replaced goes on reading and writing its own unlinked copy until it is restarted, and a connection it opens anew is refused, so a schema bump never mixes rows in one file.
  One opener at a time decides whether the file stays, under a lock beside it, so two openers of a stale index never delete each other's new one.
- **Saves**: `canonicalize` → temp file in the same directory, created with the mode of the file it replaces → fsync → mode, uid and gid kept → rename, gated on an etag `(mtime_ns, size, ino)`, which a read takes through the handle it reads — safe under Syncthing, and never over a change nobody has seen (States, Saving never answers a question).
  The etag is checked right before the rename, the saves of one file in the process taking turns at the two; a write by another process between them is the one still lost, Linux having no rename that replaces only the file checked.
- **A new file** takes the mode a new note gets from the umask, not a temp file's 0600 — an image or a drawing nobody else on a shared vault could open.
- **Syncthing**: `*.sync-conflict-*` files are never notes and get the resolve UI; symlinks dedup by `(dev, ino)`, loops and in-vault targets are rejected — conflict copies reach every device, and a vault links external directories in on purpose.
- **Symlinks out of the vault** are followed by every reader, but what leaves the app is held to the real root: the preview reads nothing a link takes outside it, nor is an agent over MCP, and a rewrite across the vault — Replace All, a move's or a page edit's link updates — writes no file a link takes outside it and reports it unwritten.
  Nothing on disk tells `code -> ~/proj`, linked in on purpose, from `keys -> ~/.ssh` in a shared or cloned vault; the user reading either in their own editor leaks nothing, an exported page or a rewrite nobody aimed at the file could.
- **A walk stays among documents**: a link into a system tree (`/proc`, `/sys`) or a FUSE mount (gvfs, the document portal, sshfs) is not followed, a linked-in tree is walked on its own filesystem, and a pipe, a socket or a device is never listed — gvfs shows a remote host's links as folders, which no loop check tells from folders (a build tree's `var/run -> /run` once walked a host's `/sys` without end), and reading a pipe waits for a writer.
  A link the vault's git ignores is skipped as an ignored folder is, and a link to a dependency tree (a linked venv) as that tree is.
  The file tree lists it a level at a time and a file opened in it joins the index (An opened file joins the index), just as VS Code's search, through ripgrep, skips such a link and searches a file there only while an editor holds it open.
  A gitignored link into a 49 GB data tree once grew an index to 15 GB.
  A linked folder keeps the vault's ignore rule, so the walk skips the folders its git ignores and indexes the files, which the tree dims as it does the vault's own.
  A vault that is itself on a FUSE mount is walked as any other.
- **Watch set**: one non-recursive inotify watch per directory the walk kept, plus each gitignored folder the file tree lists — a recursive watch re-adds every skipped tree, and the walk's own directory opens overflow `max_queued_events` into a rescan that loops.
  A walk's new folders are watched only once it ends, which on a cold index is every folder but the root, so each of them whose ctime, or the ctime of a file in it, is past the walk's start is walked again then, and a folder made in one after the walk listed it, or a file written in place after the walk read it, does not wait for the next walk.
  On macOS one FSEvents stream covers the root, and the same set decides which of its events stand: notify restarts the stream on every watch, which took 25 s for the generated vault's 2,715 folders and dropped what was in flight.
  FSEvents flags a path with what happened to it over the last moments, so the disk decides whether it was made, removed, or removed and made again.
  A file that is a symlink of its own hears of its target only in the target's folder, so that folder is watched too, unless a vault folder already is it (a second name for one folder would rename the first's news), and its news is routed back to the link.
  A link to nothing has no target to hear of, so it is looked at again after every batch of news and taken in once its file is there, its folder listed again, wherever in the vault the file came from.
  One to a file outside the vault waits for the next news from inside the vault or a Reload, which saves a watch on every such folder for a rare case.
  An alias, a second vault path to a file the index holds under another (a link into the vault, a hard link), is told of that row's news rather than indexed, which would make it a second row, and news naming the alias, a save through it included, is its row's.
  The row is the path no link leads to, then one in a linked folder that is no link itself, then the shallowest, then the first by name, so a link into the vault, or to a file in a linked folder, is always the alias of the file it names, and news of a second path, a link or a hard link made while the vault is open, makes it an alias at once (user decision 2026-11-18).
  When a row goes, its aliases are taken in afresh, so a hard link left behind keeps the file under a row of its own and a link to the file is one to nothing.
  A rename of accent's own takes the new path in before the old one goes, and in a folder the new path of every file a second path leads to, ahead of the folder's walk, so a hard link left behind is the alias of the file's row there.
- Events are debounced for 300 ms, each path keeping its last state: the debouncer drops a create followed by a remove as a file that never was, and a save's rename over a file reaches it as a create, as does a file moved in from outside the watch set, so creations and such moves are handed to it as writes and a delete right after either is still heard (on a host too, `serve` running the same watcher).
  A delete of a file renamed within the window takes the rename's place in the debouncer, so it is handed on behind a removal of the old name, which would otherwise keep its row.
- A change of the watch set (a repository's `.git`, a new directory, the end of a walk) is applied to the running watcher (`Watcher::set_dirs`), never by rebuilding it, so no event already queued is lost; only crossing the inotify budget, either way, swaps it between inotify and polling.
  A watch inotify refuses for want of budget, which other programs spend too, swaps it to polling for the rest of the session rather than leave a folder unheard, and the reader is told once, `fs.inotify.max_user_watches` named.
- **A walk is of one folder where it can be**: Reload on a folder, an edited `.gitignore` below the root, and a folder holding files that is moved in, renamed or changed in place (a `chmod`, a `touch`, which the watcher reports as the same change) walk that folder alone, under the ignore rules of every folder above it and refusing a second way into a folder the vault already links in (`Index::reconcile_with`'s `dir`); the root's `.gitignore`, a lost event and a resume walk the vault.
  On the generated vault a folder of 29 to 760 entries walks in 5–9 ms against the whole vault's 116–130 ms.
- **A walk reports what it wrote**: every file whose row a walk wrote, directories aside, reaches the window as `Event::FileChanged` once the walk ends, as a watcher event would — the watcher's news of a change a walk took in first reads as no change, and an open tab would never hear of it.
  An open tab reads again only a file its etag says moved.
  A reconnect is news no walk brings — the old server or another accent on the host may have taken the change in first, and the new server's report can land before the window may ask — so every document open across the drop looks at its file again once the host answers.
  A first index of the generated vault is 39 010 such events, one 20 ms turn of the window's event pump, and 4.5 MB over a remote link.
- **Delete** is the system trash (`gio::File::trash`) — Syncthing propagates the deletion and Files restores it; on a remote vault it is permanent behind a dialog, the static server having no trash portal.
- **Moves keep their links**: a rename or move rewrites every wikilink, embed, markdown link, reference definition and HTML `src`/`href` it would leave naming the wrong place, in the notes pointing at what moved and in the moved notes, after one Update Links? question naming only the notes that change.
  One question per link: from its note's place after the move, does it still find the file it found before?
  A wikilink resolves by name, so it changes only when its key no longer names the file and keeps its author's spelling; a markdown link is a path, so it becomes the percent-encoded relative path from its note's new folder; nothing the index did not resolve to a vault file before the move is touched.
  A link written to an alias's name (Sidebar) follows the alias and not its file, so renaming the file leaves it as written, leading on through a hard link and nowhere through a link into the vault, and renaming the alias rewrites it.
  A move refuses a taken name in the rename itself (`renameat2`'s `RENAME_NOREPLACE`, `renamex_np`'s `RENAME_EXCL` on macOS), and only a filesystem without that flag, NFS or an older FUSE daemon, gets a check before the rename, which a file made in between still beats.
- **Attachments** go where the vault's `attachment_folder` says, with Obsidian's meaning: empty is beside the note, `./sub` a folder there, anything else a folder from the vault root, `/` being the root.
  They are written through `Vault::write_file`, over ssh on a remote vault, whose index is then told at once as a local write tells its own, the write returning once the index holds the file, so the embed and the preview's first render find the image by its name rather than racing the host's watcher — a vault kept in both apps files its images the same way.
- **Remote vaults** follow Zed: the system `ssh` binary with one ControlMaster per vault (`ControlMaster=auto`), and a musl-static `accent-cli serve`, built for x86_64 and aarch64, of which a connection uploads the one the host's `uname -sm` names, under the blake3 hash of the two (in a package, of the SHA-256 digests its archives' sums give), driven by JSON-RPC over the session's stdio; index, watcher, search, git, language servers, debug adapters, kernels and shells run on the host — `~/.ssh/config`, ProxyJump and the agent stay ssh's job, the hash is the version, and a static binary starts on any distribution.
  A host of any other kind is refused, saying what it runs and what the server is built for, rather than sent a binary it cannot start.
  The Flatpak carries the server for its own machine only, Flathub never accepting a build that holds another architecture's binaries (user decision 2026-10-13), so it refuses a host of the other one, naming the one it carries. sshfs needs no code: a mount is a local vault.
  Builds pack each server as an XZ archive with its sums beside it, the SHA-256 digests of both and the binary's length, and the native packages and Accent.app carry only these two files, the binary's digest naming the build without the binary.
  The Flatpak keeps its one raw server beside them, since its local shells and ghost text run it.
  The host probe checks for `xz`, and a host with it receives the archive, while for one without the window unpacks the archive in memory, checks it against the digest and sends the raw binary.
  Each upload uses its own temporary file, so clients uploading together cannot overwrite each other's bytes. The host checks decoding and uncompressed length before replacing the installed server; upload progress counts the bytes sent.
  Upload cleanup retains older executables while a host process uses them, so a held shell or another window keeps its matching client; a later upload removes them after those processes exit. Without `/proc`, cleanup leaves older builds in place.
  An address whose host or login begins with a dash is refused, and every ssh command line puts `--` before its destination, so no address can become one of ssh's options, a local `ProxyCommand` among them (security audit 2026-11-17).
- **Remote prompts**: `SSH_ASKPASS` points back at accent, which runs as its own dialog under `ACCENT_ASKPASS` — a passphrase or a host key reaches a window, not a terminal nobody watches.
- **Command line**: read by hand in the running instance (`Shell::command_line`), which GApplication forwards every launch to.
  `accent --help`, which lists the launch forms, `--version`, an unknown option and `--export` are answered by the launching process before `app.run` — past it the arguments reach an instance whose terminal is not the caller's, and GApplication's own option parsing would take the flags out of the arguments that hand parsing reads.
- **`accent --export FILE` writes a file out as its Export as… does**, with no window (user decisions 2026-11-28), a note or a notebook as its HTML page, or as its PDF where `--format pdf` or OUT's name asks for one (user decisions 2026-11-29 and 2026-12-07), and a diagram as a PDF of every page, of the one `--page N` names (counted from 1), or as a PNG or an SVG of one page, the first unless `--page` says.
  A note's PDF takes the Preview Font and the Paper Size `config.toml` gives, as its window's Export as PDF… does, and there is no `--paper`.
  A PDF's copy needs its tab, which holds the notes' highlights, so it is refused with the reason.
  The format is `--format`'s, else OUT's extension, else the kind's own, and the file goes beside FILE under the name Export as… offers, or to `-o OUT`, `-` being stdout as a FILE of `-` is a diagram on stdin.
  Pictures are found beside FILE, as for a file from outside the vaults, or with `--vault DIR` as DIR's window finds them, by their path from its root or by a bare name through the index the app keeps for it, which is read alone and never brought up to date.
  `--max-size PX` keeps a PNG's longer side within PX pixels, and a diagram's pictures on the web are left out, since a download per export would tie what it writes to the network.
  It needs a display all the same, as GTK lays out the text it draws.
- **GNOME's search** (user decisions 2026-11-29) is answered by `accent --search-provider`, a process of its own that owns `io.github.stroblme.Accent.SearchProvider`, never starts GTK and ends 30 s after its last answer, D-Bus starting it from the `.service` file installed beside the shell's `.ini`.
  It asks the index of each local vault in the recent list, read alone as `--export` reads one, for the files holding every one of the shell's terms anywhere and in any order, each folded as search folds its text, as GNOME's own searches take the words typed into the overview, where the Search pane finds its text as one (user decision 2026-11-29).
  A qualifier such as `tag:` is a word there like any other, and five files a vault are kept, first those a term starts a word in, by `bm25`, then the rest, smallest first.
  A host's vault, whose index is on the host, answers nothing, and neither does an index another accent version wrote.
  A row is the file's title or name over the line of the first term its body holds, or over its vault and folder where that line only repeats the name or the title alone holds the terms, with the icon of its type.
  Opening one runs `accent <vault> <file>` as a launch does, and the shell's More Results opens the app on its last vault, since no launch reaches the Search pane.
  Flatpak exports a provider switched off, so there it is switched on in Settings › Search.
- **A master is adopted by a command, not by `ssh -O check`**, which asks only the process on this machine: one that is up but opens no session on the host (a session too many, a login that has lapsed since, as a cluster's key unlocked for hours does) would send every one-shot to a connection of its own that `BatchMode` refuses.
  It is retired with `-O stop` — the shells it carries go on — and a fresh one dials, prompting where the attempt may, so Reconnect is a new login rather than the same failure.
- **Remote bytes** never travel in the protocol: a reader that needs a real file `fetch`es it over the master into a cache keyed by etag — base64 through a JSON parser is neither fast nor debuggable.
  A file crosses a chunk at a time, never whole in memory, and lands under a temporary name that is renamed over the file once every byte is there — a `.part` file of the transfer's own here, a counted `.accent-` file on the host — so a transfer cut off either way leaves the last good copy, and two transfers to one name never write into one temporary.
  A fetch and a push of one file take turns on its stamp, so the copy and the etag it was fetched at always belong together, and a rename carries both to the new name; a write-back never brings back a file moved or deleted on the host while it was on its way.
  A file a tab opens is fetched for that tab and any other waiting on it, and the fetch ends once the last of them closes, or the window does, leaving the copy cached before it, if any, as it was.
  The stamp keeps the copy's own etag beside the host's, so a copy written here since — the pen, a page edit — is never fetched over, and a push of one that was not sends nothing.
  A push checks the host's etag before its first byte and again once its last is there: the bytes are staged beside the file and the host's server lands them as a save lands (Saves), or, the file having been edited meanwhile, drops them and the push goes beside it as the conflict copy.
  A PDF's save keeps the file it read and puts the session's section after it, so its push stages only that section where the host's file starts with the same bytes, which the host checks by their digest before it puts them in front of the section.
  A section writes its objects in the order they were last set, so it grows at its end, and a push sends only what follows the start it shares with the last push's section, so the pen's pushes on a 100 MB scan sent 21–23 KB each, two strokes a push, where they once sent the whole file and then the session's whole section, 203 KB after 24 strokes (2026-11-13).
  A link lost between the two leaves the staged file, which the next push or save in parts into that folder removes once it is an hour old, as no staging in progress is.
  A commit whose answer never comes, past its deadline or with the link, is found by the next push, since the host's file then carries the etag of the staged one, which the push asks for and keeps in the stamp before it commits.
  A host that does not answer that question is not asked to commit, so the window's own bytes never come back as a conflict copy.
  A copy between two vaults streams the same way, straight from one machine to the other: down into a `.part` linked to its name only while nothing holds it, and host to host through this machine, one host's `cat` piped into the other's upload, neither host reaching the other.
  A folder's Download… is the host's `tar` of it, one stream over the master unpacked here as it comes behind a first line counting its files for the status bar, so it takes everything on disk under the folder as `scp -r` would, gitignored files and dependency trees included, and a link stays a link (user decisions 2026-11-29).
  The walk a paste or a drop copies by would pay a session and a round trip for every file, and 3000 small files over a VPN link took 18 s as one stream, where file by file 300 of them took 86 s (2026-11-29).
  It fills a hidden folder beside where it lands, renamed into place only once the host's `tar` has said all of it went, under the folder's name or `notes (2)` beside one already there, so nothing here is touched, and a stop, a lost link or a file the host could not read takes the hidden folder away again.
  GNU `tar`'s exit 1, which says only that files changed while it read them, still lands the folder as it was read, and the toast says so ("Downloaded notes; some files changed while being read"), while any other exit leaves nothing, BusyBox's and BSD's exit 1 for a file they could not read among them (user decision 2026-11-29).
- **Remote lifetime**: one `serve` per window, ending on stdin EOF or after 90 s in which nothing came from the window once it has been pinged; closing stops it and cancels the forwards but leaves the master its 60 s ControlPersist — no zombies after a link that dies without closing, and a reopen within the minute skips the handshake and the passphrase.
  Its kernels end with it, as its debug sessions do.
  A server whose index is slow to open, on a slow disk or with a large WAL to recover, says so every second, which keeps the window's `hello` waiting and its banner saying "Opening the index…", and it ends at the first word nobody reads, so a Reconnect never meets it still opening the index beside the server it starts.
  The close runs on a thread of its own, which the app waits for on its way out: it is a second's wait for a wedged server and an ssh run per forward, which a window closing would otherwise hold the main loop for.
- **Remote requests are bounded on the host**: a request line holds 64 MiB at most, four times the longest note a tab opens, and the window measures each request before sending it, so one that is too long fails alone with its own error while the host reads past any such line.
  A save longer than that goes in parts, each appended to a temporary beside the file on the host and landed by a commit as one save lands, so a save cut short leaves the file as it was, and a temporary that never lands goes when its server ends (user decision 2026-11-25).
  It is named as a staged push is, so the hour-old sweep takes one a killed server left, and its server marks it written every ten minutes while it lives, so a part crossing a slow link for over an hour is never swept from under its save (user decision 2026-11-26).
  At most 64 requests run at once and 1024 more wait in the order they came, and one beyond that is answered at once that the host is busy.
  One writer thread takes every answer and event, so a link that stops taking bytes holds up the workers but never the reading, and pings and cancels still get through, a cancel dropping a request that has not started.
- **A remote call waits as long as the link is talking** (user decision 2026-11-07): its deadline, 10 s or a host bound and a round trip, counts from the last byte either side read rather than from the request, so a 16 MiB note crossing a slow link for minutes as one line is a busy link and not a lost one.
  Any byte counts, since the answers queued behind a long one on the host's one writer cannot arrive before it either, and a call on a quiet link still ends at its deadline.
  The window pings once a second, and the host's reading answers each at once (`pong`), which times the link for the status bar and is the one line that counts for no deadline, so a call no worker answers still ends at its own.
  A host still opening its index reads no ping, so a ping counts as waiting only once the host has answered one.
  The host counts its silence the same way, the window's pings waiting behind a long request on its one writer, and says once a second while a request line is still arriving (`receiving`), since ssh takes up to its 2 MB window of the line before it has crossed and the call's deadline starts there.
  A cancel never waits behind such a request, which held the window's main thread for the whole of a 16 MiB save when a dropped request's cancel went out on it, and one that finds the writer busy goes after it from the heartbeat's thread.
- **Remote session**: stays on this machine, keyed by the `ssh://` address — where the windows and tabs were is a fact about the desk, not about the files.
- **Git**: shell out to the `git` binary (Zed's choice) — least code, and hooks and credential helpers work.
  The repositories are the vault root's plus every indexed directory holding a `.git` entry — a stat per directory the index already lists, not a second walk.
  The vault worker watches each `.git` (`packed-refs` with it), its `refs`, and every folder under `refs/heads` and `refs/remotes` — a push moves a remote-tracking ref and nothing else, `feature/x`'s a folder down — on both backends (`Event::GitChanged`), the one mechanism that also works on a host.
  A folder of refs made later, a first `feature/…` branch or a new remote's first fetch or push, is watched once its making is reported.
  A window without a vault can show Git for the focused terminal's live directory: local calls use that directory's ancestor repository, and SSH calls use a short `accent-cli git-rpc` request on the shell's host without opening an index. Changing tabs or losing the link clears the old repository. Host file changes open a read-only diff; binary and merge-conflict files ask to be opened in the host's terminal. Untracked host files cannot be discarded in the pane; remove them in the host terminal. The sidebar remains hidden by default; holder facts refresh on shell reports and, while the active window shows the Git pane, every 3 s.
- **Git processes** run in a session of their own (`setsid`) and are stopped as a group, and a dead link is given up after 15 s (ssh `ServerAlive` 5 s × 3, TCP keepalive for http, unless the user's own ssh or `http.keepAlive*` says otherwise) — a stopped git removes its lock, and a vanished remote does not hang the pane.
- **Held shells**: every shell runs under `accent-cli hold`, a daemon of accent's own keeping a `vt100` model of the screen, reached by a dtach-style `attach` in VTE's pty, locally and over ssh alike — a layout-only restore loses the running build, and tmux would put its prefix key in every tab and have to be on every host.
  Its socket is `$TMPDIR/accent-<uid>/hold-3.sock`, versioned — `$XDG_RUNTIME_DIR` goes at a full logout. Existing version-2 shells are discovered, listed, attached and ended through their original holder using the unchanged terminal wire; new shells and scoped MCP operations use version 3. MCP sharing of a version-2 shell reports that its holder is too old.
  A live holder of any other version is ignored, its shells out of reach: one left running on a host would otherwise stop every new shell there. An unreadable listing or the same shell ID in multiple holders stops attachment with an error rather than silently starting a replacement. A reconnect to a version-2 shell stays with that holder even if it disappears. Socket versions change only for incompatible wire changes.
  A command line for the shell to run in place of its prompt (`attach --run`, the user's commands: Terminal) travels in the HELLO's environment as `ACCENT_RUN`, so a holder from an older build starts a plain shell rather than refusing the frame, and the socket keeps its version.
  The holder also writes a shell's output to disk for Restore Terminal Output (Terminal), being the one that sees it after its window has closed, once a minute while the shell prints and a last time as SIGTERM, SIGHUP or SIGINT ends it, as a logout or a reboot does.
  It writes only while the folder the app makes for its state directory is there, so the app's switch reaches every live and detached shell at once, and a host's shell, whose host has no such folder, is told by each attach instead (`attach --keep`, travelling as `ACCENT_KEEP` as the command line does).
- **Language client**: our own tokio client in `crates/lsp`, protocol types transcribed from `lsp-types` (MIT), one process-wide runtime — `lsp-types` is unmaintained and `async-lsp` pins an old one, and `accent-core` stays runtime-free for Android.
  A request is given 10 s, the handshake 120 s (user decision 2026-10-09): a cold `lake serve` loads its package before it answers `initialize`, past 10 s on a busy machine, and a missed handshake left the tab without a server until Restart File; a remote vault's `open_document` waits as long plus a round trip.
  A remote vault's window sends the host only what changed in a document since the text the host holds, as LSP's incremental sync does, so a line typed into a 16 MB note is a line on the link.
  It opens a document by the digest of its text, which the host then reads from its own file where that file holds the same text, so opening a note puts none of it on the link, and a text the file does not hold, a notebook's cells or edits not yet saved, follows whole.
  Each message gives the text a version no message gave it before, and the host takes an edit only of the version it holds, so one lost on the way or arriving late is refused and the whole text follows.
  A server's `workspace/applyEdit` is taken only while a command accent asked it to run is running, and its edits come back as that command's answer; at any other time it is refused, as on a remote vault there would be nobody on the host to ask.
- **Debug client**: our own tokio client in `crates/dap`, over the language client's framing and its one runtime, types transcribed from the DAP JSON schema (MIT) — DAP frames messages as LSP does, and no maintained crate carries its types.
  A request is given 10 s; a `launch` and a REPL `evaluate` wait as long as they take, the first answering once the program runs and the second running the reader's code, and neither is cancelled at the adapter, debugpy having no `cancel`.
- **Kernel client**: our own tokio client in `crates/jupyter`, speaking Jupyter's messaging protocol to an ipykernel over ZMTP 3.0's NULL mechanism — DEALER for shell, stdin and control, SUB for IOPub, no heartbeat: the kernel is our child, and its exit is how a death is heard. zmq.rs would bring a second async stack and a regex engine into the uploaded server, and libzmq is C++ to cross-compile for musl.
  The sockets are unix sockets in a folder of the kernel's own that only the user can enter (`ipc` transport), the messages signed with HMAC-SHA256 under the connection file's key: a TCP port on the loopback is anyone's on a shared host.
  A message is read up to 64 MiB across its frames and up to 64 frames, and one past either is read through without being held, whatever size its peer announces, so that its run only says it was left out (user decision 2026-11-06).
  What is read waits in a queue of 16 messages, past which the readers pause and the kernel's IOPub drops what its own queue cannot hold, as ZeroMQ does for any slow subscriber, while what goes to the kernel is the window's own requests and stays unbounded.
  A run whose reply has come is over once IOPub has said nothing of it for 4 s, as nbclient waits (`iopub_timeout`), since an `idle` that IOPub dropped, or never sent because an interrupt left ipykernel's output lock held, would keep it running for good.
  Such a run ends muted when IOPub never sent what a kernel publishes before its reply either, its `busy` or a failed run's error, which is how a kernel whose output has stopped for good shows, the interrupted run's reply coming 20–45 s late without its `KeyboardInterrupt` and every later run's with nothing on IOPub (ipykernel 7.4.0, 2026-12-15).
- **Language API**: one `Language` trait over a real server and the index, async `Vault` methods returning a `Task` that cancels at the server when dropped and lets go of the thread waiting on a host at once, positions in characters — every text tab and notebook cell takes one path, the features asking a `lang::Editor`, a code tab's view over its whole document or a cell's over its lines of the notebook's document of its kind, and a completion typed past is not answered into the void.
- **Debug API**: a façade group of its own, `Vault::debug_*`, keyed by a session number the window picks, not the `Language` trait — a session is a program, not a document, and outlives any tab of its files; the number lets its news (`Event::Debug`) arrive before the start is answered.
  Its adapter runs where the vault is and ends with Stop, with the program, or with the vault and so the window — one still starting as the vault closes too, which ends itself rather than register after the vault has stopped the rest.
- **Kernel API**: `Vault::kernel_*`, keyed by a session number the window picks, as the debug sessions are, each run's news (`Event::Kernel`) under the run number the window gave it.
  The kernel runs where the vault is, beside `serve` on a remote vault's host, its sockets never leaving it, and ends with Shut Down Kernel, its tab, or the vault and so the window.
  A notebook's cells are debugged in its kernel (`Vault::debug_kernel`), whose ipykernel takes the Debug Adapter Protocol in `debug_request`s on its control channel and sends debugpy's events on IOPub, and a bridge beside the kernel carries them to and from the debug client, so the session is an ordinary one whose Stop lets the kernel live on.
- A local window explicitly ends its vault's debug sessions, kernels and language servers on close: the last window can end the process before a retained vault reaches `Drop`.
- **Server roots**: a language server is rooted at the nearest folder inside the vault holding `.git` or one of its language's root markers (Lean: `lakefile.toml`, `lakefile.lean`, `lean-toolchain`; Typst: `typst.toml`, where a path written `/…` starts) — a Lean project is often a folder of a larger repository, and `lake serve` does not look upwards.
  A file under a `.lake` folder is looked up from the folder holding the outermost one: each package there has a lakefile of its own and no build, so a Mathlib file opened by Go to Definition is answered by the project's server rather than one that would start building Mathlib.
  A server command written `~/…` (the table's `~/.elan/bin/lake`, or a vault's own) is looked for in the home of whoever runs the server, the host's for a remote vault: a desktop session's PATH has no `~/.elan/bin`.
- **Gitignored folders are listed, not indexed**: the index never walks one, so a walk of their own lists their files (`walk::ignored_files`: the vault's walk entering them, every other skip holding, a dependency tree inside one too, a directory symlink not followed: build output's `var/run -> /run` once walked a FUSE mount without end) — the notes for Go to File and `[[`, every file for a link, which the index answers first and this listing after it.
  It is kept per vault where the files are, on the host for a remote vault, and walked again as Go to File opens, or first by whatever asks before.
  The walk is of the ignored folders the index's last walk found and the watcher has seen made since, the whole vault only before a first walk has ended: 4 ms for 531 files in an ignored folder of the generated vault, where the whole vault took 116 ms (2026-10-19).
  Indexing them again would bring back what an `mlruns/` of 40 000 files cost the cold index and the watch set.
  Nor does a setting name gitignored folders to index after all (user decision 2026-09-14): a folder that should be searched is a folder that should not be gitignored.
- **An opened file joins the index** (user decision 2026-10-19): one in a gitignored folder or behind a gitignored link, or in a dependency tree, or a gitignored file search leaves out, is indexed and searched once a tab opens it (`Index::keep_opened`, through `App::watch_folder_of`) — the last 100 so opened, kept across restarts in the index's `opened` table, the oldest leaving it as the 101st comes in.
  A walk, the watcher and a git refresh keep it: a full walk stats it again, its news is the index's while a tab holds its folder's watch, and it overrides `[search] exclude` too, which reaches the index merged with git's exclusions. Closed, it is as fresh as the last full walk (a start, a resume, a reconnect) or its next opening.
  A file outside the vault is not one: the index keys its rows by vault path.
- **A folder outside the vault is read only where it was named** (user decision 2026-12-10), as a shell's file is (`shell_file`), so a host's `serve` lists, watches, greps, reads and writes nothing outside the vault (`list_outside`, `watch_outside`, `grep_outside`, `read_named`, `save_named`) but what lies under a folder `outside_folder` answered for a shell's output, a link or the folder chooser.
  Its dangling links make no missing note (`Index::missing_notes`, `unresolved_links`), so opening a note in a gitignored folder adds nothing to `[[` completion, Go to File or MCP's `missing_notes` (user decision 2026-11-05).
- **Notes as a language**: the index answers for markdown through that trait — `[[` and `#` completion, `[[paper.pdf#` a PDF's bookmarks included, hover, definition (a link nothing answers to included, with the file New File would write for it), headings as symbols, backlinks as references, dangling links as hints, sections and fences as folds — one code path in the UI, and on a remote vault it runs on the host beside the files.
- **Tag completion suggests** (user decisions 2026-10-27): it lists the tags of the notes used lately first, as `[[` ranks those notes (user decision 2026-11-09), then those of the notes most like this one, those it has already left out of both, then every tag by use, with nothing marking a suggestion, and the popup ranks by what is typed as it does any answer. The notes most like it are found without a model: its words weighed by tf-idf against the index (document counts from the search index's own vocabulary, a word only it has counting for nothing), the ten that tell it apart most asked of `notes_fts` by `bm25`, and the twenty notes that answer lend their tags, each by how alike it is (`Index::similar_tags`). Worked out once a note until the index changes, about 50 ms on a vault of 3600 notes (2026-10-27), on the host for a remote vault; weak on a small vault, where it has few notes to go on. The front matter's `tags:` list completes too, as `tags: [a, b` or a `- a` item under a bare `tags:`, the item written as the list writes one, no `#` and quoted only where YAML needs it; a block item is one tag, commas and all, as YAML reads it.
- **Org files** (user decision 2026-10-24): an `.org` file stays a text file to the index and the tree, and opens as a note in org's syntax (`Flavour::Note(Syntax::Org)`), whose links, tags and headings the index and the notes provider read as a note's — the Outline, folds, the pinned heading, Go to Definition, dangling links as hints, backlinks both ways — through `note::Syntax`, one `match` per call between markdown and org rather than a trait.
  The reading is accent's own and line by line (`accent_core::org`), not a crate: orgize is dormant, organic unstable, what the index needs is all a line's, and the static `accent-cli` gains nothing.
  A heading's title is without its TODO keyword (`#+TODO` and its kin set them), priority, `COMMENT` and tags; the tags are its own and `#+FILETAGS`'s, the title `#+TITLE` or the file's name.
  `[[file:p]]` and `[[./p]]` are paths from the file's folder, as a markdown link's are, with org's search option after `::` their anchor (manual, Search Options in File Links): `::255` a line of whatever file it names, past the last line the last, as org's own goes to the end; `::/regexp/` its first match, ignoring case and read as accent's search reads a regular expression rather than Emacs's; `::#id` the heading whose `CUSTOM_ID` property it is; and `::*Heading` or `::Name` a heading or a `<<target>>`. Only a file link's digits are a line: `[[2024]]`, as org reads it, and a note's `[t](x.org#2024)` name a heading. Any other anchor is read by the file it lands in, as a heading's is, a `/regexp/` matching in any file, and one not there leaves the caret at the top with a toast naming what was looked for ("No match for /todo/ in main.c"). `[[*Heading]]` and a bare `[[Name]]` are org's links into the file itself, to a heading or a `<<target>>`; a web address in brackets, in angle brackets or plain is external. An `id:` link is not followed yet, nor any other link type, nor an absolute or `~/` path, which no vault path is.
  A block of code, an example, an export or a comment, a drawer, a `# ` comment, a `: ` line and `=verbatim=` or `~code~` hold none of them, and a block or a drawer that does not close before the next heading is plain lines, as org reads it.
  A note's `[[Note]]` reaches `Note.org` as it reaches any file, `Note.md` winning by its shorter path; a move or a Save As rewrites an org file's file links by org's rules, its `file:`, `::search` and description kept, and `./` kept in front of a path written without `file:`, without which org reads it as a heading's name.
  `[[` completes a file as org links one from the file's folder, `[[file:<path>][<title>]]`, a note's or an org file's title its description; a `:` in a heading's tags or on the `#+FILETAGS:` line completes a tag org can spell (no `/`), `#` offering nothing, as it opens every `#+KEY:`.
  Its page is made of the blocks a markdown note's is (`org::page`, user decision 2026-10-29), read line by line as the index reads the file and written by the same writer, so the preview, Print…, the exports and Android's rendered note show it as they show a note: headings with their TODO keyword, a done one faded, and their tags as written, `:a:b:`, each a link to the tag's notes as a `#tag` is; emphasis, `_underline_` underlined, `=verbatim=` and `~code~` as code; links, a file link by its path from the file's folder as a markdown link is and a picture's without a description as the picture; formulas, `\(…\)` and `$…$` in the line, `\[…\]`, `$$…$$` and a LaTeX environment (`\begin{align}` to its `\end`) on their own; `\\` ending a line a line break; `\vert{}` a pipe, as org's entity; lists with their boxes, `[-]` the box in progress, an ordered one counted from its first item's cookie (`[@3]`) and on from a later item's; description lists; tables, the rows above the first hline a header where rows follow it, a column aligned as its cookie or its numbers say, as org's own Tab aligns it; blocks of code, examples and quotes, a line's escaping comma taken off as org takes it, `: ` lines an example, verse, each line on its own, and a centre block centred; footnotes, an inline one (`[fn::text]`, `[fn:name:text]`) defined after the page, where org's export puts every one; and sub- and superscripts in braces (`H_{2}O`, org's `^:{}`), so `snake_case` stays as written.
  What org's own HTML export leaves out by default is left out: the `#+KEY:` lines (`#+TITLE` too, as a markdown note's front matter is), drawers, comments, comment blocks and export blocks but HTML ones (HTML of the page, as a note's is), a heading's priority and planning line (`SCHEDULED:`, `DEADLINE:`, `CLOSED:`), and a heading marked `COMMENT` with its section.
  Its formulas are read after the definitions any of them makes, as a note's are (Preview), and after those on its `#+LATEX_HEADER:` lines, which org's own LaTeX preview and export read too (user decision 2026-12-07).
  A `#+LATEX_HEADER_EXTRA:` line, which only the export reads, is passed over, and so is a header's `\usepackage` or anything else that defines no macro, while a definition there that does not hold is a warning on its line.
  A link to a heading or a `<<target>>` of the file scrolls there, a target first as org searches, and to a heading's `CUSTOM_ID`; a target shows nothing, and an `id:` link or any other link type is its text.
- **Word suggestions**: prose (markdown, org, LaTeX, Typst, BibTeX, reST, plain text) gets a second completion source under the first: the document's own words, most used first, then the system hunspell stems, 40 at most — the text's own words are the likeliest next ones, and hunspell's `.dic` is already installed for libspelling.
  A preference, Word Suggestions, on by default, takes them out of the popup and lets the dictionary go, read again where the vault is (on the host for a remote one) on the first word asked for once they are back on.
  Inside a LaTeX `\input{…}` the words give way to the files texlab leaves out, all but the `.tex` ones (an exported `.pgf` plot, say), and the folders: from the folder being typed, read from the document's own, by their whole name, LaTeX adding `.tex` only to a name without an extension, and listed by the vault's own `list_dir`, on the host beside the files.
- **Ghost text** is LSP `textDocument/inlineCompletion` from merl, painted by the view and never put in the buffer — any server answering the standard method works, and a suggestion costs no undo step, save or reparse. merl hears `didSave` when a document is left, not on each autosave.
  It keeps its last whole build of the vault's index in `$XDG_CACHE_HOME/merl/<hash>/index`, about five times the notes' size, and maps it at a start to answer at once, so only a vault's first start waits for a whole build; a start or a `didSave` then reads only the notes changed since (merl, 2026-12-13).
  merl's C runtime is compiled into `accent-cli` (the `merl-sys` crate, a cargo git dependency on merl's repository) and runs as its hidden `ghost` subcommand, a process of its own speaking what `merl-rt` speaks (user decisions 2026-11-07), so ghost text ships wherever accent-cli does, the Flatpak and the remote upload included, for 70–85 KB of each binary and 30–35 KB of a compressed upload (2026-11-08), and a `merl-rt` on `PATH` no longer counts.
  The app names the accent-cli beside it at startup, in the Flatpak the static one in `lib/accent`, the one server run inside the sandbox, and `accent-cli serve` names itself (`language::set_cli`).
  `[lsp] ghost` in `config.toml`, globally or per vault as a server is, puts a command line of one's own in its place, a merl build being worked on, `--vault <root>` added.
- **Markdown styling** is computed in core as byte-range spans both apps apply, with the markup visible and styled beside a separate rendered preview, as in Apostrophe — one styling implementation; hiding the markup would be GtkTextTag work of its own.
  An org note's spans come from `org::analyze` in the same vocabulary, so it looks as a markdown note does (Editor).
- **Syntax highlighting** is GtkSourceView's language specs and style scheme, not core spans — 180 languages for no code; syntect in core is the path the day Android needs code.
- **No modes**: behaviour follows the file type, not a writing/coding switch — a mode is a setting to get wrong, and the file already says what it is.
- **PDF engine**: pdfium-render in core over a libpdfium fetched by `make pdfium` renders, reads text and searches; `crates/pdf` writes (user decision 2026-10-20) and reads the outline, the information dictionary and links (user decision 2026-10-29) — one BSD engine on both platforms with per-glyph text and nothing new to vendor; writing through it saved the whole file under its lock for every stroke, with whatever its renders had generated into the document.
  An edit goes into the session's update and pdfium is opened again over the file and that update (`PdfDoc::reopen`: 0.7 ms on 515 pages of LaTeX, 7 ms on 2069), so what it renders is what a save writes; a file `crates/pdf` cannot read as pdfium does is taken as pdfium repairs it, and its first save writes it whole.
  A file whose xref names more objects than it has bytes is refused before pdfium reads it, since pdfium would hold an entry for each (3 GB for a 24 KB file), so its tab says Cannot Open This PDF, its outline, link preview and indexed text stay empty, and the debug log gives the reason.
  Without libpdfium a PDF tab is a status page and the build still passes.
- **SyncTeX** is read by a parser of our own in core (`accent_core::synctex`): texlab maps no position between a PDF and its sources, and the `synctex` tool and its library come with a TeX installation accent must not need.
  It reads what pdfTeX, XeTeX and LuaTeX write with `-synctex=1`, inflates a `.synctex.gz` with the `miniz_oxide` the diagrams already compile in, and parses a page's records only when that page is asked about.
  Typst writes none yet, and once tinymist writes one in pdfTeX's format (its pull request 2766) a Typst build's is read the same (user decision 2026-11-07).
- **PDF highlights live in the notes**: an Obsidian-compatible `[[f.pdf#page=N&selection=a,b,c,d|quote]]` link, found through the index's `links` table and its `alias` column, with no annotation table of its own, and rewritten where the notes are (the host, on a remote vault) when a page edit moves its page; export to real `/Highlight` annotations is optional — rewriting the PDF per highlight is Syncthing conflicts and binary churn (Zotero's reasoning), and only what the notes hold survives an index rebuild.
- **Ink geometry** lives in the annotation's appearance stream, which every viewer renders, drawn in the page's own space, and in its `/InkList`, the flattened path another editor reshapes it by; a stroke is ours by its `/NM`, `accent-` and its object number.
  The tools know each stroke and text by its object, which every move, erase and Undo keeps, so an annotation written into a page's `/Annots` itself rather than as an object of its own, as ISO 32000-1 asks, is out of the eraser's and Select's reach (user decision 2026-10-29).
- **Recolouring**: `accent_core::recolour` decides the page and paper–ink remap for PDFs, document-like images, SVGs and diagrams, taking Preferences and per-file Invert into account.
  Both apps use these rules with their own decoders; the diagram canvas remaps its painted colours.
- **Printing and export** reuse the renderers: a note or a notebook goes out as its preview's own page typeset by Pango onto paper, which cairo writes as a PDF, or as one self-contained HTML page, a PDF with note highlights in a copy of the session's update, and cairo prints or exports the diagram canvas's render nodes to PDF, SVG or image.
  Exporting never changes the open PDF.
- **Diagrams**: `crates/drawio` ports mxGraph's model, routing, shapes and label placement faithfully (the Apache-2.0 parts attributed file by file, with `LICENSE-APACHE` and `NOTICE`), keeps every attribute it does not interpret, and hands the app a UI-neutral display list — a file saved here opens in draw.io as it was, the port can be diffed against later draw.io releases, and Android can paint the same list.
  A formula in a label is typeset natively (`crates/math`), as draw.io's MathJax sets it, wherever the canvas draws.
- **Notebooks**: a Jupyter notebook (`.ipynb`, nbformat 4) and a marimo notebook (a `.py` holding `import marimo` and `app = marimo.App(`) are one model in core, `accent_core::notebook`: cells of a kind with a source and the outputs stored with them, read and written by a backend per format (user decision 2026-10-19).
  A Jupyter notebook's code cells run on a kernel (Kernel client, Kernel API); a run sets what its cells hold, their outputs and counts, which an `.ipynb` saves as nbformat writes a cell, the rest of the file as it was. A save writes back only what changed: a cell left alone keeps its bytes, an edited `.ipynb` cell has its `source` replaced in nbformat's style, and an edited marimo cell keeps its decorator, `def` line and `return` as written.
  Every change is an edit that answers the edit undoing it, so one history per notebook holds the typing in its cells and the cell operations alike.
  The index holds an `.ipynb` as its cells' sources, a line break between each two (`Notebook::sources`), as it holds a diagram as its labels, and `Notebook::place` takes a byte of what it holds back to its cell; a marimo notebook is indexed as the Python file it is, and placed from its file.
  A notebook's language document is its code cells' sources as one program, a line break after each, in the notebook's order, opened on the language layer as a code tab's file is: under the notebook's own path for a marimo notebook, under `<path>.py` for an `.ipynb` (user decision 2026-10-20). A cell is a run of its lines, so a position maps by the cell's first line alone, and the text is the model's, so a cell no editor has been built for is in it.
  Its markdown cells are a second document joined the same way (`Notebook::prose`), one note opened as a note is under `<path>.md`, so a markdown cell completes, suggests, hovers and shows its hints through the notes provider as a note does (user decision 2026-11-03), its relative paths read from the notebook's folder as Ctrl+click reads them.
  Not the marimo file itself: there a cell is a function whose parameters carry no types, and the `def` lines kept as written go stale as cells are edited. Nor LSP 3.17's notebook sync: of the Python servers only basedpyright (1.27) reads cells as cells, pyright has none, and pylsp (1.8), jedi-language-server (0.44) and pyrefly join the cells as this does.
  IPython's own syntax is not Python: a line magic or a shell line (`%`, `!`) reads as a comment at the margin or a `pass` in a block, `x = !cmd` reads as `x = []`, and `obj?` as `obj`; a cell under a cell magic is blank lines, apart from `%%time`, `%%timeit` and `%%capture`, whose body is Python. pyright's warning that a cell's last expression is unused (`reportUnusedExpression`) is dropped: a notebook shows that value.
- **MCP**: `accent-cli mcp` serves the shared core and index over stdio while the app is closed; writes reach an open window through the shared index.
  Its tools include `explore`, reads, `render_diagram` and etag-checked writes; `--read-only` omits mutation tools.
  `search_notes` gives a PDF's rows a 1-based `page` and no line, one a page, and `accent-cli search` writes one as `paper.pdf#page=12`.
  Both read the Search pane's query language (Architecture, A query is one text and qualifiers), its grammar in the tool's description, and a qualifier they cannot read is the tool's error. Qualifiers alone give rows with no line and an empty snippet.
  `read_note` and `explore` read a PDF as the text the index holds of it, each page under a `--- page N ---` line (1-based), without an etag; a PDF it holds none of, scanned or not read yet, says so.
  `--allow-jobs` opts into detached direct-argv jobs and held PTY terminals: start, list, cursor read and stop, plus literal terminal input. A shell command needs explicit `sh -lc`. Finished jobs remain for seven days; each job keeps a rolling 16 MiB output tail with byte offsets and a gap when earlier output was dropped. In read-only mode only list and read are available. A GTK terminal appears only after its Share with MCP action and may be revoked; this gates Accent's terminal tools, not arbitrary same-user host commands.
  MCP returns a host-local `attach --existing --vault` command for a detached terminal; it never starts a replacement and is omitted while a terminal is attached elsewhere. Holder lifetime follows the host's login-session policy, so final logout can end shells on some hosts.
  `explore` ranks files and passages from the index, shows relevant source with line numbers, links, outlines and call paths, and can ask a language server for a `precise` call hierarchy.
  By name, a function's callers are the places that call its name, or name it by its path, in its own language, so a variable or a parameter of that name is none, and a bare call in a file that declares a function of that name is that function's. A type, a const or a trait counts every reference instead and lists what implements or extends it, which the scanner keeps as rows of their own (`SymbolKind::Impl`).
  `precise` asks the server what implements a trait instead (`textDocument/implementation`, rust-analyzer's `impl` blocks without the subtraits), and the scanner's rows stand, marked as by name, only where it answers nothing.
  Each seed quotes its first call sites with their caller and line, and the closing list points at the declarations and headings to explore next, leaving out the code and text files the question's words found outside any.
  An org file's title (`list_dir`), outline, heading sections (`read_note`, `patch_note`) and anchors (`resolve_link`) are read as org writes them, through `note::Syntax` as the index reads them.
  `patch_note`'s whole-file `prepend` goes below a note's frontmatter, or below the `#+KEYWORD:` lines and drawers opening an org file.
  An `.ipynb` read returns indexed cell sources by default, without a write etag; `read_note` with `view: "raw"` returns its editable JSON and etag for `write_note`.
  Return partial index or language-server answers with an explicit reason when a cold walk, missing server or timeout prevents a full answer.
  Keep reads under 1 MiB, pass etags as strings, and confine every given or returned path to the real vault root.
  Run MCP beside a remote vault on its host; the Flatpak runs its bundled `accent-cli`.
- **An agent can be kept to part of a vault** (user decisions 2026-12-10). `agent_dirs = ["Projects/Public", "Reading"]` under a vault's `[vaults."<path>"]` in `config.toml` lists the vault-relative folders an agent sees, and everything else of the vault, a folder made later included, is hidden from it.
  The list lives outside the vault, so no tool of the agent's writes it, and a remote vault's host reads its own `config.toml`, as its MCP server runs there.
  Every `accent-cli mcp` on such a vault holds to it, with no flag to opt in, and its instructions name the folders.
  A path is checked as written before any file is looked at, then where a symlink takes it, so a hidden file answers as a missing one does, whether it is there or not, and the folders on the way to a listed one show nothing but that way.
  A hidden template is a missing template, and a link from a shown note to a hidden one reads as a link to a missing note.
  `--allow-jobs` is refused while a scope is set, since a job or a held terminal reads the whole vault, and a `config.toml` that does not parse stops the server instead of serving the vault unscoped.
  What the scope does not hide is a shown note's text naming a hidden note in a link, and `missing_notes` leaving out a link whose target is hidden.
  An empty list shows the agent nothing, and only a vault without `agent_dirs` is unscoped.
  A changed `agent_dirs` takes effect when the MCP server starts again.
- **An agent's own shell is kept to the scope by bubblewrap** (user decisions 2026-12-10), since an agent that reads files with its own tools or runs commands passes no check of accent's, and the ignore files of agents are filters of what they read into their context, never a lock.
  `accent-cli sandbox --vault <root> -- <command>` runs the command at the vault root under `bwrap`, which shows it the system as it is with three changes.
  The vault is an empty folder with the listed folders bound in, so its repository is gone and the agent cannot commit, and a listed folder that is a symlink is left out, as the bind would follow it.
  A `.git` above the vault root is masked as well, and `/tmp`, `$TMPDIR` and `$XDG_RUNTIME_DIR` are empty, which takes away the held terminals' socket, ssh's link to a remote vault, the session bus and the document portal.
  accent's sessions, MCP jobs and kept terminal output are empty, its index of every vault is swapped for one of the agent's own (`$XDG_CACHE_HOME/accent/agent/<hash>`, of what the agent is shown), and its config folder is read-only, so the agent cannot widen its own scope.
  The ghost text's index of every vault, merl's cache folder, is empty too, since it holds every note.
  Where the Flatpak has run, its own index, sessions and merl cache under `~/.var/app/io.github.stroblme.Accent` are empty as well, since the app keeps them inside its folder while its shells, and so the sandbox, run on the host; its config folder holds no note and stays as it is.
  An MCP server started inside sees the vault as the scope shows it and so serves `--allow-jobs`, which it decides from the files it finds, never from a variable a launch could set.
  The sandbox runs nothing without a scope or a `config.toml` that parses, and nothing where `bwrap` is missing or user namespaces are off, as Ubuntu's AppArmor can switch them off, so no command runs unsandboxed in its place.
  It runs on Linux, on this machine and on a remote vault's host, whose `config.toml` it reads, while the Flatpak's shells read the host's `~/.config/accent/config.toml` rather than the app's own.
  It does not stop a hostile agent, and running one belongs in a container or a virtual machine.
  The rest of the home folder stays readable and writable, so a key under `~/.ssh` reaches the vault again through `ssh localhost`, and a line put into `~/.bashrc` or an autostart file runs later outside the sandbox.
  The network is shared, so what the agent is shown can leave the machine, and a socket outside the file system (an abstract one, as X11's often is, or a service on localhost) stays reachable.
  Copies of the vault outside it stay visible, such as backups, a sync tool's old versions, another clone or a second mount of the same disk.
- **MCP draws a diagram page through the app**: `render_diagram` answers a page, by its number counted from 1 or its name, as a PNG beside every page's number, name and size, drawn by the `accent` beside `accent-cli` (`accent --export - --format png --page N`, the diagram on stdin) as Export as PNG… draws it, formulas typeset and pictures from the web left out, its longer side at most 1568 px — `accent-cli` has no toolkit to draw text with (user decision 2026-10-16).
  Where there is no app or no display, a remote vault's host above all, the tool says so, and a draw is given 15 s.
- **Licence**: GPL-3.0-or-later — no commercial intent, GNOME's own licence, free to borrow from Papers and Apostrophe, and compatible with pdfium's BSD.

## Layout map

<https://developer.gnome.org/hig/patterns/containers/header-bars.html> · <https://developer.gnome.org/hig/patterns/nav/sidebars.html>

### Window shell

- `AdwApplicationWindow` > `GtkPaned`, one `AdwToolbarView` per side, each with its own `AdwHeaderBar`.

### Header bars

- Two, so the sidebar reaches the top of the window and the tab bar spans only the editor column.
- Sidebar header: the start window controls and the pane switcher.
- Main header: the sidebar toggle (always visible, so a hidden sidebar comes back without the keyboard), `AdwWindowTitle` with the window's own title and the note path, the Drawing toggle while a PDF or a diagram is in front, the primary menu, the end window controls.
  It takes the start window controls while the sidebar is hidden.
- Undo and Redo sit left of the Drawing toggle, or of the primary menu over a notebook, while the PDF, the diagram or the notebook in front has something for either to walk, tool in hand or not, as a pair with the empty one greyed, so neither moves under the pointer (States).
- Toggle Preview has no button, only its action, chord and palette entry: a window has only so many places for one.
- A header carries the document's name, not its facts; those, and what the window is busy with, are the status bar's.
- The window's own title is the vault name alone — `Notes (host)` on a remote vault — and does not follow the tab: it is what tells windows apart in the switcher and the task manager.
  The header's title is the same string, made once, so the window says it is on a host where the switcher does; the subtitle's path then needs no host of its own.
  A window of documents with no vault has only its files to tell it apart, so it takes the name of the file in front, `Accent` while none is.

### Sidebar

- An `AdwInlineViewSwitcher` in icon mode over an `AdwViewStack` of nine panes: Files, Search, Info, Git, Ports, Outline, Code, Properties, Bibliography.
  The switcher sits in the sidebar header, level with the sidebar toggle, so the tree's first row lines up with the tabs.
- Bibliography shows when a `.bib` file is discovered or opened, without changing the selected sidebar pane.
- Git shows only where there is a repository, Ports only on a remote vault, Code only while the window says so — while it has a tab with a proof assistant's goals, one that can be debugged or a notebook that runs, or a debug session runs — Properties only while a diagram is in front: each only where it has something to say, so other vaults keep the switcher they had.
  One hidden while on screen gives way to a pane named for it rather than to the stack's first: Code and Properties to the Outline, Git, Ports and Bibliography to Files, or to the Outline in a window with no vault.
- A vault always opens on Files: a search from another sitting is not where a vault starts.
- Files shown with the keyboard in the sidebar, by its chord or as a pane gives way to it, gives the tree the keyboard, as Search gives its box: libadwaita would hand it to the first widget there that takes it, Sort Files.
- Width is dragged on the `GtkPaned` handle, down to 200 px or the pane switcher's width, whichever is wider: the switcher's icons are never cut.
- Below 760 sp an `AdwBreakpoint` hides the sidebar: that is the default 280 px sidebar beside the 480 px column floor.
  Above it the sidebar comes back as it was, at its dragged width.
- `F9` still shows the sidebar in a narrow window, beside the note rather than over it.
- Neither the narrow-window collapse nor presentation mode is session state: the session saves the sidebar as it was before either.

**Files**

- The vault's name sits above the tree as a plain label with a folder icon: it is what the listing is of, and a root drop zone that stays on screen however deep the tree is scrolled.
- **Sort Files** is a flat menu button at the end of the vault's row (user decision 2026-11-09), holding Obsidian's six orders as radio items, by file name, modified time or created time, each either way.
  A click on it leaves the keyboard where it was, and the menu gives it back there as it closes, by an order picked or by `Esc`, so the button keeps no keyboard that `Alt` would then show the focus ring on; Tab still reaches it.
  It ends 6 px in from the sidebar's edge, level with the Search pane's Filter button and the Git pane's Commit, so it stays put as the panes change.
  The vault's session keeps the one picked, and file name A to Z is where every vault starts.
  Folders stay on top, by name and Z to A only when the files are, unless Sort Folders Among Files (Preferences → Files) sorts them by the same order.
  The order is applied where the files are, the host for a remote vault, and a time order reads each row's time off the disk there.
  Where nothing keeps a creation time (a host's musl server, a filesystem without one) the created orders go by the modified time, and since a save replaces the file, a file's creation time is that of its last save (Info, Details).
  A folder open in the tree stays open as its row moves.
- A folder's expander arrow is drawn at Adwaita's `dimmed` opacity (`--dim-opacity`), whatever the row's own dim (user decision 2026-10-19): the folder's icon and name say what the row is, the arrow only that it opens.
- Every folder is listed, the ones the index does not walk included (`node_modules`, a `.venv`, a cargo `target/`): a listing that silently leaves a folder out cannot be trusted.
  So is a folder link the walk does not follow, to a folder the vault holds already, to one of its own parents or to a second name for a linked folder, listed as a gitignored folder is.
  A link to nothing is listed too, dimmed under `action-unavailable-symbolic` in place of its file's icon, and a click on it says the file it links to is missing (user decision 2026-11-17).
  A dot-named one is not, Show Hidden Files on or off, since it is an editor's lock such as Emacs's `.#note.md` that comes and goes while a note is edited (user decision 2026-11-17).
  An alias, a second path to a file another row holds, is listed beside it, dimmed as search does not reach it and with a link glyph after its name (`file-link-symbolic`, tabler's), as a file manager marks a symlink, while the index keeps the file once, so search, backlinks, the files used and MCP name it once (user decisions 2026-11-18, 2026-11-19).
  Opening, renaming or deleting either does so to that path alone, as a file manager does, so the file renamed or deleted leaves its link leading nowhere.
  A save through either is news for a tab on the other, as is a rewrite of the vault's own such as Replace All or a move's link rewrite, and that tab reads the file again as after a change from outside, while the tab that saved hears nothing of it (`Worker::saved_elsewhere`).
  An alias answers a link by its own name as the file's path does, the shortest path answering winning as ever, so `[[shortcut]]` for `shortcut.md` reaches the file and counts among its backlinks, which a tab on either path lists.
  Those rows are read off the disk one level per expansion, stay out of the index and every query, and are dimmed, search not reaching them.
- A dependency tree (`node_modules`, a `.venv`, a marked `target/`, Lean's `.lake`, gigabytes with Mathlib and no marker file) lists and opens but is never changed — its menu holds only what reads it (Open and Open in New Window, or Open in Terminal and Reload, Copy Name, the paths, Show in Files or Download…), and it takes no drop and is marked and dragged only whole: it is somebody else's.
  A tab on one of its files offers the same names and ways out, with Reveal in Sidebar, and nothing that changes the file (user decision 2026-11-03).
  Its top folder, the `node_modules` or `.ruff_cache` itself, adds Rename, Move to… and Move to Trash, and Delete trashes it: a cache or an environment is cleared or moved whole, never a file in it (user decision 2026-10-28).
  A row inside the tree stands for that top folder when rows are marked, so a Shift+click range reaching into the tree, or a Ctrl+click in it, marks the tree whole (user decision 2026-11-05).
  A marked set holding the tree offers only Move to… and Move to Trash, as the folder's own menu does, and drags as any marked set does, a move taking the tree whole.
  A gitignored folder is the reader's own and gets the whole menu: being out of the index stops a file being searched, not edited, and opening one puts it in (Architecture, An opened file joins the index).
- A gitignored folder is watched while the tree holds its listing, one level deep, by the vault's own watcher — on the host for a remote vault, the one place its files can be watched from — and what happens in it re-lists it and reaches nothing else (`Event::UnindexedChanged`), unless a link into the vault reaches it, whose folder is watched under its own name or not at all (a second name for one folder would rename its news); a dependency tree is not — 40 000 files is the tree that must not be watched — and is as fresh as its last expansion.
  Every opening of a folder lists it again, whatever watches it: news missed before a watch was in place is caught up by opening the folder, never lost for the window's life.
  What an opening lands under the folder fades in, the rows already listed at once and the rest as its listing comes back; its arrow turns as it opens and closes (Motion).
  Reload on a folder's menu lists it and every folder open under it again, for a listing that has fallen behind the disk anyway; where the index holds the folder it also walks that folder, and only it (`Vault::rescan_dir`), since an indexed folder is listed out of the index, and search and links catch up with it.
  A gitignored folder is read off the disk and needs no walk.
  The folder of a document open on a file in either is watched the same way, that one level alone, so its tab follows an edit made outside accent as a note's does (`App::watch_folder_of`).
- `.git` and `.trash` are out of reach here as everywhere.
  A remote vault lists the same way, the merge happening on the host.
- **A folder outside the vault is listed for the session** (user decisions 2026-12-10) under a dimmed Outside the Vault heading below the vault's rows, in the same list so the arrow keys walk on into it.
  Each folder has its folder icon, the link glyph after its name and a × at the row's end, which takes it out again as Remove from Sidebar on its menu does.
  A shell's path to a folder, a note's link to one in the editor or the preview, a notebook's markdown cell's too (a `../` climbing out of the vault, `~/`, an absolute path or a `file:` URL) and Add Folder to Sidebar… show it there, and nothing of it is kept across a restart.
  A note's link to a file there opens that file, as Go to Definition does.
  A folder of this vault is revealed and opened instead, one another window's vault holds is shown in that window, one inside a folder listed already is revealed in it, and one holding this vault is refused.
  Its rows are read off the disk one level per expansion where the files are, on the host for a remote vault, and each folder listed is watched one level deep, so a folder that is gone leaves the tree.
  A reconnect names the folders to the host's new `serve` again and watches them again before listing them afresh.
  They are never indexed, its own `.gitignore` and dependency trees dimming what a walk would leave out and Show Hidden Files hiding its dot-named rows, and the Search pane greps the rest (Search).
  A file opens as a tab from outside the vault, editable as a loose file is, a host's written on the host with the save's etag gate (`save_named`), and the tree changes nothing there, taking no drop, move, mark, rename or trash.
  Its tab has Reveal in Sidebar, which a double-click on it does too.
  Its menu has Open, or Open in Terminal and Reload, then Copy Name, Copy Absolute Path and Show in Files (here alone), and the folder itself adds Open as Vault, a remote vault on the same host for a host's folder, and Remove from Sidebar.
  A window with no vault has no Files pane, so there such a folder opens as a vault in a window of its own.
- Dot-named files and folders are listed, dimmed: a vault holds dotfiles people edit, and they are still hidden files.
  Show Hidden Files, on by default, is a preference (Preferences → Files) and a palette command with no chord (`Ctrl+H` is Replace), and on no tree menu: it shapes the whole listing, not the row clicked.
  Off, it leaves out every dot-named path the index holds, while the skipped trees still list, `.venv` included.
  Every window follows it.
- **A changed file's name is tinted, as VS Code tints it** (user decision 2026-10-10): the accent for a change, staged or not, a conflict included (the Git pane gives a conflict no colour of its own), and the green of an added line for a file new to git, untracked or only added; the change bars' colours (Colour).
  A folder takes the strongest tint under it, a change over a new file, so a shut folder still says there is something inside; it is rolled up from git's changed paths, each walking up its own folders, never from a walk of the tree (`tree::roll_up`).
  Each file takes its own repository's word: a nested repository, which its parent lists as one untracked folder, answers for itself.
  The tints follow every git refresh, local or remote, off the same answer the ignored rows' dim comes from (`App::on_git_changed`).
  The dim is its own signal and stays as it was: a changed dotfile is both.
  Colour Changed Files, on by default, is a preference (Preferences → Files); off, the names are plain and the dims unchanged.
- **The selection is the open file's row** and follows the open tab; hovering another row lights it with Adwaita's hover background and leaves the selection where it is, as in GNOME's sidebars, VS Code and Obsidian (user decision 2026-10-29).
  A click opens a file or toggles a folder on its release, once it is not a drag: the tree does it itself, GTK's single-click activation selecting on hover.
  The row clicked takes the selection, a folder's too as in VS Code, until another is clicked or the tab in front changes (user decision 2026-10-29).
  The arrow keys move the selection, and Delete, F2 and Menu act on the selected row.
  Only among rows on screen: no folder opens and nothing scrolls, which is Reveal in Sidebar's job.
- Reveal in Sidebar, from a file's menu or the palette, scrolls the row it lands on to the middle of the list, as far as the list scrolls, and outlines it in the accent for a second, which then fades over two (Motion), so the eye finds it in a long listing.
  The folders above the row are listed off the main thread as it opens them, so it goes on as each listing lands and says the file is not in the sidebar only after three seconds without it.
- A change on disk or in git refills the tree in place: the open folders stay open and the list stays where it is.
  A row that goes while it has the keyboard hands it to the row now in its place, not to the window's first widget, which would scroll the list to its top (`widgets::set_model`).
- Ctrl+click and Shift+click mark rows, the tree's only multiple selection, tinted with the accent across the row's whole shape: the selection is already the open file.
  Shift+click marks the rows on screen from the last click without Shift, else from the open file's row, and replaces the marks; Shift+Ctrl+click adds the range; a Ctrl+click marks the row clicked alone.
  While Shift is held over the list with nothing marked, the row a range would start from is drawn marked as the pointer moves, since it need not be the selected row; a capital typed with the pointer resting on the list lights nothing (user decision 2026-09-29: the Shift anchor only, Ctrl adding nothing).
  A shut folder in a range is marked whole, and a Ctrl+click on a row inside it takes that row alone out.
  Neither click opens or toggles anything; a plain click (once it is not a drag) and Escape let the set go.
  A gitignored row marks as any other, and a dependency tree marks only whole, through its top folder (above).
  There is no keyboard multi-select.
- A right-click on a marked row is about the whole set and offers only Cut, Copy, Move to…, Paste and Move to Trash (Principle 1), or Move to… and Move to Trash alone where the set holds a dependency tree; a right-click elsewhere forgets the marks.
  Delete trashes the set, a marked row dragged carries it, and a set acts on its top-most paths.
  A move or a trash lets the marks go, since it may have taken what they named.
- Files is a drag surface both ways: a row dropped into a pane opens there, on a pane's edge splits it; dropped in the tree it moves — onto a folder into it, onto a file beside it, onto the vault label or the blank area below the rows into the root.
  Folders drag too, but can never be dropped into a pane and opened as a note.
  A window showing No File Open takes a file's row anywhere on that page, as it takes a tab.
- **With Shift a row writes a reference to itself instead** (user decision 2026-10-27): let go over the middle of text, it goes in where it lands as that text names a file — in a note or a notebook's markdown cell a link, `[[…]]` as a dropped image's embed is spelled (`![[…]]` for what a note draws, an image or a diagram; `[[file:…]]` in org), in code the path from the file, at a shell's prompt the quoted absolute path, the host's on a remote vault, typed and not run — a marked set one a line (a space apart at a shell) as one undo step, and the pane and the text take the keyboard.
  Shift because it is the one modifier a drag carries on X11 and under Mutter alike, both turning it into a move, a row otherwise asking only for a copy; while it is up the shade over such text says "Hold Shift to insert a link" (or a path), and while it is down an accent caret at the insertion point takes the shade's place, as the line between a PDF's pages does.
  What takes no reference — a PDF, an image, a diagram, a comparison, a read-only or presented document, a file from outside the vault — opens or splits as without Shift; a folder's row gives code and a shell its path and a note nothing.
- **An Outline, Search or References row writes one the same way** (user decision 2026-10-28): the file it names, and an Outline row of a note's headings that heading — `[[note#Heading]]` in a note, `[[file:…::*Heading]]` in org, in code the path with a markdown note's heading as its GitHub slug (`notes/plan.md#next-steps`), at a shell the path alone; an Outline row of anything else names its file.
  Without Shift such a row is dropped nowhere, the shade staying down and the hint up.
  A dragged tab writes none: libadwaita's tab drag offers a move alone, so the drop cannot tell Shift from no Shift (checked under X11, 2026-10-28, which reports no modifier during it either).
- A row dragged out to another application — GNOME Files, a browser's upload — carries its file as a `text/uri-list` on a local vault, a marked set its top-most paths; a host's row carries nothing there, Download… being its way out.
  A drag has one set of actions for every target, the move and the copy the tree needs, so the other application decides as for any file dragged to it: Files moves one on the same disk unless Ctrl is held.
  Inside accent a row stays a row: no drop target of accent's reads the list of a drag that began in accent, so another window's tree still copies it by its own rule, and a move the tree refuses is never turned into a copy.
- A marked set dragged lands as one move: one plan, one Update Links? question, and a name the destination already holds refuses all of it.
- A move that cannot happen (a folder onto itself or into what is under it, anything into the folder it is in) is refused while the pointer is over the row, which does not light up; GTK's `:drop(active)` outline is the whole feedback, with no insertion line.
  Moves go through Rename's plan-and-rewrite, so open tabs follow the file and links keep their confirmation.
- Files dropped from another application (GNOME Files' `GdkFileList`) are copied in as a paste of the file manager's clipboard is — the same `(copy)` mark, the same upload on a remote vault; a drop offering move alone (Shift in the file manager) moves.
- **A row dropped into another window's tree is copied into that vault** (user decision 2026-10-19): a remote file downloaded, a local one uploaded, a host's piped to the other host, a folder file by file as a paste carries one, nothing in it rewritten; with Shift it moves, as in Files, the originals that all landed then leaving their vault as its Delete takes them, and links to them are left to break.
  Remote folder listings are gathered in bounded pages of one directory per RPC before the copy, so a large tree does not depend on one recursive request finishing within the RPC deadline.
  Pages continue after the last filename, so removing an earlier entry does not skip later ones; the stateless server rescans direct names on each page and keeps only one page of candidates in memory.
  The names already there are asked about once for the batch, as Upload Files… asks, Cancel copying nothing; a folder already there takes what is carried into it.
  The receiving window's status bar counts the copy to one toast.
  Every window's drop sheets go up while it is dragged, and another window's panes, tab bar and No File Open open a file's row as a tab dragged in would, as a file from outside that vault (user decision 2026-11-06).
  So with Shift it writes no reference there and goes between no PDF's pages, and a remote vault's row is refused, as its tab would be sent back.
- **One PDF dropped onto another PDF's row puts its pages after that PDF's last page** (user decision 2026-10-07), a row or a file from another application alike, in the other's tab, opened for it if it is not, so its Undo takes them out again (PDF).
  A marked set, a PDF onto its own row and a file manager's move (Shift) do what they did before.
- A drag resting over a shut folder opens it after a second, so a file reaches a folder that was not on screen; nothing shuts it again.

**Search**

- The entry shares a line with the Filter menu button. Under it come a `.linked` group of Match Case / Match Whole Word / Regular Expression / All toggles with the replace toggle at the row's far end, a revealer with the replace field and a progress bar above the results.
- A ranked search reads the query language (Architecture, A query is one text and qualifiers) as plain text without chips. The prompt page shows it at a glance, and a qualifier it cannot read marks the box as an invalid pattern does and shows an Invalid Search page saying why.
  The Filter menu puts a qualifier in at the box's cursor as a token of its own (user decision 2026-11-03). It offers a tag's `#`, `path:`, each kind under Kind, `links:`, `linked-from:`, `has:highlights`, today or the last 7 or 30 days under Modified, and Exclude's `-`, and there is no completion popover for them.
  An exact search reads a qualifier as the text it is, so the button is hidden while Aa, Word or `.*` is on or the replace row is open, the entry taking its room.
- Qualifiers alone list a row per file, newest first, with no line quoted, counted as files ("12 files").
  With text beside them they narrow the files it is looked for in, and All's walk past the index then stays off, since no row of the index tells the walk what a qualifier would leave.
- The four toggles are text (`Aa`, `Word`, `.*`, `All`): Adwaita has no glyph for them.
  The first three are the find bar's too (Find bar), built and read by the same code.
  The replace toggle is `edit-find-replace-symbolic`, outside the group: it opens a panel rather than changing the query.
- The search space is everything the index holds — every note, every other text file under 1 MiB, every diagram's labels, every Jupyter notebook's cells and every PDF's text once it is read (Architecture, PDF text) — minus what git ignores.
- A diagram — named as one, or an `.xml` whose first element is draw.io's — is searched by what its labels say, one line per label with its markup left out and a formula as written, never by its XML, where every style key and id would be a hit.
  Its row names the page the label is on instead of a line, and opens the diagram on that page with the label's shape selected and in view; Replace All rewrites the labels through the diagram's model, its markup kept, and writes the file once.
- A Jupyter notebook is searched by its cells' sources, never by its JSON, where every output's base64 and every metadata key would be a hit; what its outputs say is not searched.
  Its row names the cell the match is in instead of a line (`cell 3`), and opens the notebook on that cell with the match selected; Replace All rewrites the cells' sources through the notebook's model, every other cell keeping its bytes, and writes the file once, an open notebook's edits written first.
  A marimo notebook is the Python it is: searched and rewritten as its file, a hit opening the notebook on the cell it is in.
- A PDF's rows are its pages, one a page that holds the match, with the page instead of a line (`p. 12`) and the line of the match quoted; it opens the PDF on that page with the match marked by the PDF's own Find, the current one of its marks, so F3 steps on from it. Replace All never rewrites a PDF: its rows preview no replacement, and its button counts none of them.
- `All` drops that exclusion in either mode, and reaches the trees the walk never entered by walking them: at once in an exact search, and in a ranked one once the box has been still for 400 ms, the next keystroke cancelling the wait and the walk.
  What it finds has no FTS row to rank it by, so it comes last, in path order, under a Not Indexed heading.
  The walk greps the text as a case-insensitive literal, which folds no accent and takes a space for a space.
  Its tooltip names both halves.
- The folders listed outside the vault (Files) are grepped whatever All says, as All's walk greps, and their rows come last under an Outside the Vault heading, named by their place on the disk and never rewritten by Replace All.
- Replace All rewrites every file the index holds a body for, source files included, so its button counts every match the index lists, uncapped.
  Rows `All` adds past the index get no replacement preview: the rewrite never opens them.
- A note is never excluded, whatever ignores it: a notes vault gitignoring its own `*.md` is ordinary, so every filter has a markdown escape, and the tree dims an ignored file rather than hiding it.
- There is no ignore file in the vault: `[search] exclude` in `config.toml` (vault-relative directories) joins git's answer in the same exclusion, so every rule above holds for it and a vault without a repository still has one.
  It does not replace the walk's built-in skips, which are about what the index and the watch budget can hold, not what a reader wants to see.

**Info**

- What links to the file in front, the vault's tags and what the file is, as sections one above the other: References, Tags, then Details (user decision 2026-10-08: one pane where there would have been three, each with its icon in a switcher that sets the sidebar's floor).
  Each section folds to its header, a `GtkExpander` whose header is a tab stop that Enter and Space fold; its chevron is the one the tree's is.
  The pane's icon is `dialog-information-symbolic`.
- The open sections share the pane across dividers the reader drags, as VS Code's views do: a vertical `GtkPaned` per divider, each section over those below it (References over the other two, Tags over Details), built once and never reparented.
  With a section shut beside it, a divider lies against that section, which shows its header alone.
  A divider the reader has not dragged sits at an even split of the sections open, 1/n each for n of them, and follows them as they show, hide, open and shut; one dragged keeps its share of the height through all of that (a drag being told by the class `paned::watch` puts on a held handle), and a double-click puts it back to even.
  Which sections are open and where the dividers are are the vault's session: References and Tags open at first, Details shut.
- A section that does not apply to the tab in front is hidden, not emptied; a shell shows Details alone, and a comparison or no tab at all one `.compact` status page instead of the sections.
- **References** is titled by what it lists.
  Links: on a note, the notes linking to it, once each; and wherever nothing else answers (a PDF, an image, a diagram, a text file with no server, the caret on nothing the server knows), the notes linking to the file.
  On a note a flat button at the header's end turns the list round to the files the note links to, once each in the order it first names them, and back (user decision 2026-11-03): its arrow points the way the links listed go (`links-in-symbolic` ↙, `links-out-symbolic` ↗) and its tooltip names the other way, and every window starts on the links coming in, the direction never saved.
  The way out is the index's, as the note was last saved: web links and the note's own headings name no file and are left out, and a link nothing answers to is the file New File would write for it, underlined as the editor's hint on such a link is and followed as the link is, into New File.
  References: on a source file, every use of the symbol under the caret as `path:line`, following the caret while the section is on screen and asked again as it comes back on screen, the sidebar or the Info pane with it.
  Definitions: a Go to Definition with several answers, until the next refresh.
  The rows' count sits beside the title, left out while an answer is coming and when there is none; an empty section says why in one dim line.
- **Tags**: every tag in the vault with its count, filtered by the box over it, and the files carrying the picked tag across a vertical `GtkPaned` in the lower third.
  Shown only while a markdown note is in front (user decision 2026-10-08); a tag picked in the palette's `#` mode shows it over any tab until another tab comes to the front.
- **Details**: what the file is, as a compact grid of names and selectable values under a heading per group.
  File: Size (`g_format_size`) and Modified, an absolute date and time in the locale's own writing.
  Then what its kind adds: a note's Words, Characters, Lines and Links; a text file's Language, Encoding, Line Endings, Lines and Characters; a table's Rows, Encoding and Line Endings; a PDF's Pages and Page Size, named as the paper it is where GTK knows one ("A4"), then what the document says about itself — Title, Author, Subject, Keywords, Application (its Creator), Producer, Created, Modified and PDF Version — each only where it says one; an image's Dimensions, its own pixels the right way up or an SVG's drawn size, and Format; a diagram's Pages.
- Every row comes from what the window already holds — the tab's buffer, its etag, the PDF's page sizes and information dictionary (read on the render thread with the bookmarks, so again after a page edit or a read), the decoded image — except a PDF's, an image's or a status page's size and time, which no tab keeps: one stat of the file, on a worker, a round trip on a remote vault, asked once per file and again when it changes.
  Nothing is computed while the section is out of sight.
- No Created row: `statx`'s birth time is missing on the musl `accent-cli` a remote vault runs, and accent's own save (a new file renamed over the old), Syncthing and most editors replace the file, so where there is one it reads as the last save (user decision 2026-10-08).
  No git state, tag or backlink count either: the Git pane, Tags and References say those.
  A PDF's Modified is the date the document gives (`/ModDate`), which a copy or a sync can leave apart from the file's own Modified above it.
- A shell's Details are one Terminal group (user decision 2026-10-09): Shell, the program its holder started; PID; Host, this machine's name or the host's; Directory; Running, the command line of what holds the foreground, left out at the prompt; and Started, an absolute date and time as Modified is, so nothing ticks.
  No size, scrollback or whether it is held (user decision 2026-10-13).
  Being all a shell shows, Details opens as one comes to the front, without touching the fold the session keeps, which the next file gets back (user decision 2026-10-09).
  They come from the holder (`accent-cli held`, over the master on a host) on a worker, asked as the tab comes to the front or the section opens and again whenever the shell reports on itself — a title, a directory (OSC 7), `vte.sh`'s termprops for a command starting and the prompt coming back — so nothing polls.
  Until it answers, and without `accent-cli`, what the tab knows stands in; while a host's link is down the last answer stays.
- Info Pane (`Ctrl+Shift+B`) brings the pane up and asks References again; Go to Definition's several answers open the References section, the palette's tag and a tag clicked in the preview the Tags section and Show File Details (palette, no chord) the Details section, none of them moving the keyboard.

**Outline**

- What the open tab outlines: a text file's symbols from the language layer (a note's or an org file's headings, a source file's functions and types, nested as the server nests them), a PDF's bookmarks, comments and thumbnail strip (see PDF), the strip alone where a PDF has neither bookmarks nor comments (user decision 2026-11-22), a diagram's pages and their thumbnail strip (see Diagram), a notebook's headings (its markdown cells', in the cells' order), or an empty state.
- A code file no language server has answered with symbols for — none is installed, or it has not answered yet — is outlined from the index's declarations (Architecture, Code declarations), and a server's first symbols replace them: one inside another's span is nested under it, and a run of a type's methods declared outside it (a Rust `impl`) goes under a row naming the type, as rust-analyzer's `impl Index` does.
  The index holds the file as it was last saved, so its rows are asked for again when a save of it lands, a walk ends or it changes elsewhere, never per keystroke: an edit reaches them with its autosave.
  A server that answers with nothing, or fails before it gave anything, leaves them.
- On a text tab it follows the caret, as VS Code's Follow Cursor does: the innermost heading or symbol holding the caret is selected and scrolled into view as little as it takes, never activated and never given the keyboard.
  Above the first heading the list returns to its top; in a gap between two functions it stays put, or it would jump to the top and back.
  It follows moves of the caret — a click, an arrow key, a jump — and not edits: typing, a paste or an undo refills the list in place and leaves its scroll and its selected row as they are, a caret moved in the same turn of the main loop as an edit being the edit's.
  A tab switched back to opens on its caret's section.
  The caret's row is put back when the pointer leaves.
  There is no toggle.
- On a PDF it follows the page being read the same way: the bookmark that page is under — the one starting on it or last before it, the innermost of several starting on one page — is selected and scrolled to as the page being read changes, and above the first bookmark the list returns to its top.
  On a diagram the page shown is the selected row.
  A page edit refills the list in place, the thumbnail strip staying under it.
- On a notebook the caret is followed through its cells: the heading it is under is the last before it, in its own cell or a markdown cell above.
- While the pointer is over the list it follows nothing, a tab's caret or a PDF's page alike: the list is being read, and a PDF comment's row goes to a page under another bookmark, which following would scroll the row clicked out of sight.
  The followed row comes back as the pointer leaves.
- The row under the pointer shows its page dim at its right end, a bookmark's or a diagram page's, or its line, a heading's or a symbol's (user decision 2026-11-17).
  It lies over the end of the title on a backing of the row's own tint, so the title keeps its room and nothing moves as the number comes and goes.
  It fades in, and goes at once with the row's tint as the pointer leaves.
  A notebook's headings and a PDF's comments show none, since a heading's place there is a cell and a comment sits under its page's row.

**Code**

- What holds at the caret beyond the text, as sections each with its own scroll, sharing the pane across dividers as Info's do: Goals, counted, and Expected Type — a proof assistant's answer (Language servers, Goals).
  Each goal is a selectable, wrapping label in the editor's font at the tab's zoom, as the hover is.
  Its icon is `filetype-code-symbolic`.
- A finished proof's Goals section says "No goals" in one dim line.
  A section with nothing to say is hidden; with neither, the pane shows one `.compact` status page, "No Goals", "Place the caret in a proof".
  While the tab in front is still being checked and has no answer yet, that page reads "Checking…", "Goals show once the check reaches the caret" instead — goals wait on the check, and the status bar says how far it has got — until the answer asked for at the end of the check replaces it.
- It follows the caret, moves and typing alike, by 300 ms while it is on screen, and asks again as it comes back on screen, the sidebar with it, and when the zoom changes, which its font follows.
  The last answer stays up while the next is asked, so a caret move does not flash the pane; the pane turning to another tab clears it.
  An answer that fails while the file is being checked leaves the pane as it is, and the end of the check asks again.
- Its visibility is a window flag, never a rule about the tab in front, because a debug session keeps it up over any tab: Call Stack, Variables, Watch and Breakpoints follow Goals and Expected Type in the one stack of dividers, the session's controls in a strip over them all.
  While a session runs the pane shows its sections whatever is in front, Goals and Expected Type only with an answer, and neither the No Goals nor the Checking page.
  With no session, a tab in front that can be debugged (Debugger) has the pane too, as the strip over Watch and Breakpoints, ready to start: Call Stack and Variables have nothing to say until a program runs.
  The pane joins the switcher then without coming to the front, and nothing but its button brings it there, a session starting, stopping or ending included (user decision 2026-10-18).
  A tab in front with no goals, no debugger and no kernel — a terminal, a note — leaves the pane on the last tab in front that had one, while that tab is open, its goals as last answered, Debug running its file and the kernel's strip working its notebook; with no such tab left it goes (user decision 2026-10-25).
  Hidden while on screen, it gives way to the Outline.
  Which sections are open and where the dividers are are the vault's session: all open at first.
- **Python Environment**: beside either strip, the debugger's or the kernel's, in one row with its buttons, the dropdown that chooses the vault's interpreter (Notebook, Running), a flat button naming it as the Git pane's branch button names the branch, the buttons at the row's end; the same for a Python file and a Python notebook.
  A notebook in another language has the Kernel dropdown in its place (user decision 2026-10-27): the same button naming the kernelspec the notebook runs on by its display name, "No R kernel" while none of its language is found, and its popover that language's kernelspecs, asked afresh each time it opens, the one it runs on checked; with none it says where they were looked for. Select Python Environment does not open it.
  While a debug session runs it gives its room to the session's steps, and Select Python Environment says to wait for the session's end (user decision 2026-10-25: two rows left the idle strip mostly empty).
- **The strip**: Continue or Pause, whichever the program can take, Step Over, Step Into, Step Out, Restart Debugging and Stop Debugging as flat icon buttons on the window's actions, each greyed while the program's state does not allow it, and while starting all but Stop; then Debug Console, always live.
  With no session Run Without Debugging takes the Debug Console's slot, the console being of use only while a session runs, as a Play icon (`media-playback-start-symbolic`), and Start Debugging stands in for the rest after it, a text button reading Debug in the accent colour as the Git pane's Commit is (`suggested-action`): a step greyed until a program runs has nothing to offer (user decision 2026-11-22).
  Without the dropdown the row is centred in the pane, as the switcher's icons are in the header above it; Debug is centred on the row at its own height, as the icon buttons are.
  A press leaves the keyboard where it was, so stepping keeps the reader in the note.
  No words say what the program does (user decision 2026-10-27): Continue or Pause and the greyed steps say it, and a spinner before Continue or Pause while the program starts, runs or stops, the one the Git pane's Sync shows while it syncs (`AdwSpinner`), in room the session's row keeps while it is away, so the buttons never move.
  Why it paused is Call Stack's, and what it does — Not running, Starting…, Running, Paused, Paused on breakpoint, Paused on exception with the exception's name, Stopping… — is the strip's description, for a screen reader.
- **The kernel's strip**: a notebook that runs (Notebook) in front has the pane too, joining the switcher as a tab that can be debugged does, its kernel shown in a strip shaped like the debugger's (user decision 2026-10-20) and VS Code's notebook toolbar (user decision 2026-10-27): Run All, Restart Kernel and Clear All Outputs as flat icon buttons on the window's actions, Restart greyed until a kernel has answered, and its tooltip naming the kernel that did and its interpreter or kernelspec, which the dropdown may no longer name until a restart.
  While cells run or wait for the kernel, Stop takes Run All's place, Interrupt Kernel; while the kernel starts, Shut Down Kernel, there being nothing to interrupt yet; with the debugger's spinner before it, in room the row keeps while it is away.
  Shut Down Kernel is otherwise the palette's.
  No words say what the kernel does: Not started, Starting…, Idle and Busy are the strip's description, for a screen reader, and a kernel that ended says why in its toast (Notebook).
  While a debug session runs the pane keeps the debugger's strip, and the kernel's commands stay in the palette.
  A notebook whose cells can be debugged (Notebook) has Debug Cell at the end of the kernel's strip, in the one row with the dropdown and the kernel's buttons, and Watch and Breakpoints under it, the debugger's own strip staying away until a session runs (user decision 2026-11-19).
  It is the debugger's bug in the accent colour, as its Debug is, because the word took the row to 287 px in the GNOME runtime's font, past the sidebar's 280 (measured 2026-11-19).
- **Call Stack** lists the threads, counted, the one that stopped open on its calls, innermost first, and the innermost selected; another thread's calls are asked for as it is opened.
  A call is its function's name with its file and line dimmed beside it, the whole row dimmed for code outside the vault.
  One click on a call shows it (Debugger), as a result list's row opens; a dim "Running" stands in while the program runs.
  The thread the program paused on says why beside its name, dimmed, as VS Code's Call Stack does — Paused on breakpoint, Paused on exception with the exception's name — the exception's message in its tooltip: nothing else on screen says what was raised until the program goes on.
- **Variables** are the selected call's scopes, the first that is cheap to list open; a value is a `name = value` row in the editor's monospace, the value ellipsized and its type in the tooltip, and what it holds is listed as it is opened.
  "Shown while the program is paused" stands in otherwise.
  The Debug Console's last answer that holds more comes first, `expression = value`, opened as a value is, until the program moves on (user decision 2026-10-19).
- **Watch** lists expressions, counted, each evaluated in the selected call at every stop and whenever another call is picked (`evaluate`, context `watch`), its value shown and opened as Variables' are; an error shows the adapter's message in the error colour, and while the program runs the expressions stand alone.
  An entry under them adds one, Add to Watch adds the selection in the tab in front or the name at its caret as a hover takes it, and a row's close button takes it out; they are the vault's session, beside the breakpoints.
- **Breakpoints** lists every file's, counted, each row the breakpoint's glyph, `path:line`, opening as References' rows do, and dimmed what it does beside stopping — its log message, else its condition, else its hit count — all of it in the tooltip; "Click a line's gutter to stop there" while there are none.
  An open notebook's are listed by their cell's place, `run.ipynb cell 3:2`, a row putting the caret on that line of the cell, and a closed notebook's come back with it, its kernel being the one place they stop.
  A row's Edit Breakpoint button opens the fields under it, in the row rather than on the mark (user decision 2026-10-22): Condition, Hit Count and Log Message, those the adapter takes, and all three until an adapter has said, debugpy taking all three.
  The first takes the keyboard; Enter commits them, as does the keyboard leaving them for anything else in the window, and Escape leaves the breakpoint as it was; a field left empty sets nothing, and all three empty make it a plain breakpoint again.
  Rows are changed in place, so an editor stays open while other breakpoints come and go.
  Above them is a checkbox for each exception the adapter offers to stop at (debugpy's Raised, Uncaught and User Uncaught Exceptions), its description in the tooltip: set as the adapter defaults it until the reader changes it, kept in the vault's session, and told to a running program at once.
  Its check is drawn at 16 px on the breakpoints' glyph column, where Adwaita's 20 px stood out among the section's 16 px glyphs.

**Properties**

- The diagram's own widget: `AdwPreferencesGroup` rows for the selected cells — Position and Size while every cell selected is a shape (X, Y, Width and Height as the file has them, relative to its group as draw.io's Arrange panel shows them, mixed where the shapes differ and a value given landing on them all as one step, their other sides their own; greyed while a shape is locked or on a locked layer, and a group with `transparentBounds=1` showing the box of what it holds, greyed, as draw.io's does; and Constrain Proportions, `aspect=fixed`, under which a new width scales the height and a new height the width, each shape's by its own proportions, as in draw.io's), Position's Order row for any cells (Send to Back, Send Backward, Bring Forward and Bring to Front, as draw.io's Arrange panel has them, the middle two for one cell alone, a locked cell staying where it is, as draw.io's `orderCells` leaves it), Reverse Arrow under it while the cells selected are arrows alone, where draw.io's Direction section has Reverse, and Clear Waypoints under that while it has waypoints to take off (Diagram), as draw.io's Arrange tab has it in its Reset… list, Line Start and Line End for one line, each end on no shape (its X and Y as the file has them, relative to the line's group as draw.io's Arrange panel shows them, and greyed as a locked shape's are), Shape (fill and gradient, each with a switch for having one, the gradient shown only with a fill and its direction while there is a gradient, and the fill's opacity, where a cell takes a fill — a shape or a flex arrow; shadow; rounded, with the corners' size and Fixed Corner Size while on (`arcSize`, `absoluteArcSize`), and rotation for a shape, Fixed Size (`fixedSize`), and a swimlane's divider; Sketch; draw.io's Flip, which mirrors what a shape holds within it and an arrow across the middle of its route; a picture's fill and line being its background and border, as draw.io writes them, with no gradient), Line as draw.io's Line section, for every cell, an arrow's line being drawn from the same keys as a shape's outline (line colour with a switch for having one, its opacity, line width, the pattern from draw.io's menu of dashes and dots or its Custom numbers, as which any other pattern shows; with shapes alone, their perimeter spacing; an arrow's waypoints and line style as draw.io's two menus write them — straight, orthogonal, its two elbows, curved, which is orthogonal and curved, or entity relation; sharp, rounded or curved corners — and its start and end, each head draw.io's menu offers, filled or as an outline, a route or a head outside those menus showing as an entry of its own, named as the file writes it, which picking leaves as it is (a flex arrow's None or Block, its band's and heads' widths showing too), with its size and spacing; an arrow's rows change the arrows selected and nothing else, as draw.io's do), Text (draw.io's fonts, a font outside them showing as an entry of its own, which picking gives to every cell selected, size, colour, bold/italic/underline, alignment; for a shape the label's position as draw.io's menu writes it, beside the shape aligned towards it, word wrap and draw.io's Vertical, `horizontal=0`; the label's background and border, each with a switch for having one, its opacity, and its spacing all round and on each side), Style (one cell's raw style string) — and with nothing selected, the page (name, background, size) and Show Grid, which switches the grid of every diagram (Diagram).
  The fill's and the line's opacity write draw.io's `fillOpacity` and `strokeOpacity`, which draw.io offers in its property table and not in its Format panel, so each sits beside the colour it fades.
  Each row reads the cells it applies to and writes onto them alone, the fill and the gradient the cells that take a fill, a shape's rows the shapes and an arrow's rows the arrows, so Rounded with an arrow selected beside a shape leaves the arrow's line style as it is (user decision 2026-11-19).
  It shows the first of those cells, and where they differ it shows them mixed as GNOME does, a colour row with a hatched swatch with no colour and the tooltip Mixed (user decision 2026-11-18), a number as an empty field with a dash in it, a menu with an entry Mixed at its end picked, as Nautilus's menus show `---`, and Bold, Italic or Underline out and hatched, while a colour or an entry picked, a number typed or stepped, even the first cell's own, and a click go onto them all as one step (user decision 2026-11-19).
  The rows that switch a look on or off, Rounded, Fixed Corner Size, Fixed Size, Divider, Sketch, Shadow, Word Wrap and Vertical Text, are check boxes, since of GTK's controls only a check box shows a mixed state, which the HIG gives a setting of several items, and Bold, Italic and Underline set or clear their bit on each cell and keep its others, as draw.io's do (user decision 2026-11-19).
  That swatch is a button of accent's own whose dialog opens at no colour, because GTK's chooser keeps any colour it opens at among the custom colours every GTK app outside a sandbox shares, and a screen reader hears the row's title and Mixed (user decision 2026-11-19).
  The pane writes no whole-cell `opacity`, so fading a shape leaves its label alone, and a file's own `opacity` fades the shape and not its label, as draw.io draws it (user decision 2026-11-17).
  Fixed Corner Size shows where a corner grows with its shape, as a rectangle's, a swimlane's and a folder's do, and switching it gives each selected shape the `arcSize` that keeps its corner where it is drawn, so with it on one Arc Size draws one corner on shapes of any size (user decision 2026-11-15).
  Arc Size shows `arcSize` as the first selected shape reads it, so a folder's is draw.io's share of its shorter side, 0.1 when the style gives none and stepped by hundredths, and with Fixed Corner Size its radius, where a rectangle's is a percentage or twice its radius.
  Fixed Size does the same for a `size` that is a share of the shape's width, a process's, parallelogram's, trapezoid's, step's, hexagon's and data storage's, keeping how far in it reaches as it switches (user decision 2026-11-15).
  Sketch writes draw.io's comic drawing as `sketch=1;sketchStyle=comic`, which draw.io opens as comic too, and switched off takes `sketch`, `sketchStyle` and `comic` away.
  It shows only where the drawing would change, on a cell that paints a straight line or outline for the hand to wobble, so not for text, a picture, an ellipse or a curved connector without heads (user decisions 2026-11-15).
  Below them, whatever is selected, Layers: the page's layers, the topmost first, an unnamed one reading "Background" as in draw.io's Layers dialog.
- Every row is one undo step; spin rows wait for a burst of steps to settle, the four geometry rows read together when it does and so do an end's two, and what a row still holds lands first, on the cells it was made on, when another row changes, an edit or an undo comes, or the selection or the page changes.
  The geometry rows show a number as the file writes it, with a point under any locale, since GTK's numeric spin button refused that point under a comma locale and left the row empty (2026-11-22).
  A number typed reads as GTK reads it, with the point or the locale's own separator, so `12,5` typed under a comma locale shows on the canvas as it is typed and not only once it lands.
  The keyboard passing through a geometry row writes nothing, so a value finer than the hundredth the row shows stays as the file has it.
  The entry rows — the page's Name, the Style and a Custom dash pattern — have no apply button: what is typed is held until Enter or the keyboard leaving the row, as a layer's name is, and Escape leaves it as typed.
  The canvas shows what Position, Size and Rotation hold for one shape, and Line Start and Line End for one line, at once, as it shows a drag, digits typed into them included, which land as one step with Enter or as the keyboard leaves the row, and at the latest as a drag on the canvas begins.
  The other way round, while a move, a resize or a turn of that shape is dragged, or a move of that line or one of its ends, the rows show where the drag has it, every frame, the file written only at the drop (user request 2026-11-10).
- A layer's row holds its name, edited after a double click as in draw.io's Layers dialog, renamed on Enter or when the edit is left another way and put back by Escape, a show and a lock button always there (`visible="0"` and `locked=1` in the file, as draw.io writes them), and Move Up, Move Down and Delete sliding out on hover, the name keeping the room up to them; the header's button adds an "Untitled Layer" on top.
  Move Up is greyed on the topmost layer and Move Down on the bottom one, so neither moves under the pointer (States).
  Delete takes the layer's cells and the arrows joined to them, as one step, with no question, and the last layer cannot go, so a lone layer slides none of the three out.
  A press on a row, or Return in its name, makes it the current layer, which an accent bar down its edge marks, and a single press does nothing else (user decision 2026-10-07); the keyboard reaches the name by Tab, as any entry.
  No entry row of the Properties pane shows `AdwEntryRow`'s pencil (user decision 2026-10-07): a click edits the page's Name and the Style, and a double click a layer's name.
  The current layer is where new cells go.
  It is the session's, never written and never an undo step, as draw.io's default parent is; it starts on the topmost layer neither locked nor hidden, a page switch puts it back there, and a new layer becomes it (user decision 2026-10-04), as does the layer of a selection on one layer, as draw.io's does with `selectParentLayer` set (`Graph.getLayerForCells`), a selection on several leaving it as it is (user request 2026-11-25).
- Position, Size and Style slide Copy and Paste buttons out of their group's header while the pointer or the keyboard is on the group, as a Git pane row's buttons do (`widgets::reveal_on_hover`).
  A locked shape offers no Paste Position or Paste Size, and several cells selected no Copy Position, Copy Size or Copy Style.
  Paste Position and Paste Size go onto every shape selected that can be moved and resized, as one step, as draw.io's Paste Size goes onto each (`Actions.js` `pasteSize`), so a locked shape and a group sized by what it holds keep their own (user decision 2026-11-22).
  What is copied is plain text — `x, y`, `w, h`, the style string — and a toast says so; Paste reads it back onto the shapes, a size or a position that does not read as two numbers toasting that there is none.
  Beside the text goes a format of our own naming what it is (`application/x-accent-diagram-size` and the like), since a position and a size read alike, and the canvas's menu goes by it (Diagram).
  Paste Style is draw.io's: the look keys of `Graph.cellStyles` (fill, line, text, shadow, an arrow's heads on an arrow) onto every cell selected as one step, the shape each is left as it was and a text cell taking the text keys alone; a key the copied style draws without is taken off, or set to `none` where the cell would still draw with it.
  Beside draw.io's keys it carries the fill's and the line's opacity, which `Graph.cellStyles` leaves out, so a fade travels with its colour (user decision 2026-11-17).
- GTK's own colour chooser is the whole picker: it cannot be given a palette, so none is imitated.
  The colours the rows show and write are the file's, whatever the theme paints them as on the canvas.
- The pane leaves by showing Outline first, so the stack never shows nothing.
  Its icon is `document-properties-symbolic`.

**Ports**

- The forwards over the vault's connection, a row each — `8080 → 80`, the local port on the left either way, both ends in the tooltip, a stop button — above two port boxes with the direction between them as a flat button: `→` a local port reaching the remote one (`ssh -L`), `←` a remote port reaching this machine (`ssh -R`, on the host's loopback).
- The direction is kept across Adds; a row's own is read-only, a forward the other way round being a new forward.
- ssh refusing a port is a banner over the list: it is the state of a forward that is not up.
- The connection keeps the list and the pane draws it.
  A reconnect restores it; a forward that will not come back (its port taken meanwhile) is dropped, its row with it, and a toast names it — not retried, the port being someone else's now.
  Nothing outlives the vault.

**Result lists**

- Every result list activates on a single click, as the tree and the Git pane's changed files do: one click opens what a row stands for, as in GNOME's own sidebars.
  It opens the pane's preview tab (Tabs), so walking a list replaces one tab instead of leaving twenty.
- A search result row is a match, not a file: each quotes its line with the match marked and the file and line dim beside it, and past five rows from one file the rest gather into a "+N more in this file" row, so no file takes the list.
  A hit opens on its place with the match marked.
  Changing the query clears those rows immediately, before the next answer arrives.
  Its answer hands the list a screenful of rows and the rest a screenful a frame after, since GTK makes a widget for each of up to 200 rows whatever the pane shows, and making one costs a frame many times what drawing another answer into it does (`ACCENT_BENCH_SEARCH=answers:`).
- The "+N more" row opens nothing: a click lists those matches in its place, the first where the row was, so the pointer rests on a match and the list does not move.
  A hundred come at a time, any rest behind a "+N more" row again, so a file with thousands of matches is walked rather than poured into the list.
  The file stays open through the vault changing under the same query, and a new query lists it shut; there is no collapse.
- The marks are the tab's, not the bar's: they last until an edit moves them or that pane's bar replaces or clears the query.
- A refill behind the reader — a save, a watcher event — leaves every list here and in Info and Outline where it is, as the tree's does (Files): a row that goes with the keyboard on it hands it to the row now in its place.

### Bibliography

- BibTeX and BibLaTeX files remain authoritative. The shared core parses source ranges and changes only edited fields, preserving comments, custom fields, protected capitals, string expressions and unrelated whitespace. Malformed files remain editable in the source editor; structured edits wait for a valid parse.
- The pane selects one `.bib` by vault-relative path, with a plain name for a single file and a searchable dropdown for several. The selected name ellipsizes to the sidebar width; the tooltip and dropdown list retain the full path. A `.bib` tab selects its file without switching the sidebar. The palette always offers New Bibliography and Add Reference in a vault's window, and the other bibliography commands while a bibliography is selected or in front.
  The list follows a `.bib` made, deleted or moved outside accent: a new file reaches the window only as its folder having changed, so those folders are listed again off the main thread for their `.bib` files alone, and a removal drops what it took at once.
- Bibliography files always open in the ordinary source editor; the rendered list lives only in the sidebar. Activating a reference reveals its source, and Edit Reference opens its fields. Sidebar changes use the same buffer, undo history, autosave and external-change banner.
- The pane follows Git’s 6 px outer margins and 12 px group spacing. Open sits at the end of the file's row, as Sync All sits beside the Git pane's chooser, and Search shares the next row with More and Add, flat icon buttons as a Git section header's are. Reference rows use Search’s navigation-sidebar styling, with heading titles, dim author/year text and dim caption keys. Each row reveals flat Copy Citation Key, Reference Actions and Remove Reference buttons on hover or keyboard focus, using the same revealer as Git, which an open menu keeps on screen; a right-click on the row, or Menu or Shift+F10 on it, opens the same Reference Actions menu. Remove reviews removal of that entry and retains its attachments; the Reference Actions menu holds what acts on one reference — editing, metadata, its key, citing, usages, its PDF, copying and moving — on the marked rows when the row is one of them, as a file manager's menu does. The header's More menu holds only what acts on the whole file: Check, Merge Duplicates, Undo, Redo and New Bibliography; the palette keeps every action for the selection.
- Add Reference accepts a DOI/resolver URL, pasted BibTeX or a manual entry. Metadata is reviewed before insertion. Refresh Metadata selects missing fields initially and leaves existing values for explicit selection; key generation uses the global `bibliography_key_pattern` (`{author}_{title}_{year}` by default), never running on save.
  The review is the dialog's second page, and its back button returns to the input as it was typed.
  While a DOI's metadata comes, Review Reference greys with a spinner in its place, and a failure is said over the input.
  Refresh Metadata waits on a status bar line with a Stop, as a copy does, before its review opens, and a toast says when it was stopped.
- Checks report missing fields, duplicate keys, malformed DOIs, missing inheritance records and broken attachments. DOI cleanup has a diff preview; duplicate merging offers field choices and retains attachments. Key renames and merges that remove a used key stop when it occurs in another indexed manuscript, note or bibliography; external files are outside that check.
- Copy/Move to Bibliography uses an explicit selection, never a generated or synchronized subset. It includes inherited entries, preambles and required string definitions, refuses conflicting destination keys, and preserves existing destination text. Copies are independent. Moves cannot leave remaining source entries without their inheritance dependencies. The destination must save before a move removes source entries; a failed source write keeps the destination and reports the incomplete move.
- Attachments use JabRef's `file` field and paths relative to the bibliography. Transfers rebase those paths, sharing the PDFs by default; Copy Attachments explicitly copies files beside the destination. Removing a reference never removes its attachments. Markdown passage highlights remain in their existing notes when a PDF is copied.
- PDF download is optional and separate from metadata. Transfers are bounded and cancellable; a failed download retains the reference, a non-PDF response is refused, and a taken filename is never overwritten. Attach PDF can import a browser download into the vault.
  A download takes a supplied URL alone, or else the DOI's open-access copies, Unpaywall's when the reader supplies its required email and then Crossref's PDF links, and after them arXiv's own PDF for an arXiv ID in the DOI, `eprint` or URL.
  An arXiv DOI goes to arXiv alone, since Unpaywall and Crossref know none.
  The download runs behind the closed dialog on a status bar line with a Stop, as a copy's does ("Downloading key.pdf… 1.2/3.4 MB").
  Its toast then offers Open once the PDF is attached, or Attach PDF… beside the reason it failed, and nothing opens unasked.
  Add Reference's Download PDF check box, remembered as `bibliography_download_pdf` and on by default, tries the download as the reference goes in, from the dialog's PDF URL or else the DOI and the arXiv ID, to `papers/<key>.pdf`, asking nothing more; an entry with none of them tries nothing. The Download PDF dialog remembers its Unpaywall email (`bibliography_unpaywall_email`) for both.
- Insert Citation writes `\cite{keys}` into the active LaTeX document, and `@key` for each key into a Typst one, `#cite(label("key"))` for a key Typst's references cannot spell (user decision 2026-11-07); Copy Citation Keys works elsewhere. Existing texlab definition and reference support remains available in the source editor.
- The desktop owns these controls; parsing and edits are in core. Vault reads, writes and attachment transfers use the existing API on local and SSH vaults. Android continues to read the portable files; it has no bibliography management controls yet.

### Git pane

- One repository at a time, from a `GtkDropDown` that hides itself when there is only one and ellipsizes the name, which would otherwise set how narrow the sidebar can be dragged.
  A repository found ahead of the picked one leaves the pick on it, told by its git dir; only the picked one going moves the pick, to the row that takes its place.
  It lists the repositories picked most recently first, as the branch list does its branches, and those never picked after them in the order they are found, a pick moving its repository to the top with the refresh it asks for.
  The vault's session keeps that order, so a window opens on the repository picked last, or on the next one there is once that one has gone.
- Picking one draws the whole pane at once from what it last held about that repository — its status, which every refresh reads for every repository, and its history's first page, branches and submodules from the last time it was picked — and the refresh the pick asks for replaces that once it lands.
  Every row on screen is the picked repository's own; one never picked before shows its history when that refresh lands.
  The changes and the history go into their lists ten rows at a time, the frames drawn in between (`git::Fill`): GTK makes a row's widgets for each of a list's first 200 items, which spliced at once held the window up 80-130 ms on a repository with 2 000 changes.
  Each ten take the place of ten of the rows they replace, so a list whose every row changes never empties to fill again.
  A commit on a branch behind its upstream renamed the lanes of every commit below it, and the history went down to ten rows and grew back over 450 ms before (Xvfb, 2026-11-22), which no commit, fetch or pull does any more (lanes, below).
- Picking away from such a repository cannot be spread so, every row having to go at once, so a row makes what most rows leave out — a commit's decorations, its not-pulled arrow and "side branched here", a file's folder — the first time it shows it, and only hides it after (`git::part`): a commit row is 8 widgets where it was 15, and the pick held the window up 23 ms where it held it 30 (medians, release, Xvfb, 2026-10-07, `ACCENT_BENCH_GIT=switch`'s `pick_ms`).
- Beside the chooser, and only with it, Sync All: Sync's pull and push for every repository, one after another, carrying on past one that fails.
  One toast at the end names each that did not sync and why — git's own `error:` or `fatal:` line — and one stopped in a merge or a rebase is left alone and named with them.
  It spins while it runs, as Sync does.
- A branch row: a `GtkMenuButton` labelled with HEAD's branch, or `Detached at abc1234` (the status bar's string).
  Its popover lists the local branches, then under a dim Remote heading the remote-tracking branches no local branch shares a name with, then Create Branch… and Merge Branch…: the readout is every branch operation the pane offers.
  Each list puts the branches HEAD was on most recently first, read off HEAD's reflog (`checkout: moving from X to Y`, the last time on Y, then on X), and the rest by their tip's commit date, newest first (user decision 2026-10-28): the branch left a moment ago is one row down, and one never checked out sorts by how fresh it is. Merge Branch… and Delete Branch… pick from the same order.
- Picking a row is `git switch`, a remote row `git switch --track`; whether it is safe is git's call, its first line coming back as a toast and the label returning to the real HEAD where git refuses.
- Every row but the checked-out one carries a trash button on hover: git refuses to delete HEAD's branch, and a control that cannot work is dead chrome.
  The popover opens with the keyboard on HEAD's row, as a dropdown opens on its selection, so no trash shows until the pointer or the keyboard reaches another row.
  A branch whose commits HEAD has is deleted (`git branch -D`) without a question, nothing being lost; one with commits HEAD lacks goes only after an `AdwAlertDialog` saying where they would still be, on a remote-tracking branch or nowhere.
  HEAD is the measure, not `git branch -d`'s, which takes a branch's upstream where it has one, so a branch Sync published would go unasked; and no guess of ours at a default branch.
  Delete Branch… in the palette is the same by keyboard.
  A remote row has no trash: deleting a remote branch is a push, a terminal job.
- Create Branch… is `git switch -c` from HEAD, with no base picker.
  What `git check-ref-format` would refuse in the name becomes a dash, as VS Code makes one (`my new branch` is created as `my-new-branch`), and a dim line under the field says what will be created whenever that is not what was typed; Create is insensitive while nothing nameable is typed.
- Merge Branch… merges another local branch into HEAD with no fast-forward flag, so git's default and the user's `merge.ff` decide.
  The toast says what came of it — up to date, fast-forwarded, merged, or conflicts in N files — read off the repository, not off git's words.
- A stopped merge raises an `AdwBanner` over the pane, "A merge is in progress", until committed or aborted; its Abort asks first, since it discards every resolution made so far.
  A stopped rebase raises the same banner reading "A rebase is in progress": Commit reads Continue and the message box goes, each commit keeping its own message, and Abort asks the same question.
  A Continue that stops again leaves the banner up.
- Conflicts are the Merge Conflicts section's rows: a row opens the file as a merge (Merge), Stage marks it resolved, and nothing opens on its own.
  A working-tree comparison of a file that a merge, a pull or a rebase leaves unmerged becomes its merge with the refresh that lists it, told from the status: git refuses the index side of such a file.
- Sync and Commit share a row, the pane's two actions: a row of its own costs 40 px the changes and the history need.
  Sync carries the ahead and behind counts alone (`↑4 ↓2`), and `network-transmit-receive-symbolic` only where there are none, so it is never blank (user decision 2026-10-29): the arrows beside a count were clutter.
- Sync pulls then pushes, both halves every time: the counts come from a background fetch (on opening the vault, on picking a repository, every five minutes while the window has focus), so they are a readout, not a decision.
  A failed pull stops there and keeps its transcript.
- On a remote vault git runs on the host, which finishes a command within its own bounds whatever the link does.
  A command whose link drops part way fails in the link's words and says the host may still finish it, and that the pane shows what it did once the link is back: the reconnect refreshes it, and so does what the host finishes later, which moves a ref the vault watches.
- While a command runs (a stage, a discard, a commit, a sync, a branch switch) the control it was asked from shows a spinner in place of its icon or label, at its size, and keeps the keyboard; the pane's other actions are insensitive until git answers, so a press on a slow link is answered at once.
  One that went through holds the pane on until the refresh after it shows what it did, and says so in its toast then.
  Let go as git answered, the pane showed the rows from before it for as long as that refresh took, a file just committed still staged, and a Commit pressed meanwhile read an empty index off them and committed every change with `-a`.
  One git refused lets go at once, since it changed nothing to wait for.
  A branch operation spins the branch button, its popover having gone; one asked from the palette or a dialog spins nothing and holds the pane the same.
  One command at a time: one asked meanwhile, from the palette, a comparison's hunk or the merge view, is refused with a toast rather than raced against the first for git's index lock, and the spinning control pressed again does nothing.
- Sync's pull is a merge (`git pull --no-rebase`): it never rewrites a commit, and a conflict stops in the Merge Conflicts row.
  It merges even where the user's `pull.rebase` or `pull.ff = only` says otherwise, by the user's decision.
- A failed background fetch interrupts nobody and says so on the Sync tooltip.
  The fetch and a Sync never run together, both writing the remote-tracking refs: the fetch skips a tick that lands on a Sync, and a Sync asked for mid-fetch waits for it, 8 s at most.
- With no upstream the button's tooltip says Publish: it pushes the branch to its remote (the only one, or `origin`) and tracks it, instead of answering with git's "There is no tracking information".
- There is no Refresh button: a save, a watcher event and a `.git` write each schedule one — a write, never a read, or the pane's own reads would re-trigger it forever.
  A `git init` in a vault with no repository is such a write, so the pane shows itself unasked; Initialize Git Repository in the palette runs it at the vault root, on the host for a remote vault, and looks for the repository at once.
  A save or a watcher event asks `git status` only of the repositories holding what changed, so a file outside every repository costs no git process: a vault of 37 nested repositories ran 37 statuses for each save of a PDF drawn on at its root.
  A command, a pick and the background fetch ask about their own repository alone, its status and its history, and the refresh a command or a pick asks for starts at once.
  So does a `.git` write, which the watcher reports with the git dir it was in, asking about that repository and those it is nested in, and about the history only where the picked one is among them.
  On a vault of 37 repositories the writes of each Stage, Commit and Sync had the other 35 asked for their status and looked for again, 35 to 105 git calls a step, and now ask them nothing (`ACCENT_BENCH_GIT=refresh:`, one run each, 2026-11-23).
  A refresh already on its way read git before what that one waits on, so its answer is dropped when it lands and what it asked is asked again after.
  A refresh's git calls run together, each a round trip on a remote vault, and the other repositories' statuses go eight at a time.
  On a vault of 37 repositories with each call held 30 ms, as a distant host's round trip, a Stage now shows in 0.12 s where it took 1.6 s, a Commit in 0.23 s where it took 1.8 s and a pick in 0.06 s where it took 1.4 s (`ACCENT_BENCH_GIT=refresh:`, medians of three, local and remote alike, 2026-11-22).
  The repositories are looked for again only after a walk, which a folder moved in with a repository in it gets, when one goes, or a folder holding one, and after a write in a `.git` the pane holds no repository of, a `git init` in a folder or a `.git` removed.
  That look is at most one per 3 s, one asked sooner waiting its turn rather than dropped.
- The commit message box takes `Ctrl+Return` while it has the keyboard, although the chord is Insert Line Below: the editing chords are bound only while the keyboard is in a tab (Editing).
- Commit commits what is staged, or `git commit -a` where nothing is (tracked changes in, untracked files out, as VS Code does with an empty index).
  Where every change is an untracked file, `-a` has nothing to take: Commit keeps the message and says Stage untracked files before committing, where git would only refuse.
  git says why it refused a commit on stdout alone (nothing to commit) or, for a hook, not at all, so the toast gives that verdict or names the hook rather than an empty reason.
  Never `-a` during a merge, where it would stage files with their markers: the box reads Merge message (optional), Commit is live with nothing staged, and an empty box commits git's own message with its `# Conflicts:` list stripped.
  While a conflict is unstaged, Commit is insensitive, tooltipped Stage the resolved conflicts first, and `Ctrl+Return` does nothing: git would only refuse.
- The box is one line at rest and grows with its text to eight lines, then scrolls: a message has a body, but must not push the changes and the history off the pane.
  Its text inset is Adwaita's `entry` one, like the search field's.
- The box and the button disappear when there is nothing to commit, but never while the box holds text or the keyboard: a refresh fires on every save and would take a half-written message with it.
- A Commit pressed on the button puts the keyboard on the commit it made, its history row scrolled to: the button goes insensitive with the message it took, and away with the box where nothing is left, and the window would have nothing focused.
- Below, a `GtkListView` of sections — Merge Conflicts, Staged Changes, Changes, Submodules — with empty sections not drawn.
- Files are grouped by folder by default, as the tree sorts them, a chain of single-child folders on one row (`src/deep`, as in VS Code): a flat list repeats one directory per change.
  Under a folder row a file drops its directory label, and every file row clears the chevron column so its icon lines up under a sibling folder's.
  The grouping is one preference, `git_tree`, a switch in Preferences, not per-window state.
  A folder row folds and unfolds in place, by a click or Return: the row itself stays, its chevron turned, and only the rows under it go or come, so the keyboard stays on it and an arrow key goes on from there.
  A row drawn anew would lose the focus to wherever GTK put it.
- An untracked folder is its files, a row each as VS Code lists them, so each opens, stages and discards alone: `git status --untracked-files=all`, with `--ignored=matching` keeping git out of a folder an ignore pattern matches, whose every file the default mode would list.
  A nested repository stays one row.
  A folder row's Discard trashes what git's default mode names under it, so a folder holding nothing tracked goes whole, one trash operation, and no emptied folder is left behind.
  A repository of its own inside (a nested one, a worktree: `dir/` with a `.git`) is a row that offers nothing, its tooltip saying so: staging it would record an embedded gitlink and discarding it would trash its history.
  A folder's Discard and Discard All pass over it, and over any folder holding one, and their question says how many they leave.
- A row's Stage / Unstage / Discard buttons show on hover and on `:focus-within`, so the keyboard reaches what the pointer does.
  They slide in and out in a revealer, at full opacity both ways whichever of the two lets them go, and take no width while away.
  A right-click on a file or folder row, or Menu or Shift+F10 on it, lists the same buttons' actions under Open Changes, which a click on a file does.
  A file of the vault adds Open File beside it and the file's own menu after them, as its tab has it less Rename…, the clipboard and Move to Trash, git being how this pane changes a file (Context menus, user decision 2026-11-03).
  A row makes them the first time it reveals them, the keyboard landing on it included, and keeps them, as a commit row does its two: they are most of a row's widgets, and a list makes rows for its first 200 items, which a pick of another repository has GTK take apart again.
  Discard asks in an `AdwAlertDialog`, the one action here that can lose work.
  A folder row acts on everything under it in its section (not in Merge Conflicts, where a conflict is resolved one file at a time), and its Discard says how many files go back to the index and how many untracked ones to the trash.
  A remote vault has no trash (Architecture, Delete), so there that one question says the untracked files are deleted permanently, and no Delete Permanently? follows it.
  The section headers act on the whole section, always shown: Stage All and Unstage All, and on Changes a Discard All beside Stage All that asks the folder row's question once for every change, offered only where every one of them can go.
- A single click on a row opens its diff as a tab.
  A file deleted from the working tree opens as the index against nothing.
  Of rows clicked faster than their files are read, the last one opens.
  Its tab is up at once, as a file's is (Loading), and shows the loading page until git has answered.
  A working tree or a merge is the file's own tab, whose read waits for the comparison so it opens on it, and anything else is a tab of its own.
  An `.xml`'s working tree waits for git before its tab is up, since only its text says whether it is a diagram, whose comparison is a tab of its own (Comparison).
  Where git finds nothing to compare, the file's tab reads the file and a comparison's tab closes, as one put up for a row clicked past does.
  Where its sides cannot be read, the tab says why with Retry and no toast, as a file's tab whose read fails does, and Retry asks git again (user decision 2026-11-13).
- A binary file, whose diff would be noise, opens as it is now, as a click on it in the Files tree opens it: an image or a PDF in its viewer, anything else on its Binary File page (Unreadable file).
  One no longer on disk, deleted or moved since, has nothing to show, and a toast says so.
- A row whose file was staged, discarded or committed since the refresh opens nothing, two identical columns being no answer: the pane says the file has no unstaged changes and asks git again, which takes the row away.
  That is told from the file on disk, not from its tab, which can be behind the disk: such a tab reads the file again, and the comparison fills in with it.
- `Ctrl+Shift+G` shows the pane with the keyboard in the commit box.
- The lower half, across a vertical `GtkPaned`, is the history: 200 commits at a time behind Load More, each in its lane's colour (the hue rotation, Colour).
  Where git refuses a history's first read, a host past its deadline or a link that drops, the list says why in its place with Retry and no toast, as a comparison's tab does.
  A read refused once the rows are on screen leaves them there.
  A commit expands on a single click into the files it changed, each opening the commit against its first parent as a diff tab.
  The lanes running on past the commit are drawn dashed beside its files, so the graph stays whole while they are shown.
- A commit's age (`just now`, `5 min`, `3 h`) is told again twice a minute while the history is on screen and as soon as it is shown again, so it never trails by more than half a minute: a list binds a row only when its item changes or it scrolls into view.
- A commit leads its summary with a label per decoration — HEAD's branch in the accent, a remote branch dimmer, a tag outlined, and the stash `stash` in a local branch's label, its commits being in the history with nothing else saying what they are — three at most and `+N` for the rest; a branch and a tag of one name stay apart, and `origin/HEAD` and notes are not shown.
- Each lane is handed down first parents, and a commit's lane takes the first of the names reaching it, its own branches' and tags' and those of the lanes ending at it (the stash and a detached HEAD name none).
  The default branch comes first, the one `origin/HEAD` points at or else a local `main` or `master`, and its `origin/` one with it, so the history it shares with a branch made from it or merged into it keeps its name (user decision 2026-11-23).
  Then a local branch comes before a remote one and a remote one before a tag, and names of one kind go by name.
  A commit where lanes meet says "side branched here" of the names its lane does not carry on.
  That is the graph's own reading, with no git call of its own, so a branch that has not diverged shares its lane and forks nowhere.
  Nothing in it turns on which tip `git log --topo-order` lists first or on where HEAD is, so a branch behind its upstream keeps its name below the upstream's commits, and a commit, a fetch or a pull renames no row below what it moved.
  On a branch behind its upstream those three spliced all 200 rows of the history, and now splice 3, 5 and 7 (`ACCENT_BENCH_GIT=refresh:`, one run each, 2026-11-23).
- A commit row carries Check Out Commit and Copy Commit ID on hover and `:focus-within`, so the summary has the pane's width otherwise; two actions are two buttons, not a menu.
  Check Out is `git switch --detach`, unasked, git refusing it where work would be lost; moving onto a branch is the popover's job.
- Hovering a commit shows its decorations, short id, lane ("On main"), author and whole message, from what the log already fetched.
  The author is `Name <email>` as `git log` names them, `.mailmap` applied; the committer is left out, as `git log` leaves it out.
- One commit is expanded at a time, and a refresh closes it only where the history moved, so an expanded commit and what Load More added survive the save that scheduled the refresh.
  A refresh reads as many commits as are shown, so what Load More added survives a history that moved too, at the price of a bigger `git log` on every save once it was used.
- A refresh leaves both lists where they are, as the tree does (Files): only the rows it changed are spliced, each run of them on its own.
  While a refresh is on its way to a list, the list has the search pane's bar across its top, laid over its first row since nothing above it shares the line, and held back as that one is (Loading).
  The changes get it for a refresh asking the selected repository's status and the history for one reading it, so a history never shows empty without saying its rows are coming.
  A Stage click half way down a scrolled list takes its row out of Changes and the keyboard to the row now in its place, the rows around it staying put, and a commit goes in above the history on screen.
  One span from the first change to the last scrolled the list up to it, GTK keeping its focus and its scroll inside a span that replaces them.

### Editor

- `sourceview5::View` in an `AdwClampScrollable` in a `GtkScrolledWindow`: a plain `AdwClamp` makes GTK insert a `GtkViewport`, whose dead adjustments break the view's own scrolling to the caret.
- **An org note looks as a markdown note does** (user decision 2026-10-24): its stars dimmed and hung in the margin as `#` are, a heading's open TODO keyword as written and a done one, its priority and `COMMENT` dimmed, its tags in the accent, `*bold*`, `/italic/`, `_underline_`, `+struck+`, `=verbatim=` and `~code~` styled with their markers dimmed, a link in the accent with all but its description dimmed, lists and checkboxes (`[-]` an open box), `#+KEY:` lines and drawers as front matter, blocks as fenced code and `# ` comments dimmed.
  It has no GtkSourceView language, as a markdown note has none; a source block is coloured as a fence is (below).
  Return carries its lists on as org writes them (`-`, `+`, an indented `*`, `1.`, `1)`, a box as `[ ]`), a `*` at the start of a line being a heading, which Tab leaves alone; it has no fences or YAML sequences to continue, and its tables line up as a markdown note's do (Editing).
- **A note's block of code is coloured as the language it names**, a fence's ```` ```python ```` or an org note's `#+begin_src python`, in a code tab's colours for the theme in force: GtkSourceView highlights the code in a buffer of that language that is never shown, and each tag it puts there lends its look to one of the note's over the same characters (`codeblocks.rs`).
  The note keeps no GtkSourceView language of its own, so where a block starts and ends is the core's reading (`Syntax::code_blocks`), as for the rest of its styling.
  The language is the name's GtkSourceView id, one of a few names blocks use that are none (`python`, `bash`, `javascript`), or the extension of a file of it (`py`, `rs`); a block in another, or in none, stays plain code.
  A block is highlighted again only when its code changes, 32 lines at a time, and a styling pass spends half a frame on it at most, the blocks nearest the caret first, the rest following in idle time at half a frame a turn, each slice coloured as it is done, so the note is not read again for them.
  A block still waiting keeps the colours it had, so an edit in a long one leaves them in place until its new ones come, and one left highlighted in part keeps its hidden buffer, the language's other blocks taking another meanwhile.
- **The spell checker reads a note's prose** and passes over the rest: code, math, HTML, the front matter (org's `#+KEY:` lines and drawers), tags, a bare `http(s)://` or `mailto:` address, and a link's target, the text a link shows being prose.
  The styling pass knows those spans already, so it tags them with GtkSourceView's `no-spell-check` class name, which libspelling skips, markdown and org alike; a markdown note's bare addresses, in which pulldown-cmark reads no link, it finds as a Ctrl+click does (`markdown::bare_urls`).
- A sticky block title over the top of the view pins the opening line of the block the first visible line is in, as VS Code pins a function signature, until that line is back on screen; the innermost block wins.
  A note's blocks are its headings and fenced blocks, both already tagged by the styling pass.
  A code tab's are the language layer's symbols, a source file's functions and types, each pinned at the line of its name rather than where the server's range starts, which may be a doc comment (`lang::innermost`); a CSV tab has none.
  A plain label in the document font, aligned with the text, a fence's opening line on the wash the code under it has, on a `.view` box with a rule under it.
  Its rule keeps 6 px off the pane's sides, as every line across a tab does (Colour).
  Once the view comes to rest after a key that moves the caret or types at it, the caret's line is clear of the title.
  GTK brings the caret into view as though nothing lay over the view, so wherever the title is up, or will be once the caret's line is at the top, the tab brings the caret in again that far below the top, in GTK's own glide.
  Page Up and Page Down keep the caret where it was on screen, and a jump or the find bar places it as it means to, so neither is touched.
- **The minimap** (off by default: Minimap in Preferences, or Toggle Minimap) stands in for the vertical scrollbar, as VS Code's does, so the column loses width once.
  It is ours (`minimap/`), 100 px wide: a bar per word, a pixel per character and two per row, in the foreground at 45 %; a dimmer tone where the editor dims the text (markup, quotes, done tasks, a code comment) and the accent where it writes in the accent (a note's links and tags) and, in code, on a keyword: a tag whose look is the style scheme's keyword or statement style, GtkSourceView's highlighting tags having no names.
  No other syntax colour.
  An h1 or an h2 stands on the map as a label in the UI font and the text's tone, as VS Code draws a section header, the h2 smaller and further in, and a deeper heading is bars like the text around it (user decision 2026-11-03).
  A conflict block's row tints come along as the page has them.
  A rounded band, as Xcode draws its visible region, covers the lines on screen, always, stronger under the pointer: a press puts the line pressed in the middle of the view, a press on the band takes hold of it, a drag keeps it under the pointer, the wheel scrolls the view, Alt's a screenful a notch (Motion), and the caret never moves.
  The rows are estimated from the characters on each line and the column's width, never asked of GTK's layout, where its hidden-text aborts are; hidden lines take none.
  Once the document is taller than the map, the map scrolls itself in step with the band, which then runs from its top to its bottom as the view goes from the first screen to the last.
  A comparison or a merge hides it, since their columns have no room to spare, and the scrollbar stands in until the editor is alone again.
  It rests at 55 % and comes up to full strength under the pointer and while its band is held, on the chrome's fade, so the text stays in front until the map is reached for (user decision 2026-11-03).
  It runs between the page's rules, from the one under a pinned sticky title, else the one above the page, down to the status bar's, and a document shorter than the map is drawn from its top.
  It lies over the end of the page, so those rules run across the map as they run across the text, which keeps clear of it.
  The sticky title's rule cuts the map without moving it, so a title coming and going as a code tab scrolls does not shake it.
  GtkSourceMap, which it replaced, painted no band on GTK 4.22, laid the whole document out a second time and followed the adjustment its view had when it was set.
- **Git's conflict markers are decorated as VS Code decorates them**, in every text tab: a block's current side tinted green and its incoming side blue, each marker line more strongly than its side, a diff3 base grey and `=======` bare.
  Accept Current, Accept Incoming and Accept Both sit in a band the `<<<<<<<` line is given above itself, the comparison's `.osd` row of buttons, and each replaces the block with what it keeps as one undo step.
- A block is git's seven-character markers at the start of their lines, in order (`accent_core::conflict`); one edited out of order loses its tint and buttons alone, the blocks after it keeping theirs.
  They are found again as the styling is, on the keystroke up to 16 KB and on the debounce above.
- The markers are not markdown: read as it, `=======` would make the current side a heading and `>>>>>>>` a quote, so the analysis blanks them and each side is styled as the prose it is.
  While a comparison is up the blocks go bare, the comparison being a merge of its own; while a merge view is up they keep their tints, and their buttons move to the merge's strips (Merge).

### Code editor

- The same view, told what it is by an `editor::Flavour` of `Note`, `Code` or `Csv`: one tab type, not two, and a code tab gets none of the markdown tags.
- Code takes a GtkSourceView language guessed from the path and the content type, so `LICENSE` and `Makefile` open as what they are; bracket matching, auto-indent, and a Tab that steps by the file's own indent.
- **Each file indents by its own unit** (user decision 2026-11-22), read from its lines as VS Code's `detectIndentation` reads them when it opens or is read again after a change on disk.
  A file in which more lines open with a tab than with a space indents with tabs, and any other by the step of two to eight spaces that a line most often goes deeper by than the one above it.
  Tab, Shift+Tab, Backspace in an indent, Return and a wrapped row all step by that unit, so a file indented by two moves two columns at a time under an Indent Width of four.
  The Indent Width is the unit of a file with no indented line yet, until it is next opened, and the width a tab is shown at, while a makefile always indents with tabs.
  A notebook's code cells take the unit their lines show together, read as it opens, and a read-only column beside the editor takes the editor's unit.
- **Indentation follows the code as it is typed**, one rule in every language and no server (user decision 2026-10-19): Return after a line whose code ends in `{`, `(`, `[` or `:` indents one level deeper, by the file's unit, and between such an opener and its closer puts the closer on a line of its own at the outer level; a closer typed on a blank line goes back out to the level of the block it closes.
  A comment after the opener does not hide it and one inside a string is not one, as the language's highlighting tells them apart; a file with no language only copies the line's indent, as every other Return does.
  Each is one undo step.
  Language servers were asked first: of those accent starts, only clangd indents on a typed newline (`textDocument/onTypeFormatting`), and VS Code itself indents by per-language rules with format-on-type off.
- Brackets close themselves in code, as in a note, except in a comment or a string: the closer typed before its partner steps over it, and Backspace between an empty pair takes both.
  Quotes do not, one character being both the opener and the closer.
- A LaTeX listing is coloured as the language it names, `\begin{lstlisting}[language=Python]` and `\begin{minted}{python}` alike, by accent's own `latex.lang` (`apps/gtk/data/language-specs/`, GtkSourceView 5.20's with its listing context changed), which the language manager reads ahead of GtkSourceView's: the stock one greys every listing as verbatim, so it reads as a comment.
  A listing in a language its table does not name, or in none, is plain text.
  A default set by `\lstset{language=…}` is not followed, a language spec having no way to carry it from the preamble to the listing.
- Lean is coloured by accent's own `lean.lang` beside `latex.lang`: GtkSourceView 5.20's with Lean 4's keywords and Mathlib's `lemma` (from vscode-lean4's `lean4.json`), the declaration modifiers and `Prop`, `Type`, `Sort` as types, and `sorry`, `admit` as errors; the stock one misses most of them (ISSUES.md).
  A keyword after a `.` (`Nat.rec`) is a name.
- TSX is coloured by accent's own `typescript-jsx.lang` beside them: GtkSourceView 5.20's, with an arrow function's type parameter list that starts on the line after its `<`, as Prettier wraps a long one, read as one; the stock one takes it for a JSX element that never closes and leaves the rest of the file one colour.
  A `.mts` or `.cts` file is TypeScript, which GtkSourceView has no glob for.
- Typst is coloured by Typesetter's `typst.lang` beside them, GtkSourceView shipping none, with its comments and strings given the `comment` and `string` classes the Return and bracket rules read.
  A `:` ending a Typst or LaTeX line opens no level, since Typst's blocks are brackets and LaTeX's environments, and the prose of both ends many a line with a colon (user decision 2026-11-08).
- It wraps as prose does: nothing in a document scrolls sideways.
  A wrapped row starts one indent level deeper than its line (VS Code's `wrappingIndent: "indent"`), so it cannot pass for the next line; a note does the same, hanging a list item's rows under its text (its marker measured in the note's font as drawn, so a proportional face's `-` is not taken for a space), except in a fenced block, whose lines wrap as code's do whatever they open with.
  `Alt+Z` unwraps one tab for as long as it is open, for a generated file whose columns are the point.
  Over a comparison it unwraps every column together, and a staged change's two panes too (user decision 2026-11-03).
- A CSV or a TSV is code whose columns are coloured by the hue rotation (Colour), both with RFC 4180's quotes.
  A TSV is read with tabs whatever its first line holds; a CSV with whichever of `,`, `;` and tab its first line holds most of, the comma on a tie.
  An edit reads it again from the record it is in as far as the first record past it that starts where one started before: a record never starts inside quotes, so the reading from there is the last one's (`highlight::Csv`).

### Unreadable file

- An `AdwStatusPage` in the tab itself, not a dialog or a toast: `dialog-warning-symbolic`, Binary File or File Too Large, the size, and one Show in Files button (Download… on a remote vault).
  File Too Large offers Open Anyway in its place, which reads the file whole into the same tab and keeps reading it whole while the window is open (user decision 2026-11-25).
  Its Compare reads the file whole as well, as do a sync conflict copy's Compare and Keep Theirs and the name Save As gives it, and a notebook opened so saves every output.
  A text file is too large past Preferences → File Size Limit, 16 MiB unless set and -1 for any size, and a diagram only past its reader's budget of 64 MiB inflated and a million elements, since a diagram's bytes say little of what it costs to draw.
  The tab keeps the warning icon, so the bar says which open file would not open.

### Preview

- **A note's preview is a tab of its own** (user decision 2026-10-28): Toggle Preview (`Ctrl+M`) on a note, markdown or org, opens it right of the note in the note's bar, or brings it to the front where it is open, and on the preview goes back to the note, the keyboard going along; side by side is the preview dragged into another pane.
  One a note, closed by its × or with the note, which a click down the Files tree no longer replaces once it has a preview (the note is kept, Tabs); over anything but a note or a notebook (Notebook) the palette leaves Toggle Preview out.
  Its icon is `x-office-presentation-symbolic`, and its title the note's file name; Print…, the exports and Open in Browser on it act on the note.
  It follows the note's edits wherever it is, and the note's caret while the note is on screen too; a note changed behind it, as a sync changes it, leaves the page where it is being read.
  A session puts it back beside its note; another window does not take it, a drag there sending it back with the toast a shell gets.
- **In front, it stands for its note in the sidebar** (user decision 2026-10-28): Info, Outline and References show the note's, and an Outline row scrolls the preview to its heading rather than moving the note's caret.
  The Files tree and the window's subtitle still say what the tab is.
- **Accent draws it itself** (user decision 2026-10-20): one read-only text view on the editor's page — its gutters, zoom and column — in the Preview Font (Typography), over the blocks core cuts the note into (`note::Syntax::page`), the blocks its paper is typeset from and Export as HTML… writes as HTML.
  Each block is tagged text in the look the stylesheet gives a printed page, in the editor's colours (Colour): headings, emphasis, lists with their boxes, quotes and callouts, footnotes, a conflict's sides; a line is 1.6 times the font's size, as the stylesheet's, Pango's line height being a share of the font's height (1.16 em in DejaVu Sans Mono) which the tags make up for.
  A list item's text stands where the page's does, 1.4 em further in each depth, every line and paragraph of the item there, its marker hung before the first (user decision 2026-10-30: the preview and a printout line up).
  A picture, a diagram, a formula and a task's box stand in the text where the note has them, a table is the one widget, and what no tag draws — a code block's padded box, a quote's bar, a callout's tint, a rule — is painted under the text.
  A picture is read again when the vault's watcher says its file changed, came, went or was renamed, so one missing until a download or a sync brings it shows once it is there.
- **A definition holds for the whole page** (user decisions 2026-12-07): a `\newcommand`, `\renewcommand`, `\providecommand`, `\def`, `\let` or `\DeclareMathOperator` in any formula of a note defines its macro for every formula of the note, one above it too, as MathJax keeps one for its page, and the last one on the page wins for the formulas that make none of their own.
  A formula of definitions alone shows as an empty one, and a definition that does not hold breaks its own formula alone, which shows its source; a notebook's cells and a diagram's labels read theirs the same way.
  Under LaTeX each formula is a group, so a definition made in one holds there alone, and in an org file one its LaTeX export should know too goes on a `#+LATEX_HEADER:` line (Org files).
  braket's `\bra`, `\ket`, `\braket` and `\set`, which MathJax loads by itself, and bm's `\bm` are known without a definition, while `\usepackage` loads nothing, since no TeX stands behind the page.
- Code blocks, fences and org src blocks alike, are coloured as the editor colours them.
  A mermaid fence shows its source under a dim "Mermaid diagram" caption: drawing one is deferred (user decision 2026-10-22).
- **A `search` fence is a saved search** (user decisions 2026-11-03), and so is org's `#+begin_src search`. Its lines are one query of the Search pane's language (Architecture, A query is one text and qualifiers), and `limit=N` in its info string lists at most N rows, 20 unless it says and 100 at most.
  It shows its query under a dim "Saved search" caption and one list under that, a row a hit as the Search pane draws one, the note itself never among them. A click or Enter opens the row's file, a PDF on its page, and a last row counts what the limit left out.
  The list says "Searching…" until the first answer and "Nothing in this vault matches this search" for none, and a query that cannot be read says why in the error colour.
  It asks the vault again a second after the vault last changed, never superseding the Search pane's query nor superseded by it, and a preview out of sight asks once it is shown. An edit that leaves the query as it was keeps the list.
  Copy writes its fence. Printouts and the HTML export show the query as code under the caption, and Android's rendered note adds a Show Results link that opens Browse's Search on it.
  In the editor the fence is coloured as the query language (`accent-search.lang`).
- A note's raw HTML is unwrapped (user decision 2026-10-22): its tags are dropped and their text shown, a `<p>` or a `<div>` breaking the paragraph; `<b>`, `<i>`, `<u>`, `<sub>`, `<sup>`, `<kbd>` and `<br>` style or break the text, `<img>` is a picture, `<iframe>` and `<video>` a link to their source, and a comment, `<style>` and `<script>` show nothing.
  A `<details>` block is always open, its summary a bold line: GtkTextView cannot hide text safely.
  A named character in it (`&middot;`, `&mdash;`) is read as the HTML standard names it, as one in the prose and in a diagram's HTML label is.
- A table's cells wrap, ruled and padded as the stylesheet's, each column aligned as its delimiter row says and the header bold; a cell holds the prose's inline styles, and a link, a wikilink or a tag in one is followed as on the page.
  Its columns share the page as a browser's automatic table layout shares them (CSS 2.1, user decision 2026-10-30), so a cell wraps at the words a printout's does: each column as wide as its widest cell where they all fit, otherwise its longest word and a share of the rest in proportion to what more its cells would take unwrapped.
- Its text is one selection across blocks, and Copy writes a formula, a picture, a table and a task's box as the markdown they came from.
  Its menu is Copy and Select All, and Copy Image and Invert Image Colours over a picture (Image).
  Page Up, Page Down, the arrows, Home and End scroll it, and Space and Shift+Space page.
- Its page follows the editor's column rule (Typography): Column Width's share of the preview's own width over the same floor, gutters included, scaled by the zoom.
  Full-Width Preview, off by default, lets it fill the pane, for a note of wide tables (user decision 2026-10-14).
  Either preference restyles the page in place rather than loading a new one.
  A table wider than the page scrolls sideways on its own, once its cells have wrapped as far as they can; the page never does.
- An edit is rendered 300 ms after the last key by replacing only the blocks it changed, so the reading position, a selection, the find's place and a picture stay wherever their block did not change (the 207 KB bench note: 8–14 ms of the main thread an edit, about 100 ms as a new page, measured 2026-10-29).
  Another note goes in from the top by batches of 8 ms, so the window keeps drawing meanwhile; a new look recolours the page in place.
  Its tables past the first batch go in after its text, by batches too, or at once when the reader scrolls meanwhile (user decision 2026-10-30): GTK goes over every widget in a text view on each frame, so a table put in early costs every frame of the render after it.
- A block's `^id` is not shown: its block carries it as its anchor, so `[text](#^id)` scrolls there as `[text](#slug)` does to a heading.
  A link naming the heading by its text, `[text](#My%20Section)`, is pointed at its slug and scrolls there too, as the editor resolves it — with no Back entry, like every same-page link.
  A jump — such a link, an Outline row, the note's caret beside it — lands at once, not eased.
- A preview out of sight for five minutes is let go, its text and pictures with it; showing it again builds another and renders the note at the caret, as any render does, a moment slower.
  Five minutes, so going back and forth between a note and its preview finds it there.
- A render that panics shows "Cannot Preview Note.md" in the page's place, over what the panic said and with Retry, as a file that fails to load does (Loading).
  Any later render of the note tries again too, and the page comes back once one goes through.
- A click on a link into the vault is followed as a link is; one out of it goes to the system when Go to Definition's would (`markdown::is_url`); either only on a release that selected nothing.
- A click on a task's box flips it in the note, a done box opened and an open or in-progress one (`[/]`, org's `[-]`) ticked as org's `org-toggle-checkbox` ticks it (user decision 2026-11-19), and the pointer over a box is a hand (`markdown::click_box`).
  It is one undo step in the note's buffer, which the save and the page follow as they follow typing, and the page keeps the keyboard and so is not pulled to the note's caret.
  Undo `Ctrl+Z` and Redo `Ctrl+Shift+Z` / `Ctrl+Y` over the page step the note's own history as they would in its tab, typing included, and the page shows what they leave at once (user decision 2026-11-23).
  A note open in a terminal editor has its file written instead, a presented one keeps its boxes as they are, and the page has no key for a box, as it has none for a link.
- A wikilink without an alias reads as in Obsidian's reading view, its target's headings and block apart: `[[Note#Part#Sub]]` as `Note > Part > Sub`, `[[#Part]]` as `Part`; printouts, the HTML export and Android's rendered note show it so too.
- A `#tag` is a link to the tag, drawn as the editor draws a tag, in the accent without a link's underline; a click shows the Info pane's Tags section with that tag picked, as the palette's tag does.
- A link to `accent://search/<query>`, as Android writes one for a saved search's Show Results, puts the query in the Search pane's box and brings the pane up with the keyboard in it, as Search `Ctrl+Shift+F` does over a selection.
- A task in progress, `[/]` opening a list item (Toggle Task, Editing), is drawn as a box of its own beside the open and done checkboxes: their size, half filled in the done box's accent (user decision 2026-10-24); a checkbox has no such state without a script, and GFM reads `[/]` as text.
  Printouts, the HTML export and Android's rendered note draw it too.
- A quote whose first line is `[!type]`, Obsidian's callout (`> [!note] Title`), shows under a bold title in the accent — the title written after it as plain text, else the type's name — on a faint tint, its text upright in the body colour; one look for every type but its icon, and always open, a `+` or `-` fold marker read past (user decision 2026-10-27).
  The title leads with its type's icon in the title's accent (user decision 2026-10-30): Obsidian's glyph for each type it names, as the icon theme draws it (Iconography), a note's pencil for a type it does not.
  Printouts, the HTML export and Android's rendered note draw it too, the icon on paper alone, and a page without the stylesheet still shows a quote.
- A conflict block (Editor) shows as its sides, one box each and no marker: current, a diff3 base, incoming, in the editor's tints (`conflict::tints`), each under its marker's label — `HEAD`, the branch — in the marker line's stronger tint, laid on the page as the editor lays that line, so the two panes agree.
  The note has to read as conflicted, and blanking the markers as the analysis does would run the two sides together as one text.
- Each side is the markdown it holds: core cuts the note at the blocks and parses every stretch alone, so a fence or a list one side leaves open ends with its box, and every line marker is still the note's own line.
  Every stretch is parsed with the note's reference and footnote definitions after it, so a link or a footnote finds its definition across a block's edge.
- **Print and export** — Print…, Export as PDF…, Export as HTML…, Open in Browser — take the note as its tab holds it, unsaved edits and all, with paper's look: Light's white page and dark text under Dark and Solarized too, links in the accent, images as their files are (no recolouring, no inversion).
  A printout is paper, and a shared file is read away from the window and its theme.
- **A note has paper of its own** (user decision 2026-11-29, reversing the one of 2026-10-22).
  Its sheet is the preview's page written for paper and never shown, by the preview's own writer in the preview's own tags, so the paper shows what the preview shows; no view holds the sheet's text, as GtkTextView lays out the text it holds in idle time even when it is never shown (about 19.5 s of the 1 MB generated note's 22 s went to it, 2026-11-29).
  Pango lays each line of the sheet out as GtkTextView would, merging its tags by GTK's rules (`export::paper::typeset`), and cairo draws the pages into a PDF whose text stays text, to search and to copy.
  Export as PDF… writes that PDF (`Note.pdf`), and Print… hands the same PDF to the print dialog through `~/.cache/accent/print/`, as a PDF's tab hands its copy.
  It is laid out on Preferences' Paper Size, the locale's paper for Automatic, inside 20 mm margins, in the Preview Font at its point size, with no page number, header or title line, and its front matter is left out.
  Its outline holds the headings nested by level, and its title is the note's.
  A link out of the vault and one to an anchor of the note, a heading, a footnote or a `^id`, are links on paper, while a link into the vault, a wikilink and a tag keep the preview's look in the accent but go nowhere (user decision 2026-11-29).
  A saved search is its query as code under its caption, a mermaid diagram its code under its caption, a picture on the web its alt text dimmed, and code takes Light's colours whatever the theme.
- On paper a line is never cut and the room above a page's first line is dropped, and a heading or a caption never ends a page unless it and what follows it do not fit on one together.
  A code block, a table and a conflict block go to the next page whole where they fit on one, and one taller than a page is cut between its lines or rows, a table's head again on top of each page and a box square at the cut.
  A paragraph keeps at least two lines on either side of a cut, and a picture or a formula taller than a page is scaled down to it, a raster at its own pixels and an SVG or a diagram as vectors.
  A table keeps its printout's padding of 2 by 4 pixels, and one still wider than the page at its narrowest is scaled down to fit.
  The status bar counts the pages as they are drawn ("Exporting Note.pdf… 3/40 pages", "Printing Note.md… 3/40 pages") beside a Stop, Print… then waits on the dialog, and a toast says an export is done ("Exported Note.pdf").
- Core writes the HTML page's body (`note::Syntax::to_html_file`), the writer the preview and Android use; the window adds the stylesheet, the vault's images as `data:` URIs, a draw.io diagram as the SVG of its page and a callout's icon as the theme's SVG, and leaves the formulas as MathML for the browser to lay out and a mermaid diagram as its code block.
  It carries no script: the note's own `<script>` is taken out, and a policy over whatever is left runs none.
  A link out of the vault and one to a heading of the same note are kept, while a link into the vault, a wikilink and a tag mean nothing outside the app, so they keep the preview's look in the accent but go nowhere, as on paper (user decision 2026-11-29).
- Open in Browser opens the page in the system browser.
  The page waits in `~/.cache/accent/browser/`, named after the note, and loads nothing from outside itself, so a web image stays blocked, as on screen.
- Printed from a browser, the page takes the paper's width inside the browser's margins; a code line wraps rather than running off the page; a heading never ends a page, and a code block, a table, an image, a display formula or a conflict block is not cut where it fits on one.
- Export as HTML… writes the page where this machine's chooser says, starting in the file's own folder on a local vault, named after the note (`Note.html`); there a web image still points at the web.
  The status bar says the work while it runs ("Exporting Note.html…", "Opening Note.md in your browser…"), and a toast says it is done ("Exported Note.html").

### Terminal

- A `vte4::Terminal` in a tab, not a panel: it splits, drags between panes and takes the tab menu, and a shell at the bottom of the window is a pane split downwards.
  It does not move into another window: a running shell is handed back with a toast (Tabs).
- `Ctrl+J` opens one at the vault root, `$HOME` without a vault, and Open in Terminal on a folder's row in that folder; `Ctrl+W` closes it like any tab.
- Every shell is held by `accent-cli hold` (Architecture) and reached through `accent-cli attach <id>` in the tab's pty, `ssh -t` on a host: Close Tab ends the shell, closing the window only lets go of it, and a vault or terminal session opened again attaches to the same shell with its screen replayed.
  A shell put back behind another tab attaches once it is first shown, so the replay is drawn at the size it will have; until then its tab is titled with the title the shell last set, which the holder keeps, read with one `held` listing off the main thread (about 12 ms a tab, 2026-10-19), so a bar of restored shells says what each runs without a click.
- The tab key is `terminal:<16 hex>`, the holder's id; the shell's directory (OSC 7, else where it started) goes into the session, so a shell the holder lost (a reboot) starts again there.
- **Restore Terminal Output** (Preferences → Terminal, off; user decisions 2026-12-15) brings such a shell back with what it showed, its history and screen as they were, colours and all, under a dim line saying `Restored output from 14 Dec 2026, 18:03`.
  The holder puts it in the new shell's screen before the shell starts, so every attach replays it as it replays any output.
  What it keeps is the shell's 10,000 lines of history and its own screen, the one a full-screen program hides included, at most 4 MiB a shell with the oldest lines going first, written once a minute while the shell prints and a last time as the holder is ended (Architecture), so a power cut loses up to a minute.
  It goes to `accent/terminals/<id>` under the app's state directory, the Flatpak's own for the Flatpak, a folder only the user can enter and files only the user can read.
  The setting is off by default because a shell's output often holds secrets, which this writes to disk in plain text.
  Close Tab deletes a shell's output, and so does the shell exiting, while a shell a signal ends keeps it, as a logout may end shells before their holder.
  A user's command and a terminal editor keep nothing, since they end with what they run.
  The startup sweep deletes what no session names, and turning the setting off, Restore Defaults among the ways, deletes all of it at once.
  A remote shell keeps its output on its host, under the host's state directory, while its attaches say so, and the host deletes it after 7 days unwritten, as nothing sweeps a host's shells.
  Turning the setting off deletes what the hosts keep of the open tabs' shells where the link is up, and a shell in no open window hears of it at its next attach.
- **The user's own commands** (`[[commands]]` in `config.toml`: a `name`, a `run` command line and an optional `shortcut`; user decisions 2026-10-28) run from Run Command, by name, or by their shortcut, each in a new tab as `Ctrl+J` opens one: at the vault root, on the host for a remote vault, at home without a vault, titled with the command's name whatever the program calls itself.
  Its shell is held like any other but runs the line as a login shell, interactive still (`$SHELL -l -i -c`, so the profile's `PATH` and the rc file's aliases apply), in place of its prompt, and ends with it (`accent-cli attach --run`): closing the window, Reload Window and a dropped link leave the command running, and its tab takes it up again.
  A command marked `sandbox = true` runs in `accent-cli sandbox` of the vault (MCP), as `attach --sandbox` turns its line into `exec accent-cli sandbox --vault <root> -- "$SHELL" -c <line>` on the shell's own machine, so it fails with the reason in its tab where the vault sets no `agent_dirs` or bubblewrap does not run.
  The tab closes when the command exits 0; any other end keeps it, its output and a last line saying how (`[Exited with code 1]`, a signal being 128 and its number, as a shell reports one), until its ×.
  Only the first attach starts the command: a reconnect or a restored session takes it up only while it runs (`attach --existing`), so one that ended while no window held it is dropped, never started again, its tab closing at once, behind another too. The session marks its shell with the command's name (`ShellPlace::command`).
  An attach whose holder goes away mid-run takes the command up the same way, so a holder killed with it leaves the tab saying `[Exited with code 254]` rather than running it twice.
- **A terminal editor** (Preferences → Text Editor, one of Helix, Neovim, Vim, Kakoune, Emacs, Nano and Micro; user decisions 2026-11-04) opens every file accent would open as text, and one too large for accent's editor, in a terminal tab of its own, as a user's command runs.
  It runs at the vault root, on the host for a remote vault's file, and in its folder for a file outside the vault.
  A diagram, a notebook, a picture, a PDF, a binary file, a host's dependency and a package manager's file stay accent's, and so does whatever needs accent's own buffer, such as a session's accent tabs, Back, a comparison, a template's stops and a jump to a heading.
  Its tab stands for the file as a text tab does, titled with the file's name, led by its file-type icon, tooltipped with its path, its row lit in the Files tree and its menu holding the file's names.
  Toggle Preview gives a note there a preview tab beside it, Outline lists the note's headings or a code file's declarations as the index has them, and References its links, all read from the file as last saved and again whenever the watcher sees a save (user decision 2026-11-05).
  An Outline row scrolls the preview tab while that is in front and leaves the editor's cursor where the editor has it.
  Opening the file again brings that tab to the front, and browsing opens it as a preview, kept once a key reaches the editor (a click is the editor's mouse, which keeps nothing).
  A search hit, Go to Symbol, Go to Definition and a reference open the file in it at their line, and at their column where they know it, as each editor reads a place (Helix `file:12:5`, Neovim and Vim `+12`, Nano `+12,5`, Kakoune, Emacs and Micro `+12:5`), and one already open there comes to the front with its cursor where it was.
  The program run is the first of the editor's names the login shell finds where the file is, on this machine or the remote vault's host (Helix is `hx`, else `helix`), each shell asked once a process, a host's as its vault connects, and the first name until it has answered (user decision 2026-11-05).
  A shell that has answered without the editor sends the file straight to accent's editor with the toast exit 127 gives, and one that never got to the end of the question, such as a shell without `command -v`, has the first name run.
  With `editor = "custom"` in `config.toml`, `editor_command` runs instead, a command line for the login shell in which `{file}` stands for the file's quoted path and `{line}` for the line an open lands on, or 1 (user decision 2026-11-05).
  A command naming no `{file}` gets the file at its end, the shell is not asked about its program, and the messages call it by that program.
  Exit 0 closes the tab and any other end keeps it as a command's does, but exit 127, the shell finding no such program, closes it and opens the file in accent's editor with a toast.
  The session puts its tab back with its editor (`ShellPlace::edits`), taken up while it runs and started on the file again otherwise, every attach being find-or-start (`attach --run`), and closing the window only lets go of it.
  Closing a kept tab whose editor runs asks first, saying that the editor's unsaved changes are lost, as does closing a window that keeps no session while one runs, its shells ending with it.
  A preview's editor has taken no key and ends unasked.
  Open in Accent's Editor, on the tab's menu, in the palette and on a text file's row in the Files tree, ends the editor after that question and opens the file in accent's own editor once, as a notebook's Open as Text does.
  Colours are the editor's own over the terminal's sixteen, which a theme of sixteen colours follows, such as Helix's `base16_terminal`, Vim's default and Neovim's with `notermguicolors`.
  Helix runs without `COLORTERM`, so its default theme is its sixteen-colour one, and a truecolor theme needs `editor.true-color = true` in its config (user decision 2026-11-05).
- **The debugger's two terminals, the program's and the Debug Console, are the shells not held** (user decisions 2026-10-17). The program's: the adapter's `runInTerminal` is answered with a tab running its command line in its folder with its environment, under VTE directly, on a host over the vault's master with `ssh -t`, so the program reads its input there; the program is its session's and must not outlive it, where a held shell would.
  Its key is `program:<16 hex>`, which no holder and no session restore takes for a shell's.
  It opens where Preferences → Terminal → Debug Terminal says (`debug_terminal`): behind the tab in front of the active pane (Same Pane, the default), or in front in a pane split off it on a side (Split Right, Left, Up, Down); either way the keyboard and the active pane stay where they were, so the file stays in front with its Code pane (user decision 2026-10-25). New Terminal is not this setting's.
  It is titled with the program's file name, and starts at once behind another tab, at VTE's default size, the adapter waiting for it.
  Run Without Debugging (Debugger) runs its program in such a tab too, the interpreter and the file its command line.
  It stays when the program ends, its output kept and a last line saying how — `[Exited with code N]`, `[Ended by signal N]`, on a host `[Lost the connection to host]` — with no reconnect, and the next session's or run's takes its place in its pane and bar.
  The Debug Console runs nothing: what it shows is fed to it, and its prompt is a line editor of the window's own over the keys the terminal would send a shell (Debugger). Its key is `debug:console`.
- Shells a window left held with no session to come back in (a quit, SIGTERM, a logout) are ended at the next start, before the first window: only this machine's holder is asked, and only shells started for the same state directory, which `attach --owner` hands the holder and `held` lists: the Flatpak cannot read a host shell's environment, which holds the host's `XDG_STATE_HOME` anyway.
  A run on scratch state dirs leaves the user's alone, and a native accent and the Flatpak, sharing the host's holder, leave each other's alone.
  A host's held shells are never swept.
- Without `accent-cli` beside `accent` the tab runs `$SHELL` directly and says so once per window.
  An `attach` failing on its own account exits 254 and its tab stays, so the message can be read.
- In the Flatpak a shell is the host's, as a remote vault's is its host's (user decision 2026-10-12): one in the sandbox would see the runtime instead of the user's tools.
  `flatpak-spawn --host` runs the static `accent-cli` the Flatpak ships for this machine by its path on the host (`/.flatpak-info`'s `app-path`), so the holder and its shells live outside the sandbox and outlast the app; VTE's `TERM`, `COLORTERM` and `VTE_VERSION` go along, the host's environment having none.
  It takes `--talk-name=org.freedesktop.Flatpak`, the sandbox's end in all but name, which `--filesystem=host` had already been; revoked, the tab runs the sandbox's shell, unheld, and says so. flatpak-spawn forwards no SIGWINCH, so an `attach` that is not its terminal's foreground process group looks at the size every 100 ms instead.
- A remote vault's root that is not on the host still gets a shell, at the login's home.
- A remote shell rides a master — the vault's in a remote vault's window, one per host elsewhere — made ready once per host before the tab spawns, the tab's screen saying so.
  Its commands — attach, a close's kill, one queued while the link was down, the Git pane's `git-rpc` — name the server last made ready on the host as they run, so a reconnect after this machine's build changed attaches with what it just put there; that build still reaches a shell an older holder keeps, as long as it lists that holder's version among those it reads.
  A dropped link keeps the tab, saying "Lost the connection to host.
  Press a key to reconnect."; a key attaches it again with the screen replayed, and every other shell of the window the link took — not another window's, which the reader is not looking at — and a vault window's reconnect does it too. ssh's escape character is off, so `~.` at the start of a line reaches the shell rather than ending the attach.
  Close Tab ends the shell on the host; one closed while the link is down is ended once a connection to that host is back, if the app is still running then.
  Closing the window leaves it running.
- New Remote Terminal… opens a shell on any host from any window (the Open Remote form); New Local Terminal opens one on this machine from a remote vault's window.
- A focused shell keeps every chord the Keyboard section does not reserve, and with Forward All Keys on nearly all of those too: a terminal that answers only half of readline is not a terminal.
- Foreground, background and all sixteen ANSI colours come from `theme.rs`, one palette per theme: VTE's own is arithmetic (its blue is 1.41:1 on our dark background), and a colour read off the widget does not follow Solarized.
  `vte_terminal_set_colors` takes all sixteen or none.
  A program that turned on DEC mode 2031, as Claude Code's Auto theme does, hears of every theme switch from VTE (0.82 on).
  The holder keeps that mode and focus reports (1004) across an attach, and while a program runs in the foreground it has the new terminal report its scheme once.
- The monospace font, scaled by the terminal's own zoom; an underline cursor, so the character under it stays readable.
- Inset 12 px either side, not by the 48 px page gutter: that measure is for prose, and a terminal is a grid.
- Opening one focuses the shell, so it can be typed into without a click.
- A secondary click: Copy and Paste; New Terminal and Close Tab; Open Link and Copy Link Address, the last pair only over a URL or a file link. A held terminal on the open vault's host also offers Share with MCP or Revoke MCP Access according to the holder's state; sharing is explicit, and the vault's path is sent to `accent-cli` on the terminal's host. Sharing gates Accent's MCP terminal tools; an MCP client allowed arbitrary commands as the same host user can access host processes outside those tools.
- `http`, `https` and `mailto` URLs in the output, OSC 8 hyperlinks included, are drawn as links and `Ctrl`+click opens one (a plain click is VTE's selection).
  The three schemes are an allowlist: a shell's output is untrusted, so a `javascript:` URL or any other is never launched, and a `file:` one is never handed to the desktop.
- **A file path in the output is a link too** (user decision 2026-11-22), an absolute one, one from home (`~/`) or one from the shell's folder, with a `:line` or `:line:col` after it or not, as compilers, grep and Claude Code print them.
  Claude Code 2.1 prints its tools' paths and its `path:line` references as plain text, as its bundle reads (2.1.330), and may hand a markdown link's target to OSC 8, so an OSC 8 link to a `file:` URL or to a bare path opens the same way, a `#L12` after it naming its line.
  The shell's folder is the one OSC 7 last reported, and for a shell that reports none the holder is asked where its process is, else it is the folder the shell started in.
  A path lights up as a URL does only once its file is found, since VTE lights every match of a pattern it holds, so the pattern is asked under the pointer alone and a path whose file is there is handed to VTE as one of its own.
  `Ctrl`+click opens it at its line and column, in the vault as Go to Definition opens a place and from outside it as Open File opens a file, and Copy Link Address copies its absolute path.
  On a remote vault's host the path is the host's, looked up with one call through the vault as the pointer comes onto it and kept for 5 s, so the pointer moving along it asks nothing more.
  The host reads a `~/` path from its own home, which the window does not know.
  A folder lights up too, and `Ctrl`+click or Show Folder in Sidebar on the menu shows it in the Files pane (Files), while a window with no vault opens it as a vault instead (Open Folder as Vault).
  A host's text file outside the vault opens read-only from the host as a language server's dependency does (Language servers), and any other file there lights nothing.
  A shell on any other host lights nothing, since the window has no way to look up its files.
  VTE lights an OSC 8 link whatever it names, so there the file is looked for on the click.
- A program's OSC 52 copy (Codex, Claude Code, Vim over ssh) reaches the clipboard, which VTE does not do itself: `accent-cli attach`, which every shell's output passes through here and on a host alike, keeps the copy beside the holder and raises the valueless `vte.ext.accent.clipboard` termprop, and the tab takes the copy with `accent-cli clip`, over the master on a host.
  A termprop cannot carry the copy (2 KiB at most, and a burst keeps only its last value).
  Writes only: a query (`?`) is never answered, and a copy past 16 MiB of base64 is dropped.
- `accent --terminal [PATH]` opens a shell in a vault-less window at PATH or `$HOME` — a path that is not a directory is reported and falls back, and an `ssh://` address is a shell on that host.
  `accent terminal://NAME [PATH]` opens the terminal session NAME, made if new, and adds a shell at PATH.

### Status bar

- A `GtkBox` as the editor column's `AdwToolbarView` bottom bar, so presentation mode takes it with the header and a hover over its strip brings it back there (Keyboard, Views).
  `.caption` `.dimmed`, 6 px padding, `accent-flat`.
- At the start, the branch of the document's repository, then what the window is busy with ("Indexing… 1200/42700 files", "Opening the document…"); at the end, the file's facts (the Info pane's Details has the rest).
  The branch stands at the left edge because it is pressed, so the slow link, the busy line and its Stops, which come and go after it, never move it under a pointer about to press it (user decision 2026-12-06).
  A scan still counting has no total, so it says "Indexing… 12345 files found".
  A label with nothing to say hides.
- First after the branch, on a remote vault whose pings have taken over 300 ms to come back for 5 s, the round trip in the warning colour, "Slow connection · 420 ms" ("2.5 s" from a second up), until a ping comes back within 300 ms again (user decision 2026-11-29).
  It tells a reader who is waiting that the wait is the network's and not accent's, and a link that goes is the banner's instead (States).
- Nothing after the busy line moves while it counts towards a total.
  Its digits are tabular, and while it names the same work (its words before the ellipsis) its room only grows, as wide from its first count as the total makes it ("12/12 pages" while it says "3/12 pages"), so a Stop beside it stays where it is from the first page to the last.
  A count with no total yet, a scan's files found, still widens by a digit as it climbs.
- The vault's own work wins the first slot, being what the reader waits on, and a PDF still opening comes under it, a source of its own, so an open that ends mid-walk shows the walk's line again at once; then a copy to or from a host ("Downloading a.pdf…", "Uploading 3 files…"), the latest one running, from start to toast, saying that it runs — and, for a batch of two files or more, how far by file, as indexing counts ("Copying Photos… 12/120 files", on a local vault too), a folder's total known once it has been walked, and for one file over the link how far by byte, as the progress bar above it counts the server's upload ("Downloading paper.pdf… 12.3/80.0 MB").
  That is Download…, a single upload, a row dragged in from another window, and the copy a PDF or image tab reads, whose "Opening the document…" waits for the bytes; a completion's, a preview's and Save As's copies stay silent, and a cached copy that is current moves nothing and says nothing.
  A print or an export being made takes the same place, from the command to its toast ("Printing paper.pdf…", "Exporting Note.html…"); then "Indexing suggestions… 1200 files, sorting" (the ghost-text index, in merl's own words on how far it has got, shown as it sends them), a convenience that waits its turn: on a cold vault, whose own walk outlasts it, it shows only if merl is still at it once the walk is done.
  A diagram or a note's paper is drawn for it on the main loop, about 50 ms at a time with a frame between, so its PDF and its printout count their pages as they go ("Exporting flow.pdf… 3/12 pages"), and a Stop beside the line ends the work, which then writes nothing and says nothing.
  No language server's progress is shown but Lean's check of the tab in front ("Checking… line 12", the first line it has still to check, the gutter's bar marking the rest (Language servers), from `$/lean/fileProgress`, a new state at most every 100 ms: Lean says where it is a dozen times a line, and over an ssh link each is a message), which is what its goals wait on, and before it a server the tab in front, a notebook too, has waited on for a second to open its document, named by the program the vault's config or the built-in table gives ("Starting lake…"), until it answers or fails (user decision 2026-10-10): a cold `lake serve` can take a minute, and a fast handshake does not flash the line.
  Both come after the vault's work and the copies, before the suggestion index. rust-analyzer reports every `cargo check`, and that line would never settle.
  After them, a document a language server builds on save whose last build failed is named, "thesis/main.typ did not compile", while a tab of one of its files is in front (the main document or a file it brings in), until it builds again or its server exits (user decisions 2026-11-07 and 2026-11-08), since tinymist exports only a build that succeeds and the PDF on screen is then older than the text.
  The reading of the PDFs' text (Architecture, PDF text) comes after them and before the suggestion index ("Indexing PDF text… 120/3400 files"), with a Stop of its own that ends it until the vault is opened again, the PDFs read so far staying searchable.
- A copy the reader started — Download…, Upload Files…, a paste or a drop of files from outside, a row from another window — has a Stop beside its line, as indexing has, and no key: it kills the ssh child moving the file in flight, which lands nowhere (a download's `.part` or a folder's hidden one, the host's temporary), and the copy goes no further.
  A copy from disk to disk goes 16 MiB at a time, each a `copy_file_range`, which btrfs and XFS still answer with a reflink, and stops at the next: the part written is removed, and a file it was replacing stays as it was, the bytes going to a `.part` beside it renamed over it once whole.
  A row from another window has its line, and the Stop, from the walk of its folder on (a page at a time on a host), and a stop there copies nothing.
  What already landed stays, as a file manager's cancel leaves it, and the toast says how far it got ("Upload stopped after 2 files").
  The copy a PDF or image tab reads has none: the tab is waiting on it.
  A bibliography's PDF download and its Refresh Metadata wait carry a line and a Stop of the same kind (Bibliography), and a stop there leaves the reference as it was.
- The facts: what the file is (`Markdown`, `PDF`, `Image`, `Notebook · <language>`, or `<language> · UTF-8 · LF` for code), whether it has unsaved edits, one count of its own, and its zoom; last, at the corner, while a text tab has a selection (a comparison's editor side included), how many characters it holds ("42 characters"): Unicode characters, the unit GTK's offsets count, whitespace and line breaks included, every caret's selection summed, so it reads no text and costs the same at any size.
- The count is what the tab counts: a note's words (300 ms after the last keystroke), a code tab's errors and warnings, a PDF's `Page 4 of 12` (the page being read, which is the one under the middle of the viewport, or while presenting the page a turn goes on from as Zoom says, user decision 2026-11-19), a notebook's cells, and after them its errors and warnings in every cell, which press as a code tab's do.
  A PDF's count is a button opening Add Page Before, Add Page After and Delete Page for that page, as the page's own menu offers them.
  A diagram's opens Go to Diagram Page…, the find bar's go-to row, which its `Ctrl+G` (Group) does not reach outside presentation, then Add Diagram Page Before, Add Diagram Page After and Delete Diagram Page for the page shown.
- The unsaved mark is the `•` a dirty tab wears: one symbol, one meaning.
  A saved file shows nothing.
- The branch (which syncs the document's repository) and the zoom (which resets it) are flat buttons held to the caption's line height (`.accent-bar-button`): Adwaita's button minimum would otherwise make the bar 46 px tall instead of 29.
  A click on one leaves the keyboard on the document, as the laser toggle's does, so a presented page keeps its keys once the bar has gone again.
- The zoom shown is the active tab's, never the window's document zoom over a tab it does not reach.
- While presenting, Laser Pointer follows the zoom as a toggle of the same kind, on while the laser pointer is up, and a press puts it up or away as `L` does, the keyboard staying on what is presented (Views).
- A secondary press on the bar does nothing: a footer of facts is not a title bar.
  Button 1 still drags the window.
- The whole bar fades with the chrome while the user types, the unsaved dot included: nobody reads a footer mid-sentence.
- It speaks for the tab in front alone, so a window with no tab shows no facts.

### View modes

- One, the editor: a note's or a notebook's preview is a tab beside it (Preview, Notebook), and F5 presents one document (Views).

### Tabs

- One `AdwTabView` + `AdwTabBar` per pane, panes nesting in `GtkPaned`s.
  Each bar lives in its pane's document column (`.inline`), so it spans its own pane, and presentation mode hides it with the rest of the chrome.
  A bar under the header bar holds its tabs 6 px above Adwaita's even padding, level with the sidebar's first row (the Git pane's Commit), and keeps its height, so nothing under it moves; a bar under a split's divider keeps the even padding.
- A bar hides only while its pane is the window's only one and holds a single tab: with several panes the bar says which notes are where.
- The active pane's selected tab keeps Adwaita's filled pill; every other pane's is drawn as an outline, so a split says which pane the keyboard and the next note go to.
  A bar of one tab has no pill either way, and a tab under the pointer takes the hover fill.
- **The active pane is the one holding the keyboard**: a click into a pane's document, whatever its tab shows (an image or a file that would not open as much as a note), or a press on its tab bar gives it the keyboard, as VS Code's editor groups do, and so does a tab moved there or a note open there opened again from another pane (from the sidebar the keyboard stays in the list).
  The press puts it in the document of the tab it brings to the front, or of the tab in front when the keyboard was outside the pane; the tab in front pressed again from within the pane keeps it on its label.
  A window comes up with the keyboard on nothing, where GTK would put it on the first widget it finds before anything is laid out, Sort Files, and the tab in front takes it once the session's tabs are back, unless the reader has put it somewhere meanwhile.
  A tab that comes to the front of another pane behind the reader's back — a sync deleting the note in front of it — leaves the keyboard and the active pane where they are.
  Close Tab, the splits, the title, the find bar and focus mode all go by it; `Ctrl+Tab` and Back and Forward reach every pane (below, and History).
- A tab is titled with the file's whole name, `.md` included: a vault holds more than notes, and `todo` beside `todo.txt` should not be told apart by an icon.
- **A file's tab carries the file-type icon its row has in the file lists** (user decision 2026-11-03), so a tab and its row look alike, and a rename to another extension changes it (Iconography).
  The tab follows such a rename as the file's new kind, in place while it stays the same kind of page, a note in markdown or org, code in any language or a table, which keeps its edits and undo.
  Any other change, a note becoming code or a text becoming a PDF, opens the file anew in the tab's place, a text tab's caret going along and its undo starting over.
  A shell, a comparison, a note's preview, the graph and a file that would not open keep an icon of their own, and a terminal editor's tab is its file's (Terminal).
- **Open as Text** shows a notebook, a diagram or an SVG as the text it is drawn from, in a text tab in its place with its edits written first (user request 2026-12-10).
  Its place is its pane and its spot in the bar, kept as a preview or pinned where it was one, and Open as Image, Open as Diagram or Open as Notebook on that text tab shows the file as its kind again in the same way.
  The session remembers the tab as text, an `.xml` diagram's and a marimo notebook's as well, and closing it and opening the file again shows the file as its kind again.
  A note, an org file and a table open as text already, and a raster image or a PDF has no text to show, so the command is offered on neither.
- A pane is split from the tab or tree menu, `win.split-*`, or by dropping a tab or a tree row on one of its four edges.
  A tab dropped on the middle of another pane moves to the end of its bar, taking the keyboard.
  A pane whose last tab closes or leaves closes with it; the window always keeps one.
  When its last tab closes, a keyboard on the pane's own bar or in that tab goes to the tab in front of the pane that takes its place — the one beside it where that place is split — and that pane becomes the active one (user decision 2026-10-13); a keyboard anywhere else stays where it is.
- **Reopening a vault puts its panes back**: the splits and their shares, each pane's tabs in bar order with the one in front, and the tab notes open next to.
  A pane that would come back empty is left out and its sibling takes the room; a tab the layout does not place joins the active pane.
  The window comes back in the pane the reader was in, on the tab that was in front, a comparison with git included (Comparison).
- A debugged program's terminal and the Debug Console are a debug session's, not the vault's: neither is put back, and as any shell each stays in its window.
  The console opens right after the program's tab in its pane, behind it, and the next session reuses it where it is.
- A restore puts every tab back at once, each showing the loading page until its file arrives (Loading), and their documents land one read at a time.
  A pane the reader picks a tab in, opens a note into or moves the keyboard to meanwhile is theirs, and what lands there does not change what it shows.
  A file named on the command line is such an opening, whether or not the session holds it: it comes to the front.
  So is a file opened before the restore begins, as one is while a remote vault connects.
- A restored window has an empty Back and Forward: a restore's selections are not places.
  A first opening, or a session without a layout, is one pane; a split's share is kept to 10–90 %.
- A tab on a file outside the window's vault carries `document-open-symbolic` in its indicator slot, tooltipped Outside this vault, so saving it is never a surprise and it is plain why it has no backlinks.
- A tab dragged into another window moves there, its buffer written first; one showing No File Open takes it anywhere on that page.
  One vault never having two windows, it arrives from another vault and is adopted as a file from outside a vault: it edits and saves, without index, backlinks or wikilink resolution.
  A shell, a comparison and a remote vault's file cannot be reopened elsewhere, so they go back to their window with a toast.
- A tab let go outside every window moves to a window of its own, as Move to New Window moves it (below), wherever the compositor puts that window: GTK 4 places none at the pointer.
  A shell, a comparison or a remote vault's file goes back with the toast, and a tab let go inside a window on nothing that takes it stays where it was.
- **Move to New Window** on the tab menu is the same move into a window built for it, with no vault (Window without a vault); the Files tree's **Open in New Window** opens a file in such a window and leaves it open wherever else it is.
  Neither is offered where the move above is refused: on a shell, a comparison or anything of a remote vault's.
- **Select tabs by use, not position:** the window keeps its tabs, every pane's, in most-recently-selected order; `Ctrl+Tab` steps along it and `Ctrl+Shift+Tab` back, across the splits as VS Code's does across its editor groups (user decision 2026-10-25), and closing a tab falls back to the most recently used one left in its pane.
- While Ctrl is held each Tab moves the highlight one deeper, so three presses are three tabs back, and a press past the end comes round.
  Nothing behind the card changes until the release, which brings the tab landed on to the front of its pane with the keyboard, as VS Code's list does: stepping past a tab in another pane leaves that pane as it was.
  The window losing focus ends the chord as the release does, so a lost release never strands it.
- **A chord held 200 ms lists the window's tabs** on a card centred over the whole window, dimmed behind it as a dialog dims it (user decision 2026-10-25): most recently used first, a file by its file-type icon, its name and its folder dimmed, as the file lists show it, a shell or a comparison by its tab's own icon and title, and the tab the release will land on highlighted.
  The pane a tab is in is named (`Pane 2`, the panes counted top to bottom, then left to right) only where two rows would otherwise read the same, as two shells of one title do.
  A quick flip to the last note never shows it.
  The card is Go to File's size (user decision 2026-11-28) and shrinks with a small window as that floating dialog does, staying a card where the palette turns into a bottom sheet.
  Ten rows at most, fewer where the window is shorter, scrolled to keep the highlighted one on the card.
  The card takes no keyboard, so the chord's keys stay the window's over a shell too: a click on a row ends the chord there, and Escape or a click beside the card ends it where it began.
  A floating `AdwDialog`'s surface, corners and dimming, its shadow and edge from the shade and border variables, drawn by hand over a `.navigation-sidebar` list, the palette's rows (`switcher.rs`): a real dialog takes the keyboard, which the chord's release has to reach.
- **Under F5 the chord lists the window's tabs too**, and the release presents the one it lands on as F5 presents it — a note rendered, a PDF or a diagram fitted to a page, a source file, an image or a shell as it is — its pane becoming the one presented; Escape takes the chord back and leaves presentation on (Dismiss).
- **A tab opened by browsing is a preview** (VS Code's idiom): a click on a tree row, a search hit, a tag, a backlink, an outline heading or a Git changed file, and a wikilink followed.
  A pane holds at most one and the next such open replaces it, so clicking down a list leaves one tab, not twenty.
  What the reader named is kept: the palette, Open File…, a drop, a rename, the command line, the session.
- A preview is kept once edited, double-clicked (its tab, or its row in the Files tree), its eye clicked, or moved out of its pane — each the reader saying they want it.
- **A double-click on a kept tab reveals its file in the sidebar** as Reveal in Sidebar does, the sidebar shown and switched to Files, while the keyboard stays where the click left it (user decision 2026-11-03).
  A preview's double-click only keeps it, so one double-click never does both, and a double-click on a tab's buttons or on the bar's empty end does neither.
  A shell, a comparison and a file from outside the vault have no row to reveal, and nothing happens, unless a folder listed outside the vault holds the file (Files).
  A restored tab is always kept.
- **The eye is the mark**: `view-reveal-symbolic` in the indicator slot, tooltipped Preview — Click to Keep, gone once kept.
  `AdwTabPage` takes no style class and no title markup, so VS Code's italics are not available and the indicator is the one slot that can speak and be clicked.
  Outside this vault wins the slot, saying more.
  A preview alone in a pane has no bar to double-click, which costs nothing: it is replaced in place, and editing it or double-clicking its row still keeps it.
- **A pinned tab stays at the start of its pane's bar**, after those pinned before it, via Pin Tab and Unpin Tab on its menu or in the palette.
  It keeps its title and close button: libadwaita's own pinned tabs shrink to their icon, and a note's name is what tells it apart.
  Its mark is `view-pin-symbolic`, tooltipped Pinned, and no button: unpinning is a menu choice, not a stray click.
  Outside this vault keeps the slot on a loose tab; a pinned preview is a kept tab.
- The boundary holds whatever moves a tab — a drag, `Ctrl+Shift+PageUp` / `PageDown`, a drop, Move Tab: a tab passes the pinned ones only by being pinned.
  Pinning or unpinning puts the tab on the boundary.
- Pinned is the window's, not the pane's: a pinned tab moved to another pane is pinned there too, at the end of its pinned tabs, and one dragged into another window is pinned there afresh.
  The session keeps the pins.

### Palette

- One `AdwDialog` with a `GtkSearchEntry` and a `GtkListView`; a leading `>` switches file mode to command mode (VS Code's convention).
- A leading `#` lists the vault's tags, and a leading `@` is Go to Symbol: the declarations the index holds across the vault (Architecture, Code declarations) whose names match what follows as Go to File's paths do (`fsym` finds `find_symbols`), `Type::name` or `Type.name` keeping to a type's, each row the kind's glyph and the name with the type it is in and `path:line` dim beside it.
  The window holds every declaration's name and place as it holds the files, ranked by the same matcher, the index's order (a test's last, then the shorter name) breaking ties: read on the host for a remote vault the first time `@` is typed in the window, then kept warm as Go to File's files are, read again as the palette opens, a walk ends or the link comes back — one listing over the link a refresh, not a question a keystroke (9 610 rows on this repository, 1.2 MB of JSON and 1.7 MB held; 2026-10-13).
  Picking one opens its file as Go to File does, the caret on the name; a bare `@` says what to type.
  VS Code's `@` is the open file's symbols and its `#` the workspace's: here `#` was the tags' first, and the open file's symbols are the Outline.
- A file picked in Go to File or Go to Symbol takes the keyboard once in front, wherever the palette was opened from: the dialog gives the keyboard back to where it came from before the tab lands, and from the Files tree what is typed next would go to the tree.
- A primary click outside it closes it as Escape does, and does nothing else: no tab switches and no caret moves under it. libadwaita closes only a bottom sheet so, a floating dialog's dimming being a window handle, so the dialog's own capture-phase gesture does it (`dialogs::close_on_outside_press`), Preferences' and About's too (Dismiss).
- Go to File also lists each note a link names that is not written yet, after the files at the same score and marked Not created; picking one follows it as the link would, offering New File with its path typed in.
- It lists the notes in the folders git ignores too, after the indexed files at the same score and marked Ignored, as the tree dims them: the last walk of those folders, shown at once, and walked again in the background as the dialog opens (Architecture, Gitignored folders).
  A note a link finds in one is no Not created row.
- It finds a note by its front matter's `aliases:` (or `alias:`), behind a file at the same score: the row reads the alias over the note's path, and picking it opens the note.
  It finds a file by an alias's path (Sidebar) the same way, and picking that opens the file by its own path, as a link by the alias's name does; an alias the window opened by its own path is that row alone, not a history row too.
- A typed query also ranks the files this window opened that the index does not list (a file outside the vault, one the index has let go of); one whose file has gone leaves the history.
- Its file list is kept warm in the background, not fetched when the dialog opens: a palette that is not instant is not a palette.
  The list is read again as it opens all the same, and one that lands while the dialog is up, that one or the reconcile's, is ranked again under the query typed, the highlight staying on its row if that is still there: a note saved since, with a new link or alias, is in it on that opening, and a vault opened a moment ago fills it as the index does.
- The dialog's list is handed a screenful of rows as it opens and the rest a screenful a frame once it has opened, since GTK makes a widget for each of up to 200 rows whatever the list shows, and with all 79 of them Open Recent drew its first frame 135 ms after `Ctrl+R` against 87 ms with a screenful (`ACCENT_BENCH_SWITCHER=opening:3,77`, 2026-12-07).
- A row keeps its trash or accelerator button as it is drawn again for each query, the button acting on what the row shows when clicked, since a new button a row held the main thread 33–40 ms a query over Open Recent's 152 vaults against at most 9 ms kept (`ACCENT_BENCH_SWITCHER=typed:open-recent,150;host;ho`, AMCOMP 2026-12-12).
- **Home and End move the entry's caret while it holds text, and the highlight to the list's first and last row while it is empty** (user decision 2026-12-13), while the arrows and a page move the highlight in either case.
- Command mode lists the user's own commands (Terminal) by name after the table's commands, each with its shortcut, rebound from its row as any command is (Keyboard, Rebinding).
- **Command mode ranks the commands picked in it lately first** (user decision 2026-11-22), and only a pick counts, since a command run by its chord, a menu or a button is one the reader reaches without the palette.
- **Command mode lists only what applies** to the window as it stands, read afresh as it opens: what the tab in front can take (Export as PNG… over a diagram, not over a note), the vault, its repository, a debug session and a kernel (`actions::applies`).
  Every other action is disabled, so a menu leaves it out and its chord goes on to the focused widget.
  Go to Source and Show in PDF without SyncTeX data and Initialize Git Repository in a repository stay listed, greyed and saying why.
- Open Recent is the same dialog over the recent vaults, read as the start screen reads them, ending with Open Local… and Open Remote…, so one surface reaches every way of changing vault and is never empty; a query that names one of the two puts it first, so typing "remote" and Enter opens Open Remote….
  The window's own vault is left out: picking it could only raise this window.
  Shift+Return or a Shift+click opens the vault picked in place of the window's own.
  Delete forgets the highlighted vault as its trash button does, unless the entry holds a selection or text after the caret for it to delete.
  Once that vault has its window, newly opened or raised, this one closes as Close Vault closes it and writes or asks about its unsaved files first, while a window with no vault stays open.

### Find bar

- One `GtkSearchBar` per pane, stacking the find/replace row and the go-to-line row.
  A pane owns its document, so the bar is the pane's: a row between the tab bar and the document, pushing the document down rather than covering it; a split searches two notes at once, each with its own query, mode and open state.
  `Ctrl+F` and its neighbours open the bar of the pane the reader is in.
- A key typed as the bar slides in reaches its box, `BackSpace`, an arrow, `Ctrl+V` and `Enter` as much as a letter: GTK gives a widget off screen no key and runs no key binding on it, so until the slide's second frame puts the box on screen the bar hands it the key and runs the box's own binding for it.
- Closing it by Return on the go-to row, by `Esc` or by its close button gives the keyboard back to what it addressed, the editor searched, a PDF, a diagram or the rendered note presented, so the next key reads the document again, a page presented with the laser up included (Views).
- Over a shell the bar goes and the chord opens nothing: vte keeps its own scrollback.
- F5 keeps the presented pane where it is, so its bar stays its own over the rendered note.
- **A query is searched as it is typed** and its first match shown, everywhere alike: in a buffer the first from the caret, over a PDF the first on or after the page being read, wrapping round (or the page of the match shown while it is still on screen, so typing on does not move on from it), over a notebook the first from the selected cell's caret, through the cells in order, over a diagram the first label on or after the page shown, in the rendered preview the first from the selection or the top of the view.
  Over a graph none is shown, the query filtering the graph instead (Graph).
  A long PDF's pages are searched in the background, so its count grows ("1 of 3", then "1 of 57"), and until its first match lands the readout says "Searching…", where "No results" would be said too soon.
  A page edit searches the PDF again without moving the reader, and the next step goes from the page being read.
- Enter steps to the next match and Shift+Enter to the previous, in every bar.
- With the bar put away F3 and Shift+F3 step on from the match it left shown, over a PDF, a diagram and the graph as in a buffer.
  Closing takes the marks and leaves the matches, so a step shows only the one it lands on, as a buffer shows its match as the selection, while a PDF's matches go on being found in the background and the graph stays whole.
  A click on a PDF's page then lets go of the match a step showed, as a click in a buffer lets go of its selection.
- The readout says "3 of 12" in the buffer, a notebook, a PDF, a diagram, a graph and the rendered preview alike, and "12 matches" before a step, or "1 match".
- Beside the query sit the Search pane's Match Case, Match Whole Word and Regular Expression toggles, the same text buttons in the same `.linked` group, and a buffer, a notebook's cells and the rendered preview are matched by the Search pane's own matcher (`accent_core::search`): the whole text at once, a cell at a time in a notebook, so `^` is the start of the note or the cell and a pattern may run across lines, a whole word ends where `\b` says (`_` is a word character), and under Regular Expression a replacement's `$1` names a group, as Replace All in Files writes it.
  Each bar keeps its own toggles, apart from the Search pane's and the other pane's bar.
- A query that does not compile marks the box as the Search pane marks its own, and the readout says "Invalid pattern".
- Over a PDF, Match Case is pdfium's own, and Match Whole Word keeps those of pdfium's matches that begin and end where a buffer's `\b` puts a word's edge, since pdfium's own rule had `x` in `[x]` for no whole word and `caf` in `café` for one.
  Regular Expression is hidden there, keeping its state, pdfium matching none.
  A toggle searches again over it, as over a buffer; a remote vault's PDF is searched in the copy on this machine, so nothing crosses the link.
  Its matches look as a note's do, each a line of the font high round its glyphs as a selection of them is, and the page under each shown in the style scheme's `search-match` colours by a colour matrix that takes the page's paper to the match background and its ink to the match foreground.
  The current one also has the colour a note selects in laid over it, the accent while the page has the keyboard and a faint shade of the page's ink while the bar has it, since a note's current match is its selection, and the line Show in PDF marks looks the same.
- Over the rendered preview the page's text is searched as a buffer is, a table's cells each alone and counted where the table stands; the matches within a screen of the view are painted and painted again as it scrolls, the current one is the selection, in its cell for a cell's, and a step scrolls an unseen match a third of the way down.
  An edit beside it keeps the match selected.
- Over a diagram the bar searches its labels, each on the one line Search reads it as, by the Search pane's matcher: a hit is the cell, counted through the pages in document order, and a step selects it and brings it to the middle of the view, or on a presented page, which selects nothing, shows its page.
  While the bar is up every hit on the page shown has its label's text shown as a PDF's match is, what lies under it put through the same colour matrix from the page's paper and ink to the scheme's `search-match` background and foreground, so a light label on a dark fill reads too, and the current one is the cell selected over that.
- Over a graph the bar reads the Search pane's query and hides what it does not answer (Graph), so its toggles are hidden there, and a query it cannot read says "Invalid query" with the reason in the readout's tooltip.
  The first Enter takes the best match and each one after it the next, as the Search pane ranks them, making it the node the keyboard is on and keeping it in the middle while the layout settles, while the keyboard stays in the bar.
  With Open Found Files on (Preferences) each step also opens its file beside the graph as a click does, and the keyboard still stays in the bar.
- Over a notebook the bar searches its cells' sources, not their outputs, as Search does: a step selects the match's cell and scrolls the match into view, the keyboard staying in the bar.
  Replace takes one match, one Undo step, and Replace All every match in every cell as one step through the notebook's model (user decision 2026-10-20).
  Go to Line is Go to Cell there ("of 14 cells").
- The matches are painted in the lines on screen and a hundred either side, a notebook's in the cells on screen and a screen either side, again as the view scrolls; the count and the steps cover the whole note.
  A tag on each of a hundred thousand matches is seconds of work on every keystroke.
- In a buffer the bar searches folded text too, as VS Code does: the count includes it, a step into a shut block or a collapsed comparison run opens it, and a replacement there leaves it shut.
- In a comparison, a merge and a staged change's or a commit's tab the bar searches the column the keyboard is in, a read-only one included, as VS Code's diff editor and Meld do (user decision 2026-11-06).
  Moving the keyboard to another column takes the readout, the painted matches and the steps with it, and Replace is offered over the editor's column alone.
- Previous and next are `go-up-symbolic` and `go-down-symbolic`: the matches are places in a vertical document, and back and forward arrows read as history.
- **Escape closes the bar wherever it is pressed**, in presentation too before it leaves it, from the bar ahead of `GtkSearchEntry`'s own Escape (which only clears the query), and from the document once nothing nearer the focus has answered it.

### Start screen

- Shown when launched without a path and no recent vault left to reopen, and again from New Window and Close Vault.
- With no recent vault it is an `AdwStatusPage`: the app icon and name over Open Local… and Open Remote….
  Otherwise the two buttons, a `GtkSeparator`, then the recent vaults under a search field, top-aligned so the field stays put while the list narrows and scrolls: the separator divides the ways to a vault the app has never seen from the ones it has.
- The list keeps every vault ever opened, newest first.
  A local folder found gone is dropped for good, here or in Open Recent; a remote one cannot be checked without dialling out, so it stays until removed by hand.
- Remove from Recents on a vault removes the list entry and nothing else: nothing is asked, and its state file stays.
- A row removed from the keyboard hands it to the row showing after it, or the one before the last, or to the search while it hides the rest, or to Open Local… once the list is empty.
  Left on the removed row, GTK gave it to the first row and scrolled there.
  The Ports pane's Stop Forwarding hands it on the same way, to the Local port box once no forward is left.
- On a terminal session it asks first ("Remove session X?", "Its shells end now.") and, on Remove, ends its held shells at once, here or on a host, before deleting its state file: nothing would attach to them again.
  A session open in a window closes that window instead, unnamed, as Close Session would, without the start screen.
- The keyboard starts in the search, which takes what is typed anywhere on the screen and narrows by name and path, case aside; Enter opens the first row left, with nothing typed the newest vault.
- A row names its vault as the tree names a folder, the folder over its path; a remote one shows the address it was opened by (`me@host:/srv/vault`) under `remote-server-symbolic`.
  A terminal session is a row too, its name over "Terminal session" under `utilities-terminal-symbolic`, until its state file is gone.
- There is only ever one start screen: a second New Window presents it again.
  Opening a vault gives it a window of its own; Close Vault takes the current window away, releasing its vault and worker.
- **Open Remote…** asks for a host and a path in an `AdwAlertDialog`: the hosts from `~/.ssh/config` sit in a menu beside the host field, the one a vault was last opened on first and the never-used ones in the config's order after them, and the path field completes against the host and takes `~` for the login's home.
- That completion dials out before Connect is pressed, so it must never surprise: one attempt per dialog, made only once the keyboard is in the path field and a host is named; `BatchMode=yes`, so it never raises a prompt; a failure offers and says nothing; a five-second deadline, since a field that goes quiet is worse than one that never completes; and a control socket of its own, never an open vault's.
- `~` is resolved from the home the host reports, so no address carries a tilde into the config, the cache or a socket name; until the host has answered, the form says so and Connect stays off.
- The path field takes the keyboard as the name dialogs' does (Keyboard, Notes), Return pressing Connect where no row was arrowed to.
- **Open Local…** is this machine's folder chooser and **Open Remote…** this form, whichever window asks, a remote one included (user decision 2026-10-09); either opens its pick in a window of its own.
  Over a remote window the form is filled with the window's host and path and its folders asked for at once: the way to the host's other folders, and to the right one after a mistyped path, the path it is already on only raising the window.
  Open File… there stays this machine's chooser, not started at the vault's root, and opens its pick as a tab from outside the vault.
- The same form is **New Remote Terminal…**, with Open for its button, filled from the active remote tab's host and directory, else the window's remote vault; it opens a shell on that host in this window.

### Primary menu

- Four sections, by what an item changes: the files in this vault (New File…, New Folder…, Open File…); which vault the window is on (Open Local…, Open Remote…, Open Recent…, Reload Window, then Close Vault); what the window shows (New Terminal, Presentation Mode); the application (Preferences, Keyboard Shortcuts, About accent, Quit).
- It holds what the window does whichever tab is in front: a command acting on the document (Save, Save As…, Find, Toggle Preview, Print… and the exports) keeps its chord, its palette entry and its place on a file's menu where it has them, and has no item here.
- Print… and Export As left it for the file menus, which name the file they act on (user decision 2026-11-03, reversing the one of 2026-10-19).
- Labels come from the action table, so the menu and the palette cannot disagree.
- The sections are cut to what the window can do: without a vault, no New File, New Folder or Close Vault, which could only toast.
  A window of shells adds Save Session… after Reload Window (a focused shell keeps `Ctrl+S`) and, once named, Close Session after it.
  A remote vault's window has New Local Terminal beside New Remote Terminal….

### New Window

- **One vault never has two windows** (VS Code's rule): a vault with a window raises it, whoever asks, since two windows over one index, session and watcher have no shared state to keep in step.
  New Window therefore opens the start screen, and Open in New Window and Move to New Window open a vault's file in a window with no vault.
- It is both an `app.new-window` GAction and a `new-window` desktop action, since GNOME Shell looks for either before offering New Window in the launcher's menu; `accent --new-window` asks for it from a second process.

### Window without a vault

- A file named on the command line or handed over by the file manager, or `accent --terminal`, opens in a window with no vault: no index, no watcher, tabs keyed by absolute path, and no session, since a window opened on one file is opened the same way again.
- Files handed over together — several picked in Files, `accent a.pdf b.md` — open in one window, the one the first would open in alone: the window of the open vault holding it, else this one.
  The others join it as tabs, from outside its vault where it does not hold them, and the bar holds them in the order named with the last one named in front, whichever lands first (`Opened::Launched`).
  Each folder handed over is a vault in a window of its own, opened before the files so that a file inside one opens there; `accent FOLDER NOTE` still opens NOTE in that vault where it is a file inside FOLDER (user decisions 2026-09-30).
- A window of shells saved under a name is the exception: keyed `terminal://<name>`, listed among the vaults, one window each, and written like a vault's (Save asks for the name once), so its shells come back when it is opened again.
  Close Session, after a question saying how many shells end, ends them, forgets the session and leaves for the start screen.
- Its sidebar holds the Info pane with Details alone, and the Outline pane, the others being views of an index, and starts hidden.
  A note or an org file from outside every vault, here or as a loose tab in a vault's window, lists its headings there all the same, read from its own text as the index reads a vault's note (`language::note_outline`), with the folds and the pinned title that come from them; a source file there has no language server to ask and lists nothing, unless it is a dependency a vault's server named (Language servers).
- A note from outside every vault shows its images in the preview, read beside it: its folder stands in for the vault root, so a relative link or a `![[name]]` reaches a file in that folder or under it, and nothing above it, nothing named by its path, and nothing through a symlink out of it, as a vault's note reaches nothing past the vault (Architecture, Symlinks out of the vault).
  With no index, `![[name]]` names a file beside the note, never one in `Attachments/`.
- No watcher reports on a file from outside every vault, so each tab holding one — a note, a diagram, a PDF, an image — has a file monitor of its own (`editor::watch_file`): ink or a page added to a PDF in another window, or an image written over, is read again as a vault's file is.
- There are two unnamed ones at most, one per kind, and the launch that builds one decides its kind for good: `accent --terminal` goes to the terminal window and a file from outside the open vaults to the documents window, so a PDF opened from Files never lands among the shells.
  What is opened in either by hand stays there without changing its kind, and a closed one is built again by the next launch of its kind.
  Open in New Window and Move to New Window are the exception to "at most": each builds a window of its own for the one file, which no launch joins (user decision 2026-09-30).
- Closing an unnamed window ends its shells, nothing being able to take them up; an empty shells window says No Terminal Open.
- Everything that needs the vault says so instead of failing quietly.

### Preferences

- `AdwPreferencesDialog` of `AdwPreferencesGroup` / `AdwSwitchRow`, an `AdwComboRow` each for the theme, the focus mode (its subtitle saying what the level fades), the Text Editor and the Debug Terminal (Terminal), and a destructive `AdwButtonRow` for Restore Defaults.
- A click outside it closes it, as one outside the palette does (Palette).
- A click beside a text field takes the keyboard from it, so its caret goes, since GTK moves the keyboard only to something that takes it.
  The bibliography's forms do the same (`dialogs::unfocus_on_background_press`), while the palette's entry keeps the keyboard it drives the list with.
- Match Colours to Theme holds a switch each for Images, PDFs and Diagrams, all on (user decision 2026-10-09).
  A kind switched off shows its files as they are, and its Invert command recolours one file onto the theme's paper and ink instead (PDF, Image, Diagram).
  Images covers the images a note shows too, Diagrams the canvas and a note's embeds; a switch redoes for those files what a theme change does.
- Editor holds Preview Font under Document Font, each a font button with a Reset, and Full-Width Preview under Column Width, off, since the preview's page follows that width (Preview).
  Paper Size under it, Automatic (the locale's paper, as GTK picks it), A4, Letter, Legal or A5, is what a note's PDF is laid out on and every printout is printed on, a diagram's too (user decision 2026-11-29).
- Editor leads with Text Editor, which lists Accent and the terminal editors the login shell finds, marks a picked one it no longer finds as not found, and lists Custom Command while `config.toml` picks one, which only the file sets (Terminal).
  The shell is asked once a process, when the row is first shown or a window opens with a terminal editor picked, and never while Accent is picked and Preferences stays shut.
- Files holds Show Hidden Files and Colour Changed Files, both on, and Sort Folders Among Files, off; the second tints the tree's changed names and leaves its dims alone (Sidebar → Files).
  Follow Links into Other Windows, off, takes a link followed in a document to another window with a tab on its file, as a file opened from Files goes to the window of the vault holding it (user decision 2026-11-29).
  That window comes to the front with the tab selected at the link's place, the most recently active one where several have the file open, and a window with a tab on the file itself keeps the link.
  A note's, a notebook cell's and the preview's links obey it, and so do a PDF's link into another PDF and a diagram's link to a file in the vault, while the panes' rows, the palette and the graph open in their own window as before.
  A remote vault's files are never compared, since their paths name no file on this machine.
  File Size Limit, last, is the largest text file a tab opens, in MiB (Unreadable file).
- Graph holds Open Found Files, off, under which each step of the graph's find bar opens its file beside the graph as a click on its node does, without growing the graph (Graph).
- Terminal holds Forward All Keys, Restore Terminal Output, off, and Debug Terminal (Terminal).
- Diagrams holds Offset Copies, on, under which Paste and Duplicate put a copy a grid step of the page down and right of what it copies, as draw.io does; off, both land on the originals (user decision 2026-11-25, Diagram).
- Commands holds the user's own commands (Terminal), each an `AdwExpanderRow` of its name over its command line, opening on Name, Command, Run Sandboxed (off, `sandbox = true`, its subtitle saying it needs the vault to limit agents to folders) and Remove Command; Add Command puts a new one at the end, opened. Restore Defaults keeps them, as it keeps the recent vaults: they are the user's, not settings with a default.
  A command's shortcut is set in Run Command, as any command's is (Keyboard, Rebinding).
  A sandboxed command run where the vault does not limit agents to folders says so in a toast and opens no tab, since the sandbox would refuse to start, while a remote vault's host decides for itself (user decisions 2026-12-11).
- Each window builds its dialog once, on idle after it opens, and presents that one again: an open held the main thread about 60 ms before its animation could run, a stutter, and a dialog shown before holds it about 30 (release, Xvfb, `ACCENT_BENCH_SWITCHER=prefs`).
  Its rows follow the config rather than being built again (`settings::Rows`): a value moved while it was closed (a hand edit, the palette) is set in the row showing it as the dialog opens, and Restore Defaults sets its rows in place, since a new page cost an opening as much as the first one did.
  The rows a command or an agent folder adds or takes out are built again, and the one in the place of the row holding the keyboard takes it, since GTK gave the keyboard to another row, the first of the list, and scrolled the page to it (`settings::refocus`).
  Its first opening draws Appearance and Match Colours in the frame that shows it and the groups below one a frame after, as it fades in, since GTK styles and lays out a page never shown in the frame that shows it (`settings::stage`).
  That opening is as tall as a reopening all the same, which the window's height gives it until the rest are in, since measuring the two groups alone opened it at their height.
- This Vault holds three folder rows: Templates, New Files and Attachments.
  The Attachments row keeps `./` and `/` as typed, those being the note's folder and the vault root.
  A vault on this machine adds Agent Folders, an `AdwExpanderRow` whose one-line subtitle says what an agent sees (MCP, `agent_dirs`), the whole vault, only the folders listed or nothing, opening on Limit Agents to Folders and, while that is on, a row a folder with a button taking it out and Add Folders…, the folder chooser opened at the vault root with several folders picked at once (user decisions 2026-12-11).
  The switch is the one way to lift the limit, writing `agent_dirs` away, while on with no folder listed writes `agent_dirs = []`, so taking out the last folder leaves the agent seeing nothing rather than everything.
  A pick outside the vault or the root itself is refused in a toast. Restore Defaults keeps the agent folders, as a reset must not widen what an agent sees.
  A remote vault has no such row, its host reading its own `config.toml`, which this machine's chooser cannot browse.
- A font's Reset is an icon button (`edit-clear-symbolic`, as GNOME Settings' Reset Shortcut is) left of its font button: the font button already shows the whole font name, and a text button would leave it nowhere to go.
  It is there only while a font of the reader's own is chosen, hidden rather than greyed while the system font is in use, as there is nothing to go back to (user decision 2026-11-06).
- There is one config per process, so a change made anywhere — the dialog, the palette, the drawing ring, a rebound shortcut, Leave Out of Search — takes effect in every window at once, redoing only what it moved, and is written a second later, so a run of picks is one write.
- `config.toml` is watched: a hand edit is taken in as it lands and never written over. accent's own unsaved changes stay on top key by key; where both changed one key the file wins, and the log says so.
  accent's own write changes only the keys it changed, through `toml_edit` (user decision 2026-10-28), so the file's comments, order and formatting stay as the user wrote them; a key at its default the file leaves out stays out, and a key the config does not hold (a retired one) goes.
  An open Preferences dialog has its rows set to what was taken in, as Restore Defaults does, and a row set so writes nothing back.
- A file that does not parse is neither taken in nor written over: a toast and a log line say so once, accent keeps its running settings, and what changes meanwhile is written once the file parses again, or lost if accent quits first.
  Only a file that fails to parse at startup is moved aside to `config.toml.broken`.

### Tooltips

- The full vault path with `$HOME` as `~`, on tree rows and on tabs.

### PDF

- A `GtkScrollable` widget painting cached tiles, sharp at any zoom, with tiles from nearby zoom levels filling gaps until their replacements arrive and a low-resolution stand-in where no tiles are available.
  Fallbacks match the page and theme, leave already sharp tiles alone and exclude tiles invalidated by an edit.
  They use the existing tile budget and meet on the device pixel grid, so zooming introduces no tile seams.
  One render thread per document also opens it, so a large file costs nothing at startup.
  The reading view and the thumbnail strip each ask it for what they lack, a newer list replacing only its own asker's: each asks again only when its list changes, so one dropping another's left pages blank.
  The link preview asks it for its band alone, which lands in the popover and never in the cache.
- The Rust core retains the last PDFium page rendered, sharing its parsed paths and decoded images between tiles and zoom levels.
  A different page releases it, and an edit closes it before replacing the document, all under the PDFium lock.
  PDFium's limited image cache is enabled, and recolouring runs outside the lock as before.
  On the i7-1260P's P-cores on AC, six warm 512 px tiles of a generated 30,000-point plot fell from about 149 ms to 7 ms, and a 12-megapixel JPEG page or stamp from about 550 ms to 22 ms (2026-11-04).
  Dense overlapping paths still cost their rasterization time, so zoom fallbacks preserve detail while those tiles finish.
- Each page is painted from a corner on the device's pixel grid (`geometry::on_grid`): a tile edge between two pixels is antialiased by the tiles on both sides, cairo and GL alike, and the paper under them shows through as a thin line on a coloured page, which a centred page's half-pixel offset drew down every tile column.
- The reading view asks for the tiles on screen first, then those a viewport above and below and a tile either side (`cache::reach`), and no others: every tile of the pages near the screen outgrew the 256 MB cache at 800 % (an A4 page is 228 MB of tiles there), which then dropped what it had just rendered to make room for the rest and never went idle.
  That reach at 3840 x 2160 device pixels fits in the three quarters of the budget that eviction leaves.
- pdfium reads a document from its file as it needs it, so a file written into in place under an open tab, which is how pdflatex writes, is no longer the document that was opened: every page not read yet would render blank.
  Nothing more is read from it, and the tab reads the file again (`PdfDoc::intact`).
  A file replaced by a rename, as a save here, Syncthing and a remote fetch replace one, leaves the document reading the file it opened.
- A changed file is read again once it has been left alone for half a second, every report of a change pushing that back, so a LaTeX run is read once, when it is done, and not half-way: back on the page the reader was on.
  Where every page is the size it was, as another tab's ink or most LaTeX runs leave them, each page and its thumbnail stays as it was painted until its new render replaces it, so only what changed changes and nothing blinks.
  A document with pages added, taken out or resized is drawn afresh.
  A report that leaves the file as the tab read or last wrote it, a `chmod`, reads nothing: that would drop what was drawn since the last save.
- **A file that will not open is waited for**, not given up on: in place of the pages the tab says "Cannot Open This PDF" and "Waiting for paper.pdf to change.", and opens it once it changes and settles. pdfium's reason goes to the log; the reader can only mend the file.
  An open document whose file is overwritten with one that will not open, a failed LaTeX run, drops its pages for the waiting page, and comes back where the reader was.
  A file no watcher reports on, outside the vault or in a folder git ignores, is looked at every half second while it waits.
- Pages are recoloured onto the theme's paper and ink: light leaves them alone, dark and both Solarized halves remap them, and no theme does with PDFs switched off in Preferences.
  Invert PDF Colours puts one document the other way round: onto the other half's page (Image), or with PDFs off onto the theme's own.
  A theme change, an inversion or the switch renders every tile again, the colours being baked in.
- A drag selects the text under it, across page breaks as readily as within a page.
  A double click selects the word under it and a triple click its line, as in a note, and a drag on from either grows by words or by lines as GTK's text view does.
  A word is a run of letters, digits and underscores, as GtkSourceView reads one in `isn't` and `beta_gamma`, the run between two words is selected whole, a line is one as pdfium reads the page out, and a fourth press starts over.
  **A press that follows a link ends its click** (user decision 2026-12-16), so a second or third press, a drag on from it and its release do nothing where the link led, and a double click on a link follows it and selects nothing there, where Papers, Evince and pdf.js select the word that comes under the pointer.
  The selection is its glyphs' boxes filled in the accent as one shape, so no seam shows where two of them meet or overlap, not even in the loupe at twice the scale.
- A page turned by `/Rotate`, or shown from a box whose corner is not 0 0, is read and written as it is shown, every point between the page's own space and the view going through one transform, pdfium's page matrix with its y turned down (`Space`).
  So its text, selection and search marks, a note's highlights, other readers' comments and the drawing tools are where pdfium draws them, and what the tools write shows in the same place in poppler too.
  Typed text is set upright as the page is shown and carries the page's turn as its `/Rotate`, as pdf.js writes it, and a comment that does not turn with the page (NoRotate, as a sticky note's icon) answers upright from the corner its top left turns to, where pdfium draws it.
- A drag within 20 px of the view's edge, or past it, scrolls the view a frame at a time and faster the nearer it gets, as a diagram's canvas does, whether it selects text, moves a selection's handle, draws a stroke or a shape, or under Select moves, stretches, turns or lassos, and what it drags stays under the pointer as the page moves.
  A stroke, a lasso and a Select stretch or turn keep to their page, so they scroll the view only until that page's edge is in view, where what they drag stops too, while a Select move goes on with the pointer from page to page.
- A secondary click on the page: Go to Source on a LaTeX build (SyncTeX, below), Copy and Copy Link to Selection while something is selected, Select's commands (below) and Insert Picture…, then Add Page Before, Add Page After, Delete Page and Export Highlights — window actions in sections, the terminal's idiom, so the palette lists them and they can be rebound.
- **A highlight is a link** (Architecture): Copy Link to Selection puts `[[paper.pdf#page=1&selection=0,6,0,15|the quoted text]]` on the clipboard, one per page the drag covered, and pasting it into a note makes the highlight, painted in the accent at alpha 0.2 over the search's matches and under the selection.
  Clicking one opens the note holding it; following one from a note goes to the page and shows the selection.
  A link whose numbers no longer fit falls back to the text its alias quotes, then to the page.
- Export Highlights writes them into the file as real `/Highlight` annotations in the accent, skipping quads it already has.
- **A link into another PDF** (`/GoToR`) opens that file at the page or the named destination it gives, in the tab showing it or in a preview tab as a followed link opens one, and Back returns to the link.
  A bookmark into another PDF does the same from its Outline row.
  The link names the file from its own PDF's folder, and a file outside the vault opens as a loose file, which a remote vault cannot do.
  A file that is not there or is not a PDF is said in a toast and nothing opens, while a page or a destination the file lacks is said over the page it opened on, as a diagram says a missing page.
  Its preview shows a band of that file's page as a link within the document does, drawn by one thread for the app that keeps the last file it read open, so the links into one file open it once.
  On a remote vault, whose copy would have to come over first, the preview shows the file's name and page alone.
- **Other readers' comments are read, never written.** pdfium paints their marks as it draws them, a highlight, an underline, a strike-out, a rectangle, a sticky note's icon and typed text (`/FreeText`) even without an appearance stream of their own, but never their popups, open or not.
  What pdfium generates into such a mark to paint it stays in pdfium, which never writes the file, so a save leaves the mark as it was read.
  What a mark says (`/Contents`) is the page's tooltip over it, under its author (`/T`), as in Evince; a click that was not a drag pins the same in a popover, where the text can be selected and copied, and `Escape` or a click elsewhere closes it.
  Every comment under the pointer shows, one above the other.
  A link and a note's highlight take the click first, nothing answers with a tool in hand, and typed text is not a comment: it is on the page already.
  An exported highlight's quote is its comment.
- **Every comment is listed** in the Outline pane under the bookmarks: a Comments heading, a row for each page with any, which goes to the page, and under it each comment as its author, dim, before its first line.
  A click on one brings it into view and pins it, as a click on the page does.
  The render thread reads the comments page by page from the moment the document opens, between tiles, so the list fills while the first screen paints (552 pages in 0.3 s); a page an export, an erase, a move or an Undo changes is read again (a stroke drawn adds no comment), and a reload or a page edit keeps the rows until their pages have been read again, so the list does not empty and fill under the reader.
- **Print… and Export as PDF… hand on a copy**: the document as it now stands, its ink included (strokes not yet written too), with the notes' highlights written in as `/Highlight` annotations in the accent, as Export Highlights would write them.
  The file itself never changes and nothing is flattened, so what prints is what the tab shows.
  Print gives that copy to `GtkPrintDialog`'s `print_file` as it is: the print system gets vector pages and does ranges and copies itself, through the portal where there is one.
  The copy waits in `~/.cache/accent/print/` while the dialog is up.
  Export as PDF… writes it where the chooser says (`paper (exported).pdf` unless renamed there), and refuses the PDF itself.
- The drawing tools are a **ring**: Pen, Highlighter, Eraser, Line, Rectangle, Circle, Text and Select orbiting a hub that floats over the page, opening in the top right (the page is read from the left, a hand comes in from the bottom right), dragged anywhere by the hub and kept where this window left it, inside its pane however a split or a resize shrinks that.
  The header's Drawing toggle opens and closes it for the tab in front, and each tab keeps its own (user decision 2026-11-03): a PDF's goes into the session with its page and is closed on a PDF the session has not seen, while a diagram's opens out.
  A ring in a pane that is not the active one looks and works as the active pane's does, a diagram's too (user decision 2026-11-17), and is out as its tab has it from the moment its tab is in front, a restored window's included.
  A press on it brings its pane to the front with the keyboard, as a press on the page does, and then acts on its own tab, picking against the tool that ring shows.
  So a tab keeps its tool while another pane is in use, and only a ring coming out or a tab brought to the front of its pane takes the tool last picked in the window.
  Its buttons are opaque discs, 36 px, in libadwaita's `.opaque` button colour with the foreground's alpha dropped from the mix, so the disc stays whole on a light theme too, and a shade under them: an `.osd` disc let the text under it through, and went into a dark page.
  Presentation puts it away and the tool in hand down, so nothing draws on a presented page, and brings it back as it was afterwards, the tool still down (Views).
- With a tool in hand the pointer is the plain arrow over the whole page, the I-beam inviting a selection that will not happen; under a stylus it is a small dot where the ink goes.
- Pen draws `/Ink` at a uniform width in the accent; Highlighter draws it wide and translucent with a `Multiply` blend, darkening the text rather than covering it.
  The stroke is a curve through the points the pointer reported, those GDK merges into a frame's last motion included (`gdk::Event::history`, a pen's as a mouse's), thinned to a pixel apart at the zoom it was drawn at and ending where the pen lifted, so what lands stays within about a pixel of what the hand drew, however small or however zoomed (`pdf::thin`).
- Eraser takes every whole stroke whose edge the pointer's path comes within its reach of (3, 6 or 12 pt), testing between reports as well as at them so a quick pass cannot step over a thin line; one drag is one Undo step.
  Partial takes only what lies within reach and leaves the rest as strokes of their own in the same colour, width and opacity, drawn straight between flattened points (a spline would bow a rectangle's edges); a crumb under 1 pt goes.
  The pieces stand where the stroke stood among the page's annotations, so what lay over it still does.
  Another editor's stroke is cut along its `/InkList`, where it shows, its pieces drawn as ours; one without an `/InkList`, or whose paths differ in colour or width, is taken whole rather than redrawn wrong.
  Another editor's stroke leaves `/Annots` with its popup, its dictionary untouched in the file, so Undo puts both back where they were, as they were, appearance stream and dates included.
  A text of ours goes whole, under either eraser, once the pass comes within reach of its box.
- Line, Rectangle and Circle are `/Ink` too, from press to release — a line snaps onto an axis within 4° and with Shift to steps of 15°, a circle grows from the press — because the eraser, Select and every read here know ink alone.
- **Text types onto the page** (user decision 2026-10-27), for when no pen is at hand, as Firefox's PDF editor does: a click opens a box there, the diagram's label editor, plain, in a face like Helvetica at the text's size on screen, in its colour as the page shows it and with its lines and baselines where the page will set them.
  The box is a line tall with its caret from the click on, before anything is typed, its left edge on the click and its first line's middle too, where the Text tool's I-beam has its middle, so the text comes up round the pointer (user decisions 2026-11-22 and 2026-12-06).
  Return starts a line, nothing wraps, and the box grows with the text; `Ctrl+Return`, `Escape` or a click elsewhere finishes it, that click opening no other, and a box left empty writes nothing.
  A click on a text of ours opens it to type again, the box never smaller than the text was, so none of it shows round it; emptied, it is erased.
  While a box is open the ring's sizes and colours show its own and set it, a press on them leaving it open, and they stay the Text tool's for the next text (user decision 2026-11-22 for the size).
  A new box keeps its first line's middle where the click was as its size changes, and a text of ours keeps its corner, where the page shows it until it is written.
  The box finished stays over the page until a tile carries what it typed, as a stroke does.
  It is a `/FreeText` (ISO 32000-1 §12.5.6.6) with an appearance stream of ours, drawn alike by every reader: Helvetica, which every reader has, so nothing is embedded, in WinAnsi encoding — Latin-1, the euro and Windows-1252's quotes and dashes, anything else refused as it is typed — its text the `/Contents` and its size and colour the `/DA`, which is what Firefox and Acrobat edit it by.
  Each text typed, typed again, moved or erased is one Undo step; it is not a comment, so neither the Outline pane nor a tooltip lists it, and another editor's typed text is theirs, which the tools leave alone.
- **Select takes hold of strokes, texts and pictures** (user decisions 2026-11-03), any ink stroke, ours or another editor's, which is what the eraser takes too, and our typed text and pictures.
  A drag on the paper draws a lasso, dashed in the accent over a highlight's fill and closed by the line back to where it began, and it takes every stroke at least half of whose length lies inside it and every text and picture whose outline does.
  A click on a stroke, within 4 pt of its edge, on a text's box or on a picture picks that one alone, the stroke first, so ink drawn over a photo stays within reach, while a circle's empty middle is no part of the circle.
  Only what is held moves, so a drag that starts on a stroke, a text or a picture not held draws a lasso, as one on the paper does (user decision 2026-11-18).
  A press stays a click while it travels less than 3 px with a mouse and GTK's drag threshold, 8 px unless set otherwise, with a pen, as a diagram's does, and a click, however shaky, moves nothing (user decision 2026-11-19).
  Until then it shows nothing moved either, as a diagram's move waits, and once past it the press is a drag however near its start it comes back.
  With Ctrl a click adds a stroke or a text, a click on one held lets go of it, and a drag from one held drops a copy of all that is held where it is released, as one step, the originals staying (user decisions 2026-11-10); a lasso with Ctrl adds what it takes.
  A click on the paper lets go of everything, and so does `Escape`, a second `Escape` putting the tool down.
  Select All Drawings holds every stroke, text and picture of ours on the page being read, another editor's strokes staying out of it, and picks Select up as a paste does.
- What Select holds shows one box round it all with eight handles and the diagram's ring beyond the top-right corner, and a dashed box round each item when there are two or more.
  A drag inside the box moves the lot, stopping at the paper's edge and with Shift keeping to the axis it goes furthest along, an edge stretches one axis, a corner scales both alike, and the ring turns them about their middle, freely, or in steps of 15° with Shift.
  A move goes onto the page the press point is dragged over, in the gap below a page still that page's as a text selection's drag reads it, and stops at that paper's edges, so over the gap it waits at the bottom of the page above until the pointer reaches the next.
  Let go there, it lands on that page where it shows, as a cut and a paste would put it, that page's turn and crop included, and with Ctrl its copies do while it stays, each as one step for Undo.
  Away from its middle handle an edge gives way to what lies along it, so a click on a stroke there takes the stroke, and a drag from it moves what is held when the stroke is among it.
  With a picture among them every handle keeps the proportions, an edge scaling both axes about the opposite edge's middle, and while the hand is on it the picture shows as its outline filled as a highlight is.
  A text only moves, its corner going where the others take it, since its size is the Text tool's and an editor typing into a turned one would set it upright again, so texts alone show their box without handles or ring.
  While it turns the box turns with it and shows no handles, as a diagram's shape does, and once let go the turn is in the strokes themselves, no angle kept beside them.
  Ours are drawn again along the moved path in their place among the page's annotations, each line keeping its width, while another editor's keeps everything it carries, only its `/Rect` and `/InkList` moving, so every reader fits its appearance stream into the new `/Rect` and it scales as a picture would.
  A turn no `/Rect` can fit turns another editor's as a picture, its appearance a copy of its stream whose `/Matrix` puts it where the turn does (ISO 32000-1 §12.5.5), the stream it had left in the file.
- Cut, Copy, Paste, Duplicate and Delete are Select's commands, on the ring's outer orbit while it holds something, Paste while there is something to paste, in the page's menu, whose secondary click picks the stroke under it first, and in the palette.
  A copy goes onto the system clipboard as plain geometry in a format of our own (`application/x-accent-pdf-ink`, JSON), a picture with its image's bytes in base64, beside its texts as plain text, so any PDF tab takes it, and a paste draws it again as strokes, texts and pictures of ours, which Select then holds.
  Other applications get a picture of it too, a PNG and after it an SVG that cairo draws as the file draws it, the PNG at twice 96 pixels an inch as a diagram's Export as PNG is drawn, and a picture copied alone at its own pixels as the page shows it (user decision 2026-11-03).
  A note and a diagram still paste a copy holding texts as its text, which they read before any picture.
  Another editor's stroke is copied stroke by stroke along its `/InkList`, so one without an `/InkList` stays out of a copy, and a cut leaves it on the page.
  A paste lands where the copy came from, a step down and right for each paste of it after the first, as draw.io's does, and a cut's first in its place, wherever the pointer is (user decision 2026-11-03): one centred on the pointer put the ring's Paste under the ring.
  The menu's Paste lands on the page it was opened on, `Ctrl+V`, the ring's and the palette's on the page being read, and none off the paper.
  Text another application copied pastes as a text of ours in the Text tool's size and colour, landing as a pasted picture lands (below), a tab as four spaces and what Helvetica cannot set left out, as typing leaves it out.
  A paste with another tool in hand picks Select up.
  Duplicate pastes a copy a step down and right without touching the clipboard, and the copies are held, so another Duplicate steps on from them.
  A move, a stretch, a turn, a delete, a cut, a paste and a duplicate are each one step for Undo, however many strokes they take.
  Undo puts every stroke and text back in its place among the page's annotations, after a delete, a cut or an erase as after a move, so a stroke drawn under another comes back under it.
  Each is written in one go and pdfium opened again once, its Undo and Redo too, so moving 20 strokes on a page of a 2069-page document takes 7 ms of the render thread, where opening it after each stroke took 95 ms.
  Select holds one page at a time, and a drawing moves between pages by a drag over the page break or a cut pasted on the other page.
- **Colour recolours what Select holds** (user decisions 2026-11-04), a command on the ring's orbit beside Cut while Select holds a stroke or a text a recolour reaches.
  Clicking it puts the pen's six swatches in the commands' place with the one everything held shares checked, each where the other tools have it, as Colour sits on the last width's slot and the commands on the colours' (user decision 2026-11-05).
  A swatch recolours what is held and brings the commands back, while Colour again or `Escape` brings them back without a change.
  The palette has the same six as Recolour Selection commands named as the ring's tooltips name them, from `Recolour Selection: Accent Colour` to `Recolour Selection: Black` (user decision 2026-11-05), offered only while Select holds something a recolour reaches, so the keyboard reaches them too.
  Each does what its swatch does.
  The file is given the swatch's own colour, the accent as it is at the click, so the page's recolouring shows it as it shows the pen's ink, and the pen keeps its own colour.
  A stroke or a text of ours takes the colour in its place among the page's annotations, and a highlighter keeps its opacity and `Multiply`.
  Another editor's stroke is drawn again as ours along its `/InkList`, a stroke for each of its lines as the partial eraser draws its pieces, standing where it stood among the page's annotations, and Select holds those in its place.
  One the eraser takes whole keeps its colour, as a picture does, and both stay held.
  A recolour is one step for Undo, which puts another editor's stroke back as it was.
- **Pictures come onto the page from the clipboard and from a drop** (user decisions 2026-11-03): Paste takes another application's picture when the clipboard holds no drawing of ours, and image files or an image dropped from another application, or an image's row from the Files tree, land on the page under the pointer.
  A pasted picture lands in the middle of what is on screen of its page, stepping on as a copy does, and a dropped one centred under the pointer, each further one a step on from it, at its natural size of 96 pixels an inch, shrunk to fit half the page each way and never enlarged, and none off the paper.
  The clipboard is read in that order, our drawing, then a JPEG's bytes, then any image GDK decodes, and last text, which a copy from a browser or an office suite carries beside its picture.
  A JPEG offered beside a PNG is passed over: such a source encodes both from its pixels, GTK's for every image it copies, and its JPEG would lose detail and every clear pixel.
  Insert Picture…, in the page's menu after Select's commands and in the palette, chooses an image file and lands it as a pasted picture lands, on the menu's page or the page being read.
  It is a `/Stamp` of ours (ISO 32000-1 §12.5.6.12) whose appearance paints one image XObject into the unit square, its form's `/Matrix` putting that where the picture is, so every reader draws it, and a move, a stretch or a turn writes that small form again and never the image.
  A JPEG goes in as it is (`/DCTDecode`), turned the way its EXIF says through that matrix, and anything else is decoded by GDK, scaled down past 4096 pixels on its longer side and deflated as RGB, with a soft mask only where some pixel is translucent.
  An SVG is drawn both ways and goes in as whichever comes out smaller in the file (user decision 2026-12-16), its vectors or its pixels drawn by GDK at twice the size it lands at, as every SVG went in before.
  Vectors stay sharp at any zoom, librsvg drawing the SVG at its own size onto a page of cairo's PDF surface, whose content and everything it uses become a form XObject in the image's place, with its source beside them as the form's associated file (ISO 32000-2 §14.13).
  They weigh that page as cairo writes it, a few hundred bytes of catalog and cross-reference over what the file takes of it, and the source deflated, against the pixels' deflated samples and mask (`Picture::lighter_than`).
  So a page of text goes in as vectors, 11 KB where its pixels took 213 KB, while a 30,000-point plot, whose vectors and source came to 301 KB for 110 KB and drew four to six times as slowly, and an icon of many gradients stay pixels (AMCOMP, 2026-12-16).
  One that says no size of its own lands at its viewBox's, as GDK's loader read it, and one with neither goes in as pixels.
  librsvg draws a filter's result, a blur or a shadow, as pixels at the SVG's own size, half as sharp zoomed in as the pixels of the other way.
  A picture moves and turns in its place among the page's annotations, and a delete's Undo puts it back there, while a paste or a drop of several is one step.
  A copy carries the image, an SVG gone in as vectors its source, which another PDF draws again, and pasted into the document it came from it shares the image or the vectors already written, which nothing frees, as nothing frees a stroke.
  The eraser leaves pictures alone, another editor's stamps are theirs, and a picture is recoloured with the page.
  Reading, decoding and deflating run on a worker.
  The retained PDFium page shares a picture's decoded image across its tiles and zoom levels, as it does an image already in the page (PDF).
- A second orbit holds the tool's options: three widths (for the text three sizes, 10, 14 and 20 pt), and for the pen, the shapes, the highlighter and the text six swatches (the accent, four hues round the wheel by the CSV rule, and black), each painted as the document's recolouring shows that ink, black as the theme's text on a recoloured page, while the stroke is written in the swatch's own colour; for the eraser, Whole Strokes (`edit-delete-symbolic`) and Partial (`edit-cut-symbolic`); for Select, its commands, Delete being the `user-trash-symbolic` every other delete shows, and Colour (`preferences-color-symbolic`).
  Its discs are 30 px and their glyphs 20 px, a quarter above the tools' 16 px, so the smaller discs still read at a glance (user decision 2026-11-05).
  Each pick is kept in the config's `[drawing]`; a width there that is none of the three draws as the nearest of them.
- With a tool in hand the other tools' icons dim to Adwaita's `--dim-opacity`, their discs staying opaque, so the options read as that tool's; a dimmed tool comes back under the pointer or the keyboard and still takes a click.
  A press between the ring's buttons reaches the page.
- With a pen on the seat the mouse selects and only the pen draws, its eraser tip erasing under any tool; "Draw with the Mouse" in Preferences gives the mouse back.
  Select and Text draw nothing, so the mouse uses them whatever the seat holds, a text being typed on a keyboard anyway.
  While its eraser end is at the page, hovering or touching, the ring shows the Eraser and its options in place of the tool in hand, which comes back with the tip; nothing is picked by it.
  A finger never draws, under any tool: its drag moves the page, kinetically, through the scrolled window's own touch drag, and two fingers pinch-zoom (Zoom), the pinch taking both touches as the second lands so a pan cannot cancel it.
  A finger held still for a long press (GTK's, half a second) and then dragged selects from where it was held, as on a phone; the scrolled window's own long press stops it panning that touch.
  While a finger or a pen drags a selection, a loupe above the hand shows the line under it twice as large, as GTK's text views show one (`gtk_text_view_show_magnifier`), and the mouse, which covers nothing it selects, gets none.
  The loupe is that line twice as tall and a third wider, never under 80 px, in libadwaita's `magnifier` popover with its picture rounded 7 px inside the popover's 15 px corner as the link preview's is.
  Its line is rendered again at twice the view's scale once the hand reaches it, a band across what the view shows of the page, so its text is as sharp as the page's, and the view paints its highlights, selection and marks over the band as it paints them over its tiles.
  Until the band lands, and while a stroke of that page waits for its render, the loupe enlarges the frame the view last painted, with one band on its way at a time.
  A band takes the render thread 3 ms for a body line at 100 % and 19 ms for a 48 pt heading, but 0.4 to 0.6 s over a 30,000-point plot, whose whole path pdfium strokes for any part of the page, while the loupe's own paint stays under 3 ms of the main thread (AMCOMP, 2026-11-19).
  GTK keeps it on the screen, under the line where there is no room above.
  A finger's or a pen's selection leaves a handle under each end, libadwaita's 20 px `cursor-handle` disc in the accent with its square corner at the text, as GTK's text views raise theirs after a touch selection (`gtktexthandle.c`), and the pen has them as it has the loupe (user decision 2026-11-19).
  A press within 20 px across or 24 px down of a disc, `cursor-handle`'s padding, takes the handle whatever pressed, unless the press would draw, and its drag moves that end through the selection's own path with the loupe over it, the other end staying and the two trading places once one passes the other.
  A mouse press elsewhere puts them away, as do a key, the keyboard leaving the page and the selection going, and an end scrolled out of the view hides its handle unless that handle is in the hand.
  The view paints them itself, so a handle under the view's last line is cut at its edge, where GTK's float in popups of their own.
  A tap follows a link on its release, once it is known to be no pan.
  The pen is known by the event's device tool, since on Wayland a tablet's events come through a device whose source is a mouse.
- A stroke stays painted over the page until the re-rendered tile carries it, as that tile will show it, under the highlights and the selection.
  pdfium multiplies a highlighter onto the file's white paper and the page is recoloured after, so no colour laid over a recoloured page is that stroke: the page itself is painted again inside it, through the matrix that turns what is on screen into the recolouring of the file's pixel times the stroke (`recolour::multiplied`).
- The eraser and Select find strokes in a list per page on screen, read on the render thread. A stroke drawn comes back alone and joins it (0.1 ms, where reading again a page of 218 strokes took 12 ms a stroke); an erase, a move or an Undo has its page read again, once a turn of the main loop however many changes it made (an Undo of a partial eraser drag across 24 strokes is 72: 0.1 s of the render thread where reading it each time was 0.8–2 s), and an eraser drag, which goes on with the list it holds, once it ends (a partial drag down 24 of 218 strokes read the page 30–38 times, about once a report).
- Ink and page edits are written into the file itself, atomically and gated on the etag the document was read at; the tab does not reload over its own write, and the vault is handed the etag it left, as a note's save hands it, so the watcher's news of the write is no change from outside.
  A save is the file's bytes as they were read, copied as a reflink where the file system has them, then the session's one incremental update (ISO 32000-1 §7.5.6), so a session's saves leave one section after the original bytes, history and signatures intact, and nothing is freed: a deleted page or stroke stays in the file, out of reach.
- On a remote vault that file is the ssh cache copy, and each write goes up to the host behind it, a tab closed at once included.
  The host's index takes the upload as the vault's own write, as a local one is handed its etag: no change from outside for the window, and the text kept unless a page edit went up with it.
  One the host will not take (a folder it may not write, a full disk) is said once, with Retry, and goes again with the next stroke, a reconnect, the next opening of the document, or a change of the host's file, which is then never fetched over it.
  A reconnect sends what the window's closed tabs left unsent too, and a window closed first leaves it to the document's next opening.
- A write whose file the host has changed since it was fetched goes beside it as `<name> (edited).pdf`, and the tab moves onto that copy as onto a renamed file, its cached copy with it, so what is drawn next goes there; the original is left as the host has it, in this tab's place only.
  A closed tab's write has no tab to move, and the toast names the copy.
- A remote file deleted, on the host or here, takes its cached copy with it, so a file given its name afterwards opens as itself.
  Changes the copy held that had not reached the host go too, the delete winning as it does for the notes' page edits, and a toast says so: "paper.pdf was deleted on host before your changes reached it".
- Insert Sketch puts a blank A4 page beside the note, embeds it and hands it the pen; New Drawing makes one where the tree says, and so does New File given a name ending `.pdf` (Keyboard, Notes).
  Both write through the vault, on the host for a remote one, off the main loop.
- **The thumbnail strip organises pages:** dragging a thumbnail moves its page, an accent bar marks the destination gap, and the strip scrolls near an edge.
  The thumbnail under the pointer carries round buttons, opaque as the ring's are, with Copy Page in its top-left corner, Delete Page in its top-right (absent where it would take every page, as a PDF keeps one) and Insert Page Here on the gap below.
  Its page number shows in its bottom-left corner while it is under the pointer (user decision 2026-11-17), on a pill as opaque as the buttons with its round end on the corner's arc.
  A wheel over them scrolls the strip as it does beside them.
  A thumbnail's corners are as round as those buttons, 17 px, and each corner button is centred on its corner's arc, so it fills the corner (user decision 2026-11-09).
  A press on one of them, as a page dropped into a gap, hands the keyboard to the page, so `Ctrl+Z` right after it takes the edit back.
  A copied page stays held for the whole app until the next copy, and while it is a PDF's, every PDF's strip shows Paste Page Here before Insert Page Here (user decision 2026-11-06).
  It goes in as a dropped PDF's pages do, toast included, from a copy of its document taken at the copy, so whatever happens to that document afterwards the page pasted is the one copied.
  A click goes to its page on release, a press being how a drag begins, and frames that page even where the reading view cannot bring it to its middle, as in a document whose pages all fit.
  Ctrl+click picks a page or lets it go, and Shift+click picks every page from the one last Ctrl+clicked, else the one being read, to the one clicked, so the pages picked wear the accent frame in its place until a plain click goes to a page again (user decision 2026-11-10).
  Copy Page, Delete Page and a drag on a picked page take every page picked, in their order and as one Undo step, a drag moving them as one block into its gap, while on a page not picked they take that page alone.
  Their tooltips count the pages they take, and Paste Page Here's counts the pages held, which go in together in their order.
- The page's menu has Add Page Before, Add Page After and Delete Page for the page it was opened on; the status bar's page count and the palette have them for the page being read, and the palette Move Page Up and Move Page Down.
  A document grows at its end by Add Page After on its last page, never by itself: the view clamps a stroke to the page under it, so running off the end is no gesture to observe.
- **A PDF dropped onto the pages puts its pages in between the two under the pointer** (user decision 2026-10-07): a row from the Files tree over the middle of the pane, or a file from another application.
  While the drag rests there an accent line, the strip's drop bar, lies across that gap in place of the pane's drop shade; the pane's edges still split.
  One toast names what went in ("Inserted 3 pages from paper.pdf"), the tab is kept if it was a preview, as a drop's is, and the reader lands on the first of the pages, as on an added page.
  Each page comes with everything it uses — text, annotations, ink, pop-ups with the marks they belong to — and a link between two of the pages leads to the copy; the other document's bookmarks do not come, nor its structure tree, and a form widget is cut loose from its field.
  A file that will not open as a PDF is said in a toast; the document dropped onto itself is no such drop.
  Images dropped the same ways go onto the page under the pointer instead, as pictures (above), with no line and no shade.
- **A page edit is an Undo step**, in the one history the ink keeps, so Undo takes back strokes, adds, moves and deletes in the order they were made.
  A delete therefore asks nothing: Undo puts the page back.
  Another PDF's pages are one step, kept as a delete keeps its page, so Undo takes them all out and Redo puts them back without reading that file again.
- A move reorders the page tree, so bookmarks and links into the page follow it.
  After an add the reader is on the new page — after an Undo of a delete, on the page put back; after a move or a delete, on the page they were reading, or the one that took its place.
- The first page edit makes the page tree one node, each page given what it inherited; a delete takes the page out of that node's list and its Undo puts it back, so the page comes back as itself: its text, annotations and ink, the links on it into the document, and the bookmarks, links and `\ref` targets elsewhere that name it, in the file it saves too.
  Redo takes it out again. An Export Highlights made since the delete is no part of it, and stays through its Undo and Redo.
- Notes name pages by number, so a page edit rewrites every link into the document to its page's new number — a highlight's `page=N&selection=…`, a plain `page=N` jump, a markdown link's, a reference definition's and an HTML `href`'s alike — without a question, the edit being what was asked for, and one toast says how many links in how many notes.
  A page edit in a tab on an alias's path (Sidebar) rewrites the links into the file by either name, as one on the file's own path does.
  A note open in a tab is written out first and reloaded after, as a rename's are.
  A link into a deleted page is left as it is and counted: no page is where it was, and a neighbour would be a wrong link that looks right.
  Undo and Redo carry the links back and forward with the pages, the Undo of a delete keeping exactly the links that were left pointing into the page it puts back, found by their note's path, which follows a rename in between, and by their anchor (`page=N&selection=…`) alone, so one retyped or rewritten by its note's move is still found, two with one anchor being told apart by their order in the note.
  The pane's Back and Forward places in the document follow the pages too.
  On a remote vault the notes follow a page edit once the upload carrying it has landed on the host, which has the old pages until then: one made while the link is down once it is back, its tab closed meanwhile or not, and one whose window closed first once the document is next opened and its upload lands — the edits still to follow are the document's, kept beside its cached copy as its stamp is, and go with it: through a rename to the new name, and for good when it is deleted, so a new file given its name moves no links.
  An upload that goes beside the original as `(edited)` leaves the notes as they are: the original keeps its pages, and nothing links into the copy yet.
  A rewrite the link dropped under while it was out is said and not asked again, the host having perhaps done it already.
  Likewise a page edit made before a walk of the vault has finished, the first or one stopped from the status bar, rewrites the notes once one has, and a toast says they will: until then the index has not got every note linking in, and a note it missed would keep its old numbers for the next edit to move from there (a rename is refused until then for the same reason).
- The stand-ins have their own budget, a quarter of the tiles', so scrolling a long document end to end does not keep every page.
- A tab switched away from lets go of its tiles and keeps its stand-ins, so a document nobody is looking at holds no more than those; coming back shows them blurred for the moment its screen takes to render again.
- **SyncTeX goes both ways:** a PDF with a matching `.synctex.gz` or `.synctex` build enables Go to Source from the page menu, Ctrl+click or the palette; the source opens at the typeset line and marks it as Go to Line does, in Find's match colour until the reader touches the text.
  A build older only because accent added ink or highlights remains valid.
  Show in PDF, on a `.tex` tab's menu after the editor's own items and in the palette, opens the PDF of the first build listing the file, or brings its tab forward, and marks the line of text where the caret's line starts as Find marks its current match there, for a second and a half.
  SyncTeX's points are of the page TeX set, from the top left of its `/MediaBox`, so on a page a `/CropBox` or a `/Rotate` shows otherwise both go through the page's own space as everything else on it does (`pdf::TexPage`).
  A body TeX turned itself is recorded unturned, though, so on a `pdflscape` page, whose body `\rotatebox` turns before its `/Rotate` turns it back, both miss the body's text, landing where TeX's unturned frame has it.
  The build of a `.tex` is looked for as the outline's `.aux` is: its own beside it or in a `build/` or `out/` above it mirroring its folder, or in the `$out_dir` or `$aux_dir` a `latexmkrc` (or `.latexmkrc`) there sets to a plain string, else any other in those folders up to the vault root, for a file `\input` by another.
- Both are absent where there is no build, on a remote vault (its PDF is a copy with nothing beside it, and its sources are on the host), on a file from outside the vault, and on a build whose pages accent has added, taken out or moved since, an Undo of that too, until the next build.
  What accent wrote is remembered while it runs, through a tab closed and opened again, and not across a restart, after which an annotated build waits for the next.
  A line of a file outside the vault, a class's or a package's, is named in a toast instead of being opened.
  The file is read off the main loop, and the last two read are kept until a build rewrites them.
- A build without a SyncTeX file (`latexmk -pdf` without `-synctex=1`, and every Typst build until tinymist writes one) shows both greyed rather than not at all, saying why: a PDF is one by a `.tex` or `.typ` of its name, or the `.aux`, `.fls` or `.fdb_latexmk` a run leaves, beside it or in the folders its build is looked for in, and a `.tex` or `.typ` by its build's PDF there.
  The page's menu and the source tab's menu end the item in "(no SyncTeX data)", a menu item carrying no tooltip, and the palette's row says "This build has no SyncTeX data: build with -synctex=1" under its name, or "This build has no SyncTeX data: Typst does not write it yet" for Typst.
  A plain PDF shows neither.

### PDF Forms

- **A form's fields are filled in on the page** (user decisions 2026-11-19), as Firefox's pdf.js fills them, with `accent_pdf` reading the fields and every fill going into the session's update, so it is saved a second later and is one Undo step in the history the ink keeps.
  pdfium draws each field from the appearance a fill writes, and a field a reader can fill in has a tint of the accent at 13 % over it, which presenting and printing leave out.
  The pointer is the I-beam over a text field and the hand over a box, a list or a push button that does something, and a field's name for the reader (`/TU`) is its tooltip.
- A click on a check box ticks or unticks it and a click on a radio button turns it on, and off again only where its group allows it.
  A click on a text field opens the Text tool's editor over it, in the field's face, size and colour as the page shows them, and `Return` on one line, `Ctrl+Return`, a click elsewhere or the keyboard going elsewhere fills the field in, while `Escape` leaves it as it was.
  The editor stays over the page until a tile shows the value, as a text typed onto the page does.
- A field on a page turned by `/Rotate`, or shown from a box whose corner is not 0 0, is tinted, pointed at and clicked where the page draws it, and its editor turns as its appearance does, by the page's turn less the widget's own `/MK /R`, as pdf.js turns its fields with the page.
  A link on such a page is followed where it shows too.
  A click on a combo box or a list box opens its options under it, a click on one picking it, and a list box that picks several ticks them, picked as they stand when the list closes.
  An editable combo box takes a text of its own in an entry above its options.
- A fill writes what pdf.js writes on saving, the field's `/V`, `/AS` and `/I`, and an appearance of ours inside `/Tx BMC` with pdf.js's padding, a size of 0 fitted to the box, lines wrapped at spaces and a comb's characters a cell each.
  It is set in the field's own font where that has a code for every character, else in Helvetica, which every reader has.
  Where neither has one the value goes in as UTF-16 and the form says `NeedAppearances` (user decision 2), so pdfium and poppler draw the field without the characters their fonts lack ("Hi α" as "Hi" in accent, Evince and Okular), while Firefox shows it whole and the file holds it whole.
  A form that says `NeedAppearances` already, as LibreOffice's forms do, is drawn by pdfium from `/V` in a layout of its own, so a fill there writes the value alone.
- A password field takes nothing, its tooltip saying that Accent does not store passwords, and a signature field shows its appearance and nothing more (user decisions 9 and 11).
- A push button carries out a Reset Form, a link to a page or a URI, and a named page turn, and the palette's Reset Form puts every field back to its default as one Undo step.
- `Tab` goes through the fields in pdf.js's order, page by page and row by row from the left, opening a text field's editor and putting libadwaita's focus ring round any other field.
- A form whose fields run scripts to check or calculate their values says once that those are not run (user decision 7).
  A hybrid form's XFA datasets are written with each fill, as pdf.js writes them (user decision 8), and a form that is only XFA stays the page pdfium draws of it and says once that it cannot be filled.

### Image

- A `GtkPicture` in a scroller, fitted to the window until zoomed, the file decoded off the main loop by GDK's own decoders, and a JPEG, a WebP or a TIFF turned the way its EXIF says (`accent_core::orientation`), which they ignore, or for a TIFF only mirror.
  A browser draws no TIFF and turns a JPEG and nothing else, so an exported page carries a TIFF, and any other turned image, as an upright PNG.
  A TIFF is an image on the desktop only: Android has no decoder for one.
  An SVG is drawn at the display's scale, as `GtkPicture` draws one, and again when the window moves to a display of another; zoomed past 100 %, it is drawn again at the zoom once the zoom has been left alone for 300 ms, the drawing before enlarged meanwhile, up to 16 megapixels, past which a deeper zoom enlarges that without drawing it again.
  It is drawn once, recoloured or not, and held only as it is shown.
  An SVG whose drawing is HTML in a `<foreignObject>` and nothing else needs a browser engine, which accent has none of since WebKit went, so its tab is replaced by a text tab of its source and a toast says why, the session remembering that tab as text so a restore opens it so without a word, while a note's embed of it shows the missing-image sign (user decision 2026-12-10).
  It is known by librsvg drawing no ink for a file that has a `<foreignObject>`, so an SVG with HTML beside shapes still shows what librsvg draws of it.
  An animated GIF or WebP plays, through gdk-pixbuf's animation API, its frames read and recoloured once on a worker; a file gdk-pixbuf plays no animation of, or one past 64 MB of frames, shows its first frame.
  It plays only while drawn: scrolled away, behind another tab or closed, its timer stops.
- A document-like image — a scan, a plot, a diagram, a screenshot of text — is recoloured onto the theme's paper and ink as a PDF page is (Architecture, Recolouring); a photo is left as it is, and Light leaves every image alone, as every theme does with Images switched off in Preferences.
  An SVG is always recoloured, through a filter on its own vector, and an animation frame by frame, judged by its first; an exported page carries an animation as its file, a recoloured one there being a still.
  Transparency is judged over white, and kept on the window's own page.
  An image over 64 megapixels is left alone rather than held twice.
  A PNG, JPEG, GIF, WebP or TIFF whose header declares more than a gigabyte of pixels, at four bytes each, is not decoded and shows as a file that does not read.
  An SVG that would take more than that at its own size is drawn at 16 megapixels instead, whatever the zoom, and a diagram's pictures are held to the same, one past it drawn as its dashed box.
  `accent_core::dimensions` reads that header, because gdk-pixbuf's own size query decodes the image under glycin.
- Invert Image Colours does to one file what Invert PDF Colours does to a document: whatever it shows, it goes onto the other half's page — from Light onto Dark's, from either Solarized half onto the other's — and under Dark, whose other half is Light, it shows as it is.
  With Images switched off it goes onto the theme's own page instead, whatever it shows.
  A page that is not the window's own fills the image's transparent parts with its paper, so a drawing on nothing reads as a page.
  It lasts until the app quits and is written nowhere.
- A right-click on the image opens its menu with Copy Image and Invert Image Colours, checked while the image is inverted, both also palette commands with no chord.
  Copy Image puts the file's own pixels on the clipboard as a PNG, never recoloured or inverted, with an SVG drawn at the size the tab draws it and an animation as its first frame.
- A theme change, or the Images switch, recolours the texture already decoded, the file read again only when it changes on disk; an SVG is drawn again from its file, and an animation's frames read again.
- The preview shows an image as its tab would: read through the vault on a worker, at the file's size up to the column's width, recoloured as above, and read again when the file changes on disk; an animation plays as in its tab.
  A raster wider than the column at the display's scale is held reduced to that width and a quarter more, judged for recolouring on every pixel of the file first, and read again once a wider column or a zoom outgrows it, the reduced copy enlarged until then (user decision 2026-11-05).
  The tab holds every pixel of its file, while the preview reduces even an image over 64 megapixels, averaging a band of its rows at a time so that it is never held twice.
  A page reads two pictures at a time, since each holds its file decoded whole until it is reduced and GLib's pool would run about ten.
  An embedded diagram is drawn the same way, as the SVG of its page (Diagram).
  Its menu over a picture ends with Copy Image, which copies the file whole even where the preview holds it reduced and a diagram as the SVG of its page, and Invert Image Colours, the same toggle as the palette's.

### Diagram

- A draw.io file (`.drawio`, `.dio`, `.drawio.xml`, or an `.xml` whose first element says so) in a tab of its own, on a canvas painting `accent-drawio`'s display list: fitted to the window on open and at `Ctrl+0`, its width or its height alone by Fit Width and Fit Height from the zoom readout's right-click and the palette as a PDF's, zoomed around the pointer and scrolled like a PDF, panned by middle-drag or Space+drag.
- The plain wheel reads on through the pages as through a continuous PDF: pushed on past the bottom of the page, it turns to the next one, at the same zoom and on its top; past the top, to the one before, on its bottom.
  Only a push made at the edge turns: the scroll that reaches the edge stops there, and a touchpad turns a page a swipe at most, by a swipe begun at the edge, so one fling never reads through several (`geometry::Overshoot`).
  While the page is edited the push first pulls it off its edge as a spring would, 21 px a notch, and turns it at the third notch or after 120 px of a swipe.
  Let go before that, after 300 ms with no notch or with the fingers off the touchpad, the page springs back, though a wheel's notches still add up for a second after the last, so three slow ones turn it too, and a steady spin goes on turning a page every third notch (user decisions 2026-11-15).
  A presented page is a slide, turned by a notch or 40 px of a swipe and never pulled.
  The margin round the drawing does not count as page, or a stroke on a fitted page's edge would take a notch of its own.
- Alt with the wheel pages without reading through the page, a notch or 40 px of a swipe going straight to the top of the next or the previous page at the zoom it is at, or fitting it while presented, so no push at the edge is needed (user decision 2026-11-17).
  Shift with the wheel still scrolls sideways and Ctrl zooms.
- The page is drawn on a sheet with a hairline edge, in the theme's look as a PDF page is (Colour).
  A page with its page view off (`page="0"`) has no sheet, as in draw.io: the whole canvas takes the page's colour, the drawing's own bounds are what is fitted, scrolled over and turned from at the edge, and a move has no page middle to snap to.
- Under Dark and either Solarized half every colour the canvas paints — fills and gradients, lines, shadows and shading, text and its runs, a label's background and border, the page — is moved onto the theme's paper and ink as a PDF page's pixels are, white onto paper and black onto ink, each keeping its chroma; a formula is coloured as its label's text is; an SVG and a document-like picture go through the same remap as a colour matrix, and a photo or a GIF stays as it is (Image).
  Light leaves the page alone, as every theme does with Diagrams switched off in Preferences.
  Invert Diagram Colours paints one tab the other way round, as Invert PDF Colours does, until the tab closes: as the other half of the theme would, or with Diagrams off in the theme's own colours.
  Only the canvas changes: the file, the model, undo and the Properties pane keep the file's colours, a theme switch leaves the tab clean, a printout or an export takes the file's own colours on its own page colour (`paint::Tint::FILE`), and the selection, handles and guides stay in the accent. draw.io's dark-mode hints (`adaptiveColors`, `light-dark()`'s dark half) are not read.
- Print…, Export as PDF…, Export as PNG… and Export as SVG… (the tab menu and the palette) take the diagram as its tab holds it, unsaved edits and all, in the file's own colours on its page colour (white unless `background` says otherwise), whatever the theme or Invert Diagram Colours; what goes out is draw.io's default for each: a PDF has every page, each a PDF page the size of its sheet (pageWidth × pageHeight at 0.75 pt a unit, what is drawn past it cut off, so every page sits in the same place; the drawing alone on a page with no sheet); a PNG (2 px a unit) and an SVG (1 px a unit) are the page on screen cropped to its drawing; Print… puts every page, cut to its sheet as the PDF's are, on a sheet of paper of its own, the paper turned to the page's orientation, scaled up or down to fill it inside 20 mm margins and centred.
  The PDF's outline holds a bookmark for each page, in order and named as the Outline lists it ("Page 2" for a page with no name), and a printout none, since the print dialog picks and lays out its sheets.
  Fills, lines, text, formulas and SVG pictures stay vectors in the PDF and the SVG, and any other picture goes in at its own pixels, which the viewer or the printer scales (user decision 2026-11-19), a note's embed of a page too.
  A JPEG goes in as its own bytes, which the PDF and the SVG hold as they are, unless its EXIF turns it, it carries a colour profile, it is in CMYK, or it is lossless or arithmetic-coded, where GDK's pixels and a viewer's could differ: a 12-megapixel photo of 1.6 MB had made a 22 MB PDF in 3 s and a 20 MB SVG in 8 s.
  GSK draws a scaled picture at three pixels a unit, nine times the pixels of a picture shown at its size, which made a 12-page PDF of two photos a page 44.5 MB where it is now 5.8 MB, and a PNG still goes out as that drawing.
  That drawing also came padded with clear black pixels under a soft mask, which pdfium, poppler and Ghostscript drew as a grey hairline round the picture's box at most zooms.
  The chooser offers draw.io's names: `flow.pdf`, and `flow-Page-2.png` for a page of several.
  The status bar and the toast say the work as a note's do.
- A picture cropped in draw.io (Edit Image's Crop, `clipPath=inset(…)`, its rounded and ellipse crops too) fills the box it was cut from, and only the cell's box of it shows, as in draw.io.
  A rounded picture (`rounded=1`) has its background and border rounded by its arc size as a rounded rectangle's, and the picture cut to a crop rounded by the same share of its shorter side, which draw.io takes in the picture's own width and height, so a wide picture's corners round further across than its border's.
- The canvas and the Outline's thumbnails decode a picture on a worker the first time either shows it, once for both, one picture after another, with its dashed box showing until it lands, so a page of many pictures, or one scrolled into view, shows without waiting for them.
  An export, a printout, a note's embed and a link's preview of a page decode theirs at once.
- An SVG picture is drawn by librsvg, the system's, at the size it is shown on the display, on a worker once the zoom and the scroll have been left alone for 300 ms, while the drawing before is scaled to fit, so a frame only draws textures and a drag keeps its frame rate.
  A PNG export draws it the same way at the PNG's own pixels, since cairo replays its vectors there too low by a share of their distance from the page's top.
  A picture larger than the view is drawn where it is on screen and half a view round it, so it is sharp at any zoom, while a turned one is drawn whole up to 16 megapixels, past which a deeper zoom enlarges the drawing it has.
  The pictures on screen hold at most 64 megapixels of drawings together, and a picture leaving the screen lets its drawing go.
- A picture a diagram links from the web (`image=https://…`) is its dashed box until the reader says so: a banner on the tab, "This diagram links images from the web", offers Load, and the answer is kept for that file in the vault's session (`web_images`), never in the diagram.
  Once given, each picture is downloaded once, over libsoup, into the cache (`~/.cache/accent/web-images`, named by a digest of its address), and drawn from there by the canvas, an export, a printout and a note's embed of the diagram, offline too; a picture this machine cannot fetch says so in a toast and stays its box.
  An export, a printout and a note's embed leave out what the canvas shows as its box, such a picture as well as one whose file is missing or does not read, so the screen's box never goes out among the file's own colours (user decision 2026-12-07).
  A remote vault's diagram is no different: the picture comes from the web to this machine, not through the host.
- A picture a diagram names by a path (`image=pics/a.png`) is read beside the diagram through the vault, as a note's pictures are, so it never comes from outside the vault (or from outside its own folder for a diagram outside one), and a remote vault's comes from its host.
  The canvas, an export, a printout and a note's embed draw it alike, while draw.io's own sidebar pictures (`img/lib/…`) stay their boxes on the canvas, since they live in draw.io and not in a vault.
  When the vault's watcher says its file changed, came or went, the canvas, the Outline and a note's embed draw it again, the canvas showing the picture as it was until the new one is decoded.
  A diagram outside the vault watches the folders of its pictures itself while it is open, since no vault's watcher sees them, and draws them again the same way.
- A note embeds a diagram as `![[x.drawio]]`, its first page, or `![[x.drawio#Page name]]`, the page of that name as the Outline lists it.
  The preview shows it as the SVG Export as SVG… writes, its drawing in the file's own colours, drawn as an SVG image is (Image): recoloured onto the theme's paper and ink unless Diagrams is switched off, inverted by Invert Image Colours, and as the file is in a printout or an export of the note.
  A click follows it as the link `[[x.drawio#Page name]]`, which opens the diagram on that page, or where it was left with a toast saying it has no such page; an embed naming none shows as a broken image.
  It is drawn on the main thread, the file read on a worker (fetched first on a remote vault, as an image is); the drawing is kept by file and page until the file or a picture it names by a path changes, which the preview draws again.
  The drawings kept are let go of in two generations of 32 MiB as formulas are, so reading through many notes keeps only the embeds shown lately, while what each found of its pictures stays and still draws it again when one changes.
- Shapes are mxGraph's own, those of draw.io's General palette (rectangle, ellipse, rhombus and its `double=1`, triangle, hexagon, cloud, cylinder, process, document, cube, callout, swimlane with its footer and separator, and the rest) and the ones of its Basic palette ported so far (the rectangles with rounded, snipped or plaque corners, the frames, the layered rectangle and the diagonal stripe, and its octagon, cross, triangles, star, drop, donut, wave, isometric cube, cone and pyramid), each met by edges on its own perimeter (a lifeline's or a bus line's beside its line) and offering its own connection points, which follow the shape as it is drawn once draw.io has flipped it (`legacyAnchorPoints=0`); a shape, a picture too, faces its `direction`, is mirrored by `flipH`/`flipV` and turned by its rotation as draw.io composes them; a label with `boundedLbl=1` keeps clear of a shape's lid, wave or sides, a callout's of its tail.
  A label's text is set where draw.io's canvas sets it (`mxSvgCanvas2D`), its lines 1.2 font sizes apart, an HTML label's (`html=1`, or `whiteSpace=wrap`, which draw.io also renders as HTML) wrapped at its room and 2 units more and aligned on a unit box at its anchor in whole units, and a plain one's as draw.io's SVG text with its first baseline a font size less one below the anchor.
  Chromium puts the top of each line of an HTML label on a whole unit and its baseline below that by the font's ascent and the leading above it, both in whole units, and the canvas moves Pango's evenly set lines together by how far they are from those on average, so a one-line label sits where draw.io's does and every line of a longer one within half a unit of it.
  Its font family is drawn in the face Chromium, and so draw.io desktop, draws it in: a family whose font is neither it nor one of its metric twins takes Blink's alternate, so Helvetica is drawn in Arial's face (Liberation Sans) wherever no Helvetica is installed, Times in Times New Roman's and Courier in Courier New's.
  A generic family is drawn in the family Chromium's settings name for it, sans-serif in Arial's face and serif in Times New Roman's, and a list with none of its families installed falls to the standard family, so a Verdana missing on Linux is drawn in Times New Roman's face as draw.io desktop draws it.
  A shape whose line is an odd number of whole pixels wide is drawn half a pixel right and down, as draw.io draws it (`mxShape.getSvgScreenOffset`), and the canvas is centred and scrolled in whole pixels, so at 100 % a one-pixel line covers whole pixels, a stencil's own text and pictures moving with its lines; labels and pictures stay where they are set.
  An SVG, Export as SVG…'s and a note's embed, moves only a shape with a line, as draw.io's SVG export does (`mxImageExport.getSvgShapeOffset`), and the PNG `accent --export --max-size` shrinks to fit is drawn at its own pixels, so its lines cover whole ones.
  A line 0 wide, or any thinner than a tenth of a pixel, is drawn a tenth of a pixel wide, as draw.io draws it (`minSvgStrokeWidth`).
  A stencil, a shape that an XML program of its own draws, is drawn as that program says, with its own colours, line widths, dashes, opacity, text and pictures, and it offers its own connection points and keeps its own proportions where it fixes them, which edges then meet and route around.
  One written into a cell's style (`shape=stencil(…)`, as draw.io writes a freehand drawing, an edited shape and an imported one) needs nothing else, while a library shape (`mxgraph.aws4.lambda`) is drawn where draw.io's stencil packs are installed, which `make stencils` fetches into `accent/stencils` in the user's data folder, since they are 43 MB of optional data that accent does not ship.
  Any other shape, one that draw.io draws in code or a library shape without its pack, is its box dashed, with its label.
- A cell drawn by hand (`comic=1`, or `sketch=1`, whose rough.js sketch is drawn as comic too) is drawn as draw.io's `HandJiggle` draws it, every straight piece of its outline, its line and its heads wobbling off its course with round ends and corners and its fill following, while curves and text stay as they are.
  The wobble comes from the cell's id, so it holds still through a redraw, a zoom, a move and an export, where draw.io's changes on every paint (user decision 2026-11-15).
- Arrows are routed by mxGraph's edge styles, from a port's cell where they name one (`sourcePort`), leaving by the sides `portConstraint` allows and from `routingCenterX`/`routingCenterY`; they are drawn straight, rounded, curved or as cubics through their control points (`bezier=1`), a flex arrow rounded or curved too, with every head draw.io registers, its ER and mermaid ones included, a filled head fading with its line's opacity where draw.io fills it at the fill's (user decision 2026-11-17).
- The Properties pane offers what the canvas draws, each row where draw.io's Format panel has it, writing the keys and defaults it writes onto the cells it writes them to; what the canvas does not draw it does not offer.
- A single selected rectangle, ellipse, text box or connector can set its whole style as that type's Default Style from the star on the Properties pane's Style row. The star is filled while the cell's style is that default, and pressing it then clears the default back to the built-in one in one undo step, as setting it does (user decision 2026-11-17). Each default is stored on the diagram's `<mxfile>`, shared by all its pages and restored by Undo, so a copied diagram carries it. New cells of that type use it in place of the ring's general preset; a new connector takes its own endpoint attachment points.
  The ring shows what a default draws, its corners, route and arrow picked as the default has them and no route picked for one the ring does not offer, such as an elbow.
  A pick on the ring then rewrites only the keys it is about in that default, as one undo step saved with the file, and leaves the config's picks for other diagrams as they are.
- Edit Style beside the star opens the one selected cell's style in an editor tab of its own, right of its diagram as a note's preview opens right of the note and keeping the diagram as that note is kept, with one item a line, `key=value` or a bare named style such as `ellipse`, in the style's order (user decisions 2026-11-17).
  It is a text tab over no file (`editor::Scratch`), so it finds, zooms and edits as any code tab does, while the session does not keep it and closing it never asks.
  What is typed reaches the cell 400 ms after typing stops, as one undo step unless it reads as the style the cell already has, and leaving or closing the tab hands it over at once.
  A bare name that is no named style and that the cell does not carry yet, such as `fil` on its way to `fillColor=`, is left out until its `=` comes, so it is neither applied nor an undo step of its own.
  A named style that a longer key starts with, such as `label` on its way to `labelPosition=`, waits the same way while the caret is on its line, and lands once Return takes the caret off it or the tab is left or closed, while `ellipse` lands at the pause.
  A change made elsewhere, on the canvas, in the Properties pane or by Undo, shows in the tab while nothing typed there is still on its way, and the tab closes once its cell or its diagram goes.
  Its title names the cell by its label, or by its id where it has none, beside the diagram, and Edit Style on the same cell brings the tab back to the front.
  At the start of a line the popup offers the keys the renderer reads (`style::keys`), and after a key's `=` its values, such as shapes, edge styles, perimeters, arrows, alignments and switches, while `drawio-style.lang` colours a key apart from its value.
- A label whose object asks for placeholders (`placeholders="1"`) shows `%name%` as the attribute of that name on it or the nearest object above it, and `%id%`, `%page%`, `%pagenumber%` and `%pagecount%` (either with `+ n` or `- n`), `%date%`, `%time%`, `%timestamp%` and `%date{mask}%` as draw.io fills them in, when the page is drawn; the dates are written as US English writes them, as draw.io does in an English browser.
  The label editor and search see what is written.
- Selection follows draw.io: the outermost group first, one level further in on each click after; a shape in a container (a swimlane or a shape with `container=1`), a connector's own label and a shape in a group with `transparentBounds=1` are taken at once, while a parent with `selectParentFirst=1` is taken first even as a container and a table's cells go to the table all the same; nothing on a locked or hidden layer, and a layer locked or hidden under the selection lets go of what was on it.
  A click stays inside a group that holds the selection and takes what is one level below it, as draw.io's does beside a selected sibling, and a click on a cell already selected keeps it, or takes it alone of several, while a drag moves them all, where draw.io's climbs back out to its group, and a click on a selected group's empty middle selects the shapes it holds, where draw.io's lets go of the selection (user decisions 2026-11-15).
  Only what is selected moves, so a drag that starts on a cell not selected draws a band, which Ctrl adds to the selection, and a click on that cell selects it, where draw.io's drag takes the cell under the press and moves it at once (user decision 2026-11-18).
  A press stays a click while it travels less than 3 px with a mouse or a touchpad and GTK's drag threshold, 8 px unless set otherwise, with a finger or a pen, so a tap that wobbles as it lands still selects (user decision 2026-11-19).
  Only a group with `transparentBounds=1` is climbed back out to, as draw.io's is (`Graph.selectCellForEvent`), so a click on the one cell selected in it, or in a plain group in it, takes the group, and a click on a shape of the selected group goes back in to that shape.
  While the selection is inside a group, the group is open and its outline shows dashed in the faded accent, quieter than what is selected, until the selection is let go of, leaves it or takes the group itself, and a paste or a Ctrl+drag's copy goes into it where it would land on the layer, where draw.io's goes onto the layer unless the group was entered with Enter Group (user decisions 2026-11-15), the group fitting itself round it (Group).
  Each page keeps its own selection while the tab is open, so coming back to a page selects again what was selected there when the reader left it, less what has gone since; it is never written, and a presentation selects nothing (user decision 2026-11-09).
  New shapes, arrows and pastes go into the current layer (Properties), or while it is locked or hidden into the topmost layer that is neither, a paste while a group is open going into the group; on a page with none the ring's insert tools and their palette commands are left out, where draw.io greys Insert, a tool in hand being put down.
  Ctrl+click adds a cell or takes it away; a band over empty page or from a cell not selected takes every cell it wholly covers at any depth, as draw.io's does, a group with its shapes and the shapes it covers of a group partly inside it, Ctrl adding them to the selection, and Select All takes every cell at any depth on the layers neither locked nor hidden, as draw.io's takes every cell under its layer; a drag moves the selection on the page's grid (Alt for free, and always free on a page with its grid off), its `gridSize` halved as the page is zoomed in while a half is still 8 px on screen and doubled as it is zoomed out while under 4 px, so a dense drawing is placed finely zoomed in; the grid is drawn while anything is moved, resized, turned or drawn, an arrow's ends and bends included, and at all times with Show Grid on (the Properties pane's Page group and the palette; a preference in the config's `[diagram]` for every diagram, never written to the file, and not drawn on a page presented): draw.io's lines at that step, every fourth strong, in the ink that reads on the page's paper; an arrow moved without its shapes lets go of them.
  Shift keeps a move to the axis it goes furthest along, and with Ctrl held the drag drops a copy where it is released, as draw.io's does (`mxGraph.moveCells` with `clone`): the selection copied as Copy copies it and pasted there onto the current layer, as one undo step, its dashed box moving while the cells stay (user decisions 2026-11-10).
- The selection is framed as the PDF Select tool frames what it holds, a little outside the ink: a shape's box grown by half its line and a unit and turned with it, an arrow's by a unit round what it paints.
  One cell has a solid accent box, its handles on it; several have a dashed box each (3 px dashes) and one solid box round them all, with no handles or ring (user decision 2026-11-10).
- A single shape carries eight accent handles on that box, each edge resizing on its own, and a ring beyond its top-right corner turns it in draw.io's steps (15° near the ring, 5° a little out, whole degrees further, tenths with Alt, and 15° wherever the pointer is with Shift), as the Properties pane's Rotation row does.
  A lone arrow with neither end on a shape carries the ring too (user decision 2026-11-10), beyond its frame's top-right corner, and turns its ends and waypoints about the frame's middle, since draw.io gives an edge no rotation of its own (`mxGeometry.rotate`); one with an end on a shape has none, that end being its shape's to place (user decision 2026-11-10).
  A turned shape's handles turn with it, and it is resized in its own frame, the side not held staying put.
  A shape with fixed proportions (`aspect=fixed`, the Properties pane's Constrain Proportions) keeps them under every handle as draw.io's handles do, a top or bottom handle setting the height and any other the width, and snaps to no size guide.
  Any shape keeps its proportions the same way while Shift is held, a group scaling what it holds with it, as draw.io's handles do (`mxVertexHandler.isConstrainedEvent`).
- A move, a resize or a turn is shown live, as in draw.io: what is dragged is drawn where the pointer has it, at full strength, the arrows on it routed again and the selection's frame going along, each frame building the page as the release will leave it; a move of more than 32 cells (draw.io's `maxLivePreview`) moves a dashed box instead.
  A shape or a connector being drawn is shown the same way, in the style and on the layer its release gives it, a connector routed by its edge style as draw.io's is (`mxConnectionHandler.livePreview`) and a shape framed as it will be once selected.
- A drag within 20 px of the canvas's edge, or past it, scrolls the canvas a frame at a time and faster the nearer it gets, as the Outline's thumbnail strip does, whether it moves, resizes, turns, draws, bends an arrow or bands.
  The 20 px are draw.io's and lie inside the margin round a fitted page, so a drag to the sheet's own edge does not scroll.
  At the drawing's right or bottom end the canvas grows to scroll on into, as draw.io's does (`scrollPointToVisible` with `autoExtend`), so what is dragged can be dropped beyond where the canvas ended.
  Once the drag is over, the room it grew stays only as long as the view shows it and goes as the view scrolls back, so the page never moves under a drop.
- A move snaps to guides as in draw.io: the moved box's sides and middle to those of the shapes it sits among (its siblings, its group, the shapes an arrow joins it to) and to the page's middle, within half the grid, and its gaps to its neighbours in a row or a column to the gap they keep; each snap shows as a 1 px accent line, an equal gap as one with a tick at either end.
  A resize snaps the size its handle changes to that of a shape nearby, marked across both, and where no size snaps, an unturned shape's dragged side to another's side or middle.
  Alt moves and resizes free of guides and grid alike, and a page saying `guides="0"` has none.
- The ring is the PDF's, with select, rectangle, ellipse, shape, text, connector and image, and the tool's options on its outer orbit (square or rounded corners; plain text or a Note; a connector's route and arrow), each pick kept in the config's `[diagram]` for every diagram.
  The shape tool draws one of draw.io's General and Basic palette shapes with the style draw.io's sidebar gives it, as the rectangle tool draws a rectangle, and it has no Default Style (user decisions 2026-11-21).
  A click with it drops the shape at the size draw.io's sidebar inserts it at.
  Its one option shows the shape picked, drawn by the canvas's own renderer in the ring's ink, and opens a grid of the others beside the ring under each palette's title, which a click or `Return` picks from and `Escape` closes.
  The grid holds the shapes accent draws, the ones ported and the library stencils whose pack is installed, and leaves out those it would show as a dashed box, the edges, containers, lists and text boxes, and the shapes the ring's other tools draw.
  With Note picked the text tool draws draw.io's Note from its General palette, a sheet with a folded corner, empty and with its label open for typing.
  A text box's Default Style does not apply to a Note, so that pick always goes to the config.
  It is out whenever a diagram is in front unless the Drawing toggle or presentation put it away; select is its resting tool and dims nothing, and a shape drawn or dropped puts the tool down again, a connector staying in hand.
  A click with the connector in hand selects what is under it and over empty page lets the selection go.
- Six colour swatches follow the tool's options on the outer orbit, for every tool but select and image, in the same slots whatever the tool (user decisions 2026-11-13).
  They hold the colours this diagram's cells were given most recently, at first the file's own with its last cells' colours leading, as draw.io adds a cell after the rest, and the PDF ring's six swatches fill any slot left over.
  A colour an edit sets that is not on the ring comes in first and pushes the last one off, while one already there keeps its place, so a swatch never moves under the pointer that picked it.
  The swatch picked is the colour new cells are drawn in, over their tool's style or Default Style, a line's stroke, a text's font and any other shape's fill, and it recolours the selection the same way as one undo step, its groups and pictures aside.
  It lasts while the tab is open and is not kept in the config, since another diagram's swatches need not hold it.
  Picked again with nothing selected it is put down, and new cells take their style's own colours.
  Each swatch is painted as the canvas paints its colour under the theme, and its tooltip names it by its place, `Swatch 1` to `Swatch 6`, and the colour as the file writes it.
  The palette has the six as Recolour Selection commands of those names, offered while a diagram is in front as its Delete Selection is, each recolouring the selection as its swatch does and doing nothing with nothing selected.
- Three line widths follow the swatches, as the PDF ring's three, a `strokeWidth` of 1, 2 or 4 for every tool that draws a line, which is all but image and plain text, and for select while anything is selected (user decision 2026-11-13).
  A width works as a swatch does, the width new cells are drawn at and the selection's as one undo step, its groups aside, for as long as the tab is open, and picked again with nothing selected it is put down.
- With select in hand its commands take the swatches' slots, as the PDF Select tool's do (user decision 2026-11-13), Cut, Copy, Duplicate and Delete while anything is selected, and with nothing selected the outer orbit stays empty since Paste is left to `Ctrl+V` and the page's menu (user decision 2026-11-13).
  Colour, on the slot before Cut, puts the swatches out in the commands' place, and a swatch picked recolours the selection and brings the commands back, as Colour again or `Escape` does without a change.
- With the connector in hand the shape under the pointer shows its connection points as small accent crosses, the one in reach lit, and an end dropped on one is pinned there.
  Otherwise an end attaches to the shape under it only when its other end lies outside that shape: an arrow drawn within a slide's text box is on it, not leaving it.
  An end on no shape dangles on the grid, as an end dragged does, the second with Shift at a step of 15° from the first.
- Every selected arrow carries draw.io's handles, accent dots where a shape's are squares, one at either end dragged as a connector's end is drawn: onto a connection point it is pinned there, onto a shape its other end is outside of it floats on the outline, elsewhere it dangles on the grid, and with Shift at a step of 15° from the point before it, its length on the grid; the arrow is routed again live and the shape under the pointer shows its connection points.
  Between its ends it carries draw.io's handles: an orthogonal arrow one on each segment, moving it across, the segments' corners becoming its waypoints on release (`mxEdgeSegmentHandler`); an elbow arrow one on its elbow; a straight arrow one on each waypoint, and a faded one halfway along each segment that drags a new waypoint out of it, a waypoint dropped on another handle or onto the line between its neighbours going (`mxEdgeHandler`).
  A handle of an arrow with no waypoints of its own is faded.
  A double click on a waypoint's handle takes the waypoint away, as draw.io's does (`dblClickRemoveEnabled`), and one on an elbow's handle turns the elbow the other way, horizontal to vertical and back, as one undo step (`Graph.flipEdge`).
  For one arrow the canvas's menu offers Remove Waypoint over one of its waypoints, or over an elbow's handle once the elbow has one, and Add Waypoint anywhere else, which puts a waypoint where the menu opened, on the grid and in the segment nearest it (`mxEdgeHandler.addPointAt`), though not on an entity relation or a flex arrow, as in draw.io.
  A straight arrow then bends at it, an orthogonal one turns through it and an elbow takes it as its elbow, as draw.io's edge styles read their waypoints.
  Clear Waypoints, in the same menu and the Properties pane's Position group while the selection is arrows alone or has one with waypoints or a shape with an arrow on it, takes the waypoints off the selected arrows and off every arrow on a selected shape, putting their labels back on their middles too, as draw.io's `clearWaypoints` does.
  Reverse Arrow, in the same menu and the Position group while the selection is arrows alone, turns each selected arrow round as draw.io's Turn does an edge (`Graph.turnShapes`), as one undo step.
  Its ends swap shapes, each with the keys of where it meets its shape, and its waypoints and loose ends run back, so it keeps its route and its head points the other way.
  A label off the middle keeps its share of the way from the start, which is now the other end, as draw.io leaves it.
  A loop routed round its shape by its style first takes the bends it is drawn with as waypoints kept inside it, which then run the other way round, and a locked arrow stays as it is.
  draw.io swaps the exits, entries and perimeter spacings alone, where accent also swaps the ports, port constraints and jetty sizes, which would otherwise route the arrow differently.
  A labelled arrow's label has a diamond handle, moved off any handle it would cover, and dragging it or the label's text moves the label along and away from the arrow, kept as draw.io keeps it (`mxEdgeHandler.moveLabel`: how far along, how far across, and an offset).
- A label is edited as Markdown in the note editor, floated over the cell at the label's size with an accent outline, a label inside its shape in the box within the shape's spacing (draw.io's own shift of a top- or bottom-aligned label left out, so the box keeps off the shape's edges), at least a word wide and a line tall, grown evenly round it, its lines set as draw.io sets them and aligned in the box as the label's are on the canvas, and text longer than it scrolled with no scrollbar: opened by a double click (the innermost shape under it, or a label's own text), `Return`, or typing over the one selected shape (a bare arrow's opens halfway along it), finished by a click elsewhere, Escape or `Ctrl+Return`.
  Meanwhile the canvas leaves the label to the editor, its background and border too, so a label larger than the box never shows round it (user decision 2026-11-17), while a text the cell's stencil draws of its own stays and is never taken for the label.
- A formula is laid out by `crates/math` in the first of Latin Modern Math, STIX Two Math and DejaVu Math TeX Gyre that Pango has as an OpenType MATH font (Latin Modern's look is closest to draw.io's MathJax), and its glyphs are drawn as text in that Pango font; without one, as on macOS, it is laid out in the STIX Two Math the app carries, drawn from the glyphs' outlines, since not every platform's font map takes a font file (`math.rs`).
  A character the math font lacks, a CJK `\text{}` above all, is set by Pango in serif and the fonts it falls back on, as MathJax sets one (its `unknownFamily`).
  pulldown-latex's classes are read as its stylesheet means them, so `\not` before a group strikes it through from corner to corner; its equation numbers are not drawn, as draw.io's and JupyterLab's MathJax draw none (user decisions 2026-10-22).
  In a label a formula's room is kept by one placeholder character Pango sizes to it, so wrapping, alignment, bullets and line height stay Pango's; a display formula takes a line of its own, with an em of room above and below it as MathJax gives one, and a formula that does not parse shows its TeX, dimmed.
  A formula is laid out once at its label's font size and kept by its TeX and size while it is asked for, so a zoom lays out only the label again, and the formulas no view asked for lately are let go of past a few megabytes (`math.rs`); it is painted in its label's colour, a `\color` through the same remap, and is not clipped to its box, which a stretched accent may overhang as in TeX.
  A notebook's LaTeX output is the same layout at 16 px in a widget of its own, painted in the widget's colour.
- Pages are the Outline pane's rows, the one shown selected, over a thumbnail strip that organises them as a PDF's does (PDF): a click goes to the page, Ctrl+click and Shift+click pick pages to take together, dragging a thumbnail moves its page, and the thumbnail under the pointer carries its page number, Copy Page, Delete Page (absent where it would take every page, as a diagram keeps one) and Insert Page Here, with Paste Page Here before it while a diagram's page is held.
  A page put in is blank and named as draw.io names one, the first `Page-N` from the page count on that no page has.
  A page pasted is the one copied, from this diagram or another, with a page id of its own and every cell renumbered, as draw.io's Duplicate Page makes one, and keeps its name without draw.io's "Copy of", since a draw.io file may hold a name twice (user decision 2026-11-09).
  A thumbnail is its page in the canvas's colours, painted when it first comes on screen and again only once an edit has changed it, and its corners are rounded as a PDF thumbnail's are.
- A page edit is one undo step: the reader lands on a page put in, and otherwise stays on the page they were reading, wherever it went, or the one that took its place, Undo and Redo included, and the pane's Back and Forward places follow the pages.
  A note names a diagram's page by its name, so no link changes with one.
- A shape's link (draw.io's `link`) shows where it leads while Ctrl is held over the shape, as a PDF's does, in a popover of the page's thumbnail and name or the address, and a click on that popover follows it, the popover waiting 400 ms for the pointer on its way over.
  The popover stays inside the pane as a PDF's does, and its thumbnail is cut to the room the pane has as a PDF's band is, so a tall page's popover never runs past a short pane's foot, while one narrower than its caption keeps its own size, centred above it (user decisions 2026-11-15).
  A click on a presented page follows it too, while editing a click on the shape edits as on any other, Ctrl+click and Ctrl+drag included (user decision 2026-11-13).
  A page of the diagram, which draw.io names `data:page/id,…`, is gone to as a jump Back returns from, an address is opened as a PDF's link to the web is, and draw.io's other `data:` links go nowhere.
  A file in the vault, named by its path from the diagram's folder or by a `file:` address, opens as a note's link to it does, while the system opens one outside the vault, except on a remote vault, whose paths name no file on this machine, so such a link says it is not in the vault.
- Group puts the selected cells that share the first one's parent, two at least, into a transparent `group` cell sized to them and in front of its siblings, as draw.io's does; they stay where they are, and the group is selected.
  A group that draws nothing of its own keeps to what it holds (user decision 2026-11-17), so a shape put in, pasted in, moved, resized or deleted fits it round its shapes again in the same undo step, growing or shrinking, and the groups round it in turn.
  Its corner moves with the shapes and their offsets change to match, so nothing moves on the page, and the last shape deleted takes the group away, as draw.io's delete does.
  A container or any other shape that draws itself only grows right and down to hold a shape, as draw.io grows a parent a cell is added to or resized in (`mxGraph.extendParent`), though draw.io's does not grow one on a move.
  A group with `transparentBounds=1` is framed round what it holds, grown by its `groupPadding`, and moved by moving what it holds, its own geometry staying 0,0,0,0 as draw.io keeps it, so it carries no handles or ring.
  A swimlane or any other shape drawn with `transparentBounds=1`, as draw.io's layout containers are, is drawn and met by arrows round what it holds the same way, a swimlane's title bar and a footer counted on the sides draw.io puts them (`Graph.getTransparentBounds`).
  A shape placed on such a group by shares of it (`relative=1`), as a port is, takes its shares of the size of what the group holds but counts them from the group's own corner, as draw.io's view places it.
  Resizing a shape that holds others, by its handles or the Properties pane's Size, scales what it holds with it as draw.io's does (`Graph.isRecursiveVertexResize`), each shape's place and size, a line's points and what each shape holds in turn, unless it is a swimlane, is laid out by a `childLayout` or says `recursiveResize=0`, and with Alt it is resized alone.
  Ungroup hands a group's cells to its parent, in front, and removes the group when it has no fill, line or picture of its own, keeping it as a shape otherwise.
- The clipboard is draw.io's: Copy writes the selection as the `<mxGraphModel>` XML draw.io's own Copy writes, as text, the topmost cells with all under them, an arrow whose shape stayed behind let go of it where it is drawn; Cut does the same and removes them, the arrows on them let go.
  Paste takes a diagram back in any form draw.io leaves one — a model, a page or a file, URI-encoded or escaped in HTML — onto the current layer with fresh ids and selected, a file's other pages coming as pages of their own, the same one again a grid step further each time (and the first paste after a copy one step off it), or each on what it copies with Offset Copies off in Preferences (user decision 2026-11-25); plain text becomes a text cell at the top-left of the view, and a picture an embedded image as Add Image makes.
  Formatted text another application copied keeps what a label can show of it (bold, italic, underline, bullets and lines), both on the canvas, where a diagram in its text still wins, and in the label editor.
  A copy that marks none of those, or holds a table or code, whose cells and lines a label would run together, goes in as its plain text.
  Paste as Plain Text (`Ctrl+Shift+V`) puts the clipboard's text in a text cell as it is, a diagram in it too, and in a label being edited it pastes as in a note.
- A right-click opens the canvas's own menu, as a PDF page's does: the cell under the pointer is selected first unless it is already, and empty page lets the selection go (draw.io's).
  It offers Cut, Copy, Paste, Duplicate and Delete; Copy Position and Copy Size for one shape and Copy Style for one cell, which copy its place, its size and its style as the Properties pane's Position, Size and Style groups do; Group for more than one cell and Ungroup for a group; Reverse Arrow for arrows alone, and Add Waypoint or Remove Waypoint and Clear Waypoints where an arrow takes them, as above; Bring to Front and Send to Back, with Bring Forward and Send Backward for one cell as draw.io's menu has them; and Edit Label for one cell — with nothing selected, Paste alone.
  There is one clipboard, so the menu offers the paste for what it holds: Paste Position or Paste Size for a position or a size, onto the shapes selected that can take it, Paste Style for a style, onto the selection, and Paste for anything else; over nothing selected with nothing it can paste, no menu opens (user decisions 2026-11-10 and 2026-11-22).
- Every change is one undo step, saved a second after the last through the etag-gated save.
  A change on disk under unsaved edits raises a banner whose Resolve… asks Reload or Overwrite: there is no comparison of two diagrams to offer.
- A file is read whole with all its pages kept, so the file as a whole is bounded and not each page, its compressed pages inflating to 64 MiB together and its XML and theirs holding a million elements (2026-11-18).
  A file past either opens on Not a Diagram with the reason, and the index then finds it by its name alone.
  The stencils packed into a file's styles have one such budget of their own, each charged once when a drawing of the file first meets it, and one past it is drawn as the dashed box a shape not yet ported is, so that a file can spend no other file's (user decision 2026-11-19).

### Notebook

- A Jupyter (`.ipynb`) or marimo notebook in a tab of cells, VS Code's notebook editor (user decision 2026-10-19), its kernel an ipykernel where the vault is (user decision 2026-10-20), or another language's kernelspec (Running): a code cell is a code tab's view in the notebook's language, with its execution count beside it and its stored outputs under it; a markdown cell is a note's styled text, always editable, its attachments under it.
  A markdown cell has no execution count: its text starts where a code cell's code does, and its heading markers hang out into the room the count leaves, as a note's hang into its page margin (user decision 2026-10-22).
- **A notebook's preview is a tab of its own**, as a note's is (Preview, user decision 2026-11-13): Toggle Preview (`Ctrl+M`) opens it beside the notebook and goes back, and it is the notebook read only, each markdown cell rendered as a note's preview renders it, in the Preview Font, and each code cell read only with its outputs, a markdown output (`display(Markdown(…))`) rendered as a markdown cell is, no cell buttons or strips that add cells.
  It runs nothing and saves nothing, the Code pane's kernel strip put away while it is in front (user decision 2026-11-13), the notebook's own tab being where it runs, and it follows the notebook's edits and outputs wherever it is, a cell its kernel has yet to finish counting `[*]` there too, and the notebook's caret while the notebook is on screen, once the caret has moved, so outputs coming in leave it where it is read.
  It reads with the reading keys on its column, Space and Page Down a page on, Shift+Space and Page Up one back, the arrows a step, Home and End to either end, and a click selects a cell without giving it the keyboard.
  Its find matches what shows, a rendered cell's text as rendered, and an Outline row scrolls it rather than moving the notebook's caret.
  A rendered cell is built as it comes within a screen of the view, its source holding its place until its page is in, and a link to a heading (`#Part`) goes to that heading in whichever cell has it.
  The cells are one column in one scroller; a cell's editor and its outputs are built as the cell comes within a screen of the view, its text wrapped as its editor will wrap it, a heading at its size, and a blank as tall as the outputs will be at the column's width holding their places until then, and a new editor held at its text's height until it has laid its lines out that far, one built before its cell was ever laid out, as the keyboard given to a cell as the notebook opens builds it, from the cell's first width on, so the scroll's range keeps still as they are built, and what shows stays still while the cells above it change height (user decision 2026-10-20); a cell scrolled to — a match, a heading, a search hit — stays where it lands while the cells around it are built.
- An output shows in the first form a widget draws: a PNG, JPEG or SVG picture at its own size up to a column's width, recoloured as an image is (Image); a plain HTML table, a pandas or polars frame's, as a grid; markdown as a note's text; LaTeX typeset as a diagram's formula is, its source where it does not parse; JSON and text in monospace, ANSI colours from the terminal's palette and a progress bar's carriage returns played out, stderr and a traceback tinted.
  A line holding a run of more than 1,000 characters with nowhere to break it wraps between any two characters, as in a text tab (Typography).
  A text output past 16 KiB shows its newest lines under a line saying how much is above them, whose Show All lays out the rest, as VS Code truncates a long output, and Copy Output still takes all of it (user decision 2026-12-13).
  Show All lays it out from the top down, 16 KiB a frame, so the window keeps drawing while a megabyte of long lines comes in, over 4–6 s of frames of 0.15 s at most where it took one frame of 1.3–1.7 s, the drill drawing with cairo (2026-12-15).
  What only a script draws — an interactive plot, a widget — says what it was.
  A right-click on an output offers Copy Output for that output alone (user decision 2026-10-28): a picture goes to the clipboard as an image, as its data is rather than recoloured, and so does a picture a markdown cell carries; anything else goes as the text it shows without its colours, a table as its own plain text, pandas' or polars', else its cells a tab apart; what only a script draws has nothing to copy. Over text the item joins the menu GTK gives it, whose Copy takes the selection, so a right-click has one menu.
  The notebook's zoom scales its pictures, formulas and tables as it scales its text, a picture still no wider than its cell and an SVG drawn again at the zoom (user decision 2026-10-24).
- A click or the keyboard in a cell selects it, outlined in the accent while the keyboard is in it: the keyboard going elsewhere, to the sidebar or another pane, takes the outline but leaves the selection, which the cell commands act on and the keyboard comes back to; a click in the notebook outside every cell, between, beside or below them, selects none, the keyboard leaving the cell; and a press on a cell's buttons gives the cell the keyboard, the buttons and their menu keeping none of it.
  The cell buttons stand in a column beside the top of the cell under the pointer, else the selected one, in a rail right of it that every cell keeps, so they cover nothing and nothing moves as they go, past a cell shorter than the column on over the empty rails below it (user decision 2026-10-24), Run Cell beside a code cell of a notebook that runs — Stop in its place while the kernel runs that cell, which interrupts it, and greyed while it waits (user decision 2026-10-27) — Move Cell Up, Move Cell Down, Delete Cell and a More menu with the rest, each a sidebar button's size; and the strip under each cell, and over the first, adds a code or a markdown cell there while the pointer is in it, its buttons a sidebar button's size too.
  The buttons fade in beside each cell they come to and out where they stood once neither the pointer nor the selection is on a cell, taking no click as they go; a strip fades in as the pointer comes into it (Motion).
  Down on a cell's last screen row goes on into the next cell, and Up on its first back.
  The view follows the caret, no further than to keep it a margin inside, and never moves for a click.
- One history per notebook holds both what is typed in its cells and what is done to the cells — added, deleted, moved, converted, split, joined — so Undo walks back through both in the order they happened, typing a word at a time (user decision 2026-10-19).
- Changing a marimo cell between markdown and code wraps its text in `mo.md(r"""…""")` or takes it out, as marimo does (user decision 2026-10-20); an `.ipynb` cell keeps its text.
- A notebook saves as a diagram does: a second after the last change, through the etag-gated save, a change on disk under unsaved edits asking Reload or Overwrite.
- Search, the find bar and the Outline are the other tabs' (Sidebar, Find bar): the cells' sources are what is found, the markdown cells' headings are the Outline, and a search hit or a heading opens on its cell.
- Print… and Export as PDF… put the notebook on its own paper as a note's is (Preview, user decision 2026-12-07), unsaved edits and all, its sheet written from core's `Notebook::page`.
  A markdown cell is rendered as a note, its `attachment:` pictures in place, and a code cell's source is a code block in the notebook's language with each output under it in the form the tab shows it.
  A picture is drawn at its own size up to the text's width and never recoloured, an SVG as vectors, a data frame is a table rebuilt from its cells with a merged header's text in the first cell it spans, markdown is rendered as a markdown cell is and LaTeX as the formula its delimiters make, a display or one in the line.
  JSON and text are monospace with no box around them, in the light terminal palette's colours whatever the theme, stderr and a traceback tinted, and a long one is cut between pages wherever two lines stay on either side, while what only a script draws is the dimmed line saying what it was.
  Paper leaves out the execution counts, a raw cell and the box of a code cell with no source, so a cell with neither source nor outputs leaves nothing, and the PDF is named and titled after the notebook (`analysis.pdf`), its outline the markdown cells' headings.
- Export as HTML… and Open in Browser put the notebook on one self-contained HTML page as a note's is (Preview), unsaved edits and all, through core's `Notebook::to_html_file`: a markdown cell rendered as a note, its `attachment:` pictures in place; a code cell's source as a code block beside its `[n]`; a raw cell as preformatted text; each output in the form the tab shows it, a picture as its file is (never recoloured), a data frame as a table rebuilt from its cells, LaTeX as MathML, JSON and text in monospace in the light terminal palette's colours whatever the theme, stderr and a traceback tinted, and what only a script draws as the line saying what it was.
  Export as HTML… names the file after the notebook (`analysis.html`).
- A code cell is answered by the notebook's language server as a code tab is: diagnostics underlined with their messages at the line ends, hover, completion, signature help, the code tab's keys (a bracket closed, a new line indented), and Go to Definition, Ctrl+click too, which lands in another cell or another file. Quick Fix lists the server's fixes there too, but applies only one whose edits stay inside the cell, and refuses the rest with a toast (user decision 2026-10-22). Folding, the Outline's symbols, References and ghost text are a code tab's only.
- Every cell edits as a text tab does (user decision 2026-10-22): the editing chords (Keyboard › Editing) act on the selected cell, a column of carets staying in its cell; the selection's other occurrences are painted in every cell, the notebook being one document; Ctrl+X and Ctrl+C with nothing selected take the line. A markdown cell is spell checked as a note is, links a URL pasted over its selection, takes formatted text pasted or dropped as its Markdown, and follows a link with Ctrl+click as a note does, though its links are not indexed; an image pasted into it is not filed as a note's attachment.
  It completes and takes ghost text as a note does too (user decision 2026-11-03), the notebook's markdown cells read as one note, so `[[#` offers the headings of every markdown cell, which Ctrl+click reaches, and `](` the paths from the notebook's folder.
  Its hover and its hints are a note's as well, so a link nothing answers to carries the hint, whose Quick Fix creates the note, and a hover over a link shows the note it reaches.
- **Running**: a Jupyter notebook in a vault runs on an ipykernel in the Python selected for the vault (Debugger), started by its first run, its working directory the notebook's folder, as Jupyter's and VS Code's is; it is the tab's until Shut Down Kernel, the tab closing or the vault closing, and a notebook whose kernel runs does not move to another window, as a running shell does not.
  The Python Environment dropdown, over the Code pane's strips (Code), lists the virtual environments found in the vault, the configured interpreter and `python3`, asked afresh each time it opens, the chosen one checked; one choice is kept per vault across launches for notebooks, Python debugging and Python language analysis. Changing it updates language analysis immediately; a running kernel or debug session keeps its interpreter until restarted. A project's Pyright virtual-environment settings take precedence for analysis and the dropdown names the overriding file.
  Only a notebook's kernel needs ipykernel, so an environment without it is listed all the same, and a kernel started in one says that ipykernel is not installed there.
- A notebook in another language — its `language_info.name`, else `kernelspec.language`, R or Julia say — runs on a kernelspec of that language found where the vault is (user decision 2026-10-27): the one the reader picked in the Kernel dropdown that stands in the Python Environment's place (Code), else the one its `metadata.kernelspec` names, else the first of its language; its `argv` run with the connection file in place of `{connection_file}` and its folder in place of `{resource_dir}`, its `env` set, its display name the kernel's.
  The pick is the vault's session's, per notebook, and never written into the notebook, whose metadata stays as it was; the debugger and the Python analysis stay Python's, so such a notebook has neither.
  Kernelspecs are read as jupyter_core reads them, `kernels/<name>/kernel.json` in each of `JUPYTER_PATH`, the user's data folder (`$JUPYTER_DATA_DIR`, else `$XDG_DATA_HOME/jupyter`), the vault's virtual environments' `share/jupyter`, then `/usr/local/share/jupyter` and `/usr/share/jupyter`, the first of a name winning and one that does not read skipped; a remote vault's are the host's, read by `serve` in its ssh session's environment, and the Flatpak's the user's and the host's `/usr` under `/run/host/usr`, run on the host as a Python kernel is.
  Run refuses such a notebook while no kernelspec of its language is found, looked for afresh each time a kernel starts, and its toast names the kernel the notebook asks for ("This notebook asks for the ir kernel, which is not installed"), so ipykernel never runs another language's code.
  A kernel starts on the `ipc` transport, as ipykernel does (user decision 2026-10-27): one that takes only `tcp` is never reached, and its start says so once its minute is up.
- Run Cell runs the selected cell, Run Cell and Advance then selects the next, adding a code cell after the last, and Run All runs every code cell in order: the kernel takes them in turn, and an error stops the rest, which keep what they had. A cell with no code is not run.
- A cell waiting or running counts `[*]`; the outputs of its last run stay as it starts, dimmed over the fade's 250 ms, to be held against the new ones, until its first new output takes their place, and go at its end if none comes, an interrupt or the kernel ending included (user decision 2026-10-24); the new ones come in under it, a stream's text running on as it grows, drawn once per turn of the window's event pump, and it counts `[n]` when done.
  Each new output fades in (user decision 2026-10-28; Motion): a stream, a picture once it is decoded, an error, a display, and every output of a rerun or after a `clear_output(wait=True)`, even one that says what the one before it said; more text on a stream and an updated display do not fade again, nor do outputs drawn as their cell comes into view.
- A cell keeps what a notebook keeps of a kernel's output, bounded where the kernel runs, so that a flood neither fills the window's memory nor makes a file too large to open again (user decision 2026-11-06).
  Its stream text comes at most every 100 ms and at most a mebibyte a second, carriage returns played out, and a line past 10,000 characters is cut with a marker saying how many were left out.
  Over a remote vault's link that falls behind, a run's news waits on the host and its stream text comes as one change once the link has caught up, leaving out what a later clear or display update would replace.
  A stream past 1 MiB keeps its first 256 KiB and its newest 768 KiB, which move on as it grows, with a line such as "… 581 MiB (612345 lines) left out …" between them.
  A display or a result past 8 MiB becomes a line saying so, and past 500 outputs a cell counts the rest in one line at its end, its result and its error always kept.
  Save writes what the cell shows, and a notebook that would still pass Preferences → File Size Limit, which it opens again within, gives up its largest outputs for such a line, those of runs first, while one opened anyway or with no limit keeps them all (user decision 2026-11-25).
- `input()` asks under its cell: an entry with the prompt before it, fading in, a password's characters hidden, Return answering; in the notebook in front it takes the keyboard and is brought into view.
- Interrupt Kernel sends the kernel's process group SIGINT, as Jupyter does, or an `interrupt_request` on its control channel for a kernelspec whose `interrupt_mode` is `message`, and ipykernel drops the runs waiting behind the one it stops; Restart Kernel ends it and starts another, the cells keeping their outputs and counts; Shut Down Kernel ends it, and the next run starts a new one.
  An interrupt that lands in a `print` can leave ipykernel 7.4 sending no output at all, so a cell whose run ends muted (Kernel client) says under its outputs, dimmed as the line over a long output is, that the kernel stopped sending output, with Restart Kernel beside it, and so does each cell run after it.
  Nothing restarts on its own, so the kernel keeps its variables until the reader decides, and the lines go once it ends or a run's output starts coming again (user decision 2026-12-15).
  Stop, on the kernel's strip and a running cell's buttons, is Interrupt Kernel, which keeps what the kernel holds, and Shut Down Kernel while the kernel starts (user decision 2026-10-27): stopping only the runs waiting is not offered, as the kernel holds them once sent and Jupyter takes none back.
- **Debugging** a Python notebook's code cell happens in the notebook's own kernel, as VS Code's Debug Cell does it (user decisions 2026-11-19).
  Debug Cell, on the cell's More menu and the kernel's strip, and Start Debugging (`Ctrl+F5`) while the notebook is in front, runs the selected cell with the window's debugger attached to the kernel, which it starts first if need be, and lets go once the run is done, so the kernel and what it holds live on.
  Every code cell of a notebook that can be debugged has a code tab's marks column, and its markdown cells' text moves by the column's width so the cells' text lines up.
  A click in the column, or Toggle Breakpoint at the cell's caret, puts a breakpoint on that line.
  The kernel names each cell's file by the code the cell last ran (ipykernel's `dumpCell`), so a breakpoint stops in a function a cell defined when another cell calls it, and a cell edited since it ran keeps its old code's stops until it runs again.
  A stop brings the notebook to the front of its pane with the caret and the keyboard on the paused line of its cell, which is marked as a file's is, and Call Stack names a cell's call by the notebook and the cell's place, as in `run.ipynb cell 2:3`.
  Debug Cell is refused while the kernel runs or waits for cells ("Cannot debug the cell: the kernel is busy"), and Run Cell and Run All wait for a debugged cell's end and then run undebugged.
  Stop Debugging and Interrupt Kernel let the debugger go before they interrupt the kernel, so the cell ends with `KeyboardInterrupt` and the kernel keeps what it holds, because a SIGINT while debugpy holds a cell at a breakpoint leaves the kernel answering nothing (measured 2026-11-19).
  The exception switches are a file's, but Uncaught never stops a cell, because IPython catches what a cell raises, and User Uncaught does (measured on ipykernel 6.31 and 7.4, 2026-11-19).
  The kernel's Python needs debugpy, which ipykernel 6 and later install, and a missing one is named ("Cannot debug the cell: debugpy is not installed in .venv/bin/python"), and marimo's notebooks and other languages' are not debugged.
- Every ipykernel starts with `-Xfrozen_modules=off`, as ipykernel's own kernelspec starts it, so debugpy can stop in the standard library's frozen modules, at no measurable cost to its start (0.66 s against 0.67 s, the median of ten starts each, 2026-11-19).
- A run is not an edit: it costs no undo step, marks the notebook changed and saves with it (user decision 2026-10-20), its cells' outputs and counts written as nbformat writes them and the notebook's metadata left as it was.
  Clear Outputs and Clear All Outputs are edits, which Undo walks back.
- A kernel that ends on its own says so ("The kernel ended: <why>", its last words), and a link that drops ends it in the window; the cells it ran or held keep what they had.
- A marimo notebook is not run — its cells are a reactive program marimo runs itself — nor a notebook outside a vault, nor a presented one: the run commands say why.
- In the Flatpak a local vault's kernel is the host's, through `flatpak-spawn --host --watch-bus` with the user's login `PATH` as a language server's (Language servers), as a shell is; its sockets are in `$XDG_RUNTIME_DIR/app/<id>`, the one folder the sandbox and the host share, and a venv's `python`, a link into the host's `/usr`, is found by its link.
- A file that does not read as a notebook opens as text, its banner saying why; Open as Text on a notebook's tab menu shows its file as text, and Open as Notebook there shows it as a notebook again (Tabs).

### Graph

- **The graph is a tab of its own** (user decision 2026-11-21), one a window, titled Graph and led by `links-graph-symbolic`, on a canvas of ours drawn with GSK rather than the diagram's.
  Show Graph opens it right of the tab in front, in that pane, as Toggle Preview opens a preview, and from the graph it goes back to the file in front.
- **It opens on the whole vault**, one node a file, fitted to the canvas and with the file in front in the accent, whatever the last graph showed (user decision 2026-11-24).
  Unchecking Show Whole Vault makes the graph local, the file in front at that moment and every file that file links to or is linked from (user decision 2026-11-21).
  The file in front is the active pane's tab, or with the graph in front the most recently used tab of the window that is a vault file, a preview tab's note and a terminal editor's file among them.
  Without one the whole vault still shows, and a local graph says so on a status page whose one button is Show Whole Vault.
  The loading page comes up only once the vault's answer has taken 300 ms, a new tab blank and a graph started again kept as it was until then, which is longer than a file's open waits since the whole vault's answer takes up to about 220 ms (Loading).
- **A click on a node opens its file beside the graph, and in a local graph adds that file's neighbours**, so the graph grows as it is read (user decision 2026-11-21).
  The file opens as the preview of the most recently used other pane, so clicking down the graph leaves one tab there, and in a window of one pane it splits a pane off to the graph's right.
  A file open in another pane already comes to the front there, and one open behind the graph moves over to it.
  The keyboard stays on the graph as it stays in the Files tree, and a double-click keeps the tab and gives it the keyboard, as a double-click on a tree row does.
  A click on a tag adds the files carrying it.
  Reset Graph takes it back to the whole vault as Show Graph opens it, and Show Graph over a file a local graph does not hold starts it again around that file, while the whole vault's graph is only brought to the front.
- A link to a note that is not written yet is a ghost, a ring with its name dimmed, and a click on it offers New File with the path typed in, as following the link does (user decision 2026-11-21).
  Tags, images and orphans stay out until Show Tags, Show Images or Show Orphans puts them in, an orphan being a file linked neither way and offered under Show Whole Vault alone.
  A code file's links are the files it imports, and an import that names no file in the vault is left out.
- **A node takes its kind's colour** from the hues a table's columns take (Colour), and the file in front takes the accent itself with a ring round it (user decision 2026-11-21).
  A note is drawn in the foreground, code, a PDF, a diagram, a notebook and an image each in one of the five hues after the accent, and a text file or a tag in the foreground at 60 %.
  Links are hairlines in the foreground at a fifth of its strength.
  Show Arrows, off at first, ends each link in a small head at the disc of the file it links to, pointing away from the file that links, sized with the zoom as the discs are, and a tag's link has none (user decision 2026-11-23).
- The pointer over a node lights it, its links and its neighbours, and dims the rest to 35 % (user decision 2026-11-22).
  The change crossfades over 150 ms, the names with the discs, and the lit node stays lit for 150 ms after the pointer leaves it, so moving from node to node goes straight from one neighbourhood to the next.
  With animations off nothing crossfades, and the lit node still stays lit for those 150 ms.
  While the pointer lights no node, the file in front is lit the same way but milder, the rest dimmed to 60 %, so the graph shows where the note being read sits, and the pointer takes over at once and hands back to it with the same crossfade (user decision 2026-11-22).
  When the file in front changes to a node off the canvas, as a tab picked in another pane makes it, a graph the reader has moved eases over to put that node in the middle, at once with animations off, while a fitted graph stays as it is.
  It does the same when the canvas narrows from under that node, as the pane a click splits off makes it, but not for a node the reader had moved off the canvas already.
  A pan, a zoom or a step of the find bar made while the graph eases over, after a wheel notch too, ends the ease where it has got to.
- Names are placed best first, the file in front, the node the keyboard is on and the lit node always, then the names already shown, so they stay while the nodes move, then the lit node's neighbours and then the rest by how many links each has (user decisions 2026-11-22).
  The pointer's light puts its node's neighbours ahead of the names already shown, so they show as soon as it lights them.
  A name whose box meets one already placed is left out, so how many show follows the zoom, and a pan alone changes none of them.
  Each sits on a soft rounded backdrop in the canvas's colour, so it reads over the discs and links beneath it without covering its own disc.
- **The layout is a live force layout** worked out off the main loop (user decision 2026-11-21), so the nodes settle as they are watched, a dragged node pulls its neighbours along and what a click adds slides out of the node clicked.
  A dragged node is held only while the pointer holds it, and settles back with the rest once let go, however long it was held.
  With animations off the settled layout shows at once, and a drag moves the one node until it is let go.
- **Spread sets how far apart the nodes settle**, one slider from half d3's spacing to three times it in quarter steps, marked at d3's own (user decision 2026-11-22).
  A link's length grows with it and the push between nodes with its square, so the layout keeps its shape and only the room between its nodes changes, and the nodes move to the new spacing as the slider moves.
- Dragging the background or with the middle button pans, and so do the wheel and the touchpad, while `Ctrl+scroll`, a pinch and the zoom chords zoom as over a diagram (Zoom).
  Until the reader pans or zooms, the graph is kept fitted as it settles, never past 100 %, and the readout says Fit as an image's does.
  `Ctrl+0` fits it again at once.
  A fit keeps on the canvas the names the graph would show with nothing lit, so a name right of a node near the right edge reaches the canvas's edge but not past it, as long as the graph keeps at least half the zoom its nodes alone would fit at, and past that the nodes keep to the left and those names are cut at the right (user decision 2026-11-25).
  Which names those are follows only the graph and the canvas, so the pointer, the keyboard and a change of the file in front leave a fitted graph as it is.
  A fitted graph is fitted again to a canvas of a new size, and one the reader moved keeps what was in its middle in the middle at its zoom, both before the canvas is drawn at that size (user decision 2026-11-25).
  Until the next picture is drawn the last one is moved and scaled, and one drawn for a view the reader moved reaches an eighth of the canvas past each edge, so the edges stay filled through a pan of that much and through a zoom step out from 90 % up, or from 50 % up round the middle.
  A picture of the settled graph at another zoom crossfades in over the scaled one, as a newly lit node's does, which softens the edges a larger step leaves empty for a moment.
- It follows the vault 300 ms after the last change, a note saved here or by another program and a file added, renamed or deleted, each node keeping its place, a renamed one too.
  Behind another tab it waits, and catches up once it is shown again.
- **The find bar filters the graph** by the Search pane's query, its text in the files and its qualifiers alike, and a query of text alone also finds a node whose name holds it, a tag's and a ghost's too (user decisions 2026-11-23, 2026-11-29).
  The vault answers it once a query, on its host for a remote vault, searching the graph's own files (Architecture, Graph).
  Every node the query does not answer is hidden with its links, the file in front too, and the layout settles the rest round one another while the view fits them, so a query nothing answers leaves the canvas empty.
  A hidden node keeps its place, so once the query is cleared or the bar closed the graph comes back round it, and the view from before the query is put back.
  A node the graph gains while the bar holds a query, by a click or a change in the vault, stays hidden until the query has answered for it.
- Its menu, a right-click anywhere on the canvas or the button in its top right corner, holds Show Whole Vault, Show Unresolved Links, Show Tags, Show Images, Show Orphans and Show Arrows as checks, then Reset Graph, each a palette command too (Keyboard, Graph).
  The button is a disc as opaque as the ring's (PDF), and its popover holds Spread above Reset Graph (user decision 2026-11-22).
  What it shows, its spread and its arrows are kept in the vault's session with the files a click grew it around, and a restored graph comes back around those once the session's tabs are back, or around the file in front if it was around none (user decision 2026-11-23).
  Only a restored graph comes back local, as a graph that Show Graph opens takes all but Show Whole Vault from the session.
- Like a shell or a comparison it is no file, so it stays in its window and is no recent file.
  While it is in front Info and Outline speak for the file in front as if its tab were, and an Outline row brings that tab to the front to show its place (user decision 2026-11-23).
- The status bar names it Graph and counts it, "42 files · 57 links".

### Comparison

- A side-by-side line diff, in a tab rather than a dialog: it is something to work beside, and git produces them by the dozen.
- One involving a file — the working tree against the index, a note changed under its buffer, a sync conflict copy — happens in the file's own tab: the editor is the editable side, a read-only companion styled the same sits beside it, and the diff is highlighting over both.
- A read-only side is read as the editor is (user decision 2026-11-03), in a file's tab and in a staged change's alike.
  Its caret moves, selects and copies with the editor's keys, a column of carets included, and the caret chords act in the column the keyboard is in, but nothing is typed into it.
  Both columns number their lines whatever Line Numbers says, so their gutters are equally wide.
- Rows are kept level by blank space, never filler text, and a line's number stays beside its text.
- Paired lines start on the row they share.
  A changed line shorter than its partner carries the difference as blank space under it, in its own tint, so a change reads as one block of equal height on both sides.
  The blank of a hunk that only adds or only deletes is left plain: the strip's band beside it narrows to the point the lines went in at or came out of.
- A strip between the columns joins them as a merge's do (Merge), one between each two: a band for every hunk, from the rows its lines take on the left to those they take on the right, straight where both cover the same rows and curving where one covers fewer, down to a point where a side has none.
  In a comparison of two it shades from the removed lines' red on the left into the added lines' green on the right.
  Each column gives up the same room for the strips, an outer one all of it to its one strip and a middle one half to either of its two, so the text of every column is equally wide: 22 px each of two, so their strip is 44 px and the divider wide, and a merge's 30 px a side and 15 px either side of the file, 45 px a strip.
  Either way there is room for a button in each half.
- Unchanged runs beyond three lines of context hide behind a "⋯ N unchanged lines" button, N being three or more: one or two lines stay shown, the button being as tall as they are.
  All of them on opening, the caret going to the first change, then all but the run holding the caret.
  A hidden line's end-of-line diagnostic message is left off (the gutter icon still says it is there), or a collapsed run's messages would stack on one row.
- Opening a run keeps the view where it was: the rows above stay, and the run opens downwards from its button's row, the one at the top of a file too.
- A run opened — from its button, by Go to Line or by a jump into it — stays open through the edits made in and around it: a line changed inside it leaves both halves shown, and the run is whole again once the line is changed back.
- Lines staged, unstaged or reverted, a hunk taken and a side read again leave every line shown or hidden as it was: the lines worked on stay where they are read, unchanged now, and the runs either side stay shut rather than join over them, to open whole around the caret or shut over what was just staged.
- Show All Unchanged Lines, a toggle with GitHub's unfold arrows in the title row beside Stop Comparing or Done (at the end of the right column's in a tab of two texts), opens every run while it is down, those an edit makes too; letting it go hides them all again, those opened one by one included, but for the run holding the caret.
  The caret's line stays where it is on screen, or, with the caret off it, the first change on screen, the runs above it opening upwards and shutting towards it, so the diff being read stays in view; with no change on screen, the line at the top of the view, and where letting go hides it, the nearest line still shown.
  It is the comparison's own, never saved: each comparison opens with it up, and it is hidden while there is no run to hide, its title row keeping its height.
- A new width — a divider dragged, the sidebar toggled, the window resized — keeps the line at the top of the view there: every line wraps again, and left to GTK each column keeps its own top line on the one scroll they share.
- What the comparison keeps in place while its rows are laid — the first hunk as it opens, the rows above a run opened, the line at the top across a new width, the line Show All Unchanged Lines keeps — gives way to the reader: a wheel turn, a page key, Ctrl+Home or Ctrl+End, or a press on a scrollbar ends the keeping, and the line the reader's scroll leaves at the top is held there instead until the rows are laid, GTK laying out the lines above moving it otherwise.
  Ctrl+Home and Ctrl+End hold the caret's line instead, where the scroll to it leaves it, so they end at the start or the end however the lines above are laid meanwhile.
  An arrow that takes the caret past the edge of the view is not the reader scrolling, and the comparison's own scrolls never end the keeping.
- The collapsed runs are the only folding while a comparison is up: the tab's shut folds open with it, nothing folds meanwhile (the chevrons go), and when it goes each fold shuts again whose header is still there unchanged, unless the caret is inside.
  GTK 4.22 lays a line where a fold ends inside or beside a collapsed run out as a blank row, and aborts when asked for a position in it.
- Typing re-diffs on each keystroke and moves no row that did not change.
  A line just edited or re-padded is measured in its own layout until GTK has laid it out again, its figure until then being the one from before, and a pass that re-pads has both columns laid out again in the same frame.
- Each column keeps its lines' heights from one relayout to the next, and a pass measures only the lines whose text, size-setting tags or page have changed since, or that are shown again (`diff::heights`; chosen 2026-10-10 over spreading a pass across idles).
  A side read again has only the lines that differ replaced, so the rest keep theirs.
  A column that no longer adds up to GTK's own layout is read again whole, which catches a change no signal told of.
  A pass measures and pads for half as long as reading the padding took, 50 ms at least, the rows within a page of the view first and those above them next, and leaves the rest to a pass at idle, a line not measured yet standing at one line's height meanwhile: what is on screen levels out at once and the rest over the next seconds, nothing holding long (Show All Unchanged Lines on 120,000 rows held 15 s; user decision 2026-10-10).
- The texts are diffed again only when one has changed; opening a run or Show All Unchanged Lines lays the diff it has.
  Past 64 KB of the two together, the diff after an edit is made on a worker: the rows stay as they were laid until it answers, a hunk's buttons doing nothing meanwhile, and one made of texts that changed while it was out is dropped.
  Word emphasis compares only the lines of a block laid beside each other for their words (user decision 2026-11-05).
  Two lines sharing at least half their words, spaces and punctuation left out, face each other on a row, the block's pairs together as alike as can be, and the lines between two pairs stand side by side in order with the longer side's rest beside blank space.
  So a line put in above edited ones stands alone and each edit faces its original, where pairing by position had put each edit beside the line after its original.
  A block of more than 50 lines each way is paired by position, and a diff made where the reader waits refines for 100 ms and leaves the pairs past that to a worker, laid again when it answers.
- A differing hunk carries Take and Keep Both at the top of its band in the strip, so a merge is a click or a keystroke into the note itself, and no button stands on a line: Take an arrow pointing at the editor, in Theirs' half of the strip, Keep Both (+) in the editor's.
  A band's buttons hold at the top of the text while the band is beside it and go once its bottom reaches them, never over the columns' title rows.
  A sync conflict and a changed-on-disk note keep the Keep Theirs / Keep Mine bar under the panes; Keep Mine on a changed-on-disk note writes against the version it showed.
  Keep Theirs on a sync conflict keeps the note it replaces as a conflict copy of its own, `-accent` and then `-accent-2` within one second, and is refused when the note changed after that copy was taken.
  The banner that asked drops its button while its comparison is on screen.
- A press on a button laid over the text is the button's alone: the caret and the keyboard stay where they were, as on a conflict block's band.
- A staged change or a commit compares two texts that are not files, in a transient tab of two read-only panes keyed by what it compares, so asking twice updates one tab.
  It opens as the pane's preview, a list of changed files otherwise stacking a tab per click, and is re-read when the Git pane refreshes, the line at the top of the view staying there.
- A commit's file also carries Show Changes, a toggle at the end of the right column's title row that is down as the tab opens and that the palette and the tab's menu run too, with no chord.
  Letting it go shows the file as the commit left it, alone and as its own tab would show it with the Column Width and Line Numbers preferences, from the line the right column had at its top.
  Pressing it again brings the comparison back as it was, and like Show All Unchanged Lines it is never saved.
  A file the commit deleted has nothing to show alone and no toggle.
  A notebook is shown alone in the notebook viewer from its top, read only as its preview tab is, and as its text where it does not read as one.
- A diagram's comparison, from any Git row but a merge's, opens on its drawing, with the XML comparison one toggle away under Show Drawing, a toggle at the end of the title row that the palette runs too (user decision 2026-12-07).
  One canvas shows the new version, and Show Old Version beside it, or `o` on the canvas, flips it to the old one, keeping the zoom and the place as draw.io's Compare does.
  The new version marks what was added in green and what changed in amber, the old one what was removed in red and what changed in amber, each a frame and a light wash round a shape or a trace along an arrow, and a mark's tooltip names what changed.
  Only a cell's own changes are marked, so an arrow re-routed because a shape it joins moved and the shapes of a moved group stay plain, the group itself marked, while a shape brought forward or sent back is marked (`accent_drawio::diff`).
- The drawing's title row names the version shown and counts the page's added, removed and changed shapes and arrows, and its list of pages, where there are several, says the same of each, a page renamed, added or removed included.
  A line under it says what else changed about the page, its name, its settings or its layers, and how many changes are on hidden layers, which are counted but not marked.
  It opens on the first page with changes, and Page Up and Page Down go through the pages.
- Next Change and Previous Change, `n` and `p` on the canvas, go through the changes top to bottom and left to right, flipping to the version that holds each, then on to the next page with any and round at the end.
- A commit's diagram with Show Changes let go shows the commit's drawing alone and unmarked.
  A version that cannot be read, or is past the reader's limit, leaves the XML comparison shown, Show Drawing greyed and saying why.
  Pictures named by a path are drawn as each version's revision has them, read with `git show` on the machine the repository is on, and a working tree's from today's files.
  One missing at its revision is drawn as its box, as a missing file is.
  The XML comparison is built only once Show Drawing is let go, so a large diagram is not diffed as text for nothing.
- A comparison with git is part of the session (`Session::compared`): a note compared with the index comes back compared, a merge as a merge (Merge), and a staged change's, a commit's or a diagram's working tree's tab comes back in its place in its pane at once, on the loading page until git has answered (Loading), each read from git again.
  One that has nothing left to show comes back as the plain note, or not at all, without a word.
  A comparison with a conflict copy or with the disk comes back as the plain note: what it showed may be gone, and where a copy is still there its banner offers the comparison again.
- A selection in the working-tree comparison puts Stage Selected Lines and Revert Selected Lines on the view's menu, in a section of their own, and one in a staged comparison Unstage Selected Lines: exactly the changed rows the selection covers go in or out, a row with no line on the selection's side going with the line above it.
  Revert puts those rows back to the index's in the editor, the file's own tab, as one edit that Ctrl+Z takes back and that is saved as any edit is, so it asks nothing first; the staged comparison has no revert, its index not being the reader's text.
  Without a selection the entries are absent.
- Each hunk of the working-tree comparison carries Revert and Stage at the top of its band, where one with Theirs carries Take and Keep Both, each an arrow the way its lines go, in the half they come from: Revert pointing at the Working Tree from the Index half, Stage at the Index from the Working Tree half.
  Stage is Stage Selected Lines over exactly that hunk, and Revert puts the index's lines back in its place in the editor, the same one edit as Revert Selected Lines.
  Their tooltips say what they do, and are their accessible descriptions.
  Stage Hunk, Revert Hunk, Take Hunk and Keep Both Versions from the palette act on the hunk holding the caret, or the deletion just above its line.
- The working-tree comparison ends with Done, a text button in the accent colour where another comparison has Stop Comparing, at the end of the Working Tree's title row (user decision 2026-11-09).
  An edit there is saved a second after the last key as any edit is, and Done saves it at once and stops comparing, staging nothing, so the edits read as confirmed where a bare close button read as dropping them.
  A comparison that asks something under its columns, Keep Theirs or Keep Mine, keeps Stop Comparing, which leaves the question unanswered.
  Done fades with the other title-row buttons while the reader types and comes back with the chrome (Chrome auto-hide), and it has no palette entry, as Stop Comparing has none, Escape stopping either comparison.
- Every comparison follows the document zoom, page margins included.
  A read-only side beside the editor takes the editor's page whatever moves it: its heading markers hang in the same margin, and a tab is as wide as the Indent Width makes it there.
- The sticky block title stays off while a comparison is up: the other side has none, and one over the editor's first row alone puts the two first rows out of level.

### Merge

- A file git left unmerged opens from its Merge Conflicts row as a merge in its own tab: three columns on one scroll, the current side on the left, the file in the middle as the editor, the incoming side on the right, the rows kept level as a comparison keeps them (`diff::align3`, `diff::columns`).
- The middle column is the result: the working-tree file with git's markers, edited and saved as any note, so a merge left half done is still the file git has, and what a terminal or another editor sees.
- Each side column's title is its choice of git's stages — Current, Base, Incoming, named by the markers' labels, `HEAD` and the branch, which a rebase swaps — and its lines are tinted where they differ from the file, in the tint of the stage it shows, and all through a block still unresolved, so the conflict reads across the three columns until it is taken.
  The middle column keeps the conflict blocks' own tints.
- A comparison's strip (Comparison) between each side column and the file joins them as Meld does: a band in the side's tint for every run of rows where the two differ, from the rows the side has lines in to those the file has.
  Drawn from the rows as laid, again on every scroll and relayout.
  A strip has a fixed width and straddles its divider, each column giving up the same share of room for the two, so the three columns' text is equally wide wherever the dividers stand evenly.
- Each block has a band of its own in both strips, and its buttons sit at the top of its band as a hunk's do in a comparison, each an arrow the way the lines go, in the half they come from: in the left strip an arrow from the left column's half takes the side that column shows and + in the file's half takes both, in the right strip an arrow from the right column's half takes the side it shows.
  Each is one undo step; a column showing the base has no arrow.
  Accept Current, Accept Incoming and Accept Both from the palette act on the block holding the caret.
- It opens with the unchanged runs hidden and the caret on the first block; the runs, Show All Unchanged Lines and a new width behave as in a comparison.
  Show All Unchanged Lines sits left of Mark Resolved, so nothing moves under the pointer as it hides (user decision 2026-11-13).
  Stop Merging, beside Mark Resolved, leaves it.
- Mark Resolved, a check in the middle column's title row and in the palette, writes the file as it stands and stages it.
  A file that could not be written is not staged, and one with blocks left asks first, their markers going into the commit as text.
  The view ends by itself once git no longer lists the file unmerged — Mark Resolved, Stage on its row, a `git add` in a terminal — and leaves the file in its tab.
- A merge is part of the session, as a comparison is, and comes back as one while git still lists the file unmerged; otherwise as the plain file, without a word.
- A conflict that is not two texts — a binary, or a side that deleted the file — opens as the plain file, and a toast says why.

### Language servers

- One client for every text tab: accent's own index answers for markdown (Architecture), and a real server (clangd, rust-analyzer, pyright, taplo, …) starts on demand for code and stops when its last document closes, so nothing runs for a file nobody has open.
- A notebook's code cells are one document to its server (Architecture, Notebooks); an edit a completion makes outside the cell being typed in, an auto-import, is left out (user decision 2026-10-20).
- **Completion** is a popup of our own at the caret, one provider behind it whatever the language: kind icon, the label with what was typed in bold, the server's detail, and beside the list the selected row's detail and documentation, resolved once the row has been looked at.
  Rows and documentation are set in the editor's font at the tab's zoom; a list of plain words drops the icons; eight rows show before it scrolls.
- It opens on the server's trigger characters, after one character of an identifier in code and two of a word in prose, and at once on `[[`, `#` and a link's `(` in a note.
  A character deleted opens it only where a trigger leads the caret, as `[[AB` does once the `C` of `[[ABC.pdf]]` is gone.
  It never takes the keyboard: typing goes into the text, the list helpers and brackets included, and narrows the rows by the fragment they complete up to the caret, read from each row's own start, those starting with it first, then the closer match, then the server's order, `cafe` finding `café`.
  The server is asked again where it said its list was cut short, once the text has changed, and at once whenever an answer lands typed past, narrowed meanwhile with its rows cut back to where it was asked: it read text holding some of that typing; a request typed past is cancelled at the server.
- **The popup stays while the caret moves inside the fragment** (user decision 2026-10-28), by an arrow, a click or a delete there, and goes once the caret leaves it, past its opening or its end or off its line; Up and Down still walk the rows.
  The rows are matched by the fragment up to the caret, and the one accepted replaces all of it, so `[[AB|.pdf]]` offers `ABCD.md` beside `ABC.pdf` and writes over the whole target.
  A caret gone back before where the answer was asked asks again, as VS Code does, since rows the provider left out for the longer text may match the shorter one.
  A note's is a link's text between `[[` and `]]`, a destination between `(` and `)`, a tag past its `#`, a front matter tag item, an org tag between its colons, and in a Lean file an abbreviation past its backslash, asked for in its middle too; a server's, a citation key or an identifier, runs from where its rows start as far past the caret as every row replaces (an `InsertReplaceEdit`'s `replace`, a `textEdit` past the caret), so one asked inside a word covers the rest of it.
- Accepting applies the server's own edit over what was typed since it answered, snippet stops and imports included, as one undo step, and waits on no server: a row is resolved as it is selected, which is when rust-analyzer sends an auto-import, and one accepted before that answer goes in as the server first sent it, what the resolve adds following when it lands, or once the walk of the row's snippet stops is over (GtkSourceView would take it for typing at the stop and drop the placeholder's selection), as an undo step of its own, unless the text before it has changed meanwhile — VS Code's rule.
  A server's commit character (the row's `commitCharacters`, or the server's `allCommitCharacters`) typed with a row selected accepts the row and is then typed after it, as in VS Code.
  Words stay out of a link or a tag being typed.
- In a note, `[[` offers notes and `![[` every file; both write a note by its stem and anything else by its whole name, or by its path where the name would resolve to another file first.
- **Files rank as Go to File ranks them** in `[[`, `![[` and a link's `(` (user decision 2026-11-09).
  The files the window used lately lead their tier, the latest first, and before anything is typed the files changed last follow them, so an empty `[[` lists what was just worked on.
  A file that appears in the vault while it is open counts as used from then on, whoever made it, so a citation's downloaded PDF, a pasted picture or a note a sync, a pull or an agent wrote is the first one offered (user decision 2026-11-17).
  The watcher reports it as added (`Event::FilesAdded`) and says whether it counts (`Event::FilesUsed`), and a move, an edit, a hidden file, a conflict copy or a file git ignores that is no note is none, nor is whatever the vault's opening walk finds, while a file deleted leaves the list.
  Nor are the files of a burst adding more than ten (`BULK_ADDED`), a checkout's, a sync's or a folder's copied in, so a bulk never pushes the files the reader used out of the fifty the window keeps (user decision 2026-11-17).
  A burst is every batch that adds files less than the watcher's debounce after the one before, as the debouncer hands a checkout over in parts, and its files count once it has ended, a debounce later.
  The note being written is never offered, here or in an org file's `[[`, since a link to itself is rarely wanted.
  The popup keeps the provider's order inside a path's tier, where a name starting with what was typed counts as the path starting with it.
- `[[` also offers the notes in the folders git ignores, after the indexed ones and marked ignored, and a link to one opens it with no dangling hint (Architecture, Gitignored folders).
- `[[` also offers a note only linked to so far, after the real ones, by its path from the vault root and marked not created, so a second link reaches the same file once it is written; and a note by each front matter alias, written `[[Note|alias]]` because a link resolves by the name of a path to the file alone.
  A file is offered by an alias's name too (Sidebar), written by that name as typed since a link reaches the file by it, unless it is the link the file's own row writes.
- `[[Note#` (or `[[#`, this note) offers the note's headings by their text, as Obsidian links them, and `[[Note#^` its block ids, each beside the first line of the block it marks.
  A block id is Obsidian's: `^id` ending a paragraph, a list item or a heading marks it, and on a line of its own it marks the list, quote, table or block it follows.
- A markdown link's destination, `[text](` or `![alt](`, offers every file by its percent-encoded path from the note's folder — how the index resolves it; the row reads the name, and what was typed, as the name reads or as the link spells it, matches anywhere in the vault.
  `[text](#` and `[text](Other.md#` offer headings by their GitHub slug, and block ids after `#^`; a link written with the heading text still resolves.
- `#` offers tags, at the start of a line only once a letter follows a single `#`: writing a heading must not open a list.
- In a Lean file a backslash opens Lean's abbreviations, from the window's own table (vscode-lean4's `abbreviations.json`, Apache-2.0, its NOTICE beside it) rather than the server, which has nothing to say after one: `\al` lists `\alpha  α` and the rest, the shortest name first; accepting writes the symbol, and `\norm` writes `‖‖` with the caret between.
  It needs no server, so it works before `lake serve` answers and puts nothing on an ssh link.
  The popup rather than VS Code's replace-as-you-type (user decision 2026-10-09): one completion mechanism, not a second input path.
- **Hover** is the server's markdown as Pango markup, then every diagnostic at that position, all four severities: a hint shows nowhere else.
  While a debugged program is paused, a hover over a name in a file its debugger runs leads with the name's value (Debugger).
- It is a popover of our own over the hovered word, as the completion is one, so libadwaita draws the two alike; GtkSourceView's own hover was a plain box no different from the text (user decision 2026-10-22).
  It keeps GtkSourceView's rules: asked once the pointer has rested half a second on a run of text between spaces, up while the pointer is on that run or in the popover, and gone on a key, a wheel over the text, the caret moving, the view losing focus, or the pointer leaving both.
- It is set in the editor's font at the tab's zoom, wraps at what fits between the hovered word, where its text starts, and the window's right edge (80 characters at most, 30 at least), and grows to half the window's height, scrolling past that: GTK fits a popover into the room beside the text by shrinking it, which cut a long note's preview off mid-line.
- Over a diagnostic the server has fixes for, a **Quick Fix…** button under the text, asked before the hover shows, puts the caret there and opens the menu `Alt+Return` opens (user decision 2026-10-22).
- **Signature help** is a popover over the caret's line, the active parameter in bold, taking no grab so the call goes on being typed.
- **Diagnostics** underline the text, mark the gutter and print errors and warnings at the ends of their lines, cut with an ellipsis to the room the text column leaves, and cut again as their line is typed on; the hover and the gutter icon carry the whole message.
  Between publishes they move with the text, messages included, so a line typed in above one takes it down with its line.
- The status bar counts them where a note counts words, and pressing the count takes the underlines, marks and line-end messages out of the text and back, the count and hover staying.
  Per tab, and not kept across a restart: a way past something in the way, not a preference.
- On a note they are accent's own: a hint on a link the index cannot resolve, and a warning with the converter's reason over each formula the preview shows as source, and one saying "Cannot read this definition" over an org file's `#+LATEX_HEADER:` definition that does not hold (user decision 2026-12-07) — a warning because pulldown-latex rejects some valid LaTeX.
  Quick Fix on such a link, and the hover's Quick Fix… over its hint, offer Create note, which opens New File with the link's path typed in, as following the link does: one place that creates a note, with its templates and its folder.
- **Quick Fix** lists what the server offers over the selection or at the caret, in a menu at the caret: its quick fixes first, the one it prefers on top, then its refactorings.
  Source actions (Organize Imports, Fix All) are **Source Action…**'s, which asks the server for them alone (`context.only`), as VS Code does, and lists them in the same menu.
  The diagnostics there go to the server as it published them but at the place the editor shows them, moved with the edits since, as VS Code sends them, which is how clangd finds its fixes (user decision 2026-11-06).
- Picking one applies its edit, resolved first where the server sent it without one, or runs its command (clangd's tweaks): each open document's part as one undo step, and files no tab holds written as a move's import updates are, gated on their etags, and named in a toast.
  An action with both has its edit made first and its command run after, as LSP orders them, the command's edits a second undo step.
  A fix may create a file, as rust-analyzer's Extract module to file does: it is written new with the fix's text in it, on a local or a remote vault alike, and where a file is there already the whole fix is refused before anything is written, unless the server said to write over it or to leave it.
  A fix that would rename or delete a file, or change one outside the vault, is refused, and so is one whose file was typed in while the server answered.
  There is no lightbulb (user decision 2026-10-22): asking at every caret move would wait on Lean's check and cross a remote link each time.
- **Outline** and the Info pane's **References** section are the sidebar's; **folding** is the gutter chevrons.
- **Checking**: while Lean checks a file, a bar in the change bars' column marks the lines it has still to check, as VS Code's Lean extension does, and shrinks as the check passes them until it is gone: `$/lean/fileProgress`'s ranges in progress, whole lines, those that touch made one.
  Lean checks declarations in parallel, so the bar is in pieces, each declaration in flight one, and the rest of the file below.
  It covers a line's whole cell, wrapped rows and a comparison's padding included, as a change bar does, and nothing for a hidden line.
  The column comes up with the first check, git or not, and stays, so the text does not move each time a check starts and ends.
- **Goals**: a proof assistant's server (`lake serve`, or `lean --server` set in the vault's config) answers `Vault::goals` in plain text — the goals of the tactic proof at a position from `$/lean/plainGoal`, the type expected there from `$/lean/plainTermGoal` — shown in the sidebar's Code pane.
  Plain text, not the `rendered` Markdown: the pane shows text, and the debugger moving in has no use for a Markdown renderer.
  Lean answers a position once its check has got that far (a short file importing Mathlib: 104 s cold, measured 2026-10-09), so a request still out at the client's 10 s fails and is asked again when `Event::Checking` says the check is done.
- A file whose server is not installed says so once — a toast on Go to Definition, a sentence in the Outline pane — and everything else keeps working.
- A file on a remote vault longer than one request to its host carries (Architecture) opens on no language layer, so it has no diagnostics or completion, and its tab says so once as it opens (user decision 2026-11-28), since a document goes to the host whole as it opens and again after an edit the host refused.
  A notebook's cells are held to the same line as they open, and a text that grows past it while open, a tab's or a notebook's, drops its document there and says so the same way, staying without one until it is opened again.
- A Go to Definition whose request fails says why ("Cannot go to the definition: …"), a host that stopped answering included; "No definition found" is a server that answered with nothing.
- **A dependency**: a definition or a reference outside the vault — a crate in `~/.cargo/registry`, the toolchain's standard library, site-packages, a system header — opens as a tab from outside the vault that the server whose answer named the file answers for, as in VS Code: hover, Go to Definition again, References and the Outline.
  It joins that server's session by the file's URI, starts none, holds the session while it is open and closes its document there with the tab.
  An installed one — under cargo's registry or git checkouts, rustup's toolchains, a `site-packages`, `dist-packages` or `node_modules` folder, or `/usr`, one list (`accent_core::path::managed`) — is read-only behind a banner, "This file belongs to an installed package and is shown read-only", with no button: it is its package manager's, not the vault's to edit.
  That goes by the path alone, so any tab from outside the vault there opens read-only at once, a restored one or one from Open File… included, before and without a server, and joins when a definition lands on it.
  Any other, a sibling crate a path dependency names, joins all the same and stays editable (user decisions 2026-10-13).
  A file from outside the vault no running server named is a tab like any other from there, and joins once a definition lands on it again (a restored tab, say).
  On a remote vault, a dependency named by a host language session has its own host-file tab key, distinct from a loose file at the same path on this machine. The host reads its absolute path only while that session names it; the tab is read-only and has no local file monitor. Such tabs are not restored after a restart, when no session has named them yet. Other loose tabs still read this machine's disk.
  A file outside the vault that a shell's output names opens the same way once the host has found it there (Terminal).
- A C or C++ header goes to clangd as its language does: a `.h` as C (`languageId` `c`, GtkSourceView's own reading of the name), a `.hpp` as C++ — clangd takes the dialect from the compile command, so a C++ header named `.h` is read as C++ all the same.
- **Typst** is tinymist's, started with its PDF export on every save beside the main document (`exportPdf: onSave`, `$dir/$name`) and its compile status on (user decisions 2026-11-07), which it reads from the `workspace/didChangeConfiguration` sent after the handshake, never asking for them.
  It builds one document a session, so before a file is opened or saved it is told that file's main document by `tinymist.pinMain` where that changed, sent without waiting for its answer so it reaches tinymist first.
  The main document is the one pinned where it brings the file in, else the file including it, looked for in its folder and then each folder above it inside the root, nearest first, up to one nothing includes.
  Unpinned, a chapter's save exported the chapter alone, and its labels named nothing.
  Its outline holds the headings with their labels, `#let`s and loop variables inside, each heading spanning its title alone, so accent runs each to the next heading beside it, as the sticky title reads a section, and leaves out the `<anonymous>` row it gives a show rule's function.
- In the Flatpak a local vault's servers are the host's, as its kernels and shells are (user pick 2026-11-18), since the sandbox ships none.
  Each starts through `flatpak-spawn --host --watch-bus` in its session's root, a path the host shares under `--filesystem=host`, and is looked for on the host with one `command -v` off the main thread, never cached, so a server installed later is found at the next open.
  The start and the lookup both go by the user's own `PATH` (user decision 2026-11-19), which the login shell the user database names sets as a terminal tab's does (`-l -i`), so `~/.cargo/bin`, `~/.local/bin` and nvm's `bin` count where the session's environment lacks them.
  The host is asked for it once a run, off the main thread, and where the shell says nothing usable within 5 s the session's `PATH` stands.
  The program then starts through `env`, since flatpak-session-helper looks a program up on its own `PATH` and not on the one it is handed.
  Only what the Flatpak ships under `/app` stays inside the sandbox, which is the bundled ghost text alone.
  A host server is told no `processId`, because ours is the sandbox's and names another process on the host, which pyright's watch would take for our exit.
  Its session's `exit` ends it, and a dropped session's or a crashed accent's ends with the SIGINT flatpak-session-helper sends its group once `flatpak-spawn` is gone, so only a server that ignores SIGINT outlives a crash.
- Which server answers for which language is a table in the app, overridden in `config.toml` for every vault on this machine (`[lsp.servers]`) and per vault (`[vaults."<root>".lsp.servers]`), the vault's own winning key by key; a remote vault takes its own table alone, the host's servers being the host's.
  No preference, the answer being whether it is installed.
- **Ghost text** (Architecture) is the rest of the line as the vault has written it, in prose, painted dim after the caret; `Tab` accepts and `Esc` dismisses.
  It is offered only at the end of a line, with no selection and a single caret: mid-line it would paint over the text after the caret.
  It has a preference, Ghost Text, on by default: unlike a server it indexes the whole vault, seconds of CPU at a vault's first start, and keeps that index on disk at about five times the notes' size.
  Switching it off ends merl at once and takes every painted suggestion off the screen; switching it on starts it again as soon as a prose document is open, answering from the index it kept.
- A ghost session that exits is started again on the next suggestion asked for, the language server beside it untouched; after three starts in a minute the vault gives up on it until it is opened again or Ghost Text is switched on again, and says so once.
- The completion popup wins every contest with it: while the popup is up nothing is asked or painted, so `Tab` is the selected row when there is one and the suggestion when there is not.
- Nothing in the popup is selected until an arrow key picks a row, and until then `Return` and `Tab` are the editor's, as in VS Code and Obsidian: a list carries on or an item indents, and the popup goes.
  The exception is a Lean abbreviation typed out in full (`\to`), selected as the list opens so `Tab` writes `→` (user decision 2026-10-09): `Completion::preselect`, set only by the abbreviations — a server's own `preselect` is not read, as `Return` would stop meaning a new line in code.
- **A move asks the servers already running**, never one started for it, what it breaks in the code (`workspace/willRenameFiles`), before anything moves, a server reading the disk to answer.
  The files it names follow the notes in the one Update question; a moved Rust or TypeScript file no running server answered for is said to be unchecked. rust-analyzer answers only for a rename within one folder.

### Debugger

- Python is debugged through debugpy (`python3 -m debugpy.adapter`), whatever interpreter the program runs in: the program loads debugpy from the adapter's install, so an environment without debugpy debugs as well (measured 2026-10-17).
- The program runs in the Python chosen for the vault, or in the nearest `.venv` or `venv` above it inside the vault, else in `python3`.
- Its working directory, and the adapter's, is the nearest folder inside the vault holding `.git`, else the vault root: VS Code's workspace folder.
- Which adapter debugs which language is a table in the app, overridden in `config.toml` for every vault on this machine (`[debug.adapters]`) and per vault (`[vaults."<root>".debug.adapters]`), the vault's own winning key by key, as the language servers are; the interpreter likewise under `[debug] python` and `[vaults."<root>".debug] python`, a relative path holding a `/` read from the vault root and a bare name from `PATH`.
  A remote vault takes its own alone. No preference, the answer being whether it is installed.
- On a remote vault the adapter runs on the host beside `serve` and ends with it at the latest (Remote lifetime), and at once when the window closes, before `serve` waits on the calls still out: a console's evaluation runs the reader's code, which may never return; the session's news reaches the window as the vault's other events do, and a link that drops ends the session in the window.
- **Breakpoints** are a source mark per line in a Python tab: a click in the marks column, where the diagnostics' icons are, puts one on its line and a second click takes it off, and Toggle Breakpoint does the same at the caret.
  They move with the text as it is edited, and a reload from disk keeps them, and the paused line's mark, on their lines.
- A breakpoint may stop only where a condition holds or on the hits a count names (debugpy reads `5`, `>= 5`, `% 5`), or print a log message to the Debug Console, `{expressions}` evaluated, instead of stopping: VS Code's conditional breakpoints, hit counts and logpoints, set in its Breakpoints row (Code) and told to a running program at once.
  Taking a breakpoint off takes them with it.
- They are kept in the session per file, with what is set beside each line, never in the vault: a file closed and opened again, or the vault reopened, has them back; a file renamed or moved takes them along, and a file deleted takes them with it.
  A notebook's cells' breakpoints are kept under the notebook's path as lines of its code cells joined, the program the language server reads (user decision 2026-11-19), so they come back on the cells they were on and a program's session is never told them.
- A breakpoint is a foreground symbolic glyph, never red, one size whatever its kind, as VS Code's: a dot, a dot with `=` for a condition or a hit count, a diamond for a log message, and each as an outline for one the program has not bound, its tooltip saying what is set and why it is not bound where the program said.
  The dot takes its line's cell from a diagnostic's icon, which GtkSourceView would draw under it rather than hide; the line's message and underline stay.
- **Start Debugging** (`Ctrl+F5`) runs the Code pane's Python file — the one in front, else the last one in front (Code) — else the program last debugged in the window, which the window remembers for its life and never in the vault's session.
  With a Python notebook as the Code pane's tab it is Debug Cell, a session like a program's whose debugger is the kernel's own debugpy, reached through the kernel's control channel, so the strip, the sections, the Debug Console and the keys are the same and the vault's files' breakpoints hold in it too (Notebook).
  The vault's tabs with edits are written first, as VS Code's `debug.saveBeforeStart` does: the program runs what is on disk.
  One session at a time: a second Start says "Cannot start debugging: a program is already being debugged".
  The sidebar stays on the pane it shows, and hidden if it was: the session is in the Code pane, which its button in the switcher brings up (user decision 2026-10-18).
- **Run Without Debugging**, the strip's Play, runs the Code pane's Python file without the debugger (user decision 2026-11-22), in the interpreter and from the folder a session would run it in, both worked out where the vault is, once the vault's tabs with edits are written.
  It runs in the program's terminal (Terminal), which takes the last program's place as the next session's does, its breakpoints passed by and no session started, so the strip and the Debug Console stay as they were.
  It is not offered while a session runs, since its tab would end the program being debugged, and the Flatpak runs only a remote vault's program, as it debugs only one.
- **A stop brings the paused call's file to the front**, in the preview tab unless a tab has it already (Tabs), the caret on the line the paused line's mark shows: `go-next-symbolic` in the marks column and the warning's amber across the line.
  The arrow takes the line's cell from a breakpoint's dot or ring, which waits under it until the program moves on, and either from a diagnostic's icon: one drawn over another reads as neither.
  An open tab comes to the front of its own pane and the active pane stays; where the tab it covers had the keyboard, it takes it, as AdwTabView hands the keyboard to the page it selects (user decision 2026-10-17).
  Code outside the vault opens in a kept tab on a local vault, read-only where a package manager put it (Language servers); a remote vault's, and code the adapter holds no file of, open nothing, Call Stack still listing them.
- Continue and the steps go from the thread that stopped, and the mark, Call Stack and Variables go at once; Pause stops the first thread the adapter lists.
  A breakpoint toggled while the program runs tells it the file's breakpoints, all of them, and the marks move to where it holds them; the program runs the text it started with, so edits since are not its business.
  One toggled while it starts is told once it runs, the adapter's answer for the lines it was launched with leaving the marks be, and an answer that does not come leaves them as the reader set them.
- **Restart Debugging** is Stop, then Start with the same program once the session has ended: debugpy has no restart of its own.
  A notebook's cell (Notebook) is debugged again once its interrupted run has ended.
  **Stop Debugging** ends the program, then the adapter.
- The session's end — the program's, Stop's, or the vault's link dropping — takes Call Stack, Variables and the mark away, the strip offering Debug again over Breakpoints while the tab in front can be debugged and the pane otherwise staying only for goals; a ring is a dot again, for the next session to bind.
- A failure is a toast under one key, so the next takes its place: "Cannot start debugging: <why>", the why being the adapter's own last words where it exited before answering — Python's `No module named debugpy`, once — and "The debug session ended: <why>" for an adapter that died under a running program.
  What the adapter marks important is a toast as well, and all its output goes to the Debug Console.
- **The Debug Console** is a terminal tab (user decision 2026-10-17), not an editor: it has no file, and as a terminal it has the shells' palette, font, zoom, scrollback, menu and links.
  It opens with the program's tab, after it and behind it, the keyboard staying where it was; a new session clears it, and Debug Console, on the strip while a session runs, brings it to the front with the keyboard, or opens it in the active pane once closed.
- It says what is debugged ("Debugging demo.py"), prints the adapter's output and what the console's evaluations print — the program's own is its terminal's — and at the end says how the session ended ("Session ended (exit code 0)"), leaving no prompt.
  Its own words and the adapter's are the terminal's ink at 0.6 over its page, as a quote's are (SGR's dim is VTE's darker ink on a light page), stderr is the palette's red and what the adapter marks important bold.
  What it prints is text alone: escape sequences and control characters but newlines and tabs are dropped from output, answers and tracebacks, so nothing a program prints retitles the tab, moves the cursor out from under the prompt, or asks the terminal a question whose answer VTE would type at the prompt.
- Its `>>> ` prompt is Python's REPL in look, drawn by a line editor of the window's own: Left, Right, Home, End, Backspace, Delete, `Ctrl+A`, `Ctrl+U`, Up and Down through the lines sent before — kept for the window's life, a closed console's included — and `Ctrl+C` giving the line up; a paste sends each of its lines in turn, and a wide character takes two columns.
  A line wrapped over several rows is drawn again in place after the terminal is resized: the cursor stands on a cell, a space after the text when it is at the end, which VTE keeps it on as it rewraps the line, so its row is found from the new width.
- A line sent is evaluated in the call selected in Call Stack while the program is paused (`evaluate`, context `repl`), one at a time as Python's REPL waits: its answer comes under it, an error in the red, one that holds more atop Variables as well (Code), and what is typed meanwhile shows when the prompt is back.
  While the program runs a line gets "Evaluates while the program is paused".
  A line that leaves its statement open — ending in `:` or a backslash, inside a bracket or a triple-quoted string — gets Python's `... ` for the next, a block opened by `:` running to a blank line, and the statement is sent whole.
  `Tab` asks what completes the text before the cursor in the call selected (`completions`): one candidate, or the start all of them share, is written in, and otherwise they are listed under the prompt, as a shell does.
  Output that arrives while a line is typed goes above the prompt, a part of a line waiting for the rest of it, so it never breaks into the line.
- **Values on hover**: while the program is paused, a hover over a name in a file its debugger runs leads with `name = value` in monospace, its type dimmed, from the call selected (`evaluate`, context `hover`), asked at once beside the language server.
  The name is taken with the names it is reached through, `self.items` over the `items` of `self.items.append(x)`, as VS Code's hover takes it; a number or a bracket asks nothing.
- **Inline values**, VS Code's `debug.inlineValues` as it paints them for a language with no provider of its own: while the program is paused, each variable of the call selected follows the lines of its file that name it, from the first to the paused one (debugpy gives its scopes no lines), as `name = value`, the names in the order the line names them and joined by commas, cut at 150 characters (VS Code's) and then to the room the line leaves, in the foreground at half alpha, as VS Code paints them (`AnnotationStyle::None`, Typography); a name in a comment or a string is not one.
  The variables are those of each scope cheap to list, as Variables lists them, at most 100 a scope (VS Code's), the first of a name winning, and never an `evaluate` a name; a group with no value of its own (debugpy's "special variables") is not one.
  They are painted again at each stop and for each call picked in Call Stack, and go as the program moves on; a line a diagnostic's message ends keeps it, two annotations on one line drawing over each other. No setting turns them off (2026-10-27): VS Code's default shows them.
- A notebook's cells debugged (Notebook) have both, a hover over a code cell leading with the value while its cells are debugged and the paused cell's lines, from its first to the paused one, painted as a file's are.
- **The Flatpak debugs a remote vault only**, whose adapter and program are its host's already, the program's tab running `ssh -t` from the sandbox. On a local vault both would have to be this machine's, debugpy's launcher calling back to the adapter over a loopback the sandbox does not share, so Start says "Cannot start debugging: the Flatpak cannot debug a local vault yet".
  A notebook's cells are debugged on a local vault all the same, the kernel and its debugpy being the host's and the window reaching them over the kernel's sockets in the folder the sandbox shares (measured 2026-11-19).

### Context menus

- `GtkPopoverMenu` from a `gio::Menu`, parented to a plain widget (States), in sections: what creates or opens; what copies a name or a path or leaves the app; Move to Trash alone.
- **A file has one menu wherever it is named** (user decision 2026-11-03): its Files tree row, its tab and its Git row each lead with what that place does, then share one file part, built in one place (`fileops::file_sections`) and in this order.
  Rename… (a folder adding Leave Out of Search and Reload), then Cut, Copy and Move to… (the tree adding Paste), then Copy Name, the two paths and Show in Files or Download…, then Print… and the exports, and Move to Trash alone at the end.
  A remote vault has no trash, so there Move to Trash is Delete… on every file menu and in the palette, and asks before it deletes (user decision 2026-11-03).
  Each item is a `fileops` action on the file's path, one group on the window, and takes its label from the palette's command where there is one, so the two cannot disagree.
  The tree's own commands are palette entries too (Principle 3), each named there by what it acts on, which a menu item leaves to its row: Cut File, Reload Folder (Keyboard, Files).
- **A tab's menu leads with Split ▸ and Move Tab ▸**, each side an item of its submenu, then Move to New Window and Pin Tab or Unpin Tab, then the document's own view (Open as Text and the command back from it, a terminal editor's Open in Accent's Editor, a commit's file's Show Changes), then the file part with Reveal in Sidebar after Show in Files.
  A preview tab's file part is its note's, a terminal editor's is its file's, and a shell or a comparison has no file part at all.
- A file's row in the Files tree offers Open in Accent's Editor under Open while a terminal editor is picked (Terminal).
  A file from outside the vault has Copy Name, Copy Absolute Path, Show in Files and its prints, which are the window's own commands, and nothing the vault does to its files.
- **New File…, New Folder… and New Drawing… are on every tree menu**, aimed at the folder clicked, the folder of the file clicked, or the vault root.
  The vault root's menu is on the blank area below the rows, an empty vault's page and the vault's name above them: those three, Upload Files… on a remote vault, and Paste.
- **Cut, Copy and Paste are a section of their own**, over a **hybrid clipboard**, because a vault's files are not always on this machine.
  A local vault writes the real clipboard in GNOME Files' own formats, so a file crosses between accent and Files either way.
  A remote vault's Copy remembers vault-relative paths in the window and its Paste copies or moves them on the host, so duplicating a folder sends no bytes over the link.
- A Cut pasted **is a move**, with its one Update Links? (Imports?) question for everything the Cut took, so notes cut together that link each other are rewritten together.
  The rows waiting on it are dimmed until the paste.
- A clipboard file this vault does not hold is carried in, and so is a folder, walked on this disk and made again file by file — everything in it, as Files copies a folder, except a symbolic link leading out of it or to a folder; a folder copied within the vault goes the same way.
  What lands stays when a later file fails, as in a file manager, and one toast says what went where and names what did not ("Copied Photos (120 files) to Media/Photos, but not Photos/raw.cr2"); a Cut takes away only what went.
- **Paste never replaces** — a paste has nowhere to ask — so a taken name gets GNOME's own mark: `notes (copy).md`, then `notes (copy 2).md`, a folder taking it at the end; nor does it put a folder inside itself, where a copy would copy itself again.
  The vault holds to it below the paste: a copy, an upload or a pasted image lands only on a name nothing holds, a pasted folder in a folder made for it, so a name taken between the choosing and the writing moves on to the next mark, and only a confirmed Replace writes over a file.
  A Copy of several files is one toast once they have all landed ("Copied 3 files to Notes"), a copy that fails being named on its own, as Move to Trash does.
  Paste is drawn only while the clipboard holds something.
- **Show Hidden Files is on no tree menu**: it is about the listing, not the row, so it is a preference and a palette command (Sidebar).
- **Show in Files is a local vault's**: on a remote one Download… takes its place on every file menu, and the palette's Show in Files says why in a toast.
  A folder's Download… and a marked set's ask for a folder here and put each path in it, a name it already holds kept beside it as `notes (2)` or `a (2).pdf`, while a file's alone asks for its name.
- **Splitting is the tab menu's alone**: a split opens the active tab beside itself, which is not done to a file in the tree.
  So is pinning: Pin Tab or Unpin Tab ends the tab's own section after Move Tab ▸, as in GNOME Web.
- **Rename… and Move to Trash are on the tab menu too**, acting on the page right-clicked, and only where it holds a file of this vault outside a dependency tree; on a shell, a comparison or a loose file they are absent rather than refusing.
- **Open in New Window follows Open** on a file row, and only a local vault's: a window with no vault opens a file by its path on this machine.
  On the tab menu it is **Move to New Window**, ending the moves before Pin Tab, since the tab leaves (Tabs).
- **Open in Terminal begins a folder row's menu**, where a file's has Open: a shell in that folder, as `Ctrl+J` opens one at the vault root — on the host for a remote vault, the host's in the Flatpak (Terminal).
- **Reload** ends a folder row's first section, after Leave Out of Search (Sidebar, Files).
- **A code tab's text menu** ends with Quick Fix… and Source Action…, asked at the caret the press put there; a note's ends with its spelling suggestions instead (Language servers).
- **Print… and the exports are a section of every file's menu**, after the names, as they make something of the file rather than name it: a note and a notebook have Print…, Export as PDF… and Export as HTML…, a PDF Print… and Export as PDF…, a diagram Print…, Export as PDF…, Export as PNG… and Export as SVG…, anything else none, and a loose file's tab as much as a vault's.
  A tree or Git row tells the kind by the name, so a marimo notebook and a diagram saved as `.xml`, which only their bytes tell apart, offer them on their tab alone.
  From a row whose file is not open the file opens as a kept tab first, and the print or the export runs on it once it lands (user decision 2026-11-03).
- **Move to…** sits with Cut and Copy, on a row's menu and a marked set's: the dialog is a folder path in the vault's path field, from the vault root, opening on the folder the first path is in.
  It is a drop onto a folder by another way, for a folder that is not on screen — one plan, a taken name refusing the whole batch — and a folder not there yet is made once any Update Links? question is answered, as Rename makes the folders a typed path names.
  A folder moved into itself is refused, and what is already there stays; Rename is still the one path's move from the keyboard.
- **A tree menu selects its row** until it closes, a right-click selecting nothing by itself; the row selected before, the open file's, is selected again after, so the keys act where they did.
- A popover parented by hand is unparented **from an idle**, never from `closed`: `closed` comes inside the item's own `clicked`, and unparenting there silently drops the item's action.
- **A menu gives the keyboard back** on `closed`, before the item's action, to the widget that had it: GTK otherwise hands it to a widget above the menu's host, where no document's keys reach, and a diagram's `Ctrl+Z` after its menu's Paste did nothing.
  A press that opens a canvas's menu gives the canvas the keyboard, as any other press on it does.

### Empty states

- `AdwStatusPage` (States): no vault; no note open (in a remote window, the stored tabs waiting for the host); no search results ("Nothing in this vault matches this search", a hit being possibly a source file); no file in front of the Info pane; no language server for the open file; nothing to outline.
  A hint that names a shortcut names the one in force, and a way that needs none once it is unbound.
- `.compact` in the sidebar, where the full size dwarfs a 200–420 px column.
- An empty section of the Info pane is one dim line under its header: a status page each would stack them in a column.

### Feedback

- Toasts in a pile of our own, each drawn as `AdwToast` is (`toasts.rs`); `AdwBanner`; `AdwAlertDialog`; see States.

### Loading

- The status bar's progress text; never a modal, never a blocked window.
- A background query whose answer replaces a list gets a `GtkProgressBar` across the top of that list, faded rather than hidden so nothing shifts, and only after 160 ms: a bar that appears and goes in one breath reads as a flash.
  It fades in on its first step and goes at once when the answer comes, a fade still running stopped with it.
  Between queries its place says what the answer holds — "12 results in 3 files", `+` on a number the cap may have cut — in `.caption` `.dimmed`.
- **Every other bar is an operation's, and the window has one**, right above the status bar whatever pane started the work (user decision 2026-11-22), laid over the bottom of the document column so it reserves no height, inset as the status bar's line is and lifted 4 px off the line a scrolled document draws against it.
  A remote vault's connection fills it, since that wait makes the whole column usable and can take seconds, measuring the upload of the server binary and pulsing through the rest, and fading in as the connection starts.
  A print or an export being made shows it once it has taken 160 ms, filling as a diagram's pages are drawn and pulsing for anything else, until its toast comes or its print dialog opens.
  While presenting it goes up with the toasts as the status bar comes up over the document (Views).
- **A file's tab is up at once** (user request 2026-11-07), however slow the host.
  A click, the palette or a restore puts it in its pane, titled and with its file's icon, before a byte has arrived, and the document takes its place once its read or fetch lands.
  Until then the tab is blank, and once the open has taken 160 ms it shows the loading page, a centred 32 px `AdwSpinner` and nothing else (user decision 2026-11-07).
  It crossfades in and out of it, and a local note or a cached copy lands before it would show, so a quick open never flashes it.
  A note, a diagram or a notebook is read before its tab can be built, so its tab is held for it until then (`loading::Held`), and an image's and a PDF's tab, built at once, holds its picture or its pages back the same way.
  Opened again meanwhile it comes to the front and stays one tab, and closed meanwhile it lets go of what was read, so nothing is built and nothing written.
  A read or a fetch that fails says so in the tab, "Cannot Open paper.pdf" over the reason, with Retry as a failed upload's toast offers it, and opening the file again or the link coming back tries again too, while what waited on the tab, a jump to a match say, is told in a toast.
  A file that is not there closes its tab instead, as it would never have had one, and the toast names it.
- Elsewhere a 16 px `AdwSpinner` beside the control that started the work, unless that would move the layout: a Git command's spinner takes the place of its button's icon or label, at the button's size, so the row keeps its width (Git pane), crossfading in once the command has taken 160 ms and back out, so a quick command does not blink the button; the Code pane's strips keep the spinner's room while it is away (Sidebar, Code).
  The status bar's branch, the same action as Sync, does nothing while a sync runs, looking as it did and saying "Syncing…" in its tooltip.
  While a background fetch runs for its repository, the one on opening the vault included, it dims a step further and its tooltip says "Fetching…" (user decision 2026-12-06), and a press still syncs once the fetch is done.

## Typography

<https://developer.gnome.org/hig/guidelines/typography.html> · <https://developer.gnome.org/hig/guidelines/writing-style.html>

- Prose is **the monospace family at the document font's size** until the document font preference overrides it: a vault is prose with code fences, tables and wikilinks in it, none of which line up in a proportional face, so the family is the monospace's and the size the document font's.
  One function (`editor::font_css`) writes the display-wide rule and each zoomed tab's — the font's family, size, weight, slant and width — so a zoomed note cannot come out in another face; the default takes the monospace font's face, so a light document font leaves the editor's weight alone, where a font chosen in Preferences or the Preview Font's default keeps its own. libadwaita's `--document-font-family` / `--document-font-size` are the upgrade from the hand-built provider.
- Code uses the **monospace** font, through a class and provider of its own (`accent-code`): one display-wide selector cannot answer for both faces.
- The rendered preview's prose is the **Preview Font** preference, the document font itself until one is chosen (user decision 2026-10-30): a page read rather than edited, where nothing has to line up; its code, a formula's source and raw HTML keep the monospace.
  A note's paper and the page Export as HTML… writes are set in it too, the page's weight, slant and width as `editor::font_css` writes them, so a printout looks like the preview (user decision 2026-10-30); its code and keys keep the monospace.
- The document and monospace fonts are the platform's, named in one place (`platform.rs`): GNOME's settings through libadwaita, and on macOS, which has no such settings (libadwaita falls back to GSettings' Adwaita Sans and Mono, which macOS lacks), AppKit's default for each role — Helvetica 12 for documents, Menlo 11 for code and terminals (SF Mono is Terminal's and Xcode's own), and the system font at 13 pt for the interface, where GDK sets 12.
- Code sits in the same clamped, centred column as prose, with the same page gutters: a file is a document whatever its language, and a column changing width from tab to tab is what the eye notices.
- Code wraps as prose does: the far end of a long line off screen is worse than a folded line.
  The scroller's horizontal policy stays `Automatic`, so a line unwrapped with `Alt+Z` stays reachable.
- A code tab's colours come from the GtkSourceView style scheme (`Adwaita` / `Adwaita-dark`, or `solarized-light` / `solarized-dark` under Solarized), never from our tags.
  Each is set through a scheme of ours (`data/styles`) that takes it as its parent and only empties its draw-spaces style, writing no colour down: GtkSourceView paints an annotation without a severity, the debugger's inline values, in that style's colour, faint on every page but Solarized's dark one and fainter still on the paused line's amber, and without one in the view's foreground at half alpha, VS Code's inline-value colour (2026-10-27). Nothing of ours draws spaces.
- **The syntax scheme is the one place the single-accent rule gives way**, deliberately: one derived colour can say *link*, not *keyword*, *string*, *comment* and *number* at once, and the platform's scheme answers light, dark and the user's theme with no palette of ours to keep in step.
  A note is still styled from the accent and the foreground alone.
- The `code`, `codeblock`, `math`, `html` and `frontmatter` tags name the monospace family themselves, so they keep it under a document font of the user's choosing.
- Heading scale, relative to the document font: h1 1.6, h2 1.4, h3 1.2, h4 1.1, h5 and h6 bold at 1.0.
  `strong` and list markers are weight 700, `em` italic.
- A section's or a group's title in a sidebar pane is libadwaita's `heading`, bold at the size of the rows under it, its count beside it dim at that size: a title smaller than what it heads reads as a footnote to it.
  A section's header is one of its pane's rows in shape and state (user decision 2026-10-18): a `navigation-sidebar` row's 36 px pill, 6 px in from the pane's sides with 9 px corners, tinted as libadwaita tints the rows — `currentColor` at 7 % under the pointer, 16 % pressed — and ringed as they are on the keyboard, so every theme carries it and the header no longer reads as a label over the list.
  A group's title set among the rows themselves, which opens nothing, is dimmed as well and takes no hover (Search's Not Indexed, the Outline's Comments, the branch list's Remote, Details' groups).
- Line numbers are optional and off by default (`Config::line_numbers`, a switch in Preferences), and the switch decides for every text tab, code as well as prose.
- A comparison's second pane is the exception and always numbers its lines.
- Line numbers sit outside the 48 px page gutter, so turning them on shifts the page rather than crowding it.
  Every line is numbered, headings included: the number and the hanging `#` markers are a gutter apart and read as two margins.
- They rest at 0.6 opacity and come back to the scheme's gutter grey while the pointer is anywhere in the gutter, fading there and back (Motion).
- The gutter's background is the view's, not the scheme's: Solarized gives line numbers a shade of their own, which would put them in a stripe against the one flat background.
- A fold's chevron, like a diagnostic's icon and the line number, sits beside its line's first row, also where a comparison pads the line.
- An ATX heading's `#` markers hang in the left gutter so its text, wrapped lines included, lands on the body column, as in Apostrophe.
  A setext heading has none; h5 and h6 markers are wider than the gutter and clamp at the window edge.
- A wrapped line carries on under its own indent, not at the left margin: under the text behind a list, enumeration or quote marker (a task item under its `[`), and one indent level deeper than any other indented line, in every text tab.
  The hang stops at 32 columns: a tag's indent is pixels, not a function of its line.
- A line holding a run of more than 1,000 characters with nowhere to break it, hex digits or a query string, wraps between any two characters, the words beside the run too, since Pango's word wrap takes time growing with the square of such a run (a keystroke in a 30,000-character line took 2.5 s).
  Where to break is Pango's own answer, so base64, a path or a paragraph of CJK still wraps where it may break, and `Alt+Z` still unwraps the line; the rendered preview and a notebook's outputs and cells wrap such a line alike, and a label holding one, a link's preview in the hover say, wraps all of its text so.
- Markup is styled as it is typed in a note below 16 KB.
  Above that the line under the caret is styled on the keystroke and the full pass waits for the 150 ms debounce: it reads every tag back off the buffer in one walk a range, 2.4 ms at 64 KB of dense markup, and a keystroke that runs it costs 3–6 ms at 31 KB against 0.9–1.6 ms for the caret's line alone.
  That pass brings the tags within 32K characters of the caret up to date at once and the rest of the note in idle time, 16K characters at a time and half a frame a turn, and a fence's wash whole, since a line's wrap and the sticky title read it.
  On the generated 1 MB note it holds AMCOMP's main loop 18–19 ms after a typed line, where reading and tagging all of it took 29–45 ms.
  A note opened or put back is tagged whole at once, since its caret may not yet be where the reader looks.
  A pass applies and removes tags only where they changed, since GTK lays out again whatever range a tag is applied to or removed from, there or not.
- Line length is set by width, not by counting characters: the clamp's maximum is a share of the editor's own width, floored at 480 px and scaled by the zoom, and it tightens from three quarters of that, so a window too narrow for the cap still gives the text everything it has.
  The width read is the scroller's own allocation: the adjustment's page size would feed the cap back into itself.
- **The column's width is the user's dial**, Column Width in Preferences: a percentage of the editor's allocation, not the window's, since the sidebar and the preview take their share.
  Comfortable prose is 60 to 72 characters, and the user asked for a column of at least half the viewport: the default 50 % is the old fixed 800 px cap on a maximised 1920 px screen.
  The 480 px floor keeps a small window readable at about 52 characters.
  Zoom scales the cap with the gutters, so a zoomed page keeps its proportions until the column fills the editor.
- Header capitalisation for buttons, menu items, tab titles and tooltips; sentence capitalisation for messages and descriptions.
  An ellipsis (…) only when the label needs further input before acting.
  No OK / Yes / No: the affirmative button carries its verb, such as Save or Discard.
- Keep UI copy short and direct. Toasts state the outcome without a trailing full stop; descriptions use full sentences where needed.
  Errors name the action and cause, with a recovery step when available. Keep data-loss warnings explicit.
  Use “changed outside Accent” for external edits, “changes” for unsaved work and “indexing” for vault progress on both platforms.

## Colour

<https://gnome.pages.gitlab.gnome.org/libadwaita/doc/1.8/css-variables.html> · <https://gnome.pages.gitlab.gnome.org/libadwaita/doc/1.8/style-classes.html>

- The only three colour sources in code are `AdwStyleManager`'s accent, `Widget::color()` (the resolved foreground) and `StyleManager::is_dark()`; the comparison's hues below are the one place that bends.
  A rendered PDF page or a recoloured image cannot read a CSS variable, so `theme.rs` hands the PDF renderer, the image loader and the diagram canvas the paper and ink, and stays the only file that writes a colour down.
- GTK CSS uses `var(--accent-bg-color)`, `var(--view-bg-color)`, `var(--window-fg-color)` and friends: never `@named_colors` (libadwaita replaced them with variables), never a literal hex.
  A translucent colour is `color-mix(in srgb, <colour> N%, transparent)`, as libadwaita writes its own, never `alpha()`; dim text and glyphs take `.dimmed` or `var(--dim-opacity)`, not an opacity of ours.
- Editor tag colours are all derived (`highlight::restyle`): `link`, `wikilink`, `tag` and `image` take the accent in its standalone form, the colour the platform writes its own links in; `marker`, `frontmatter` and `listmarker` take the foreground at alpha 0.4, `quote` and `taskdone` at 0.6, each held above 2.8:1 against the page — 1.8:1 on Solarized, whose prose is only 4.1:1, so a quote stays a step above a marker there; `code` and `codeblock` get a foreground background at 0.07.
  No other colour is set anywhere.
- Three things depart from the single accent, each where one colour cannot carry the information:
  - the style scheme a code tab is coloured by (Typography), and its `search-match` colours, which a find's matches take in a note, the preview, a notebook, a PDF and a diagram's labels;
  - a palette of hues rotated from the accent, for a CSV's columns, the git history's lanes and a graph's kinds of file: a sixth of the wheel per column, keeping the accent's saturation and value, column 0 the accent itself — in the standalone form the links take, both being text on the page — a seventh column repeating the first hue rather than inventing a colour — derived at runtime, so it follows the system accent;
  - a comparison's green and red, a conflict block's green and blue, and a warning's amber, which washes the line a debugged program is paused on too: fixed hue weights mixed with the resolved foreground (`diff::tint`), because a diff has to read as green and red, a conflict's two sides as VS Code's green and blue, and libadwaita publishes its success and error colours only as CSS variables Rust cannot read.
    The editor gutter's change bars take the same two, green for an added line and a red wedge where lines went, and the accent for a rewritten one, which the Files tree's changed names take too, the green mixed in CSS from the same hue (`diff::css_tint`) and the accent in its standalone form, being text; beside them a line Lean has still to check takes the accent at half alpha (user decision 2026-10-10), so where a rewritten line is being checked the two bars read as two.
    On Solarized's light page a conflict's incoming side is Solarized's own blue instead, a little stronger (`theme::incoming_on`): the cream cancels a light wash of the derived blue into grey, and the base00 ink keeps 3:1 on both of its tints.
    A diagnostic's gutter icon takes an error's or a warning's colour of its own, per theme (`theme::error_warning`, user decision 2026-10-28): the theme's red and yellow in the form libadwaita gives a colour standing on the page, which under Adwaita is its `--error-color` and `--warning-color` written down, as its view background is; Solarized's yellow as it stands is 2.3:1 on the paused line's light wash. Each holds 4.3:1 or more on its page and on that wash.
- The preview's tags, and the stylesheet of a page Print… or an export writes, derive everything from three values: foreground, background, accent, a conflict block's tints being the editor's from the same foreground.
  Neither a text tag nor a browser sees GTK's CSS variables, so both get the background as a literal from `theme.rs`.
  One rule is not derived: a `$$` block gets 1.2 em of the prose above and below, a heading's standing room, since a `<math display="block">` box carries none of a prose line's half-leading and two formulas would otherwise sit closer than two paragraphs; two in a row share one, as a browser collapses the margins.
  A `$$` block is set 1.15 times an inline formula's size, being read as a figure on a line of its own (user decision 2026-10-28); the page an export or Print writes is the same.
  A formula's capitals stand as tall as the prose's: `font-size-adjust: cap-height` on `math` is the prose font's cap height, measured through Pango, so whichever math font the page gets is scaled to it (user decision 2026-10-27). At one font size Latin Modern Math's capitals (0.68 em) were a little shorter than the prose's (about 0.73 em, in Adwaita Mono and Adwaita Sans alike) and its `x` (0.43 em) a fifth shorter; matching the `x` instead, as MathJax's `matchFontHeight` does, made the capitals stand out. Its lowercase stays a little short of the prose's. The page an export or Print writes carries the same rule, which Firefox and Chromium both read, and the preview lays its formulas out at that size itself (`crates/math`), from the MathML core writes; one that does not parse shows its source.
- A diagram is painted as a PDF page is, its colours moved onto the theme's paper and ink and left alone under Light (Diagram), the accent reaching only the selection; the file keeps the colours it was given.
  The Properties pane may put any colour into the document; none is a literal in code.
- **`theme.rs` is the only file allowed to write a hex literal**, and one anywhere else is a bug the pre-flight grep catches.
  It holds libadwaita's `--view-bg-color` pair (`#ffffff` / `#1d1d20`) and their foregrounds, a diagnostic icon's error and warning colours, the Solarized palette (Ethan Schoonover's, MIT), and the terminal's ANSI palettes: Ayu and Ayu Light (MIT, from `mbadolato/iTerm2-Color-Schemes`) under the Adwaita themes, Solarized's own under Solarized.
  Only the dark one has a contrast floor in the tests (3.0:1 on `#1d1d20`): Ayu Light and Solarized are low-contrast by design and ship as their authors made them.
- One flat background: the sidebar, both header bars, the tab bar and the document all paint `var(--view-bg-color)` (`accent-flat`), so the window reads as one surface rather than banded panels.
- The find bar paints the note's own background (`--view-bg-color`) in every theme through `accent-flat`, which has to reach `searchbar > revealer > box`: Adwaita paints that box in the header-bar colour, a band that shows once the chrome around it fades, and draws a shade line under it, black in dark, which goes too: the bar sits on the note, divided from it by nothing.
- The 1 px paned separator is the only division.
  Under the pointer it takes the accent at the same width, dragged it thickens to 3 px, and a double-click puts it back at its default position.
- A line across a tab or a sidebar pane stops 6 px short of the pane's sides, as the Git pane's divider does, so it never runs into the sidebar's line or a split's divider (`.accent-pane`).
  That holds for a rule, such as a sticky title's or a comparison's under its column titles, for the divider between two sidebar sections, and for the line a scrolled view draws against the tab bar or the status bar while there is more of it that way.
- Four themes, chosen in Preferences: System, Light and Dark are `AdwStyleManager` colour schemes and paint nothing of ours; Solarized redeclares libadwaita's `--*-bg-color` / `--*-fg-color` on `:root`, so every widget follows untouched and it still follows the system between its halves.
  It leaves the accent, shade and border variables alone, so the one-accent rule holds in all four.
- Light and dark are the same design by construction: outside `theme.rs` no colour is picked per theme (Solarized's lower dim floor is a number), so there is no second palette to keep in step, and the same holds for the accent, which the user can change at any moment.

## Spacing

- The scale is 6, 12, 18, 24, 36 and nothing between: 6 inside a control group, 12 between related widgets, 18 between groups, 24 for dialog and page padding, 36 for empty-state breathing room — the long-standing GNOME convention, the current HIG having no spacing page.
- The window opens at 1100 × 760; the sidebar's floor is 200, or the pane switcher's width where that is more (Sidebar), and its width is kept in the session.
- The editor's margins are 48 left and right, 24 top and 96 bottom, with 2 px above and below lines, all scaled by the document zoom with the clamp, so a zoomed page keeps its proportions and its character count.
  They sit off the scale on purpose: page gutters inside the clamp, not layout spacing.
- A vertical `GtkSizeGroup` keeps the two header bars one height whatever the interface font, so the switcher and the tab bar line up; `.accent-lone-header` cancels the extra padding libadwaita gives a header alone in its toolbar view.
- Every icon button in a header, the pane switcher's included, is centred rather than stretched, so it reads square at 34 × 34.
- Buttons take libadwaita's metrics and style classes (`flat`, `suggested-action`, `pill`, `circular`, `opaque`) with no height, padding or radius of ours; the status bar's readouts (`.accent-bar-button`) and the comparison's link arrows (`.accent-strip-button`) are the compact exceptions.
  A button in a row dims its label, never itself, so its hover is every flat button's; a CSS variable of ours is for a value that repeats, and none does yet (audit 2026-10-25).

## Chrome auto-hide

The point of the app: the chrome fades while the user types and comes back the moment attention leaves the text, in every view mode.
How much fades is the Focus Mode preference, three levels in one combo row under Theme rather than a switch per surface, each level containing the one before.

- **None**: nothing fades.
- **Medium**, the default: the header bars, the tab bars, the status bar, the sidebar's panes, the minimap and the buttons on a comparison's or a merge's column titles go to nothing, the tree being one pointer move away, and with the bars the undershoot line a scrolled window draws against a flat one, which would stay behind as a lone line across the column.
  The pane switcher rides in the sidebar header and goes with the top band, so the two columns stay in step.
- **High**: Medium, plus every pane but the one being written in recedes to 0.3 (a PDF or a shell like a note), the dividers go — every paned handle, which would frame the receding panes — and the text in the focused view fades away from the carets, as in Apostrophe's focus mode.
  A pane showing the preview of the note being written stays crisp.
- The fade: a line keeps `α(d) = F + (1 − F)·exp(−d²/2σ²)` of itself, `d` its distance in buffer lines from what the carets and the selection cover, σ = 2 and F = 0.3, the receding panes' floor.
  Neither is a preference.
  The unit is the buffer line: a paragraph in prose, a line in code, and a blank line between two paragraphs counts as one.
- In a comparison the column beside the editor fades with it, measured from the lines facing the editor's carets: those on the rows the carets are on, or the two either side of the blank facing an added line.
  Stepping through the changes keeps both columns' focus level.
- A notebook fades as one text: its cells' lines in order, through the cells' borders, measured from the selected cell's carets, a cell's outputs fading with its last line.
  Typing or stepping in a cell hides the chrome as in a note, the cell buttons and the add strip with it, and the keyboard going from one cell into another, by the arrows or a cell command, is a step through the notebook, not a focus change.
- It hides on the first keystroke into the editor, and on any key that steps through the document the keyboard is in, moving through the text being attention on it: in an editor tab the caret keys (arrows, Home, End, Page Up, Page Down, alone or with Shift or Ctrl); in a PDF or the preview the same keys plus Space, and a PDF's `n` and `p`.
  Not with Alt or Super, which make a chord; not under a completion popup, whose arrows pick a row; not while presenting, which owns the chrome.
  The key is heard at the window, so one that a column of carets or a PDF uses up still counts.
- It returns on pointer motion anywhere in the window, a wheel or touchpad scroll (which need not move the pointer), Escape, a focus change, a view-mode change, and any keyboard focus move out of the editor.
  Hover must never be the only route back, or a keyboard-only user is stuck.
- Firing an action is not a route back: a chord is typing, so `Ctrl+S` and the scroll chords keep the mode.
  The palette and a menu still reveal it, through the focus change and the pointer motion they bring.
- Coming back takes away everything a level faded, whatever the level is by then.
- Never hidden: the editor, toasts, banners, dialogs, an open find bar.
  Suspended while a dialog, banner, popover or the palette is open, but not the find bar: its matches are what the reader is working through, so at High a line holding one keeps all of itself.
- The chrome fades by a CSS `opacity` transition on `.chrome-hidden` and `.chrome-away`, opacity only, so the layout never shifts and widgets keep their size and focus order.
  `AdwToolbarView:reveal-top-bars` is the upgrade if CSS ever fights the toolbar view.
- The line fade is a band of the view's own background painted over each visible line, under the carets and the ghost text, not a tag: `GtkTextTag` has no opacity, a `foreground-rgba` would flatten link and syntax colours into one grey, and re-tagging is the churn a re-style already pays.
  It covers the page gutters and the hanging markers, stops at the line-number gutter, ramps over the chrome's 250 ms and lives only while the chrome is hidden.
- With `gtk-enable-animations` false the classes toggle with no transition and the line fade jumps with them, so nothing fades and nothing becomes unreachable (<https://docs.gtk.org/gtk4/property.Settings.gtk-enable-animations.html>).

## Keyboard

Every user-facing action is a `GAction` with an accelerator and an entry in the palette's command mode: without an action it cannot be scripted, tested or found, and without a palette entry it does not exist. <https://developer.gnome.org/hig/guidelines/keyboard.html> · <https://developer.gnome.org/hig/reference/keyboard.html>
The `Ctrl` chords for application and document commands use GTK's `<Primary>` modifier: Command on macOS, Control elsewhere. Terminal control keys and toolkit bindings stated as such remain literal Control.

### Files

- Save `Ctrl+S`, Save As… `Ctrl+Shift+S`, Print…, Open in Browser, Export as PDF…, Export as HTML…, Export as PNG… and Export as SVG… (unbound), New File `Ctrl+N`, New Folder `Ctrl+Shift+N`, Upload Files (unbound), Add Folder to Sidebar (unbound), Close Tab `Ctrl+W`, Open File `Ctrl+O`, Open Local `Ctrl+Shift+O`, Open Remote (unbound), Open Recent `Ctrl+R`, New Window (unbound), Reload Window (unbound), Close Vault (unbound), Quit `Ctrl+Q`.
- Open in New Window, Open Folder in Terminal, Cut File, Copy File, Move File to…, Paste Files, Download File… (a remote vault's), Leave Folder Out of Search and Reload Folder are the Files tree's own commands, all unbound (user decision 2026-11-03).
  Each acts on the selected row, else on the vault file in front, as Rename does, and Paste, the terminal, Leave Out of Search and Reload on the folder that is, or that the file is in.
- Print… and the exports act on the tab the menu was opened on, else the tab in front (Preview, Notebook, PDF, Diagram); over any tab but a note, a notebook, a PDF or a diagram they do nothing, as Save As… does, and one a tab has no such file for (PNG and SVG for a note or a notebook, HTML for a PDF or a diagram, PNG and SVG for a PDF) does nothing over it.
  Open in Browser acts the same way on a note or a notebook alone.
  Each is disabled where it would do nothing, so the palette leaves it out.
- Open Local…, Open Remote…, Close Vault and Quit are `app.` actions, since each outlives the window that fired it; picked in the palette, they still count among its recent commands (Palette).
- **Reload Window** closes the window the way closing it does — every edit written or asked about, the session saved — and opens what it showed again: the same vault (a remote one connecting afresh), the same files from outside a vault, the same terminal session, with its tabs, panes and shells, at its size and maximized or fullscreen as it was.
  The shells are detached rather than ended, an unnamed window's too, and taken up again.
  A close given up at a question leaves the window as it was.
  It is a new window, since the vault and its worker go with the old one; GTK 4 cannot place a window, so where it appears is the compositor's to say.
- **Save As…** is Rename's dialog with Save as its verb, so it names a path in the vault: the tab's content is written there and the tab follows it, while the original keeps what was last written to it (a PDF's strokes are written first, then the file copied; an image is copied as it is).
  A file already there asks Replace, saying so when a tab has it open, which then closes unsaved; a folder is refused; a new extension reopens the tab as what the file now is.
  A note's relative paths — markdown links, reference definitions, HTML `src`/`href` — are pointed back at what they named from the copy's folder, in the tab's text, unsaved edits and all, and the tab reloads what was written, as a rename's notes do; a wikilink resolves by name and stays as written.
  The index says what each path names, on a remote vault the host's, which is sent the paths alone, so a note past the 64 MiB a request holds is rebased as any is and then written in parts (Architecture).
  Over a loose tab, a window without a vault or anything that is no file it does nothing.

### Palette and find

- Commands `Ctrl+P` (also `Ctrl+Shift+P`), Go to File `Ctrl+E`, Go to Symbol… and Filter by Tag… (unbound), Find `Ctrl+F`, Replace `Ctrl+H`, Replace in Files `Ctrl+Shift+H`, Search Ignored Files (unbound), Find Next / Previous `F3` / `Shift+F3` (`Enter` / `Shift+Enter` in the query box), Go to Line `Ctrl+G`.
- Find, Replace, Find Next / Previous and Go to Line act on the focused pane's own bar.
  Find and Replace open with the selection as the query when it is one line, whether a buffer's, a notebook cell's or an output's while that has the keyboard, the rendered preview's, a table cell's in it while that has the keyboard, a diagram label's being edited or a PDF page's while the page has the keyboard.
  The find selects nothing on a PDF page, so from the bar's own box the page's selection would put back a query typed over since, and a selection of lines leaves the query as it was.
  Replace over a selection starts in the replacement box, the selection being the query already.
- Search `Ctrl+Shift+F` and Replace in Files `Ctrl+Shift+H` do the same in the Search pane: the text selected in whatever has the keyboard — an editor, a find bar's box, a notebook cell, a diff, a PDF page, the preview, a table cell or another selectable label, a terminal — is the query, its first line, as the box holds one line (user decision 2026-10-27). With nothing selected there the query stays as it was: neither the caret's word nor a find bar's query stands in, and the Search pane's own boxes are where the query goes, not where it comes from. The box that takes the keyboard has all it holds selected, so what is typed next replaces it.
- `Up` / `Down` in a query or replacement box, the find bar's or the Search pane's, walk back through the ones used earlier in this run and forward again to what was being typed, as a shell does; each kind of box shares one list, not saved.
- Search Ignored Files is the Search pane's `All` button by another route.
- Typed first in the palette, `>` runs a command, `#` filters by tag and `@` goes to a symbol (Palette); Filter by Tag… and Go to Symbol… open it in the last two, for a reader who would rather bind them than type them.

### Editing

- Duplicate Line `Ctrl+D`, Delete Line `Ctrl+L`, Insert Line Below `Ctrl+Return`, Toggle Comment `Ctrl+K`, Toggle Word Wrap `Alt+Z`, Scroll Viewport `Ctrl+Up` / `Ctrl+Down`, Add Caret Above / Below `Shift+Alt+Up` / `Shift+Alt+Down`, Add Caret at Next Occurrence `Alt+J`, Select All Occurrences `Ctrl+Shift+L`, Paste as Plain Text (unbound).
- **The editing chords act only with the keyboard in a tab** (user decision 2026-10-13): in its document or anything over it, a comparison's columns and a diagram's label included, and on its pane's tab bar, where a second click on the tab in front leaves the keyboard (user decision 2026-10-16, which takes the tab bar out of "anywhere else").
  Anywhere else — the sidebar, a find bar, a dialog — they are unbound, so the key is the focused widget's (`Ctrl+Down` moves along the Files tree) and nothing edits the note behind it; the palette still runs them on the tab in front.
  They are this section's, Fold and Unfold (Code), Toggle Breakpoint (Debugging) and `Ctrl+Shift+V` (Paste as Plain Text over a text tab, a notebook or a diagram); the find family goes by the active pane instead (Tabs).
- Over a notebook they act on the selected cell (Notebook), but for Insert Line Below, whose chord runs the cell, and Toggle Word Wrap, which does nothing: the cells' column never scrolls sideways.
- Duplicate Line is VS Code's Copy Line Down: every line the selection touches, the caret and selection moving onto the copy.
  Insert Line Below copies the current line's indent, one level deeper after an opener in code (Code editor).
- Add Caret Above / Below puts a caret a line past the outermost caret that way.
  Pressed the other way it takes back the caret it added last, as JetBrains' Clone Caret does, so a caret too many is one key away; with only the primary left it adds again.
  It goes by the lines of the text, hidden ones included: a caret added on a line a shut block hides opens the block.
- With a selection on one line, a word say, Add Caret Above / Below grows a box from it: each caret added selects the same columns on its line, as a box does, a line ending short of them getting an empty caret at its end and one ending inside them selected to its end; the other way takes back the line added last.
- **Box selection** is `Shift+Alt` and a drag, VS Code's chord: a caret on every line from the press to the pointer, selecting what lies between the two on screen.
  Nothing is padded, as in JetBrains without virtual space: a line ending short of the box gets an empty caret at its end and one ending inside it is selected to its end.
  A wrapped line gets one caret, on its row nearest the press.
  The press is the primary caret and the box replaces any column; a press that does not move is a caret there.
  The view follows the pointer, and while it rests past the view's top or bottom edge goes on scrolling, the box growing with it: every 50 ms the line under the pointer is brought on screen, as GTK's own drag does, so the further past the edge, the faster.
- Add Caret at Next Occurrence is JetBrains' `Alt+J`, `Ctrl+D` staying Duplicate Line.
  With nothing selected the first press selects the word under the caret; each press after adds a caret selecting the next occurrence after the caret added last, wrapping at the end of the buffer and passing over what a caret already holds; with none left it does nothing.
- Select All Occurrences (VS Code's `Ctrl+Shift+L`) puts a caret on every occurrence of the selection, or of the word under the caret.
  Both match literally and by case; a word taken from under the caret matches only as a whole word, `foo` passing over `foo_bar`, as in VS Code, where a selection made by hand matches anywhere.
- **Toggle Task** `Alt+X`, over a note (user decision 2026-10-24), moves each line a caret or the selection covers one step along `[ ]` → `[/]` → `[x]` → `[ ]` (`[X]` counting as done) as one undo step, keeping its indentation and list marker: a plain list item or line becomes `- [ ]`, a blank line inside a selection of several is passed over, and so is a line of the front matter or a code block, under a caret of its own too; `[/]`, text to GFM, is styled as an open task.
  In an org note a box goes `[ ]` → `[-]` → `[X]` → `[ ]` and a heading's TODO keyword one step along its `#+TODO` line (none, each keyword in turn, none again; TODO and DONE where the file sets none), its priority and `COMMENT` staying as written and its tags going where org's own `C-c C-t` puts them, whatever their place before (`org-align-tags` with org's defaults): ending at column 77, or one space after a title too long for that; `[/]`, a statistics cookie to org, is never written, and a cookie already there is left as it is (user decision 2026-10-27). Its `#+KEY:` lines, drawers, blocks and `: ` lines are passed over as front matter and code are.
- **Up and Down go by screen rows** (user decision 2026-11-03), in code and a table as in prose, at one caret and at a column of carets alike, on every surface a text is read or edited in.
  A shut block takes no rows, and each caret keeps aiming for its place on screen across shorter rows.
- **Home and End go as VS Code's do on a wrapped line** (`cursorMoveCommands.ts`, read 2026-11-03).
  End goes to the end of the screen row, and from there or from the line's last row to the end of the line.
  Home goes to the start of a row the line wraps onto, and from there or from the line's first row to the line's first character that is not a space, then to its start and back.
- **A column of carets follows VS Code**, whether made with `Shift+Alt+Up` / `Down`, as a box or at the occurrences of the selection: typing, the deletes and every caret motion (Page Up and Page Down included) act at every caret, and Shift with a motion extends each caret's own selection.
  Typing, Backspace, Delete and a paste take each selection; a plain Left or Right collapses it onto its start or end, and Up, Down, Home and End collapse it and move on.
- A paste goes to each caret, a line each when the clipboard holds one line per caret.
  Duplicate Line, Delete Line and Insert Line Below take every line a caret or its selection covers, once, a run of lines as a block.
  So does Toggle Comment, deciding once over all those lines whether the comment goes on or comes off, as VS Code does: a column half commented is commented whole.
  Cut and copy take each caret's selection joined by newlines top to bottom, or every caret's whole line where none has one.
- **Toggle Comment in a note** writes its syntax's comment, a note having no GtkSourceView language to name one: markdown puts the lines in one `<!-- … -->` and takes it off lines that are one, and org puts `# ` before each line, a `#+KEY:` line being no comment; a code tab writes its language's, a line comment where it has one. A notebook's markdown cell comments as a markdown note, its code cells by the notebook's language.
  The text between keeps its place, the caret included.
- Overlapping selections, and a caret touching a selection, become one; two that only meet stay two.
  Undo and Redo put the carets and their selections back with the text.
  The other selections are painted in the primary's colour.
- A modifier on its own, AltGr included, and any chord the column has no use for leave it up.
  Escape ends it and keeps the primary's selection (a second Escape is GTK's), and so do a dead key or Compose, whose next keys are the input method's, and anything that moves the caret or edits at it alone — a click, `Ctrl+A`, `Ctrl+Home`, a completion.
  No completion is offered unasked while a column is up, and no ghost text; `Ctrl+Space` still asks.
- `Ctrl+X` and `Ctrl+C` with nothing selected take the caret's whole line with its newline, so the paste that follows opens a line instead of splicing into one.
  They are the widget's own chords refined, not bound here, so they stay on the never-bind list; the context menu's Cut and Copy do the same with nothing selected.
- **A secondary click puts the caret where it lands** before the menu opens, as VS Code does, in every text view with a caret, a comparison's sides included: the menu's Cut and Copy with nothing selected take the clicked line, Paste goes there, and the spelling suggestions are the clicked word's.
  They show, with Add to Dictionary and Ignore, only while nothing is selected or that word alone is, a suggestion then going over the selection (user decision 2026-10-28): a selection of more, or a column of carets, gets none, the menu being about the selection.
  One landing on a selection, any of a column's, moves nothing, the menu being about the selection; one landing off every selection ends a column of carets at the click.
- A selection dragged within a note moves, the pointer saying so, and `Ctrl` held makes it a copy; one holding folded lines carries them too, every time, where GTK's own drag carried only what shows and left the rest behind on a move: a drag never takes away text it does not carry.
  A drag from anywhere else is a copy.
- Copy and cut put plain text on the clipboard, so a paste takes the styling of the text it lands in; a middle-click paste, GTK's own copy of the selection, is styled again once in.
- **A URL pasted over a selection in a note links it**: with one selection on one line that is not an address itself, and a clipboard holding a single `http`, `https` or `mailto` address, `Ctrl+V` writes `[selection](address)` as one undo step, written to read back as that one link: a bracket in the selection escaped (`\]`, one it escapes itself left so, nothing in a code span), and an address with a space, a parenthesis left open or shut once too often, or an angle bracket in it put between `<` and `>`.
  In an org note it is org's `[[address][selection]]`, written as org writes a link (`org-link-make-string`): the address's brackets escaped, and a zero-width space breaking a `]]` in the selection or a `]` ending it.
  Anything else is the formatted paste below in a markdown note, and the ordinary paste in a column of carets and every code file.
- **Formatted text pasted or dropped into a note becomes its Markdown or org** (user decisions 2026-11-13, 2026-11-17).
  Where another application copied HTML beside its text, as a browser, an office suite or Google Docs does, `Ctrl+V` writes what the HTML marks as Markdown, in one undo step, and a drop of it writes the same where it is let go.
  Headings, paragraphs, lists, quotes, code blocks, GFM tables and rules come over, and so do bold, italic, strikethrough, inline code, links and pictures on the web, while underline, sub- and superscript stay the HTML a note keeps (`<u>`, `<sub>`, `<sup>`) and colours, fonts and sizes are left out.
  The core reads the HTML (`markdown::from_html`) with the tag reader a diagram's labels use, so a style counts as its tag does and Google Docs' `font-weight` on a span is bold.
  Text is escaped only where a note would read it as markup, so `$x$`, `[[x]]` and `<script>` stay text.
  An org note gets org from the same reading (`org::from_html`), with headings as stars, `*bold*`, `/italic/`, `+struck+`, `_underlined_`, `^{sup}` and `_{sub}`, `=code=`, `[[url][text]]`, a picture as `[[url]]`, `#+begin_quote` and `#+begin_src` blocks and org's tables, while a heading inside a list item or a quote is its bold text and a pipe in a cell is `\vert{}`.
  Its text is escaped with the zero-width space org's manual escapes with, which Emacs and accent read as a space, so `/usr/bin/`, `*x*` and `[[x]]` stay text there too.
  A picture held in the HTML or in a file the copying application made (`data:`, `file:`) leaves its alt text behind.
  The plain text goes in instead when the HTML marks nothing, when it is a link alone showing its own address as a browser's Copy Link copies one, when all its text keeps its whitespace as an editor's or a code block's does (VS Code, JetBrains, a `<pre>`), when VS Code marks the copy as its own, and when the caret or the drop is in a code block, the front matter or a table row.
  Such a drop and one with no HTML are GTK's own, which puts in the text, and files and pictures dropped keep their own handling.
  A code tab, a CSV, the terminal, a PDF and every entry paste as they did, and so does a middle-click.
  Paste as Plain Text is the way round both, unbound because `Ctrl+Shift+V` is Paste in Terminal's chord, which a text tab, a notebook or a diagram in front answers with it.
- **An image pasted or dropped into a note becomes an attachment**, filed where the vault's `attachment_folder` says (Architecture).
  A clipboard holding an image and no text is saved as `Pasted image YYYYMMDDHHMMSS.png` (local time, PNG).
  Image files dropped on the text from another application are copied in under their own names, `name 1.png`, `name 2.png` on a clash, unless the vault already holds them, in which case they are only named.
- The note gets Obsidian's `![[name]]` at the caret or where the drop was let go, as one undo step, and undoing it leaves the file.
  The whole path is written instead where the name already finds another file; an org note gets `[[file:<path>]]`, the path from its folder, which org shows as the image.
- Text on the clipboard wins over an image.
  A code tab's paste and drop, a loose note's, and a file dropped on a tab bar are unchanged.
- **Shift+Tab takes back what Tab gave**, on the caret's line or on every line a selection covers, as one undo step.
  A list item in a note loses a leading tab or its marker's width, so a fourth-level `- ` item goes to the third, where GtkSourceView's own took off the Indent Width and skipped a level (2026-11-22).
  Any other line, in a note or in code, goes back to the indent stop before it as VS Code outdents, a makefile's leading tab staying.
  Tab over whole lines of a note gives each item its marker's width and every other line a tab, so the two keys undo each other there too.
- **A nested list item is indented the same way however it is started** (user decision 2026-12-10).
  Tab on an item, and Tab on a blank line under one before its `- ` is typed, both give the parent's indent and then spaces up to the parent's text, two under `- ` and three under `1. `, which every CommonMark reader nests alike.
  Preferences › Indent Lists with Tabs (`indent_lists_with_tabs`) makes that one tab instead, and a line already indented with tabs keeps them, as spaces in front of a tab would vanish into its stop.
- **Return after a fence that opens a block writes its closer**, a run of the same backticks or tildes, unless a fence below already closes it.
  A fence typed inside an open block closes it or is code there, so it gets none.
- **A table in a note lines up on Tab and Return**: in a GFM pipe table, a header row over a delimiter row of as many cells and not in code or front matter, either key pads every cell so each column is as wide as its widest cell, keeping the delimiter row's colons and redrawing its dashes to the width.
  An org note's table is every line opening with `|`, not in a block or a drawer, its hlines (`|-`) redrawn to the widths with a `+` where two columns meet, as org draws them, and a column one wide at least, aligned as its first cookie says (`<r>`, `<c>`, `<l>`, a width after one being ignored), else right aligned where at least half its filled cells are numbers as org reads one (`org-table-number-regexp`, `org-table-number-fraction`) and left aligned otherwise; a row added goes under the last, above an hline closing the table, as org's own Tab puts it.
  A cell is as wide as org shows it (`org-string-width`): a described link `[[url][desc]]` its description, `[[url]]` its link, emphasis markers and all, so a table org aligned stays aligned, though one holding a link looks ragged in accent, which shows a link's brackets and target.
  Return leaves the caret where it was in its cell's text; in the last row it adds an empty row, and in an empty last row it takes that row away and leaves the table on a line of its own, as an empty list item ends a list.
- Tab and Shift+Tab walk the cells, to the end of each one's text, and Tab in the last cell adds a row.
  Each key is one undo step with the padding it brought.
  A template being walked, the suggestion and a completion's selected row keep Tab first, and a column of carets takes both keys before the table can, so only a single caret lines a table up.
  A cell splits at every pipe not escaped, inside code too, as the preview reads it, and widths are display columns, a wide character taking two, so the table lines up in a monospace font.

### Bibliography

In a bibliography list, `Ctrl+Z` undoes and `Ctrl+Shift+Z` / `Ctrl+Y` redoes through the shared text history. Other bibliography commands have no default chords. The palette and Bibliography menu expose creation, import, editing, checks, merge, metadata refresh, citation keys, citation insertion/usages, attachments and manual copying/moving. Custom bindings appear under Bibliography in Keyboard Shortcuts. Bibliography source tabs use the existing editor chords and undo history.

### PDF

- Copy `Ctrl+C`; next and previous page `Space` / `Shift+Space`, `n` / `p`, `Right` / `Left` and `Alt+scroll` a page a notch, as on a diagram (Diagram); `Up` / `Down` scroll a step and are not paging.
  A page presented alone is turned by them too, and by Page Up, Page Down and the plain wheel (Zoom).
  `Alt+scroll` pages the PDF under the pointer, which need not be the focused pane's.
  Paging on stops at the last page, however far down it the reader is.
- Next Page and Previous Page are palette commands with no accelerator, fired by those keys as the tab's own: each is a typing key, and an application accelerator is dispatched at the window ahead of whatever has the keyboard, so `Space` in the table would be taken from the editor, the terminal and every entry.
- Back and Forward are the window's (History): a PDF keeps no stack of its own.
  Only jumps go in — a link, an outline row, a page typed into Go to Line, a search's first step; paging is reading, and a history of single steps would have nothing to go back to.
- Ctrl held over a link previews where it leads without following it: a band of the target page around the destination, in this document or in another PDF under that file's name, or an external link's address.
  The band is drawn at the zoom the PDF is read at, so it reads as the page will once the link is followed, though never below 100 % where it would be unreadable again, and it is as wide as the page and three eighths as tall, about a quarter of a portrait page.
  The preview stays inside the PDF pane, above the link or below it where there is no room above and slid along to keep clear of the sides, and a page too wide for the pane is drawn smaller to fit.
  The page's stand-in shows under the band until it is drawn, and a zoom takes the preview away.
  The band's corners are rounded to run alongside the popover's, 7 px inside Adwaita's 15 px corner and 8 px padding, as a diagram link's thumbnail is (`pdf::preview::paint`).
  Ctrl+click on a link follows it; anywhere else on a LaTeX build's page it is Go to Source.
- Fit Width and Fit Height from the zoom readout's right-click and the palette; Invert PDF Colours from the palette, and over an image Invert Image Colours and Copy Image.
- Drawing `Ctrl+Shift+I` opens the ring.
  Pen, Highlighter, Eraser, Line, Rectangle, Circle, Text and Select (unbound) are on the ring and in the palette, a tool picked from the palette bringing the ring out.
  `Ctrl+Return` finishes a text being typed, as it does a diagram's label; the text's own box keeps its own undo.
- Copy Selection, Copy Link to Selection, Export Highlights, Insert Sketch, Insert Picture…, Add Page Before, Add Page After and Delete Page are in the palette and the page's menu, Move Page Up and Move Page Down in the palette, all unbound: the thumbnail strip is where pages are organised by pointer.
- Go to Source (the page's menu) and Show in PDF (a `.tex` tab's menu) are in the palette too, unbound: Ctrl+click is Go to Source's pointer, and no free chord says either.
- Select's Cut Selection `Ctrl+X`, Copy Selection `Ctrl+C`, Paste into PDF `Ctrl+V`, Duplicate Selection `Ctrl+D` and Delete Selection `Delete` or `Backspace` are the tab's own keys, as Copy is, and `Ctrl+D` is Duplicate Line's chord, which a PDF in front leaves to the page.
  Select All Drawings is `Ctrl+A` while Select is in hand, and in the palette.
  Paste into PDF pastes another application's picture or text too.
  While Select holds something the arrows move it a point, ten with Shift, each press a step for Undo, and `Escape` lets go of it, the arrows paging again, once it has put away the ring's Colour swatches if they were out.
  With Select in hand Ctrl+click adds a stroke or lets go of it, Ctrl+drag copies what Select holds and Shift+drag keeps a move to one axis, and Go to Source is the page's menu's.
  The six Recolour Selection commands are in the palette, unbound.
- `Ctrl+Z` takes back the last stroke, text, erase, move or page edit of this session, tool in hand or not, and `Ctrl+Shift+Z` or `Ctrl+Y` makes it again, as in a note; `Escape` puts the pen down, once Select has let go of what it held.
  They are the tab's own keys, like Copy, so an entry with the keyboard, the find bar's included, keeps its own undo.
  Undo PDF Edit and Redo PDF Edit are also the header's two buttons and palette commands.
- Find and Go to Line keep their chords; over a PDF they search the document and go to a page.
- In a form `Tab` and `Shift+Tab` go from field to field, `Space` or `Return` presses the field the ring is on, the arrows move a radio group's pick and `Escape` takes the ring away (PDF Forms).
  In a text field's editor `Return` fills in a field of one line and `Ctrl+Return` any field, as it finishes a text typed onto the page.
  Reset Form is in the palette, unbound.

### Diagram

- The canvas's own keys, as a PDF's are, firing actions the palette lists without an accelerator: Undo Diagram Edit `Ctrl+Z`, Redo `Ctrl+Shift+Z` / `Ctrl+Y`, Delete Selection `Delete` / `Backspace` (the arrows on it left where they are drawn, as draw.io's), Delete with Edges `Ctrl+Delete` / `Ctrl+Backspace`, Select All Shapes `Ctrl+A`, Cut, Copy and Paste into Diagram `Ctrl+X`, `Ctrl+C` and `Ctrl+V`, Edit Label `Return` (or any character typed over one selected shape, which becomes the label's first), Next and Previous Diagram Page `Page Down` / `Page Up`, and while it is presented `Space` / `Shift+Space`, `Right` / `Left` and `n` / `p` too, with `Home` and `End` going to its first and last page as a PDF's do, its other keys then doing nothing (Views).
  The arrows nudge the selection a unit and Shift+arrows ten; Space held pans; `Escape` puts the ring's Colour swatches away, then the tool down, then clears the selection.
- Duplicate Selection is `Ctrl+D`, Duplicate Line's chord, and Group `Ctrl+G`, Go to Line's, which a diagram in front answers and a presented one leaves to Go to Line, going to a page as over a PDF; `Ctrl+Return` finishes a label being edited; `F2` stays the file's Rename.
- The tools (Select and Move, Add Rectangle, Add Ellipse, Add Shape, Add Text, Add Connector, Add Image…), Ungroup, Bring to Front, Bring Forward, Send Backward, Send to Back, Copy Position, Paste Position, Copy Size, Paste Size, Copy Style, Paste Style, and Add, Rename, Delete, Move Up and Move Down Diagram Page are unbound, on the ring and in the palette; a tool picked from the palette brings the ring out, and the same tool twice puts it down.
  draw.io's chords for the order are Search Pane's `Ctrl+Shift+F` and Info Pane's `Ctrl+Shift+B` and two `Ctrl+Alt+Shift` chords that Never bind leaves to the desktop, so the four stay unbound and are reached from the Properties pane's Order row, the canvas's menu and the palette (user decision 2026-11-22).
  The page commands act on the page shown, Add putting a page after the last: the thumbnail strip is where pages are organised by pointer.
  Go to Diagram Page…, Add Diagram Page Before and After, Fit Width and Fit Height are unbound too, in the palette, the first three also on the status bar's page count and the last two on the zoom readout's right-click.
  Invert Diagram Colours is unbound and in the palette alone, and so are the six Recolour Selection commands.
  Clear Waypoints is unbound as well, in the palette, the canvas's menu and the Properties pane, while Add Waypoint and Remove Waypoint are the menu's alone, since only it has a point to act at.
  Reverse Arrow is unbound too, in the same three places, because draw.io's `Ctrl+R` is Open Recent here.

### Notebook

- Undo Notebook Edit `Ctrl+Z` and Redo `Ctrl+Shift+Z` / `Ctrl+Y` are the notebook's own keys, as a diagram's canvas's are, the header's two buttons too, and so are Insert Cell Below `Alt+B` (Jupyter's `B`; `Alt+Return` is Quick Fix's, user decision 2026-10-22), Insert Cell Above `Alt+Shift+Return`, Split Cell `Ctrl+Shift+-` and Move Cell Up / Down `Ctrl+Shift+Up` / `Ctrl+Shift+Down` (user decision 2026-10-20).
  `Ctrl+Shift+Up` / `Down` select by paragraph everywhere else, as GtkTextView does, and move the cell in a cell only, `Alt+Up` / `Down` being on the never-bind list and `Shift+Alt+Up` / `Down` adding carets.
- Insert Markdown Cell Below, Delete Cell, Change Cell to Code, to Markdown and to Raw (an `.ipynb`'s) and Join with Next Cell are unbound; every cell command acts on the selected cell, Split Cell at the caret, and is in the palette and on the cell's buttons and More menu.
- Run Cell is `Ctrl+Return`, Insert Line Below's chord, which a notebook in front answers, and Run Cell and Advance `Shift+Return`, the notebook's own key: Jupyter's and VS Code's (user decision 2026-10-20).
  Run All, Interrupt Kernel, Restart Kernel, Shut Down Kernel, Clear Outputs and Clear All Outputs are unbound and in the palette; Clear Outputs is on the cell's More menu beside Run Cell, Shut Down Kernel only in the palette but as the kernel strip's Stop while a kernel starts, and the rest on that strip, Interrupt Kernel as its Stop.
  Debug Cell is unbound too, on the cell's More menu after Run Cell and on the kernel's strip, Start Debugging's `Ctrl+F5` doing it while the notebook is in front.

### Graph

- The graph's own Show Whole Vault, Show Unresolved Links, Show Tags, Show Images, Show Orphans, Show Arrows and Reset Graph (unbound), beside Show Graph `Ctrl+Shift+M` (Views).
- Typing over the graph opens its pane's find bar on what is typed, which hides every node its query does not answer (Graph).
  Enter steps through what it found as in every bar, and Escape closes the bar with the keyboard on the node found and the graph whole again.
- On the canvas the arrows move the keyboard to the nearest linked node that way, or else the nearest node that way, and Enter opens its file beside the graph as a click does.

### History

- Back / Forward `Alt+Left` / `Alt+Right`, and the mouse's side buttons (8 and 9) through the same actions.
- **One history per window** (user decision 2026-10-25), of places rather than tabs: a document and a position in it, a caret, a caret in a notebook's cell, a PDF's page anchor or a diagram's page.
  Back goes to the tab that holds the place, in whichever pane, with the keyboard, and that pane becomes the active one.
  A PDF's page edit takes its places with the pages, and a rename or move takes them with the file.
- What goes in is a jump — a wikilink followed, a search hit opened, Go to Definition or References landing, a page or line typed into Go to Line, a find's first step (so Back returns to where the search began), an Outline row, the next or previous conflict, a switch to another document in the active pane, a move to another pane — and an edit, coalesced: keystrokes within ten lines and ten seconds of the last entry replace it, so a typed paragraph leaves one mark.
- **A caret taken ten lines or more at once leaves the place it was at** (user decision 2026-11-03), as VS Code's does (`TextEditorPaneSelection`), whether a click, Page Down or Ctrl+End took it, so walking line by line adds nothing.
  In a notebook the distance is counted in the lines of its cells joined, so arrowing into the next cell adds nothing and a click in a far one does, and typing in a cell leaves its place as typing in a note does.
  Places where the reader already is — the last edit's, say — are passed over, so Back never seems to do nothing.
- A hundred places.
  A closed file's places stay: Back to one opens the file again in the active pane, at the place (user decision 2026-10-25, as VS Code does).
  A shell's and a comparison's go with their tab, there being nothing to open again.
- **A caret's place is a mark in its buffer**, so Back lands on the character the reader left however the text around it was edited since; a mark dies with its place, and with its tab, which leaves the line and column it had reached.
  Where the whole text was replaced since, a reload from disk, it lands on the line and column the place was taken at.

### Zoom

- Zoom In `Ctrl++` (also `Ctrl+=` and the keypad), Zoom Out `Ctrl+-`, Reset `Ctrl+0`, `Ctrl+scroll` over a document, a PDF, a diagram, an image, the preview or a terminal, and a two-finger pinch over a PDF, a diagram or an image — never the chrome, which keeps the system interface font.
- The chords go to the active tab: a PDF fits its pages, an image is given a size of its own and centred, a terminal scales its own font (a grid of columns, not a page of prose), a document scales the display-wide one, a diagram's comparison zooms its drawing as a diagram's tab does, and a status page and any other diff have no zoom.
  The preview is zoomed with the editor, so presentation follows.
- A step is a tenth for the document font, a PDF page and an image alike, from the chord, the wheel or a pinch, and lands on the next tenth: a page fitted at 137 % steps to 140 %.
  A pinch follows the fingers in the same tenths, around the point between them.
  A two-finger scroll with Ctrl takes a step every 40 px of it, about what a wheel notch scrolls, so a swipe zooms a few tenths and never a tenth an event (`zoom::wheel_steps`).
  A step is taken from the zoom asked for, never read back off the rendered pixels, and counted in whole percent, so a zoom a hair off its tenth still moves.
- A wheel notch keeps what is under the pointer under it on a PDF page, an image and a notebook alike, and a pinch what is between the fingers.
  A PDF, a diagram, an image, a notebook, a note and its preview stop coasting before they zoom, after a fling or back off an edge, because GTK coasts in the pixels of the scale it began at and would carry what is read off to another place.
  A touchpad's pinch can begin with such a coast, since libinput may take up to its first 300 ms for a two-finger scroll.
  A chord, having no pointer, keeps a PDF's reading position, the view's top-left corner, the line at the top of a notebook's view, and the middle of an image's view, as a diagram's.
  A page or an image narrower than the view is centred in it, so that point stays put only once it fills the view.
- The range is a tenth to eight times for a page or an image, a half to triple for the document font.
- The readout at the end of the status bar is the Reset control: clicking it is `Ctrl+0` — 100 % for a document, Fit Height for a PDF, though a PDF opens at Fit Width.
- Fit Height fills the viewport's height with one page, edge to edge, landing on the top of the page being read: any margin would only show the next page.
  Presented at Fit Height, each page is shown alone, centred in the view across and down with nothing of the pages before and after it, as Evince and Okular present a page (user decision 2026-11-22), while reading ends at the last page's bottom.
  Every turn goes a whole page, a wheel's notch or 40 px of a swipe, Up, Down, Page Up and Page Down among them, and a pan or a scrollbar lands on the nearer page, so no two pages ever share the view.
  Zoomed while presented, the pages read on in one column as they do outside presentation, until Fit Height comes back.
  A turn goes on from the page at the top while the whole of it is on screen, since the middle of the viewport may already lie on the next one, and a presented PDF's count names that page too (Status bar).
  A pane too narrow for that fits the width, so the whole page stays on screen.
- A PDF always shows its zoom (`Fit Width`, `Fit Height` or `N %`), fitting being a zoom too, and an image likewise (`Fit` or `N %`); a document and a terminal only off 100 %; a status page, a diff and a window with no tab never.
  Right-clicking it over a PDF offers Fit Width and Fit Height in a menu opening upwards, the bar being the window's bottom edge; the readout takes that press whatever the tab, so it never reaches the window handle under it.

### Terminal

- New Terminal `Ctrl+J`; `Ctrl+W` closes the tab and ends the shell, where closing the window does not.
  New Remote Terminal…, New Local Terminal, Save Session… and Close Session are unbound.
- In a window of shells with no note in front, `Ctrl+S` saves the session; a focused shell keeps that chord, so Save Session is in the primary menu and the palette.
- Inside a shell, Copy in Terminal `Ctrl+Shift+C` and Paste in Terminal `Ctrl+Shift+V` are rows like any other: they rebind, list in the palette and name the shell's menu items.
  Over a text tab, a notebook or a diagram `Ctrl+Shift+V` is Paste as Plain Text.
  `Ctrl+PageUp` / `Ctrl+PageDown` stay `AdwTabView`'s.
- **A focused shell wins by default**: while a terminal has the keyboard the window keeps a small reserved set and unbinds the rest of this table, so `Ctrl+A`, `Ctrl+C`, `Ctrl+D`, `Ctrl+K`, `Ctrl+L`, `Ctrl+R`, `Ctrl+U` and the rest of readline behave as in any terminal.
  Reserved: `Ctrl+W`, `Ctrl+Tab`, `Ctrl+J`, `Ctrl+E` (Go to File), the three zoom chords, `F11`, the Move Tab chords and any Move Divider is given, and every chord spelled with both `Control` and `Shift`; while a debug session runs, its seven chords as well (Debugging).
  A presented shell gives up `F5` and `Esc` as well, which leave presentation (Views).
- **A click gives a shell the keyboard, and takes it back** (user decision 2026-10-16): a click on a shell's tab gives the shell the keyboard, from another tab of its pane as from anywhere else, so a tab clicked to is typed into.
  A second click on that tab leaves the keyboard on its label, where the whole table is the window's (Editing), and a click outside the shell's tab on chrome that takes no focus — a header bar, the title, the status bar, a tab bar's empty end — takes it to nothing, the window's chords but the editing ones applying again.
  A click that drags, the window or a divider, and the one that brings the window back to the front leave the shell its keyboard.
- **Forward All Keys** (Preferences → Terminal, `forward_keys_to_terminal`) hands a focused shell the reserved set too, for a program that binds those chords itself.
  The window keeps Copy and Paste in Terminal — they act on the shell, and a terminal sends `Ctrl+Shift+C` on as `Ctrl+C`, which would interrupt the program instead of copying — and `AdwTabView`'s own `Ctrl+PageUp` / `Ctrl+PageDown` and `Alt+1` to `Alt+9`, which are not in this table: they are how the keyboard leaves such a shell.
  A change applies to the shell that has the keyboard at once.
- The rule lives at the window, not on the shell: GTK dispatches application accelerators at the window ahead of the VTE, so unbinding them is the only way a key gets through.
- `Ctrl+W` is the budgeted cost — readline loses delete-word, which `Alt+Backspace` still does; `Ctrl+E` is the same trade, end-of-line being `End` too; the zoom chords are the same trade, a terminal having its own zoom; `F11` means nothing to readline or curses and is what GNOME Terminal keeps.
- A rebound chord follows the rule of the default it replaced.
- A user's command (Terminal) follows the general rule (user decision 2026-10-28): its chord stays the window's in a focused shell only when it is spelled with both `Control` and `Shift`, any other being the shell's there.
- **A terminal editor keeps `Ctrl+W`, `Ctrl+E` and `Ctrl+J`** (user decision 2026-11-04), which Vim, Helix and the rest bind, and leaves the window the rest of a shell's reserved set, so `Ctrl+Tab`, the Move Tab chords, zoom, `F11`, every chord spelled with both `Control` and `Shift`, `Ctrl+PageUp` / `Ctrl+PageDown` and `Alt+1` to `Alt+9` still leave it.
  Its tab closes by its ×, the tab menu or the palette.
  Forward All Keys and a debug session's chords treat it as they treat a shell.
  Its view is told from a shell's by its widget's name (`terminal::EDITOR`).
- The table is the application's, one for every window, so the shell that narrows it is the one in the active window: moving to another window gives that window its chords back.

### Dismiss

- `Escape` is the way out of whatever is up, one thing per press.
- While a `Ctrl+Tab` chord is held it goes back to the tab the chord started from and does nothing else, ahead of everything: the chord is what is up, its card on screen or not.
- In presentation mode it ends presentation and does nothing else, ahead of the rest, so a presented shell or preview cannot keep it.
- Otherwise it brings the hidden chrome back, takes no key from anyone, and the nearest thing over the document takes it: the word popup, painted ghost text or a signature popover; failing that, the focused pane's find or go-to-line bar, from the bar or the document (only that pane's, so a query in the other half of a split survives); failing that, the comparison or the merge the pane's tab hosts stops, as Stop Comparing does.
  A diff that is a tab of its own is closed like any tab.
- A primary click outside the palette, Preferences, Keyboard Shortcuts or About closes it, as Escape does, and reaches nothing under it, a bottom sheet in a window under 450 × 360 px included.
  An `AdwAlertDialog` stays, its question waiting for an answer, and so does a dialog under one (Preferences under Restore Defaults' question): libadwaita keeps an alert floating at every window size, and a floating dialog's dimming closes nothing.
- It has no `GAction` and no palette entry: it names no one thing.

### Panes

- Sidebar `F9`, Files / Search `Ctrl+Shift+E` / `Ctrl+Shift+F`, Info `Ctrl+Shift+B`, Git `Ctrl+Shift+G`, Outline `Ctrl+Shift+W`, Properties `Ctrl+Shift+A` (a diagram's), Show Hidden Files (unbound, also in Preferences → Files), Sort Files… (unbound, the Files pane's menu).
- The pane chords carry Control and Shift, so they stay the window's while a shell has the keyboard and open their pane from a shell too, unless Forward All Keys gives the shell them as well.

### Git

- Sync (unbound): pull then push, from the pane's button, the status bar's branch or the palette — one action, syncing the repository the active document sits in.
  Sync All Repositories (unbound) is the chooser's Sync All.
- Accept Current Change, Accept Incoming Change and Accept Both Changes (unbound) resolve the conflict block holding the caret, Accept All Current Changes and Accept All Incoming Changes (unbound) every block in the file as one undo step, Mark Resolved (unbound) is the merge view's check, Next Conflict and Previous Conflict (unbound) put the caret on the next block's `<<<<<<<` line, going round at the ends; each says so in a toast when there is none.
- Stage Hunk, Revert Hunk, Take Hunk and Keep Both Versions (unbound) are the buttons on the band of the comparison's hunk holding the caret; each says so in a toast when there is none.
- Show Drawing, Next Change, Previous Change and Show Old Version (unbound) act on a diagram's comparison, the last three while its drawing is shown, where `n`, `p` and `o` on the canvas are their keys.
- Merge Branch…, Abort Merge and Delete Branch… (unbound) act on the repository the pane shows, the one whose conflicts it lists.
  Merge Branch… is also the branch popover's last button and puts the pane on screen; Abort Merge is the merge banner's Abort and says so when there is no merge to abort; Delete Branch… is the popover's trash buttons by keyboard and puts the pane on screen.
- Initialize Git Repository (unbound) is the palette's alone, the pane not being there to hold a button in a vault without a repository; its row is greyed, saying why, where the vault root is in a repository already, and the call refuses it there too: a `git init` there would nest a second repository in the first.

### Notes

- Rename `F2`, Move to Trash `Delete` (tree only), Delete… (a remote vault's Move to Trash, unbound), New from Template… `Ctrl+Shift+D`, Insert Template… (unbound).
- Each template that names an `accent-target:` is also a command of its own, New and the template's name, which does what New from Template does with that template.
  It is unbound until its palette row is given a chord, and a template without a target has no such command, since New from Template has nowhere to put its note.
- A name with `/` in it is a path from the file's own folder, `..` included, so Rename is the move too and the keyboard needs no second dialog.
  It opens with a file's name selected up to its last dot, so typing keeps the extension, and a folder's selected whole.
- A template names where its notes go with an `accent-target:` front-matter line, so `accent-target: Daily/{{date:%Y-%m-%d}}.md` is the daily note, and asking twice in a day opens the one already made.
  The directive never reaches the note.
- New File uses its typed name for the destination; its template picker fills content only. New from Template follows `accent-target:`.
- Insert Template… puts any template at the caret of the open note, whose stem is its `{{title}}`: a meeting is typed into the day's note, not filed as one.
- Every `{{cursor}}` is a stop: the first takes the caret, Tab moves to the next and past the last to the template's end, Shift+Tab back, Escape leaves the rest.
  So a template asks for its fields in the editor, with `#` and `[[` completion, rather than in a dialog, and Templater's prompts and pickers are left out.
  Stops and a completion's placeholders are all Tab walks: GtkSourceView gets no snippet files, so Tab after a word expands nothing.
- The placeholders are strftime's — `{{date}}`, `{{time}}`, `{{date:%Y-%m-%d}}`, a signed day offset `{{date-1}}` / `{{date+3:%A}}`, `{{title}}`, `{{cursor}}`: one small mapping instead of a moment.js subset.
- **Rename and New File are one rule**: both take the name as typed, read `/` as a path from the folder they were opened on, create the folders it names as New Folder would, and show the vault-relative destination in a dim line under the entry, the only place `../Archive/note.md` says where it lands.
- New File with a name ending `.ipynb` writes the empty notebook nbformat writes, one empty Python code cell, rather than an empty file, so it opens as a notebook (user decision 2026-10-20: no command of its own; marimo is left out).
- New File with a name ending `.pdf` offers New Drawing's page sizes under the name, shown once the name says PDF, and writes that blank page rather than an empty file, which no reader opens; it opens with the pen down, as a drawing does.
- A dot-named name is taken like any other (`.gitignore`, `.config/init.lua`), and while Show Hidden Files is off the toast says the file is hidden, so it does not seem to vanish; only what the vault never lists is refused: `.git`, `.trash` and the temporaries.
- **A typed path completes**: the folders under what the path names so far are listed under the entry as it is typed, and the folder button beside it shows the same list for an empty entry.
  Folders only: the last segment is a name being invented.
  The list is a revealer inside the form, pushing the buttons down: GTK4 has no replacement for `GtkEntryCompletion`, and in a dialog this small any popover lands on the buttons.
  Its rows are the palette's pills (`.navigation-sidebar`) on a card, in Open Remote… as in the name dialogs.
- **The keyboard never leaves the entry**: Down opens the list and steps into it, the arrows walk it, Tab takes the selected row or else the first, Escape puts the list away before closing the dialog, and Return takes a row that was arrowed to and otherwise confirms — nothing is selected until aimed at, so a finished path confirms on Return.
  The entry stretches with the dialog, whose width the list decides.
  Nothing is created until the dialog is confirmed.
- Renaming a note out of `.md` is the one rename that asks first: the file stays in the vault, searchable and still found by a link naming its stem, but it stops being a note — it opens as plain text, and its own links and tags are no longer read.
  Update Links cannot cover it, leaving those links nothing to rewrite.

### Code

- Go to Definition `Ctrl+Shift+Return` / `F12` / Ctrl+click, one question for every text tab and code cell, asked about the text as it stands: on a note it follows a link — offering New File with the path typed in where nothing answers to it, and landing on the heading or the block (`#^id`) its anchor names, and going to the top of the note with a toast for one the note does not have, as a click in the preview does — and an external link (any `scheme://`, `mailto:`, `tel:`, `sms:`; never `file:`, `javascript:` or `data:`) goes to the system.
  A bare `http(s)://` or `mailto:` URL under the caret opens in the browser from any text tab, ahead of the language server (a URL is not a symbol), and Ctrl+hover underlines it as it does a link.
- Quick Fix `Alt+Return`, an editing chord: Lean's "Try this", clangd's fix-its and tweaks, rust-analyzer's fixes and assists (Language servers).
  VS Code's `Ctrl+.` is GtkTextView's emoji chooser here; Quick Fix takes `Alt+Return` in a notebook's cells too, Insert Cell Below moving to `Alt+B` (user decision 2026-10-22).
- Source Action… is unbound, in the palette and in a code tab's right-click menu beside Quick Fix… (user decision 2026-10-26).
- Fold / Unfold `Ctrl+Shift+[` / `Ctrl+Shift+]`, Fold All / Unfold All from the palette.
  Fold takes the innermost block holding the caret; the gutter chevron beside a block's first line is the same by pointer.
  A block shut over a column of carets brings each caret it hides out to the end of its header, those meeting there merging, and the column stays up, as in VS Code.
- A shut block keeps to the lines it hid: text typed, pasted or inserted next to it stays in sight, and a line put between its header and what it hides opens it.
- Up and Down pass over a shut block as over one line, with Shift and by the page too, at one caret and at a column, so no caret lands out of sight; with nothing shown past a block at the end of the text, Down stops at the end of its header.
  Add Caret Above / Below goes by the lines of the text instead and opens the block (Editing).
- Nothing folds until a language server says what the blocks are, so there is no chevron column before it answers.
  Both chords carry Control and Shift, so they stay bound while a shell has the keyboard.
- Restart File in Language Server (palette, no chord) closes the document at its server and opens it again with the buffer's text: Lean's Restart File, which reads the imports afresh after a `lake build`; as the server's last document it restarts the server.
- Select Python Environment (palette, no chord) opens the Code pane's Python Environment dropdown, which chooses the vault's interpreter for notebooks, Python debugging and language analysis (Notebook, Running), while a strip is up under it.

### Debugging

- Start Debugging `Ctrl+F5`, Toggle Breakpoint `Ctrl+F9`, Run Without Debugging, Remove All Breakpoints and Add to Watch (unbound).
  With a Python notebook in front `Ctrl+F5` is Debug Cell, and `Ctrl+F9` takes the selected cell's caret line.
- While a session runs, VS Code's keys (user decision 2026-10-17): Continue `F5`, Stop Debugging `Shift+F5`, Restart Debugging `Ctrl+Shift+F5`, Pause `F6`, Step Over `F10`, Step Into `F11`, Step Out `Shift+F11`.
  They are the Code pane's strip and the palette's as well, each greyed on the strip and out of the palette while the session cannot take it.
- Outside a session the seven mean nothing, so `F5` presents, `F10` opens the primary menu, `F11` goes fullscreen and `F6` is GtkPaned's (Widget chords).
  While one runs, Presentation, Primary Menu and Fullscreen give their chords up and keep their palette entries; `F5` continues in presentation too, and `Esc` still leaves it.
- The window hears them ahead of whatever has the keyboard, so they step from the Files tree, the editor and a focused shell alike: the program's own terminal gives them up, as VS Code's terminal skips its debug commands, and Forward All Keys hands them to the shell with the rest.
  A dialog keeps them, so the rebind dialog takes `F5` as a chord.
- A session's chord may equal the one it shadows without a clash; two of the session's own may not share one.
- Toggle Breakpoint is an editing chord (Editing): it puts a breakpoint on the caret's line of the tab in front, or takes it off, and does nothing in a file no debugger runs.
  Remove All Breakpoints clears every file's in the window, open or not, and a running program's with them.

### Completion

- Down selects the first row and walks down, Up walks back to none, Page Down and Page Up go seven rows.
  Return and Tab accept the selected row; with none selected they are the editor's, a newline or an indent, and the popup goes.
  A Lean abbreviation typed out in full is selected already, so `\to` Tab writes `→`; Up takes the selection away.
  Escape closes the popup and nothing behind it.
  A server's commit character accepts the selected row and is typed after it (Language servers).
  A click accepts a row.
  `Ctrl+Space` asks at the caret, over a column of carets too, where what the popup does not take goes to the primary caret and ends the column.
  Every other key is typed into the text and narrows the list; the input method's keys stay its own while it composes.

### Ghost text

- `Tab` accepts the suggestion after the caret, `Ctrl+Right` takes its first word, `Esc` dismisses it, and typing what it shows shortens it rather than dismissing it.
- None of them carries a `GAction`: each means something else when there is no suggestion, which is most of the time, and still does (`Tab` indents, `Ctrl+Right` moves by word).

### Views

- Toggle Preview `Ctrl+M` (a note's or a notebook's preview tab and back, Preview and Notebook), Toggle Minimap (unbound), Show Graph `Ctrl+Shift+M` (Graph), Presentation `F5`, which is Continue while a debug session runs (Debugging), and Laser Pointer `L` while presenting.
- Presentation hides the sidebar, the other panes, the tab bars and both header bars, and shows the note rendered.
  The presented pane stays where it is in the pane tree with the branches beside it hidden, so its find bar and its `Ctrl+Tab` card stay its own and every divider is where it was afterwards; the rendered note is the preview laid over the pane's tabs.
  A tab that draws its own document — a source file, a PDF, a diagram, a notebook, an image, a diff, a terminal, a note's preview tab — is presented as it is; a PDF shows one whole page at a time meanwhile, alone and centred (Zoom), and gets its zoom back afterwards.
  A presented notebook is read only and runs nothing, its cell buttons and the strips that add cells put away, and its markdown cells and markdown outputs rendered as its preview tab renders them (user decision 2026-11-13), their sources back afterwards; the selected code cell's editor keeps the keyboard, and over a rendered cell the notebook reads with the preview tab's reading keys.
  A diagram is a slide deck: each page is fitted as it is shown, Space, Page Down, Right, `n` and a wheel notch down go to the next, Shift+Space, Page Up, Left, `p` and a notch up to the one before, and Home and End to the first and last, and leaving gives back its zoom, and its scroll if the page is the one it began on.
  The drawing ring goes away meanwhile, a PDF's and a diagram's alike, and the tool in hand is put down (a PDF back to reading, a diagram to select), a diagram's label being edited finished and its selection let go, so a click never draws on what is presented; leaving brings the ring back as it was, with no tool in hand.
  A presented diagram is read only: a click selects nothing and follows a shape's link, a drag moves the page rather than what is on it, its menu stays shut and its keys do nothing but page, `Ctrl+G` going to a page and `Ctrl+F` finding a label as they do over a PDF, so only paging, finding, links, zoom and panning are left.
  What is presented has the keyboard, from F5 and from each tab a held `Ctrl+Tab` steps to — the rendered note, a source file, a PDF, a diagram, an image, a shell — so Space, Page Down, the arrows, Home and End read it as they do outside presentation and a shell takes typing; F5 and `Esc` still leave it, ahead of a presented shell too, which gets neither, though `Esc` closes the find bar first while it is up.
  The find bar, a menu of the status bar and `F10`'s menu give it back as they close, and Back or Forward within a note presented rendered leaves it on the page, never on the editor under it.
  A pane's chord, as `Ctrl+Shift+F` is Search's, brings the sidebar up beside what is presented with the keyboard in it, and `Esc` there takes the sidebar away again and gives the keyboard back, presentation staying on until the next `Esc` (user decision 2026-11-28).
  Leaving gives the keyboard back to the document in front.
- `L` puts a laser pointer over whatever is presented and takes it away again, as leaving presentation does, Xournal++'s laser highlighter (user decision 2026-11-18).
  A press and drag draws a translucent red stroke 12 px wide over the pane and never on the document, which meanwhile neither selects, follows a link nor moves its page, though the wheel and the keys still read it.
  The stroke is drawn smooth as it goes, since it mostly circles or underlines something: points closer than half its width to the last one kept are dropped as the hand's tremor, and the rest have their corners cut twice (Chaikin), so the freehand shape stays and is never snapped to a figure.
  The press still gives what is presented the keyboard, as a click on it does, from wherever the find bar, a menu or the sidebar left it.
  The pointer meanwhile is the dot a press leaves, as wide and as red as a stroke, in place of whatever cursor the document would show (user decision 2026-11-25).
  It goes once the pointer has rested three seconds, as PowerPoint's Automatic pointer does, and comes back with the next move or press, a key being neither.
  Moved without a press, the dot draws a comet's tail behind it as Google Slides' laser does, the way it went over the last 150 ms tapering to nothing, so a fast move leaves a long tail and a still pointer none, and a press draws no tail.
  The strokes stay half a second after the last one ends before they fade out together, unless a press brings them all back first.
  Where the keyboard types the letter, in a presented shell or source file, the find bar or a dialog, `L` types it and the palette's Laser Pointer or the status bar's toggle puts the pointer up instead.
- It does not resize the window: fullscreen stays `F11`'s, so the two compose.
- The bars go through `AdwToolbarView::set_reveal_top_bars(false)`, not the opacity fade, which would leave an empty band; the pointer-motion reveal is off meanwhile.
- The status bar alone comes back while the pointer rests on its strip at the bottom of the document column, over the document rather than pushing it up, so nothing reflows under the pointer; it goes when the pointer leaves the strip or the window.
  A menu opened from it (the page count's, the zoom's Fit Width and Fit Height) keeps it up until the menu closes, wherever the pointer goes to pick from it, since the menu goes with the bar; then the pointer decides again.
  The toasts go up by its height while it shows and back down after it, so neither covers the other.
- It is not saved in the session: a window restored without chrome would be hard to leave.

### Window

- Fullscreen `F11`, Preferences `Ctrl+comma`, Keyboard Shortcuts `Ctrl+?`, Primary Menu `F10`, About accent (unbound); `F11` and `F10` are Step Into and Step Over while a debug session runs (Debugging).
- **Keyboard Shortcuts** is libadwaita's shortcuts dialog over this table as it stands (`shortcuts.rs`): every bound command under this chapter's headings, a rebound one with its new chord, an unbound one left out, and the keys a PDF, a diagram's canvas, a notebook or presentation answers itself beside their commands (a presented diagram's paging aside), Duplicate Selection, Group and Run Cell with the chords they borrow.
  The palette's command mode lists every command that applies to the window as it stands, bound or not, and is where one is rebound.

### Tab menu

- Copy Name, Copy Relative Path, Copy Absolute Path, Show in Files, Reveal in Sidebar, Move to New Window, Pin Tab and Unpin Tab, Open as Text with Open as Image, Open as Diagram and Open as Notebook, and a terminal editor's Open in Accent's Editor, all unbound: what a tab's menu offers, from the palette on the active tab.

### Tabs and panes

- Next / Previous Tab `Ctrl+Tab` / `Ctrl+Shift+Tab`, `Ctrl+PageUp` / `Ctrl+PageDown`, `Alt+1` to `Alt+9`; Split Right `Ctrl+\`, the other three sides from the menus and the palette; Move Tab Left / Right `Shift+Alt+Left` / `Shift+Alt+Right`, Up and Down from the menus and the palette; Move Divider Left / Right / Up / Down from the palette, unbound.
- The first pair walk the window's tabs in most-recently-used order (Tabs); the rest stay `AdwTabView`'s, stepping along the bar and picking by number being what it means by them.
- `AdwTabView` gives up the two Tab chords and both Home / End pairs, whose capture-phase bindings took GtkSourceView built-ins from the never-bind list.
  The chords it keeps — `Ctrl+PageUp` / `PageDown`, `Ctrl+Shift+PageUp` / `PageDown`, `Alt+0` to `Alt+9` — are listed in `panes::CHORDS`, so the rebind dialog refuses them by name rather than let a command shadow the bar.
- Next and Previous Tab and the four Move Tab actions are in a shell's reserved set, as Close Tab is: a tab chord must mean the same over every tab.
- **Close Tabs in Pane** (unbound) closes every tab of the active pane but the pinned ones, which stay as VS Code keeps them, the least recently used first, each as Close Tab closes it: one whose edits cannot be written is asked about and stays on Cancel.
  The pane goes with its last tab, as any pane does, so one holding a pinned tab stays.
- Move Tab moves the tab into the pane that way and splits one off where there is none, so the chord works in a single-pane window; the tab takes the keyboard with it.
  `Ctrl+\` and its siblings stay the always-split.
  Plainer arrows were taken: `Alt+Left` / `Right` are Back and Forward, `Shift+Alt+Up` / `Down` the carets, `Alt+Up` / `Down` on the never-bind list.
- **Move Divider** moves the divider of the nearest split around the active pane that runs that way — left and right a side-by-side split, up and down a stacked one — and does nothing where there is none.
  A step is a twentieth of the split on a grid anchored at the centre, where a split starts and a double-click puts it back, so the centre is always one press away; it stops at a pane's minimum width.
- **Move Divider has no chord** (user decision 2026-10-13): the obvious four, `Ctrl+Alt`+arrows, are GNOME's workspace switching (`switch-to-workspace-*`), which a stock desktop takes before the window sees them.
  The palette runs the four, and `[shortcuts]` or the rebind dialog gives them chords, which a shell then leaves to the window as it does Move Tab's: arranging panes has to work from any of them.

### Never bind

`Super`+anything (the shell owns it), `Alt+Tab`, `Alt+F4`, `Alt+F7`, `Alt+F8`, `Ctrl+Alt+*` (workspace switching), `F1` (help), `Ctrl+Shift+U` (IBus unicode entry), `Ctrl+Space` (input-method switch), and the GtkSourceView built-ins (`Ctrl+Z`/`Ctrl+Y`, `Ctrl+A`, `Ctrl+X`/`C`/`V`, `Alt+Up`/`Alt+Down`, `Ctrl+Home`/`Ctrl+End`, `Ctrl+Shift+Home`/`Ctrl+Shift+End`).

### Rebinding

- The table is the set of defaults.
  The accelerator beside a command in the palette is a button, its keys drawn as the shortcuts dialog draws them (`AdwShortcutLabel`): clicking it asks for a new chord, Backspace unbinds the command, Restore Default puts the default back.
- Overrides live in `[shortcuts]` in `config.toml`, keyed by full action name (`"win.save" = ["<Control>s"]`), only what the user changed being written, so the table keeps deciding the rest.
  An empty list is deliberately unbound, and an unbound action still lists in the palette wherever it applies, so nothing becomes unreachable.
- A chord in use is refused by naming the command that holds it; a clash from a hand edit is marked on both rows, or on the command's alone where the tab bar keeps the chord.
- A user's command (Terminal) is `win.command-<i>`, in the file's order, unbound unless its entry names a `shortcut`; rebound from the palette, its one chord is written to that entry, not to `[shortcuts]`, and Restore Default leaves it unbound.
- A template's command (Notes) is `win.new-template-` and the template's vault-relative path, every byte but an ASCII letter, a digit or a dot written as `-` and two hex digits (`Templates/Daily.md` is `win.new-template-Templates-2fDaily.md`), so its chord in `[shortcuts]` follows the file.
  Once the template is renamed or deleted, its row goes and the chord stays stored, firing nothing until a template is back at that path.
- The never-bind list is shown in the rebind dialog, not enforced: the desktop and the widget keep those chords whatever is stored.

### Widget chords

- Five Editing chords are the widget's class shortcuts — GtkTextView's `Ctrl+Up`/`Ctrl+Down` (paragraph movement) and `Ctrl+K` (delete to line end), GtkSourceView's `Shift+Alt+Up`/`Shift+Alt+Down` (`move-viewport`) — which run before the window's accelerators, so a capture-phase controller on the window claims them for our actions, except in a shell, where `Ctrl+K` kills to the end of the line.
  Quick Fix's `Alt+Return` is claimed the same way: GtkTextView types a new line for Return whatever the modifiers.
  Taking a widget binding needs that deliberation; it is not the default way to add a shortcut.
- The other way round, a controller on one of our own widgets never sees a chord the table holds while it holds it, so a chord a focused widget must own is left out of the table there: the editing chords are bound only while the keyboard is in a tab (Editing), which is how the commit box keeps `Ctrl+Return`.
- GtkPaned binds `F6` / `Shift+F6` to the next or previous pane and `F8` / `Shift+F8` to its divider, and the innermost split around the focus takes them; every document sits in one.
  They stay GtkPaned's but for `F6` while a debug session runs, which the window's capture-phase key controller takes for Pause ahead of the binding (Debugging).

### Deviations

- The HIG reserves `Ctrl+P` for Print and `Ctrl+Shift+P` for Print Preview; accent's users come from VS Code and Obsidian, where both open the palette, so both stay the palette's and Print… has no chord: it is reached from the primary menu, the tab menu and the palette, as the exports are.
- VS Code's Toggle Breakpoint is `F9`, which is the sidebar's here (Panes), so it takes `Ctrl+F9`.
- VS Code's Start Debugging is `F5`, which is Presentation Mode's here (Views), so it takes `Ctrl+F5`, VS Code's Run Without Debugging.

## Iconography

<https://developer.gnome.org/hig/guidelines/ui-icons.html>

- Symbolic icons from the Adwaita theme, with the shipped sets below as the exception: no other bundled glyphs, no emoji.
- Every theme name the code asks for (`grep -rhoE '"[a-z0-9-]+-symbolic"' apps/gtk/src`) must exist in `/usr/share/icons/Adwaita/symbolic/`.
- Where the theme has no glyph, the nearest name that says what the control does: Sync is `network-transmit-receive-symbolic`, arrows leaving and arriving, the Git pane's one network action; Outline is `view-list-bullet-symbolic`; a tab from outside the vault is `document-open-symbolic`, the action that put it there.
- Diagnostics are `dialog-error-symbolic` and `dialog-warning-symbolic` in the gutter, the pair every desktop reads as those severities.
  In the marks column a breakpoint, a logpoint and the paused line's arrow are the foreground and a diagnostic's icon the error's or the warning's colour (Colour), one a line and an error's where a line has both, each glyph one colour whole, the parts a theme colours itself included.
  A fold's chevron is `pan-down-symbolic` open and `pan-end-symbolic` shut, as the sidebar's disclosures are.
- Where nothing fits, ship a glyph in the app `GResource` under the `io.github.stroblme.Accent` prefix, drawn on the 16 px symbolic grid with `fill="currentColor"` so it recolours with the theme.
  Never a coloured icon.
  A GResource rather than hicolor, so a run from the source tree has them too.
- The shipped sets are [tabler-icons](https://github.com/tabler/tabler-icons) outlines (MIT, `apps/gtk/data/icons/LICENSE.tabler`) with their strokes turned into fills, GTK recolouring a symbolic icon by its `fill`: eighteen completion kinds (`lsp-<kind>-symbolic`), Adwaita having no glyph for a function or a type parameter; the drawing tools (`tool-pen`, `tool-highlighter`, `tool-eraser`, `tool-line`, `tool-rect`, `tool-circle`, `tool-shapes`, tabler's `triangle-square-circle` for a diagram's Shape tool, and `tool-select`, a PDF's and a diagram's), the theme having no pen, marker or eraser, and Select's Duplicate (`tool-duplicate`, tabler's `copy-plus`), the theme having no duplicate, beside Adwaita's `insert-text`, `insert-image` and the Drawing toggle's `document-edit-symbolic`; the file types; `remote-server-symbolic`, tabler's `server`, for a remote vault on the start screen, in Open Recent and on its waiting pages: a rack, where Adwaita's `network-server` is a box on a cable; a breakpoint's dot and ring, `dap-breakpoint-symbolic` and `dap-breakpoint-unverified-symbolic`, tabler's `point-filled` and `point` enlarged to about 9 px so an `=` reads at 1×, with the `=` of tabler's `equal` cut into them for a condition (`dap-breakpoint-conditional`, `-conditional-unverified`), and tabler's `square-rotated` at the same size for a logpoint (`dap-logpoint`, `-unverified`), the theme having no breakpoint; the debugger's steps, `dap-step-over`, `dap-step-into` and `dap-step-out` (tabler's `arrow-forward-up`, `arrow-bar-to-down` and `arrow-bar-up`), and the Debug Console's `dap-console-symbolic`, tabler's `bug`, on its tab and its button, beside Adwaita's `media-playback-start`, `-pause` and `-stop`, `view-refresh` and the paused line's `go-next`, the theme having no step; and the Git pane's tab, `scm-branch-symbolic`, tabler's `git-branch`, the theme having no git glyph and Sync's `network-transmit-receive` reading like Port Forwarding's `network-wired` on a tab (user decision 2026-10-29), named `scm-` because apps and icon kits ship `git-branch-symbolic`; a quote callout's `callout-quote-symbolic`, tabler's `quote`, the theme having no quotation mark; and the Links direction's `links-in-symbolic` and `links-out-symbolic`, tabler's `arrow-down-left` and `arrow-up-right`, the theme's `go-previous` and `go-next` being chevrons that read as Back in a header; and the Graph's tab, `links-graph-symbolic`, tabler's `chart-dots-3`, the theme having no graph.
- A callout's icon is the theme's glyph for Obsidian's: `document-edit` for a note, `edit-paste` for an abstract, `help-about` for info, `checkbox-checked` for a to-do, `object-select` for a success, `dialog-question`, `dialog-warning` and `dialog-error` for a question, a warning and a danger, `process-stop` for a failure, `view-list-bullet` for an example; where the theme has no flame or bug, a tip is `starred` and a bug the Debug Console's `dap-console`.
- The Search pane's Filter menu is `search-filter-symbolic`, tabler's `filter`, as the theme has no funnel.
- Sort Files is `files-sort-symbolic`, tabler's `sort-descending`, because the theme's sort glyph is a solid arrow filling its grid and reads heavier than the outlined glyphs beside it.
- **Every file list leads its rows with a file-type icon** — the Files tree and its vault row, the palette's file rows, the Git pane's folders and files, search results, a tag's files, References — and a file's tab leads with the same one (user decision 2026-11-03).
  The kind comes from the name (note, PDF, diagram, notebook, table, image, code, config, text, anything else) and is drawn by `filetype-<kind>-symbolic`: tabler's `markdown`, `file-type-pdf`, `sitemap`, `notebook`, `file-spreadsheet`, `photo`, `file-code`, `file-settings` and `file-text`, with `filetype-folder-symbolic` and `filetype-file-symbolic`.
  The PDF one letters `PDF` into the page, kept over `file-description`, which would make a PDF and a text file look alike.
- The prefix is `filetype-`, not `file-`: a GResource is searched as part of hicolor, after the user's theme, and themes ship `file-*` names of their own.
- **The name is ours, the artwork is not**: a theme may redraw any Adwaita name, so prefer a name that says what the control does over one that says which way a panel opens — `edit-find-replace-symbolic` for the Replace toggle.
- A disclosure is libadwaita's own: `pan-end-symbolic` shut and `pan-down-symbolic` open, as its stylesheet draws a tree row's expander and a dropdown's arrow; an arrow that turns (Motion) is one `pan-down-symbolic` turned a quarter back while shut (`install_chrome_css`).

## States

- Empty: an `AdwStatusPage` with a symbolic icon, a header-capitalised title, one sentence of body and at most one button (<https://developer.gnome.org/hig/patterns/feedback/placeholders.html>); in the sidebar `.compact`, or the icon alone takes 128 px of a 200 px column.
- A context menu never scrolls: parent it to a plain box and translate the pointer into its coordinates.
  GTK re-presents a popover only when its parent is allocated, which a widget with its own `size_allocate`, such as `GtkListView`, never is, so a menu hung off one freezes at its first size and scrolls.
- Loading is the status bar's progress text ("Indexing… 1200/42700 files"): indexing and saving never block the window, so no spinner covers content and no progress bar owns the window.
  Two bars are drawn, and no third without a line here: the sidebar's search progress, held back for its first two pulses so that a requery nobody asked for is over before there is anything to see; and a remote vault's first connection, which a print or an export being made shows too (Layout map, Loading).
  The third is the search bar's again, over each of the Git pane's two lists while a refresh is on its way to it (Git pane).
  GTK4 has no indeterminate mode, so both pulse on timers of ours, removed when the work ends and when their window closes: a leaked `glib::timeout` keeps firing.
- **Stopping a first index pauses it:** the status bar keeps indexed files usable and shows Resume; no other walk runs until Resume or the next vault open.
  A stop during the scan writes nothing, since a partial scan would read every file it had not reached as deleted.
  The pause is not saved: the index is a diff of the disk, so opening the vault again is the resume.
  Closing the window stops a walk the same way, on a host too, so a close never waits for a first index; it is no pause, and the next open carries on by itself.
- **A control that cannot act is hidden, not greyed**, so whatever is on screen can be pressed (user decision 2026-11-13).
  The rule is for the controls accent builds, so what GTK builds itself, a text view's menu or a spin row's button at its limit, still greys as GTK greys it.
  A control stays greyed in four cases.
  One whose going would move its neighbours under the pointer keeps its place greyed, as Undo and Redo, the debugger's and the kernel's strips, a cell's Run and a layer's Move Up and Move Down do.
  One held for a moment while work runs greys until the work answers, as the Git pane's actions and a Ports row being cancelled do.
  A form's confirming button greys until the form can be confirmed, as Commit, Create, Connect, Add and Replace All do.
  A command that says why it cannot run stays greyed beside its reason, as Go to Source and Show in PDF without SyncTeX data and Initialize Git Repository in a repository do, and so does a value shown on a control, as a locked shape's Position and Size are.
- A toast for a thing that happened and is over ("Saved", "Moved to Trash"); a banner for a state that persists and needs a decision ("This file changed outside Accent", "This file has a sync conflict"); an `AdwAlertDialog` only for a choice that can lose data: overwrite, discard, delete permanently. <https://developer.gnome.org/hig/patterns/feedback/toasts.html> · <https://developer.gnome.org/hig/patterns/feedback/banners.html> · <https://developer.gnome.org/hig/patterns/feedback/dialogs.html>
- Toasts stack at the bottom centre, the newest on top, three at most, a fourth taking the oldest away: `AdwToastOverlay` shows one and queues the rest, so a newer toast waited behind every older one.
  Each goes on its own timeout, held while the pointer is over it or it has the keyboard; Escape takes the newest away, and what is on screen is all the history there is.
  A toast may carry a key, and a newer one under the same key takes its place.
  The pile is ours (`toasts.rs`), each toast under Adwaita's own `toast` CSS node and announced as libadwaita announces its own; the gaps around the toasts take no click from the document.
- A sync conflict copy raises the banner on the tab showing its file, any text file, and never a toast per copy: on a synced vault that is a wall of them at startup.
  Conflicts on files nobody has open are counted at the end of the "Indexed N files" toast.
- The vault worker's own failures (indexing, link resolution, watching) are said once per vault and logged every time: nobody can act on them, and they recur as long as their cause does.
- Replace All in the sidebar rewrites files nobody has open, so past a single match it asks first; the one match already on screen, struck through, goes through on the click.
  Its toast offers Undo, which writes back what each file held unless it changed since, naming the file it left alone (or counting them, where several were); there is one undo, the last rewrite's, and none past 64 MB of rewritten files, which the question says.
  So a rewrite's toast takes the place of the one before it, whose Undo would now undo the newer rewrite.
- A remote vault that stops answering is a banner across the window, every tab being affected and the state lasting.
  So is a vault whose worker is gone ("This vault is no longer watched or indexed", Reload Window; Reopen on Android), no restart in place: a panic that recurs on the same file would loop. A reconnect takes it down, its new server being a new worker.
  A link that was up comes back on its own: the banner counts down to each attempt ("Lost the connection to host · Reconnecting in 8 s") after 1, 2, 4, 8 and 16 s, then every 30 s, each with `BatchMode=yes`, so it never raises a passphrase dialog over the reader's work.
  Its button, Reconnect Now, is the one attempt that may ask.
  While an attempt runs the banner says "Reconnecting…" and has no button, the keyboard going back to the document if the button had it.
- A first connection that failed and an outage past ten minutes keep a plain Reconnect under the last reason: neither comes back by itself.
  So does a refusal from the host — `serve` refusing a root that is not a folder ("cannot open the vault on host: /srv/x is not a folder") — which is not a dropped link and stops the countdown.
- While a remote window's stored tabs wait for the host, the document column says how many ("Waiting for host", "3 tabs will open when it answers.") and the tree says its files will appear when the host responds, rather than No File Open and No Files Yet; a window closed before its host answered leaves the stored session as it found it.
  A window without a vault has no banner: its remote tabs say for themselves when the link went, and come back on a key press.
- A file that will not open as text — binary (a NUL byte, the test `grep` and `git` use) or over the 16 MiB cap — gets an `AdwStatusPage` in its own tab, not a dialog or a toast: the file is what failed, so the failure stays with it.
  Anything waiting for it to become a tab (a comparison, a jump to a match) is told in a toast ("Cannot compare notes.png: binary file"), the status page answering only the open.
- A file that is text but not valid UTF-8 opens read-only behind a banner with no button: the screen shows a lossy reading of the bytes, so the only safe answer is to leave the file alone.
- A tab has one banner and may have several things to say, so they queue and the one that can cost most shows: "deleted on disk", then "changed on disk", then a sync conflict copy (which blocks nothing), then the read-only report (which asks nothing).
  Taking one down brings the next up.
  Queued, not merged: `AdwBanner` has one button, and two questions share no honest label.
- **Saving never answers a question** (VS Code's rule).
  A buffer whose file moved under it holds the only copy of its edits and of the answer not yet given, so nothing writes until it is given; `editor::may_save` is the one predicate every save path asks.
  Autosave does nothing meanwhile, the banner and the tab's dot being the only signal, and writes the buffer nowhere else: a copy nothing reads back would be a second source of truth.
  `Ctrl+S` refuses too, through the overwrite dialog (over a note deleted on disk it writes it back, as that banner's button does).
  A closing tab or window still tries the write and asks when refused: a buffer on its way out has nowhere else to be kept.
  The answers themselves — Overwrite, Keep Mine, the Save over a deleted note — write on a worker as a save does, gated on the version the question showed, so answering one over a remote vault holds no window.
  The Save over a deleted note makes its folders again where they went with it, as Android's Keep Mine does, and lands only where nothing is, so a file found there again is a change on disk and kept.
  Overwrite's question shows no text, so it is about the version on disk as it comes up, whose etag a worker reads before it is asked, and a change after that refuses the answer and leaves the edits and the banner as they were.
  The etag gate has the last word, and a failed `stat` is never read as a change, nor is an etag that moved alone: a file still holding the bytes the tab last read or wrote (their blake3) takes its new etag in the tab, and a save writes over it, where Syncthing setting an mtime or writing the same bytes again raised the banner over a note just opened.
  A buffer typed into while a reload reads its file keeps the typing and asks, as a dirty tab does.
- **Closing while git works**: a command rewriting the working tree or the index — a pull (every Sync's first half), a merge, a switch, a commit, Stage, Unstage, Discard, Abort Merge — cannot be cut off without leaving the repository half-updated, so closing then asks "Git Is Updating Files", with Cancel and Close When Finished (suggested) and no answer that stops git.
  Waiting says "Closing when git has finished…" and closes once git lands; a failure keeps the window open under it.
  The question comes before any buffer is flushed, so the flush and Unsaved Changes run on what git left.
- A fetch and a Sync's push half are stopped instead and the window closes at once: a fetch moves only remote-tracking refs, and a remote takes a push whole or not at all, so what a stopped push did not send is the ahead count the next fetch shows.
  A Sync is two calls, the pull and then the push, so the window knows which half it has caught on a remote vault too; there the window still closes at once, and the host finishes the push or the fetch within its bound.

## Motion

- Every fade, crossfade and slide takes 250 ms and eases out, libadwaita's ease-out cubic (`widgets::FADE_MS`, user decision 2026-10-28): GtkRevealer's own default, which a revealer keeps and a stack is set to, a stylesheet transition writing the easing out (`widgets::CSS_EASING`).
  Switches crossfade and new pages fade in: the sidebar's panes, a tab picked in the pane the reader is in (a newly opened one too), a PDF's pages on their first open, a file's loading page once its open has taken 160 ms and its document crossfading in from it (Loading), the PDF's "Cannot Open" page, the card a held `Ctrl+Tab` shows, and each new output of a notebook's run (Notebook).
  A toast slides into the pile and out of it, and the toasts slide out of the status bar's way in presentation mode.
  A diagram's page pulled off its edge by the wheel springs back the same way (Diagram).
- Buttons a hover brings slide in where they take room (a list row's, Sidebar) and fade where they keep it or lie over something (a branch's trash, a page thumbnail's round buttons and its number, an Outline row's number, a notebook's add strips); the Search pane's replace row and a folder field's list slide open.
  The line numbers brighten as the pointer comes into the gutter and dim again as it leaves, one fade that turns round where it is (Typography).
  A folder the reader opens in the Files tree turns its arrow, one `pan-down` turned a quarter back while closed, and fades in the rows its listing lands under it, so what opened reads as coming out of it; a section of the sidebar, a variable of the Debug pane and a folder of the Git pane's changes turn theirs too.
  Only on the reader's toggle: a list binds its row widgets to other rows as it scrolls, so an arrow that turned on every change of its widget's state would spin under a scroll; and only the rows bound in the frame the listing lands, so a row scrolled to, a refill (Show Hidden, a change on disk) and the folders Reveal in Sidebar opens come at once, as a closing folder's rows go.
  A cell added to a notebook — inserted, split off, converted, or past the last by Run Cell and Advance — fades in, and Stop and Run Cell fade in as each takes the other's place; a cell deleted or moved goes or moves at once, as do the cells Undo and Redo bring back, which walk back what was done rather than make anything (Notebook).
  A notebook's cell buttons fade in beside each cell they come to and fade out where they stood when they go, the one fade out besides a toast's and a revealer's: one shared column, faded by one animation that turns round where it is, so a pointer sweeping the cells starts no fade per cell (Notebook).
  Nothing else fades in: not a reload (a LaTeX build rewrites its PDF every few seconds), a restore, a tab landing in another pane, or a layout change (F9, a split).
- The graph's pictures crossfade over 150 ms, eased out as the rest, since the pointer brings a new one at every node it crosses (Graph, user decision 2026-11-22).
- Focus mode fades as the chrome's CSS transition does, over 250 ms of `ease`, its line fade and a notebook's outputs eased the same (Chrome auto-hide); Reveal in Sidebar's outline holds a second and fades over two.
- The laser pointer's strokes keep Xournal++'s timing instead, holding half a second and fading over another half at an even pace, and with animations off they go at the end of the hold (Views).
  Its dot's tail is redrawn each frame only while it shows, and with animations off there is none.
- `gtk-enable-animations` off stops all of it, read as each motion starts, so a change to it holds at once: libadwaita's and GTK's animations skip to their end, GTK runs no stylesheet transition, and our own ramps check it themselves; the outline then holds the three seconds and goes at once.
  The other timings we own are debounces, which keep the main loop free.
- A mouse wheel's notch eases over 200 ms, ease-out cubic, as GTK eases a page key or a scrollbar press (`widgets::smooth_wheel`): GTK moves a notch's whole step at once, which reads as a stutter over text.
  Notches in quick succession add up to one target; a touchpad, Shift's sideways scroll and Control's zoom stay GTK's.
  The graph eases over to the file in front the same way when that file's node is off its canvas (Graph).
  Every scroller that scrolls up and down eases it: documents, the minimap (the view's own easing), images, diagrams, terminals, popovers, dialogs and the sidebar's panes, the Git pane's among them.
  The scrollers libadwaita builds into Preferences, Keyboard Shortcuts and About ease it too (`widgets::smooth_wheels`).
  Any other scroll meanwhile takes over where the easing is: the caret followed, a page key, a heading jumped to, a diagram's page turned at its edge.
  A list (`GtkListView`) keeps its scroll in whole pixels, so the easing takes the pixel or two it rounds away as its own, which otherwise stopped each notch after its first frame, a fifth of its step at 60 Hz (`widgets::holds`).
  For the same reason a touchpad's delta goes onto the value GTK asked for last, not the one the list rounded down, which took a fifth off a scroll of 2.5 px a frame going down, added a fifth going up and kept a slower one from going down at all.
  A terminal's scrollback is its scroller's, in pixels (VTE's fallback scrolling off), so a touchpad glides there too; a program reading the mouse, and the alternate screen turning the wheel into arrow keys, keep the wheel.
- Alt with the wheel is a page wherever it is: every scroller that eases the wheel scrolls a screenful a notch, or every 40 px of a swipe, as far as Page Down scrolls and eased as a notch is (`Wheel::alt`), and a PDF or a diagram turns to the next page's top instead (Diagram).
  That is the sidebar's panes, popovers and dialogs as much as a note, a code tab, the preview, a notebook and a terminal's scrollback, so the gesture never needs a second thought.
- Motion the platform owns keeps its own timing: GtkSearchBar, AdwBanner, AdwTabBar, AdwToolbarView (presentation mode's status bar coming up on a hover), AdwDialog, a popover.
- The document follows the caret and nothing else: GTK keeps the insert mark on screen by itself (arrows, typing, find, Go to Line, a search hit, every extra caret), a wheel scroll away from the caret stays put, and a dialog opening and closing over it puts nothing back.

| Timer | Value | Where |
|---|---|---|
| Re-highlight after a keystroke | 150 ms | `editor/mod.rs::DEBOUNCE` |
| Every fade, crossfade, slide and turn above, the toasts' lift over the status bar too | 250 ms | `widgets.rs::FADE_MS` |
| Focus mode's fades: the chrome, the receding panes, the line fade, a notebook's outputs | 250 ms | `fade.rs::RAMP_MS` |
| A wheel notch's scroll | 200 ms | `widgets.rs::WHEEL_MS` |
| A push past a diagram page's edge rests and is let go | 300 ms | `diagram/geometry.rs::REST_MS` |
| A diagram link's popover waits for the pointer on its way over | 400 ms | `diagram/link.rs::LEAVE_MS` |
| A file still opening shows its loading page | 160 ms | `loading.rs::OPENING` |
| A graph started afresh shows its loading page | 300 ms | `graph/mod.rs::GRACE` |
| A Git command still running shows its button's spinner | 160 ms | `git/mod.rs::SPIN_AFTER` |
| A held `Ctrl+Tab` shows its card | 200 ms | `switcher.rs::DELAY` |
| End-of-line messages cut again after a width change | 150 ms | `editor/mod.rs::DEBOUNCE` |
| Palette query | 50 ms | `palette/mod.rs::DEBOUNCE` |
| Search progress pulse | 80 ms | `sidebar/search.rs::PULSE` |
| Connection progress pulse | 80 ms | `connect.rs::PULSE` |
| A copy's count on the status bar, by file or by byte | 200 ms | `statusbar/mod.rs::TICK` |
| Automatic reconnect | after 1, 2, 4, 8, 16 s, then every 30 s, for 10 min; the banner's count ticks every 1 s | `reconnect.rs::backoff`, `GIVE_UP` |
| Preview re-render, a note's word count | 300 ms | `main.rs::RENDER` |
| The graph's crossfade between two pictures, and its lit node held once the pointer leaves it | 150 ms | `graph/view.rs::FADE_MS`, `LINGER` |
| The graph after a change in the vault | 300 ms | `graph/mod.rs::REFRESH` |
| Symbols and folds after an edit | 300 ms | `lang.rs::REFRESH` |
| References after a caret move | 300 ms | `references.rs::REFERENCES` |
| Outline row after a caret move | 100 ms | `editor/mod.rs::CURSOR` |
| Autosave | 1 s idle | `editor/mod.rs::AUTOSAVE` |
| Show in PDF's mark on the line of text | 1.5 s | `pdf/source.rs::MARK` |
| Reveal in Sidebar's outline holds, then fades | 1 s, then 2 s | `tree/mod.rs::FLASH_HOLD`, `FLASH_FADE_MS` |
| The laser pointer's strokes hold, then fade | 500 ms, then 510 ms | `laser.rs::HOLD`, `FADE_MS` |
| The laser pointer's dot once the pointer rests | 3 s | `laser.rs::IDLE` |
| The laser pointer's tail reaches back | 150 ms | `laser.rs::TRAIL` |

## Material 3 mapping

<https://m3.material.io/> · <https://developer.android.com/develop/ui/compose/designsystems/material3>.
MOBILE_DESIGN.md says what to build; this says what each desktop surface became.

| libadwaita | Compose Material 3 |
|---|---|
| `AdwApplicationWindow` + `AdwToolbarView` | `Scaffold`, one screen holding the window insets |
| `AdwHeaderBar` | the `DocumentBar` row lying over the document |
| Sidebar panes and the palette | the Browse panel: Search, Files, Tags, Backlinks and Command chips over a `HorizontalPager` |
| `sourceview5::View` in `AdwClampScrollable` | `BasicTextField(TextFieldState)` styled from the same core spans |
| The preview | `WebView` over `markdown::to_html`, the same blocks written as HTML |
| `AdwTabView` + `AdwTabBar` | the tabs overview, a pull-down panel the count on the Browse button opens, one document composed at a time |
| `AdwStatusPage` | a centred `Column`: icon, `headlineSmall`, `bodyMedium`, one `FilledTonalButton` |
| The toasts / `AdwBanner` / `AdwAlertDialog` | `Snackbar` / an inline row above the content / `AlertDialog` |
| `AdwPreferencesDialog` | none: the app has no settings screen |
| `AdwStyleManager`'s accent | `primary` of `dynamicLightColorScheme` / `dynamicDarkColorScheme`, the page and ink staying the desktop's (<https://m3.material.io/styles/color/dynamic-color/overview>) |
| Chrome auto-hide | one `Chrome` state: the bar and buttons leave on scroll and return on scroll back or a tap, through `AnimatedVisibility` |

## Pre-flight checklist

- Run `make check` for formatting, linting, tests and drills; run `make pdfium` first when PDF tests need the library.
- Run `make smoke` for launch or window changes.
- For a UI change, inspect light and dark themes, another system accent, reduced motion, keyboard navigation, scaling and IME input in a scratch session as described in the project instructions.
- Run `make android-check` for shared Rust changes that affect Android; build and test the Android app with its Gradle gate for Android UI changes.

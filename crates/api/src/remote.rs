//! Remote vaults over system SSH. `accent-cli serve` handles indexing, watching, search, and git
//! beside the files; window state stays local. Opening returns before the connection completes,
//! with status reported through [`Event`]. SSH handles configuration and authentication;
//! `SSH_ASKPASS` routes prompts to dialogs.

use std::collections::{BTreeSet, HashMap};
use std::io::{BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, RwLock};

use serde_json::json;

use crate::language::synced::{self, Change, Opening};
use crate::link;
use crate::rpc::{Client, Hello};
use crate::ssh::{self, Forward, Url};
use crate::{Error, Event, Result, VaultConfig};

/// A call on the main thread that takes longer than this has cost the windows a frame.
const FRAME: std::time::Duration = std::time::Duration::from_millis(16);

/// How much of a file a transfer moves between two reports of how far it has got.
const CHUNK: usize = 256 * 1024;

/// How many documents a reconnect reopens at once: see [`Remote::reopen`].
const REOPENING: usize = 8;

/// Where a call in flight leaves its request id, so a caller that gives up on the answer can
/// cancel it at the server.
pub type Asked = Mutex<Option<u64>>;

/// Where a remote vault has got to. The UI shows the first two as the wait it already knows how
/// to show, and the third as a banner with a way back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Connecting,
    Connected,
    Disconnected(String),
}

/// What [`Remote::push`] made of a cached copy that has been written to.
pub enum Pushed {
    /// The bytes are on the host, and the copy is stamped with what the host says now.
    Sent,
    /// The host changed since fetch. Upload edits beside the original under
    /// this vault name, preserving both versions. The cached copy and reader
    /// move to the conflict file, which the tree lists for comparison or deletion.
    Conflict(String),
    /// Neither could go to the host, so what was written is only on this machine — at this path,
    /// for this reason.
    Kept(PathBuf, String),
}

/// Maximum conflict-name probes before keeping bytes locally. Each occupied
/// name costs a `stat` round trip, so bound repeated conflicts.
const EDITED_COPIES: usize = 20;

/// Conflict destination: `notes/doc.pdf` becomes `notes/doc (edited).pdf`,
/// then `notes/doc (edited 2).pdf`, for ink or page edits refused over the original.
pub fn edited_name(rel: &str, nth: usize) -> String {
    let (stem, ext) = match rel.rsplit_once('.') {
        // A dot in a directory's name is not this file's extension.
        Some((stem, ext)) if !ext.contains('/') => (stem, format!(".{ext}")),
        _ => (rel, String::new()),
    };
    match nth {
        1 => format!("{stem} (edited){ext}"),
        n => format!("{stem} (edited {n}){ext}"),
    }
}

/// `name` the `n`th time a download keeps it beside what already holds it: itself first, then
/// `notes (2)` for a folder and `a (2).pdf` for a file, whose extension stays last.
pub fn numbered(name: &str, is_dir: bool, n: usize) -> String {
    let (stem, ext) = match name.rfind('.') {
        // A leading dot names a file rather than starting its extension.
        Some(dot) if dot > 0 && !is_dir => name.split_at(dot),
        _ => (name, ""),
    };
    match n {
        1 => name.to_string(),
        n => format!("{stem} ({n}){ext}"),
    }
}

/// Last-resort local copy beside the cache, with its extension preserved
/// and a name no fetch overwrites. Prefer a vault conflict copy when upload succeeds.
fn kept_path(dest: &Path) -> PathBuf {
    match dest.extension() {
        Some(ext) => dest.with_extension(format!("kept.{}", ext.to_string_lossy())),
        None => dest.with_extension("kept"),
    }
}

/// Copy the written-on cache file somewhere no fetch overwrites, and say why it had to stay here.
fn keep(dest: &Path, why: String) -> Pushed {
    match std::fs::copy(dest, kept_path(dest)) {
        Ok(_) => Pushed::Kept(kept_path(dest), why),
        // Nowhere left to put it: the cached copy itself holds the bytes until the next fetch.
        Err(e) => Pushed::Kept(dest.to_path_buf(), format!("{why}; {e}")),
    }
}

/// A cached copy here that could not be read or written, by its path.
fn cached(path: &Path, e: std::io::Error) -> Error {
    accent_core::Error::io(path.display(), e).into()
}

/// Put a finished `.part` at `dest`: renamed over whatever is there when `replace`, else linked
/// to the name, which fails on any name taken, and let go of, so nothing there is written over.
/// A filesystem without links (FAT or exFAT on a USB stick) gets a rename that refuses a taken name.
fn land(part: &Path, dest: &Path, replace: bool) -> Result<()> {
    if replace {
        return std::fs::rename(part, dest).map_err(|e| cached(dest, e));
    }
    let landed = match std::fs::hard_link(part, dest) {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => {
            accent_core::fs::rename_new(part, dest)
        }
        linked => linked,
    };
    let _ = std::fs::remove_file(part);
    landed.map_err(|e| cached(dest, e))
}

/// Create a `.part` beside `dest` that is this transfer's alone, `<dest>.<pid>-<n>.part`, claimed
/// with `create_new`: a file already there, another transfer's or anyone's, is never written to.
pub(crate) fn part_beside(dest: &Path) -> std::io::Result<(PathBuf, std::fs::File)> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    loop {
        let mut part = dest.as_os_str().to_owned();
        part.push(format!(
            ".{}-{}.part",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let part = PathBuf::from(part);
        match std::fs::File::create_new(&part) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            created => return created.map(|out| (part, out)),
        }
    }
}

/// Stream `child`'s stdout into `dest` in chunks, reporting bytes of `total`, until `stop`.
/// Write a `.part` of its own beside it ([`part_beside`]) and [`land`] it only when complete,
/// preserving the last good copy on interruption, a stop included, and existing readers' open
/// files.
fn receive_from(
    mut child: Child,
    dest: &Path,
    total: u64,
    replace: bool,
    progress: &dyn Fn(u64, u64),
    stop: &link::Stop,
) -> Result<()> {
    let (part, mut out) = match part_beside(dest) {
        Ok(created) => created,
        Err(e) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(cached(dest, e));
        }
    };
    let stdout = child.stdout.take();
    let (child, received) = stop.holding(child, || -> std::io::Result<()> {
        let mut stdout = stdout.ok_or_else(|| std::io::Error::other("ssh has no stdout"))?;
        let (mut buf, mut done) = (vec![0; CHUNK], 0);
        loop {
            let n = stdout.read(&mut buf)?;
            if n == 0 {
                return Ok(());
            }
            out.write_all(&buf[..n])?;
            done += n as u64;
            progress(done, total);
        }
    });
    let out = child.wait_with_output().map_err(link::no_ssh)?;
    let finished =
        received
            .map_err(|e| cached(&part, e))
            .and_then(|()| match out.status.success() {
                true => land(&part, dest, replace),
                false => Err(Error::Remote(
                    String::from_utf8_lossy(&out.stderr).trim().to_string(),
                )),
            });
    if finished.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    finished
}

/// Create a hidden folder in `into` for one download of the folder `name`,
/// `.<name>.<pid>-<n>.part`, claimed with `create_dir`: one already there, another download's or
/// anyone's, is never written into.
fn part_folder(into: &Path, name: &str) -> std::io::Result<PathBuf> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    loop {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let part = into.join(format!(".{name}.{}-{n}.part", std::process::id()));
        match std::fs::create_dir(&part) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            made => return made.map(|()| part),
        }
    }
}

/// Rename the finished folder `part` to `name` in `into`, or to the first of `name (2)`,
/// `name (3)`… nothing holds there ([`rename_new`](accent_core::fs::rename_new)), so whatever is
/// already there stays as it was. Answers where it landed.
fn land_folder(part: &Path, into: &Path, name: &str) -> Result<PathBuf> {
    for n in 1.. {
        let dest = into.join(numbered(name, true, n));
        match accent_core::fs::rename_new(part, &dest) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            landed => return landed.map(|()| dest).map_err(|e| cached(part, e)),
        }
    }
    unreachable!("a folder cannot hold every name")
}

/// Unpack what [`ssh::tree_cmd`] sends into `dest`: the count on its first line, then the archive,
/// telling `progress` each file that lands of how many. Folders get their own mode and date last,
/// deepest first, as `tar::Archive::unpack` does, so a read-only one never stands in the way of
/// what goes into it, nor of taking the lot away again after a stop. `unpack_in` keeps every
/// member inside `dest`, and a link is made as the link it was.
fn unpack(
    mut stream: impl BufRead,
    dest: &Path,
    progress: &dyn Fn(usize, usize),
) -> std::io::Result<()> {
    let mut count = String::new();
    stream.read_line(&mut count)?;
    let total = count
        .trim()
        .parse()
        .map_err(|_| std::io::Error::other("the host sent no count"))?;
    progress(0, total);
    {
        let mut archive = tar::Archive::new(&mut stream);
        let (mut dirs, mut done) = (Vec::new(), 0);
        for entry in archive.entries()? {
            let mut entry = entry?;
            if entry.header().entry_type().is_dir() {
                dirs.push(entry);
                continue;
            }
            entry.unpack_in(dest)?;
            done += 1;
            progress(done, total);
        }
        dirs.sort_by(|a, b| b.path_bytes().cmp(&a.path_bytes()));
        for mut dir in dirs {
            dir.unpack_in(dest)?;
        }
    }
    // The zeros `tar` pads its last record with, so ssh writes all it has and ends of itself.
    std::io::copy(&mut stream, &mut std::io::sink())?;
    Ok(())
}

/// Where a folder's download landed, and whether the host's GNU `tar` said some of its files
/// changed while it read them, which came as they were read ([`CHANGED`]).
#[derive(Debug, PartialEq)]
pub struct Landed {
    pub at: PathBuf,
    pub changed: bool,
}

/// GNU `tar`'s words for a file that changed while it was read, under `LC_ALL=C`: the one thing
/// its exit status 1 means for an archive it makes (user decision 2026-11-29). BusyBox and BSD
/// `tar` exit 1 for a file they could not read too, and never say these.
const CHANGED: [&str; 3] = [
    ": file changed as we read it",
    ": File shrank by ",
    ": File removed before we read it",
];

/// Stream `child`'s [`ssh::tree_cmd`] into a hidden folder of its own in `into`
/// ([`part_folder`]), and once all of it is there and the host's `tar` said it all went, or said
/// only that files changed as it read them ([`CHANGED`]), rename it to `name` or the next free
/// `name (2)` ([`land_folder`]). Anything short of that, a stop, a lost link or a file `tar`
/// could not read, takes the hidden folder away: nothing is left.
fn receive_tree(
    mut child: Child,
    into: &Path,
    name: &str,
    progress: &dyn Fn(usize, usize),
    stop: &link::Stop,
) -> Result<Landed> {
    let part = match part_folder(into, name) {
        Ok(part) => part,
        Err(e) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(cached(into, e));
        }
    };
    let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
    // Read beside the stream, so a host that says much, `tar` naming each file it cannot read,
    // never fills the pipe and stalls it. Its first line is the reason given, and whether every
    // line was one of GNU's for a changed file.
    let said = std::thread::spawn(move || {
        let stderr = stderr.map(std::io::BufReader::new);
        let mut lines = stderr
            .into_iter()
            .flat_map(|s| s.lines().map_while(Result::ok));
        let changes = |line: &str| CHANGED.iter().any(|words| line.contains(words));
        let first = lines.next().unwrap_or_default();
        // Every line read, matched or not, so the pipe keeps draining.
        let others = lines.filter(|line| !changes(line)).count();
        (first.trim().to_string(), changes(&first) && others == 0)
    });
    let (mut child, unpacked) = stop.holding(child, || -> std::io::Result<()> {
        let stdout = stdout.ok_or_else(|| std::io::Error::other("ssh has no stdout"))?;
        unpack(std::io::BufReader::new(stdout), &part, progress)
    });
    let status = child.wait().map_err(link::no_ssh)?;
    let (said, only_changes) = said.join().unwrap_or_default();
    let changed = status.code() == Some(1) && only_changes;
    let finished = match (unpacked, status.success() || changed) {
        (Ok(()), true) => land_folder(&part, into, name).map(|at| Landed { at, changed }),
        // A lost link or a file `tar` could not read: the host or ssh says why, which is more
        // than what the stream it cut short made of it here.
        (_, false) if !said.is_empty() => Err(Error::Remote(said)),
        (Err(e), _) => Err(cached(&part, e)),
        (Ok(()), false) => Err(Error::Remote(format!("the host's tar {status}"))),
    };
    if finished.is_err() {
        remove_part(&part);
    }
    finished
}

/// Take a download's hidden folder away, its folders made writable first: a stream cut short
/// can still end as an archive does, and the read-only folders it then set stand in the way.
fn remove_part(part: &Path) {
    fn writable(dir: &Path) {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                writable(&entry.path());
            }
        }
    }
    writable(part);
    let _ = std::fs::remove_dir_all(part);
}

/// A name for a write-back staged on the host ([`ssh::stage_cmd`]) that no other transfer's is,
/// from this window or another machine: `RandomState` is keyed at random.
fn staged_name() -> String {
    use std::hash::BuildHasher;
    let random = std::collections::hash_map::RandomState::new().hash_one(());
    format!(".accent-up-{random:016x}")
}

/// Move a cached file or folder with its host original, creating destination
/// folders. Missing caches are ignored; failure requires a later download.
fn carry(from: &Path, to: &Path) {
    if !from.exists() {
        return;
    }
    let moved = to
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::rename(from, to));
    if let Err(e) = moved {
        tracing::debug!("moving the cached {}: {e}", from.display());
    }
}

/// Take away the cached copy at `dest`, a file or a folder of them, with the stamps at `stamp`
/// and a copy kept beside it ([`kept_path`]): `true` when one held edits the host never had.
/// Not under the stamp's lock, which an upload holds for as long as it takes.
fn uncache(dest: &Path, stamp: &Path) -> bool {
    let unsent = match std::fs::read_dir(dest) {
        // Every entry, past the first that held edits.
        Ok(entries) => {
            let mut any = false;
            for entry in entries.flatten() {
                any |= uncache(&entry.path(), &stamp.join(entry.file_name()));
            }
            any
        }
        Err(_) => {
            let stamped = std::fs::File::open(stamp)
                .ok()
                .and_then(|file| serde_json::from_reader(file).ok());
            unsent(dest, stamped)
        }
    };
    for path in [dest, stamp, &kept_path(dest)] {
        remove_any(path);
    }
    unsent
}

/// Remove the file or folder at `path`, if there is one.
fn remove_any(path: &Path) {
    let _ = std::fs::remove_dir_all(path).or_else(|_| std::fs::remove_file(path));
}

/// Host and local etags at the last fetch or push. A changed local etag
/// identifies unsent pen or page edits.
#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
struct Stamped {
    host: crate::Etag,
    copy: crate::Etag,
    /// The `host` and `copy` of a write-back whose commit has not answered, for the next push to
    /// [settle](Self::settled): the etag of the file it staged, which the commit's rename keeps,
    /// and the copy's it sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    landing: Option<(crate::Etag, crate::Etag)>,
}

impl Stamped {
    /// The stamp once the host's file is found at `current`. A commit whose answer never came
    /// landed where that file is the one it staged, which no other write leaves there; anything
    /// else leaves the stamp as it was before the push.
    fn settled(self, current: crate::Etag) -> Stamped {
        match self.landing {
            Some((host, copy)) if host == current => Stamped {
                host,
                copy,
                landing: None,
            },
            _ => Stamped {
                landing: None,
                ..self
            },
        }
    }
}

/// Whether `dest` changed locally since `stamped`. An unstamped copy is
/// treated as fetched because no prior state is available.
fn unsent(dest: &Path, stamped: Option<Stamped>) -> bool {
    stamped.is_some_and(|s| crate::Etag::of(dest).is_ok_and(|now| now != s.copy))
}

/// Lock one cached file's stamp ([`Stamped`]) through stat, transfer and update.
/// Serialize fetches and pushes so old bytes cannot acquire a newer stamp
/// and watcher-triggered fetches cannot overwrite locally edited pages.
struct Stamp(std::fs::File);

impl Stamp {
    fn hold(path: &Path) -> std::io::Result<Stamp> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        file.lock()?;
        Ok(Stamp(file))
    }

    /// `None` for a copy never fetched. Read once per hold: it reads from the file's position.
    fn read(&self) -> Option<Stamped> {
        serde_json::from_reader(&self.0).ok()
    }

    /// Written in place: a file renamed over it would be one the next holder is not waiting on.
    fn set(&self, stamped: &Stamped) -> std::io::Result<()> {
        use std::os::unix::fs::FileExt;
        self.0.set_len(0)?;
        self.0.write_all_at(&serde_json::to_vec(stamped)?, 0)
    }
}

/// An open document as the window last told the host of it.
struct Doc {
    language: String,
    text: String,
    /// The version the last message about it gave it ([`next_version`]).
    version: u64,
    /// Whether the host answered that message, so it holds `text` at `version` and the next change
    /// can be an edit of it.
    answered: bool,
}

/// A version no document was given before, by any window: the host's language layer takes an
/// edit only of the version it holds, so one made to a text it held before, sent again or late,
/// can never apply ([`synced`](crate::language::synced)).
fn next_version() -> u64 {
    static LAST: AtomicU64 = AtomicU64::new(0);
    LAST.fetch_add(1, Ordering::Relaxed) + 1
}

/// Open `rel` on the host's language layer, giving `text` its `version`: by the text's digest,
/// which the host takes from its own file where that holds the same text, so the text stays off
/// the link, and else whole. `ask` sends `open_document` its arguments.
fn open_on_host(
    rel: &str,
    language: &str,
    text: &str,
    version: u64,
    ask: impl Fn(serde_json::Value) -> Result<Option<crate::Support>>,
) -> Result<crate::Support> {
    let digest = accent_core::fs::digest(text).to_hex().to_string();
    if let Some(support) = ask(json!([rel, language, Opening::File(digest), version]))? {
        return Ok(support);
    }
    let whole = Opening::Whole(text.to_string());
    ask(json!([rel, language, whole, version]))?
        .ok_or_else(|| Error::Protocol(format!("the host would not open {rel}")))
}

/// What a PDF's push left on the host after the first `len` bytes of the file its save read: the
/// session's section as the copy whose etag is `copy` held it.
struct Section {
    len: u64,
    copy: crate::Etag,
    bytes: Vec<u8>,
}

/// One vault on a remote host.
pub struct Remote {
    url: Url,
    ctl: PathBuf,
    /// Server-canonicalized root, empty until `hello` replies. Locked because
    /// connection setup updates the base used by UI paths.
    root: RwLock<PathBuf>,
    config: Mutex<VaultConfig>,
    /// Global ghost-text and word preferences, sent alongside vault config
    /// in each `hello`, including reconnects.
    ghost: Mutex<bool>,
    words: Mutex<bool>,
    /// Held while a preference change's `hello` is read and sent ([`Remote::send_hello`]).
    hellos: Mutex<()>,
    client: Mutex<Option<Arc<Client>>>,
    /// Open documents as the host was last told of them. Replay on reconnect
    /// so the fresh server can answer existing tabs without reopening them.
    /// Stored here because only `Remote` knows the connection was replaced.
    docs: Mutex<HashMap<String, Doc>>,
    /// The section each PDF's last push left on the host, by vault path: the next push sends only
    /// what follows the bytes its own section shares with it ([`Remote::stage_appended`]).
    sections: Mutex<HashMap<String, Section>>,
    /// The unindexed folders the window asked to have watched, which a new server has to be
    /// asked again for the same reason. See [`Vault::watch_unindexed`](crate::Vault::watch_unindexed).
    unindexed: Mutex<BTreeSet<String>>,
    /// The methods the host's server was found not to have, each said once.
    unknown: Mutex<BTreeSet<String>>,
    /// Active forwards to restore after reconnect. They belong to the SSH master;
    /// [`connect`](Self::connect) recreates them on a replacement master, and
    /// vault close cancels them all.
    forwards: Mutex<Vec<Forward>>,
    /// Shared with the rpc reader thread, which is the first to know the link has gone.
    state: Arc<Mutex<State>>,
    child: Mutex<Option<Child>>,
    events: Sender<Event>,
}

impl Remote {
    /// Start connecting. Returns immediately; watch the event channel for progress.
    pub fn open(url: Url, cfg: VaultConfig, events: Sender<Event>) -> Arc<Remote> {
        let ctl = ssh::control_path(&url);
        let remote = Arc::new(Remote {
            root: RwLock::new(url.path.clone()),
            url,
            ctl,
            config: Mutex::new(cfg),
            ghost: Mutex::new(true),
            words: Mutex::new(true),
            hellos: Mutex::new(()),
            client: Mutex::new(None),
            docs: Mutex::new(HashMap::new()),
            sections: Mutex::new(HashMap::new()),
            unindexed: Mutex::new(BTreeSet::new()),
            unknown: Mutex::new(BTreeSet::new()),
            forwards: Mutex::new(Vec::new()),
            state: Arc::new(Mutex::new(State::Connecting)),
            child: Mutex::new(None),
            events,
        });
        remote.clone().start(false);
        remote
    }

    pub fn url(&self) -> &Url {
        &self.url
    }

    pub fn control_path(&self) -> &Path {
        &self.ctl
    }

    pub fn root(&self) -> PathBuf {
        self.read_lock(&self.root).clone()
    }

    pub fn state(&self) -> State {
        self.locked(&self.state).clone()
    }

    pub fn config(&self) -> VaultConfig {
        self.locked(&self.config).clone()
    }

    pub fn set_config(self: &Arc<Self>, cfg: VaultConfig) {
        *self.locked(&self.config) = cfg;
        self.send_hello();
    }

    /// Told on every preference change, so only a change is sent on.
    pub fn set_ghost(self: &Arc<Self>, on: bool) {
        if std::mem::replace(&mut *self.locked(&self.ghost), on) != on {
            self.send_hello();
        }
    }

    /// As [`Self::set_ghost`].
    pub fn set_words(self: &Arc<Self>, on: bool) {
        if std::mem::replace(&mut *self.locked(&self.words), on) != on {
            self.send_hello();
        }
    }

    /// Send current preferences in a worker-thread `hello` to avoid a main-loop
    /// round trip. Serialize sends and read values at send time so the last send
    /// carries the latest state. [`Self::start`] resends changes made during connection.
    fn send_hello(self: &Arc<Self>) {
        let remote = self.clone();
        let _ = std::thread::Builder::new()
            .name("accent-hello".into())
            .spawn(move || {
                let _turn = remote.locked(&remote.hellos);
                let _ = remote.call::<serde_json::Value>("hello", remote.hello());
            });
    }

    /// What `hello` tells the server: the vault's config, then the global preferences it acts on.
    fn hello(&self) -> serde_json::Value {
        json!([
            self.config(),
            *self.locked(&self.ghost),
            *self.locked(&self.words)
        ])
    }

    /// Try again after a failure. The master usually survives whatever killed the server, so the
    /// second attempt is normally the fast one.
    pub fn reconnect(self: &Arc<Self>) {
        self.retry(false);
    }

    /// Reconnect without prompting for automatic retries. Passphrase-required
    /// keys fail quietly; explicit [`reconnect`](Self::reconnect) may prompt.
    pub fn reconnect_quietly(self: &Arc<Self>) {
        self.retry(true);
    }

    fn retry(self: &Arc<Self>, quiet: bool) {
        let mut state = self.locked(&self.state);
        if *state == State::Connecting {
            return;
        }
        *state = State::Connecting;
        drop(state);
        self.clone().start(quiet);
    }

    // ------------------------------------------------------------- calling

    /// Ask the connected server, returning immediately with an error while
    /// connection setup is still in progress.
    pub fn call<T: serde::de::DeserializeOwned>(
        &self,
        method: &str,
        params: serde_json::Value,
    ) -> Result<T> {
        self.call_within(method, params, crate::rpc::DEADLINE)
    }

    /// The same, waiting up to `deadline` for the answer: for a method the host itself may take
    /// longer over than [`crate::rpc::DEADLINE`].
    pub fn call_within<T: serde::de::DeserializeOwned>(
        &self,
        method: &str,
        params: serde_json::Value,
        deadline: std::time::Duration,
    ) -> Result<T> {
        self.call_tracked(method, params, &Asked::default(), deadline)
    }

    /// The same, leaving the request id in `asked` for [`cancel`](Self::cancel).
    pub fn call_tracked<T: serde::de::DeserializeOwned>(
        &self,
        method: &str,
        params: serde_json::Value,
        asked: &Asked,
        deadline: std::time::Duration,
    ) -> Result<T> {
        self.remember(method, &params);
        let client = self.wait_for_client()?;
        let asked_at = std::time::Instant::now();
        let answer = client.call_tracked(method, params, asked, deadline);
        // Every window shares the one GTK main thread, so a round trip made there stalls them
        // all. `RUST_LOG=accent_api::remote=debug` names each one that cost a frame.
        let took = asked_at.elapsed();
        if took > FRAME && std::thread::current().name() == Some("main") {
            tracing::debug!(method, ms = took.as_millis() as u64, "held the main thread");
        }
        if answer.is_err() && client.is_dead() {
            self.disconnect(&self.lost(), Event::Disconnected);
        }
        if let Err(Error::UnknownMethod(method)) = &answer {
            self.unknown(method);
        }
        answer
    }

    /// Report each unsupported host method once. Every call still returns its
    /// error, while readers that can omit the result need no separate message.
    fn unknown(&self, method: &str) {
        if self.locked(&self.unknown).insert(method.to_string()) {
            let _ = self.events.send(Event::Error(format!(
                "The host's accent-cli has no method {method}: run make server"
            )));
        }
    }

    /// Tell the server nobody is waiting for that request any more. Nothing to do if it never
    /// got as far as being asked, or if the connection has gone since.
    pub fn cancel(&self, asked: &Asked) {
        let Some(id) = *self.locked(asked) else {
            return;
        };
        if let Some(client) = self.locked(&self.client).clone() {
            client.cancel(id);
        }
    }

    /// Remember document and watch state for reconnect, even if the call fails.
    /// A document opened offline still needs to be registered on the next server, which
    /// [`opening`](Self::opening) does, as [`change_document`](Self::change_document) notes a
    /// change.
    fn remember(&self, method: &str, params: &serde_json::Value) {
        if method.ends_with("watch_unindexed") {
            let dirs: Vec<String> = params
                .get(0)
                .and_then(|d| serde_json::from_value(d.clone()).ok())
                .unwrap_or_default();
            let mut watched = self.locked(&self.unindexed);
            for dir in dirs {
                match method {
                    "watch_unindexed" => watched.insert(dir),
                    _ => watched.remove(&dir),
                };
            }
            return;
        }
        if method == "close_document"
            && let Some(rel) = params.get(0).and_then(serde_json::Value::as_str)
        {
            self.locked(&self.docs).remove(rel);
        }
    }

    /// Note `rel` as opening with `text`, giving it a version: what the host holds once it has
    /// answered ([`answered`](Self::answered)), and what a reconnect opens it with again.
    pub(crate) fn opening(&self, rel: &str, language: &str, text: &str) -> u64 {
        let doc = Doc {
            language: language.to_string(),
            text: text.to_string(),
            version: next_version(),
            answered: false,
        };
        let version = doc.version;
        self.locked(&self.docs).insert(rel.to_string(), doc);
        version
    }

    /// The host answered the message that gave `rel` `version`: it holds the text sent with it,
    /// unless another message has given it a later one since.
    pub(crate) fn answered(&self, rel: &str, version: u64) {
        if let Some(doc) = self.locked(&self.docs).get_mut(rel)
            && doc.version == version
        {
            doc.answered = true;
        }
    }

    /// Open `rel` on the host's language layer with `text`, which [`opening`](Self::opening) gave
    /// `version`, and say it [`answered`](Self::answered). The host may be starting the file's
    /// server, which has `STARTING` to answer.
    pub(crate) fn open_document(
        &self,
        rel: &str,
        language: &str,
        text: &str,
        version: u64,
        asked: &Asked,
    ) -> Result<crate::Support> {
        let deadline = accent_lsp::STARTING + crate::rpc::DEADLINE;
        let support = open_on_host(rel, language, text, version, |params| {
            self.call_tracked("open_document", params, asked, deadline)
        })?;
        self.answered(rel, version);
        Ok(support)
    }

    /// Send the host's language layer what changed in `rel`, `text` being all of it now: the
    /// edit from the text the host holds ([`synced`](crate::language::synced)), or the whole
    /// text where it may hold another, which it also asks for by refusing an edit.
    pub(crate) fn change_document(&self, rel: &str, text: String) -> Result<()> {
        let closed = || Error::Language(format!("{rel} is not open"));
        let (version, change) = {
            let mut docs = self.locked(&self.docs);
            let doc = docs.get_mut(rel).ok_or_else(closed)?;
            let change = match doc.answered {
                true => Change::Edit {
                    from: doc.version,
                    edit: synced::edit_between(&doc.text, &text),
                },
                false => Change::Whole(text.clone()),
            };
            (doc.text, doc.version, doc.answered) = (text, next_version(), false);
            (doc.version, change)
        };
        if self.call("change_document", json!([rel, version, change]))? {
            self.answered(rel, version);
            return Ok(());
        }
        let (version, whole) = {
            let mut docs = self.locked(&self.docs);
            let doc = docs.get_mut(rel).ok_or_else(closed)?;
            doc.version = next_version();
            (doc.version, Change::Whole(doc.text.clone()))
        };
        if !self.call("change_document", json!([rel, version, whole]))? {
            return Err(Error::Language(format!("{rel} is not open on the host")));
        }
        self.answered(rel, version);
        Ok(())
    }

    /// Replay open documents and watched folders to a fresh server. Send
    /// [`REOPENING`] requests concurrently, reducing round trips without creating
    /// a thread for every tab at once.
    fn reopen(&self, client: &Client) {
        let unindexed: Vec<String> = self.locked(&self.unindexed).iter().cloned().collect();
        if !unindexed.is_empty()
            && let Err(e) = client.call::<serde_json::Value>("watch_unindexed", json!([unindexed]))
        {
            tracing::warn!("watching the unindexed folders on the new server: {e}");
        }
        // A version of their own, which the new server holds each at once it has answered.
        let open: Vec<(String, String, String, u64)> = self
            .locked(&self.docs)
            .iter_mut()
            .map(|(rel, doc)| {
                (doc.version, doc.answered) = (next_version(), false);
                (
                    rel.clone(),
                    doc.language.clone(),
                    doc.text.clone(),
                    doc.version,
                )
            })
            .collect();
        if open.is_empty() {
            return;
        }
        self.say("Reopening the documents");
        let next = Mutex::new(open.iter());
        std::thread::scope(|s| {
            for _ in 0..REOPENING.min(open.len()) {
                s.spawn(|| {
                    loop {
                        let Some((rel, language, text, version)) = self.locked(&next).next() else {
                            break;
                        };
                        // One that will not reopen is one tab without a language, not a failed
                        // connection.
                        match open_on_host(rel, language, text, *version, |params| {
                            client.call("open_document", params)
                        }) {
                            Ok(_) => self.answered(rel, *version),
                            Err(e) => tracing::warn!("reopening {rel} on the new server: {e}"),
                        }
                    }
                });
            }
        });
    }

    /// Get the client or fail immediately. Do not wait during connection setup:
    /// callers may run on the GTK main loop. The UI retries after [`Event::Connected`].
    fn wait_for_client(&self) -> Result<Arc<Client>> {
        match &*self.locked(&self.state) {
            State::Connecting => return Err(Error::Offline("still connecting".to_string())),
            State::Disconnected(why) => return Err(Error::Offline(why.clone())),
            State::Connected => {}
        }
        match self.locked(&self.client).clone() {
            Some(client) => Ok(client),
            None => Err(Error::Offline("not connected".to_string())),
        }
    }

    // -------------------------------------------------------------- files

    /// Return a local file for PDF, image and preview readers, downloading stale
    /// copies by host etag. Preserve copies edited since fetch or push: their
    /// unsent bytes must survive until [`push`](Self::push), including conflicts.
    pub fn fetch(&self, rel: &str) -> Result<PathBuf> {
        self.fetch_with(rel, &|_, _| (), &link::Stop::default())
    }

    /// [`fetch`](Self::fetch) with received and total byte counts during transfer, until `stop`,
    /// which leaves the copy cached before, if any, and its stamp as they were.
    /// Current cached copies report no progress.
    pub fn fetch_with(
        &self,
        rel: &str,
        progress: &dyn Fn(u64, u64),
        stop: &link::Stop,
    ) -> Result<PathBuf> {
        let (Some(dest), Some(stamp)) = (
            ssh::cache_path(&self.url, rel),
            ssh::stamp_path(&self.url, rel),
        ) else {
            return Err(crate::paths::outside(rel));
        };
        let stamp = Stamp::hold(&stamp).map_err(|e| cached(&dest, e))?;
        let stamped = stamp.read();
        if unsent(&dest, stamped) {
            return Ok(dest);
        }
        let current: Option<crate::Etag> = self.call("stat", json!([rel]))?;
        let Some(current) = current else {
            return Err(accent_core::Error::NotFound(rel.to_string()).into());
        };
        // The remote etag against the one the cached copy was written with. Size and mtime are
        // enough here: the inode is the remote's, and it is in the etag we stored.
        if stamped.map(|s| s.host) == Some(current) && dest.exists() {
            return Ok(dest);
        }

        if let Some(dir) = dest.parent() {
            std::fs::create_dir_all(dir).map_err(|e| cached(dir, e))?;
        }
        self.receive(rel, &dest, current.size, true, progress, stop)?;
        // A copy fetched afresh holds no page edit made here, so none waits on it for the notes.
        if let Some(edits) = ssh::relink_path(&self.url, rel) {
            let _ = std::fs::remove_file(edits);
        }
        if let Ok(copy) = crate::Etag::of(&dest) {
            let _ = stamp.set(&Stamped {
                host: current,
                copy,
                landing: None,
            });
        }
        Ok(dest)
    }

    /// Push local PDF edits back to the host. Unchanged copies need no round trip.
    /// Check the fetched host etag before streaming, and again on the host once every byte is
    /// there ([`ssh::stage_cmd`], the server's `commit`); conflicts upload
    /// [beside](Self::push_beside) the original. After success, stamp both the
    /// committed host state and the bytes sent, preventing watcher refetches from
    /// overwriting later local edits and keeping edits made during upload unsent.
    /// Return `NotFound` for a moved or deleted host file rather than recreating
    /// it under its old name; readers following a rename retry at the new path.
    /// `same_text` when no page edit goes up with it, so the host's index keeps the text it read.
    /// A commit whose answer is lost, past its deadline or with the link, is found landed by the
    /// next push where the host's file is the one it staged.
    /// `base_len` where the copy is a PDF's save, the first that many bytes of the file it read
    /// with the session's section after them: only the section goes up where the host's file
    /// starts with the same bytes, and of it only what the last push did not leave there
    /// ([`stage_appended`](Self::stage_appended)).
    pub fn push(&self, rel: &str, same_text: bool, base_len: Option<u64>) -> Result<Pushed> {
        let (Some(dest), Some(stamp)) = (
            ssh::cache_path(&self.url, rel),
            ssh::stamp_path(&self.url, rel),
        ) else {
            return Err(crate::paths::outside(rel));
        };
        let stamp = Stamp::hold(&stamp).map_err(|e| cached(&dest, e))?;
        let stamped = stamp.read();
        if stamped.is_some() && !unsent(&dest, stamped) {
            return Ok(Pushed::Sent);
        }
        let current: Option<crate::Etag> = self.call("stat", json!([rel]))?;
        let Some(current) = current else {
            return Err(accent_core::Error::NotFound(rel.to_string()).into());
        };
        let settled = stamped.map(|s| s.settled(current));
        let Some(stamped) = settled.filter(|s| s.host == current) else {
            return Ok(self.push_beside(&dest, rel));
        };
        // A landing found, and nothing drawn since.
        if !unsent(&dest, Some(stamped)) {
            let _ = stamp.set(&stamped);
            return Ok(Pushed::Sent);
        }
        let appended = match self.stage_appended(&dest, rel, current, stamped.copy, base_len) {
            Err(Error::Core(accent_core::Error::ChangedOnDisk { .. })) => {
                return Ok(self.push_beside(&dest, rel));
            }
            appended => appended?,
        };
        let (staged, copy, host, section) = match appended {
            Some((staged, host, section)) => (staged, section.copy, Some(host), Some(section)),
            None => {
                let staged = staged_name();
                let path = self.remote_path(rel);
                let stage =
                    |size| ssh::run(&self.url, &self.ctl, &ssh::stage_cmd(&path, &staged, size));
                let copy = self.send(&dest, stage, &|_, _| (), &link::Stop::default())?;
                // Asked before the commit, which takes the staged file's name away, and no commit
                // is asked of a host that does not answer this. A file that is a link stages
                // beside its target, out of the vault's sight: none is found, and a lost answer
                // then leaves a conflict copy as before.
                let beside =
                    accent_core::path::resolve(accent_core::path::parent_dir(rel), &staged);
                let host = self.call::<Option<crate::Etag>>("stat", json!([beside]))?;
                (staged, copy, host, None)
            }
        };
        if let Some(host) = host {
            let landing = Some((host, copy));
            let _ = stamp.set(&Stamped { landing, ..stamped });
        }
        let gate = accent_core::fs::Gate::Etag(Some(current));
        match self.call("commit", json!([rel, staged, gate, same_text])) {
            Ok(host) => {
                let _ = stamp.set(&Stamped {
                    host,
                    copy,
                    landing: None,
                });
                let mut sections = self.locked(&self.sections);
                match section {
                    Some(section) => sections.insert(rel.to_string(), section),
                    None => sections.remove(rel),
                };
                Ok(Pushed::Sent)
            }
            // Edited on the host while the bytes were on their way.
            Err(Error::Core(accent_core::Error::ChangedOnDisk { .. })) => {
                Ok(self.push_beside(&dest, rel))
            }
            Err(e) => Err(e),
        }
    }

    /// Stage what follows the first `len` bytes of the cached copy `dest`, the section of a PDF's
    /// save, beside `rel` on the host, and have the host put its own file's bytes before it where
    /// they are the copy's, which their digest tells ([`crate::Local::prefix_staged`]). Where the
    /// host's file is still the copy `synced` the last push left, the start the section shares
    /// with that push's stays on the host too. The name staged, the staged file's etag and the
    /// section; `None` where the bytes differ, or `len` is none or past either file's end, and
    /// the copy goes whole.
    fn stage_appended(
        &self,
        dest: &Path,
        rel: &str,
        current: crate::Etag,
        synced: crate::Etag,
        len: Option<u64>,
    ) -> Result<Option<(String, crate::Etag, Section)>> {
        let Some(len) = len.filter(|&len| len <= current.size) else {
            return Ok(None);
        };
        let unread = |e| accent_core::Error::io(dest.display(), e);
        let file = std::fs::File::open(dest).map_err(unread)?;
        let copy = crate::Etag::from_meta(&file.metadata().map_err(unread)?);
        let Some(after) = copy.size.checked_sub(len) else {
            return Ok(None);
        };
        let mut kept = blake3::Hasher::new();
        std::io::copy(&mut (&file).take(len), &mut kept).map_err(unread)?;
        let mut bytes = Vec::with_capacity(after as usize);
        (&file).read_to_end(&mut bytes).map_err(unread)?;
        let shared = match self.locked(&self.sections).get(rel) {
            Some(last) if last.len == len && last.copy == synced => {
                let pairs = last.bytes.iter().zip(&bytes);
                pairs.take_while(|(a, b)| a == b).count()
            }
            _ => 0,
        };
        kept.update(&bytes[..shared]);
        let (sent, never) = (&bytes[shared..], link::Stop::default());
        let size = sent.len() as u64;
        let staged = staged_name();
        let stage = ssh::stage_cmd(&self.remote_path(rel), &staged, size);
        let stage = ssh::run(&self.url, &self.ctl, &stage);
        link::send(&stage, sent, size, &|_, _| (), &never)?;
        let kept_len = len + shared as u64;
        let digest = kept.finalize().to_hex().to_string();
        let staged_etag: Option<crate::Etag> = self.call(
            "prefix_staged",
            json!([rel, staged, current, kept_len, digest]),
        )?;
        let section = Section { len, copy, bytes };
        Ok(staged_etag.map(|host| (staged, host, section)))
    }

    /// Move the cached file or folder, stamp and pending page edits from `from`
    /// to `to` after a host rename. The host etag remains valid, so subsequent
    /// pushes do not mistake the rename for an external edit.
    pub fn moved(&self, from: &str, to: &str) {
        for place in [ssh::cache_path, ssh::stamp_path, ssh::relink_path] {
            if let (Some(from), Some(to)) = (place(&self.url, from), place(&self.url, to)) {
                carry(&from, &to);
            }
        }
    }

    /// Drop the cached copy of `rel`, a file or a folder, with its stamp, its pending page edits
    /// and a copy kept beside it, once it is deleted, so a new file given the name is fetched as
    /// itself. `true` when the copy held edits that never reached the host: the delete wins.
    pub fn removed(&self, rel: &str) -> bool {
        if let Some(edits) = ssh::relink_path(&self.url, rel) {
            remove_any(&edits);
        }
        match (
            ssh::cache_path(&self.url, rel),
            ssh::stamp_path(&self.url, rel),
        ) {
            (Some(dest), Some(stamp)) => uncache(&dest, &stamp),
            _ => false,
        }
    }

    /// Upload a conflict as `<name> (edited).pdf` beside the unchanged original.
    /// Move the cache and stamp to the new name so the reader continues there
    /// and the original is fetched afresh when reopened. Choose a free numbered
    /// name to preserve earlier conflicts. If upload fails, retain a local
    /// `.kept.pdf` copy and report it.
    fn push_beside(&self, dest: &Path, rel: &str) -> Pushed {
        let sent = self.free_edited_name(rel).and_then(|name| {
            let put = |size| self.put_into(&name, size, false);
            let copy = self.send(dest, put, &|_, _| (), &link::Stop::default())?;
            Ok((name, copy))
        });
        match sent {
            Ok((name, copy)) => {
                self.adopt(dest, &name, copy);
                Pushed::Conflict(name)
            }
            Err(e) => keep(dest, e.to_string()),
        }
    }

    /// Adopt `dest` as `name`'s cache after uploading its `copy` state. Leave it
    /// unstamped if the host etag cannot be read, preserving edits at the cost
    /// of another conflict copy on the next push.
    fn adopt(&self, dest: &Path, name: &str, copy: crate::Etag) {
        let (Some(to), Some(stamp)) = (
            ssh::cache_path(&self.url, name),
            ssh::stamp_path(&self.url, name),
        ) else {
            return;
        };
        let Ok(stamp) = Stamp::hold(&stamp) else {
            return;
        };
        carry(dest, &to);
        if let Ok(Some(host)) = self.call::<Option<crate::Etag>>("stat", json!([name])) {
            let _ = stamp.set(&Stamped {
                host,
                copy,
                landing: None,
            });
        }
    }

    /// The first of `<name> (edited).pdf`, `<name> (edited 2).pdf`, … the host does not hold.
    fn free_edited_name(&self, rel: &str) -> Result<String> {
        for nth in 1..=EDITED_COPIES {
            let name = edited_name(rel, nth);
            let held: Option<crate::Etag> = self.call("stat", json!([&name]))?;
            if held.is_none() {
                return Ok(name);
            }
        }
        Err(accent_core::Error::AlreadyExists(edited_name(rel, EDITED_COPIES)).into())
    }

    /// Copy a local file into the vault, over the file at `rel` when `replace` and otherwise to a
    /// name nothing holds. The remote watcher indexes it as it lands.
    pub fn upload(&self, local: &Path, rel: &str, replace: bool) -> Result<()> {
        self.upload_with(local, rel, replace, &|_, _| (), &link::Stop::default())
    }

    /// [`upload`](Self::upload), read and sent a chunk at a time, telling `progress` the bytes
    /// sent so far and how many there are, until `stop`.
    pub fn upload_with(
        &self,
        local: &Path,
        rel: &str,
        replace: bool,
        progress: &dyn Fn(u64, u64),
        stop: &link::Stop,
    ) -> Result<()> {
        let put = |size| self.put_into(rel, size, replace);
        self.send(local, put, progress, stop).map(|_| ())
    }

    /// Send a local file into the command line `put` gives for its size: an upload
    /// ([`put_into`](Self::put_into)) or a staged write-back ([`ssh::stage_cmd`]). Return the
    /// etag of the bytes sent, unaffected by a concurrent save replacing `local`.
    fn send(
        &self,
        local: &Path,
        put: impl FnOnce(u64) -> Vec<String>,
        progress: &dyn Fn(u64, u64),
        stop: &link::Stop,
    ) -> Result<crate::Etag> {
        let unread = |e| accent_core::Error::io(local.display(), e);
        let file = std::fs::File::open(local).map_err(unread)?;
        let sent = crate::Etag::from_meta(&file.metadata().map_err(unread)?);
        link::send(&put(sent.size), file, sent.size, progress, stop)?;
        Ok(sent)
    }

    /// Create `rel` from `bytes` over the master using the host umask, failing with
    /// `AlreadyExists` when the name is taken by the time they land. Notify the
    /// host index immediately so pasted embeds resolve before watcher debounce.
    /// Notification failure does not fail the write; the watcher still indexes it.
    pub fn write_file(&self, rel: &str, bytes: &[u8]) -> Result<()> {
        let size = bytes.len() as u64;
        let never = link::Stop::default();
        link::send(
            &self.put_into(rel, size, false),
            bytes,
            size,
            &|_, _| (),
            &never,
        )?;
        if let Err(e) = self.call::<()>("wrote", json!([rel])) {
            tracing::debug!("telling the host's index of {rel}: {e}");
        }
        Ok(())
    }

    /// The command line that writes its stdin, `size` bytes of it, to `rel` on the host. With
    /// `replace`, require the destination to remain present; without, require the name to be
    /// free, a taken one failing with `AlreadyExists` ([`ssh::put_cmd`]).
    fn put_into(&self, rel: &str, size: u64, replace: bool) -> Vec<String> {
        let command = ssh::put_cmd(&self.remote_path(rel), size, replace);
        ssh::run(&self.url, &self.ctl, &command)
    }

    /// Copy a file out of the vault to somewhere on this machine.
    pub fn download(&self, rel: &str, dest: &Path) -> Result<()> {
        self.download_with(rel, dest, true, &|_, _| (), &link::Stop::default())
    }

    /// [`download`](Self::download), telling `progress` the bytes received so far and how many
    /// there are, as they arrive, until `stop`. Over whatever is at `dest` when `replace`;
    /// otherwise only where nothing is, a taken name failing with `AlreadyExists`.
    pub fn download_with(
        &self,
        rel: &str,
        dest: &Path,
        replace: bool,
        progress: &dyn Fn(u64, u64),
        stop: &link::Stop,
    ) -> Result<()> {
        let size: Option<crate::Etag> = self.call("stat", json!([rel]))?;
        let size = size.map_or(0, |etag| etag.size);
        self.receive(rel, dest, size, replace, progress, stop)
    }

    /// Copy the host folder `rel` into the folder `into` on this machine, everything on disk
    /// under it as `scp -r` takes it, links kept as links, telling `progress` the files landed so
    /// far and how many there are, until `stop`. One `tar` stream over the master
    /// ([`ssh::tree_cmd`]) fills a hidden folder that only a whole download renames into place
    /// ([`receive_tree`]), under the folder's name or, that being taken, `name (2)`…; answers
    /// where it landed, and whether files changed as the host read them.
    pub fn download_folder(
        &self,
        rel: &str,
        into: &Path,
        progress: &dyn Fn(usize, usize),
        stop: &link::Stop,
    ) -> Result<Landed> {
        let command = ssh::tree_cmd(&self.remote_path(rel));
        let child = self
            .ssh(&ssh::run(&self.url, &self.ctl, &command))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(link::no_ssh)?;
        let name = accent_core::path::basename(rel);
        receive_tree(child, into, name, progress, stop)
    }

    /// Copy host `rel` to `to_rel` on `to`'s host, piped through this machine: this host's `cat`
    /// into the other's upload ([`ssh::put_cmd`]), so neither host has to reach the other. A stop
    /// kills the upload, and the `cat` ends on the pipe it then writes into.
    pub fn send_to(
        &self,
        rel: &str,
        to: &Remote,
        to_rel: &str,
        replace: bool,
        progress: &dyn Fn(u64, u64),
        stop: &link::Stop,
    ) -> Result<()> {
        let size: Option<crate::Etag> = self.call("stat", json!([rel]))?;
        let size = size
            .ok_or_else(|| accent_core::Error::NotFound(rel.to_string()))?
            .size;
        let mut child = self.cat(rel)?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| Error::Remote("ssh has no stdout".to_string()))?;
        let sent = link::send(
            &to.put_into(to_rel, size, replace),
            stdout,
            size,
            progress,
            stop,
        );
        let out = child.wait_with_output().map_err(link::no_ssh)?;
        // A read that failed here cuts the upload short there, and says why it did.
        let said = String::from_utf8_lossy(&out.stderr).trim().to_string();
        match out.status.success() || said.is_empty() {
            true => sent,
            false => Err(Error::Remote(said)),
        }
    }

    /// `cat` of host `rel` over the master, its bytes on the child's stdout.
    fn cat(&self, rel: &str) -> Result<Child> {
        self.ssh(&ssh::run(
            &self.url,
            &self.ctl,
            &format!("cat {}", ssh::quote(&self.remote_path(rel))),
        ))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(link::no_ssh)
    }

    /// Stream host `rel` into `dest` ([`receive_from`]).
    fn receive(
        &self,
        rel: &str,
        dest: &Path,
        total: u64,
        replace: bool,
        progress: &dyn Fn(u64, u64),
        stop: &link::Stop,
    ) -> Result<()> {
        receive_from(self.cat(rel)?, dest, total, replace, progress, stop)
    }

    fn remote_path(&self, rel: &str) -> String {
        self.root().join(rel).to_string_lossy().into_owned()
    }

    // ---------------------------------------------------------------- ssh

    /// One ssh invocation that may prompt through a dialog: see [`link::command`].
    fn ssh(&self, argv: &[String]) -> Command {
        link::command(argv)
    }

    /// Start a forward on the existing master without spawning another process.
    pub fn forward(&self, f: Forward) -> Result<()> {
        self.control(ssh::forward(&self.url, &self.ctl, f))?;
        let mut forwards = self.locked(&self.forwards);
        if !forwards.contains(&f) {
            forwards.push(f);
        }
        Ok(())
    }

    /// Stop and forget a forward even if SSH fails: a dead master has already
    /// lost it, and reconnect must not restore an explicitly stopped forward.
    pub fn cancel_forward(&self, f: Forward) -> Result<()> {
        self.locked(&self.forwards).retain(|kept| *kept != f);
        self.control(ssh::cancel(&self.url, &self.ctl, f))
    }

    /// The forwards the window started and has not stopped, which is what the Ports pane lists.
    pub fn forwards(&self) -> Vec<Forward> {
        self.locked(&self.forwards).clone()
    }

    /// Restore forwards on the master found or made by [`connect`](Self::connect).
    /// Surviving masters accept existing forwards. Report and drop failed restores
    /// without failing the vault or retrying, so [`forwards`](Self::forwards)
    /// reflects what the Ports pane can use.
    fn restore_forwards(&self) {
        let forwards = self.forwards();
        if forwards.is_empty() {
            return;
        }
        self.say("Restoring the forwards");
        for f in forwards {
            if let Err(e) = self.control(ssh::forward(&self.url, &self.ctl, f)) {
                self.locked(&self.forwards).retain(|kept| *kept != f);
                // ssh's first line, "… Port forwarding failed": a toast is one line.
                let why = e.to_string();
                let why = why.lines().next().unwrap_or_default();
                let _ = self.events.send(Event::Error(format!(
                    "Cannot restore the forward {f}: {why}"
                )));
            }
        }
    }

    fn control(&self, argv: Vec<String>) -> Result<()> {
        control(&argv)
    }

    // ----------------------------------------------------------- connect

    fn start(self: Arc<Self>, quiet: bool) {
        let _ = std::thread::Builder::new()
            .name("accent-connect".to_string())
            .spawn(move || match self.connect(quiet) {
                Ok(()) => {
                    // Said under the lock, so a loss the reader reports at once lands after it.
                    // One it saw before now, while the documents were reopened or the forwards
                    // put back, found the state still Connecting, which it does not speak for;
                    // the client it left dead is what says so here instead.
                    let mut state = self.locked(&self.state);
                    let dead = self
                        .locked(&self.client)
                        .as_ref()
                        .is_none_or(|c| c.is_dead());
                    let event = match dead {
                        false => {
                            *state = State::Connected;
                            Event::Connected
                        }
                        true => {
                            *state = State::Disconnected(self.lost());
                            Event::Disconnected(self.lost())
                        }
                    };
                    let _ = self.events.send(event);
                    // A preference changed while the connection was being made had none to go
                    // on, and the `hello` that made it may have read the values first: one more
                    // carries them as they stand now. The server takes an unchanged one as a no-op.
                    if !dead {
                        self.send_hello();
                    }
                }
                Err(Error::Refused(why)) => self.disconnect(&why, Event::Refused),
                Err(e) => self.disconnect(&e.to_string(), Event::Disconnected),
            });
    }

    fn say(&self, what: &str) {
        self.step(what, None);
    }

    /// The same message with a measure on it, for the one step of a connection whose length is
    /// known before it starts.
    fn step(&self, what: &str, fraction: Option<f64>) {
        let _ = self.events.send(Event::Connecting {
            what: what.to_string(),
            fraction,
        });
    }

    /// Say the vault is not answering, as `event` says it: a link that went, or a refusal.
    fn disconnect(&self, why: &str, event: fn(String) -> Event) {
        let mut state = self.locked(&self.state);
        if matches!(&*state, State::Disconnected(_)) {
            return;
        }
        *state = State::Disconnected(why.to_string());
        drop(state);
        let _ = self.events.send(event(why.to_string()));
    }

    /// What a dropped link is called, whichever side notices it first.
    fn lost(&self) -> String {
        format!("Lost the connection to {}", self.url.host)
    }

    /// Handle unsolicited server EOF. Capture state and events rather than
    /// `Remote` to avoid retaining the owner whose close ends the reader.
    /// Only established connections report loss; startup failures report
    /// through `hello` or [`start`](Self::start).
    fn on_lost(&self) -> Box<dyn FnOnce() + Send> {
        let (state, events, why) = (self.state.clone(), self.events.clone(), self.lost());
        Box::new(move || {
            let mut state = crate::locked(&state);
            if *state == State::Connected {
                *state = State::Disconnected(why.clone());
                let _ = events.send(Event::Disconnected(why));
            }
        })
    }

    fn connect(&self, quiet: bool) -> Result<()> {
        // Whatever the last attempt left running goes first: `spawn_server` overwrites both slots,
        // so without this a retry would leak an ssh child and a reader thread every time.
        teardown(
            self.locked(&self.client).take(),
            self.locked(&self.child).take(),
        );
        link::prepare(&self.url, &self.ctl, quiet, &|what, fraction| {
            self.step(what, fraction)
        })?;
        self.spawn_server(&link::prepared(&self.url)?)?;
        self.restore_forwards();
        Ok(())
    }

    fn spawn_server(&self, hash: &str) -> Result<()> {
        self.say("Opening the vault");
        let command = ssh::serve_cmd(&ssh::server_path(hash), &self.url.path);
        let mut child = self
            .ssh(&ssh::run(&self.url, &self.ctl, &command))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(link::no_ssh)?;
        let piped = || Error::Remote("ssh has no pipes".to_string());
        let stdin = child.stdin.take().ok_or_else(piped)?;
        let stdout = child.stdout.take().ok_or_else(piped)?;
        if let Some(stderr) = child.stderr.take() {
            drain(stderr);
        }
        *self.locked(&self.child) = Some(child);

        let client = Arc::new(Client::new(
            Box::new(stdin),
            Box::new(stdout),
            self.events.clone(),
            self.on_lost(),
        ));
        let hello: Hello = client
            .call("hello", self.hello())
            // The server's own refusal ("/srv/x is not a folder") or the link's failure.
            .map_err(|e| {
                let why = format!("cannot open the vault on {}: {e}", self.url.host);
                match e {
                    Error::Refused(_) => Error::Refused(why),
                    _ => Error::Remote(why),
                }
            })?;
        *self.root.write().unwrap_or_else(|e| e.into_inner()) = hello.root;
        self.reopen(&client);
        *self.locked(&self.client) = Some(client);
        Ok(())
    }

    fn locked<'a, T>(&self, m: &'a Mutex<T>) -> std::sync::MutexGuard<'a, T> {
        crate::locked(m)
    }

    fn read_lock<'a, T>(&self, m: &'a RwLock<T>) -> std::sync::RwLockReadGuard<'a, T> {
        m.read().unwrap_or_else(|e| e.into_inner())
    }
}

impl Drop for Remote {
    /// Close `serve`, reap SSH and cancel forwards, leaving the master for its
    /// ControlPersist minute so quick reopens reuse authentication. Run cleanup
    /// on a thread joined by [`finish_closing`] to avoid blocking the GTK main loop
    /// on child timeouts and per-forward SSH commands.
    fn drop(&mut self) {
        let (client, child) = (
            self.locked(&self.client).take(),
            self.locked(&self.child).take(),
        );
        let cancels: Vec<Vec<String>> = std::mem::take(&mut *self.locked(&self.forwards))
            .into_iter()
            .map(|f| ssh::cancel(&self.url, &self.ctl, f))
            .collect();
        let closing = std::thread::Builder::new()
            .name("accent-close".to_string())
            .spawn(move || {
                teardown(client, child);
                for argv in cancels {
                    let _ = control(&argv);
                }
            });
        match closing {
            Ok(handle) => {
                let mut closing = crate::locked(&CLOSING);
                closing.retain(|h| !h.is_finished());
                closing.push(handle);
            }
            Err(e) => tracing::warn!("closing {}: {e}", self.url),
        }
    }
}

/// The closes of [`Remote`]s still running on their threads.
static CLOSING: Mutex<Vec<std::thread::JoinHandle<()>>> = Mutex::new(Vec::new());

/// Join pending remote closes before app exit, ensuring cancelled forwards
/// do not survive on lingering masters.
pub fn finish_closing() {
    for handle in std::mem::take(&mut *crate::locked(&CLOSING)) {
        let _ = handle.join();
    }
}

/// Tear down RPC and its SSH child for both close and reconnect, preventing
/// leaked processes and readers. Close the writer first so `serve` sees EOF;
/// give the child one second, then kill and reap it. Join the reader only
/// after stdout closes, avoiding an indefinite wait on a wedged SSH process.
fn teardown(client: Option<Arc<Client>>, child: Option<Child>) {
    if let Some(client) = &client {
        client.close();
    }
    if let Some(mut child) = child {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(std::time::Duration::from_millis(20))
                }
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
            }
        }
    }
    if let Some(client) = &client {
        client.join();
    }
}

/// Run one `ssh -O` instruction to the master, saying why it was refused.
fn control(argv: &[String]) -> Result<()> {
    let out = link::command(argv)
        .stdin(Stdio::null())
        .output()
        .map_err(link::no_ssh)?;
    match out.status.success() {
        true => Ok(()),
        false => Err(Error::Remote(
            match String::from_utf8_lossy(&out.stderr).trim() {
                "" => "ssh refused".to_string(),
                why => why.to_string(),
            },
        )),
    }
}

/// Drain child stderr into the log so a full pipe cannot block the process.
fn drain(stream: impl Read + Send + 'static) {
    let _ = std::thread::Builder::new()
        .name("accent-ssh-log".to_string())
        .spawn(move || {
            for line in std::io::BufReader::new(stream)
                .lines()
                .map_while(Result::ok)
            {
                tracing::debug!(target: "accent_api::remote", "ssh: {line}");
            }
        });
}

#[cfg(test)]
mod tests {
    use super::{
        Stamp, Stamped, carry, edited_name, kept_path, land, numbered, receive_from, receive_tree,
        uncache, unsent,
    };
    use accent_core::fs::rename_new;
    use std::path::Path;
    use std::time::Duration;

    /// A download stopped mid-file leaves neither the file nor its temporary, and a `.part` it
    /// did not make as it was.
    #[test]
    fn a_stopped_download_leaves_nothing_behind() {
        use std::process::{Command, Stdio};
        let dir = tempfile::tempdir().unwrap();
        let theirs = dir.path().join("a.pdf.part");
        std::fs::write(&theirs, "theirs").unwrap();
        // A first chunk, then a host that sends nothing more: `exec`, as ssh is the child.
        let cat = Command::new("sh")
            .args(["-c", "echo first; exec sleep 30"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let stop = crate::link::Stop::default();
        let dest = dir.path().join("a.pdf");
        let received = std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(200));
                stop.stop();
            });
            receive_from(cat, &dest, 1 << 20, true, &|_, _| (), &stop)
        });
        assert!(received.is_err());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        assert_eq!(std::fs::read_to_string(&theirs).unwrap(), "theirs");
    }

    /// `command` run as a host's shell runs it, its stdout piped as ssh's is.
    fn host_tree(command: &str) -> std::process::Child {
        use std::process::{Command, Stdio};
        Command::new("sh")
            .args(["-c", command])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    }

    /// A folder downloads whole, dot files, a gitignored file and a read-only folder included,
    /// each link as the link it was, wherever it leads; a second download of it lands beside the
    /// first as "notes (2)", and neither leaves a hidden folder behind.
    #[test]
    fn a_folder_downloads_whole_and_again_beside_itself() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = tempfile::tempdir().unwrap();
        let notes = dir.path().join("host/notes");
        std::fs::create_dir_all(notes.join("sub/deep")).unwrap();
        std::fs::create_dir_all(notes.join("ro")).unwrap();
        std::fs::write(notes.join("a.md"), "a").unwrap();
        std::fs::write(notes.join(".gitignore"), "*.log\n").unwrap();
        std::fs::write(notes.join("build.log"), "ignored").unwrap();
        std::fs::write(notes.join("sub/deep/b.md"), "b").unwrap();
        std::fs::write(notes.join("ro/c.md"), "c").unwrap();
        symlink("a.md", notes.join("inside")).unwrap();
        symlink("/etc/hostname", notes.join("out")).unwrap();
        symlink("gone", notes.join("dangling")).unwrap();
        let ro = std::fs::Permissions::from_mode(0o555);
        std::fs::set_permissions(notes.join("ro"), ro).unwrap();

        let into = dir.path().join("Downloads");
        std::fs::create_dir(&into).unwrap();
        let path = notes.to_string_lossy();
        let counted = std::cell::Cell::new((0, 0));
        let progress = |done, total| counted.set((done, total));
        let stop = crate::link::Stop::default();
        let download = || {
            let host = host_tree(&crate::ssh::tree_cmd(&path));
            receive_tree(host, &into, "notes", &progress, &stop).unwrap()
        };
        let landed = download();
        assert!(!landed.changed);
        let landed = landed.at;
        assert_eq!(landed, into.join("notes"));
        assert_eq!(counted.get(), (8, 8), "every file and link counted");
        let read = |rel: &str| std::fs::read_to_string(landed.join(rel)).unwrap();
        assert_eq!(read("a.md"), "a");
        assert_eq!(read("build.log"), "ignored");
        assert_eq!(read(".gitignore"), "*.log\n");
        assert_eq!(read("sub/deep/b.md"), "b");
        assert_eq!(read("ro/c.md"), "c");
        let mode = std::fs::metadata(landed.join("ro"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o555);
        for (link, to) in [
            ("inside", "a.md"),
            ("out", "/etc/hostname"),
            ("dangling", "gone"),
        ] {
            assert_eq!(
                std::fs::read_link(landed.join(link)).unwrap(),
                Path::new(to)
            );
        }

        assert_eq!(download().at, into.join("notes (2)"));
        let names: Vec<_> = std::fs::read_dir(&into)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names.len(), 2, "{names:?}");
        let writable = std::fs::Permissions::from_mode(0o755);
        for ro in [
            notes.join("ro"),
            into.join("notes/ro"),
            into.join("notes (2)/ro"),
        ] {
            std::fs::set_permissions(ro, writable.clone()).unwrap();
        }
    }

    /// A folder download stopped part way leaves nothing in the folder it was going to, a
    /// read-only folder it had unpacked among it, and a host that cannot send the folder says why.
    #[test]
    fn a_stopped_folder_download_leaves_nothing() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let notes = dir.path().join("host/notes");
        std::fs::create_dir_all(notes.join("ro")).unwrap();
        std::fs::write(notes.join("ro/c.md"), "c").unwrap();
        std::fs::write(notes.join("big.bin"), vec![7u8; 1 << 20]).unwrap();
        let ro = std::fs::Permissions::from_mode(0o555);
        std::fs::set_permissions(notes.join("ro"), ro).unwrap();
        let into = dir.path().join("Downloads");
        std::fs::create_dir(&into).unwrap();

        // The read-only folder first, then part of the big file and a host that sends no more.
        let cd = crate::ssh::quote(&notes.to_string_lossy());
        let host = host_tree(&format!(
            "cd {cd} && echo 2 && tar -cf - ./ro ./big.bin | head -c 600000; exec sleep 30"
        ));
        let stop = crate::link::Stop::default();
        let landed = std::sync::atomic::AtomicUsize::new(0);
        let progress = |done, _| landed.store(done, std::sync::atomic::Ordering::Relaxed);
        let received = std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(300));
                stop.stop();
            });
            receive_tree(host, &into, "notes", &progress, &stop)
        });
        assert!(received.is_err());
        assert_eq!(landed.into_inner(), 1, "ro/c.md was in before the stop");
        assert_eq!(std::fs::read_dir(&into).unwrap().count(), 0);

        let gone = crate::ssh::tree_cmd(&dir.path().join("gone").to_string_lossy());
        let fresh = crate::link::Stop::default();
        let refused = receive_tree(host_tree(&gone), &into, "gone", &|_, _| (), &fresh);
        assert!(matches!(&refused, Err(crate::Error::Remote(why)) if why.contains("gone")));
        // More than a pipe holds of `tar` naming what it could not read stalls nothing.
        let loud = "yes 'tar: ./x: Cannot open' | head -n 20000 >&2; echo 0; exit 2";
        let refused = receive_tree(host_tree(loud), &into, "loud", &|_, _| (), &fresh);
        assert!(
            matches!(&refused, Err(crate::Error::Remote(why)) if why == "tar: ./x: Cannot open")
        );
        assert_eq!(std::fs::read_dir(&into).unwrap().count(), 0);
        let writable = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(notes.join("ro"), writable).unwrap();
    }

    /// GNU `tar`'s exit 1 after a whole archive, saying only that files changed as it read them,
    /// lands the folder and says so; its exit 2, and an exit 1 with any other word, BusyBox's for
    /// a file it could not read, leave nothing (user decision 2026-11-29).
    #[test]
    fn a_file_that_changed_while_read_still_lands_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let notes = dir.path().join("host/notes");
        std::fs::create_dir_all(&notes).unwrap();
        std::fs::write(notes.join("a.md"), "a").unwrap();
        std::fs::write(notes.join("log"), "grown").unwrap();
        let into = dir.path().join("Downloads");
        std::fs::create_dir(&into).unwrap();
        let cd = crate::ssh::quote(&notes.to_string_lossy());
        let host = |said: &str, exit: u8| {
            let said = crate::ssh::quote(said);
            host_tree(&format!(
                "cd {cd} && echo 2 && tar -cf - .; printf %b {said} >&2; exit {exit}"
            ))
        };
        let download = |said: &str, exit| {
            let stop = crate::link::Stop::default();
            receive_tree(host(said, exit), &into, "notes", &|_, _| (), &stop)
        };

        let changed = concat!(
            "tar: ./log: file changed as we read it\\n",
            "tar: ./a.md: File shrank by 3 bytes; padding with zeros\\n"
        );
        let landed = download(changed, 1).unwrap();
        assert!(landed.changed);
        assert_eq!(landed.at, into.join("notes"));
        let log = landed.at.join("log");
        assert_eq!(std::fs::read_to_string(log).unwrap(), "grown");

        let refused = [
            ("tar: ./log: Cannot open: Permission denied\\n", 2),
            ("tar: ./log: file changed as we read it\\n", 2),
            ("tar: can't open './log': Permission denied\\n", 1),
            ("tar: ./a: file changed as we read it\\ntar: oops\\n", 1),
        ];
        for (said, exit) in refused {
            assert!(download(said, exit).is_err(), "{said} {exit}");
        }
        let names: Vec<_> = std::fs::read_dir(&into).unwrap().flatten().collect();
        assert_eq!(names.len(), 1, "only the first download is there");
    }

    #[test]
    fn a_kept_download_is_numbered_before_a_files_extension() {
        assert_eq!(numbered("notes", true, 1), "notes");
        assert_eq!(numbered("notes", true, 2), "notes (2)");
        assert_eq!(numbered("v1.2", true, 3), "v1.2 (3)");
        assert_eq!(numbered("a.pdf", false, 2), "a (2).pdf");
        assert_eq!(numbered(".bashrc", false, 2), ".bashrc (2)");
    }

    /// Downloads to one name at once each write a temporary of their own: the name gets one
    /// whole copy, or with no Replace the first to land keeps it, and a `.part` that was there
    /// already is left as it was.
    #[test]
    fn downloads_to_one_name_never_share_a_temporary() {
        use std::process::{Command, Stdio};
        let dir = tempfile::tempdir().unwrap();
        let theirs = dir.path().join("a.pdf.part");
        std::fs::write(&theirs, "theirs").unwrap();
        // Half the bytes, a pause the other download writes into, then the rest.
        let host = |half: &str| {
            Command::new("sh")
                .args(["-c", &format!("printf {half}; sleep 0.3; printf {half}")])
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap()
        };
        let both = |dest: &Path, replace: bool| {
            std::thread::scope(|s| {
                let [a, b] = ["aaaa", "bbbb"].map(|half| {
                    let (cat, stop) = (host(half), crate::link::Stop::default());
                    s.spawn(move || receive_from(cat, dest, 8, replace, &|_, _| (), &stop))
                });
                [a.join().unwrap(), b.join().unwrap()]
            })
        };
        let whole = |dest: &Path| {
            let got = std::fs::read_to_string(dest).unwrap();
            assert!(got == "aaaaaaaa" || got == "bbbbbbbb", "{got:?}");
        };

        let dest = dir.path().join("a.pdf");
        assert!(both(&dest, true).iter().all(Result::is_ok));
        whole(&dest);
        let fresh = dir.path().join("b.pdf");
        let landed = both(&fresh, false);
        assert_eq!(landed.iter().filter(|r| r.is_ok()).count(), 1);
        whole(&fresh);
        assert_eq!(std::fs::read_to_string(&theirs).unwrap(), "theirs");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 3);
    }

    /// A deleted file's cached copy goes with its stamp and the copy kept beside it, a deleted
    /// folder's with all of theirs, and the answer says whether one held edits the host never had.
    #[test]
    fn a_deleted_files_cached_copy_goes() {
        let dir = tempfile::tempdir().unwrap();
        let (cache, stamps) = (dir.path().join("cache"), dir.path().join("stamps"));
        let cached = |rel: &str, drawn_on: bool| {
            let (dest, stamp) = (cache.join(rel), stamps.join(rel));
            std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
            std::fs::write(&dest, "fetched").unwrap();
            let fetched = crate::Etag::of(&dest).unwrap();
            (Stamp::hold(&stamp).unwrap())
                .set(&Stamped {
                    host: fetched,
                    copy: fetched,
                    landing: None,
                })
                .unwrap();
            if drawn_on {
                std::fs::write(&dest, "drawn on").unwrap();
            }
        };
        cached("a.pdf", false);
        std::fs::write(kept_path(&cache.join("a.pdf")), "kept").unwrap();
        cached("sub/b.pdf", false);
        cached("sub/c.pdf", true);

        assert!(!uncache(&cache.join("a.pdf"), &stamps.join("a.pdf")));
        assert!(!cache.join("a.pdf").exists() && !stamps.join("a.pdf").exists());
        assert!(!kept_path(&cache.join("a.pdf")).exists());
        assert!(uncache(&cache.join("sub"), &stamps.join("sub")));
        assert!(!cache.join("sub").exists() && !stamps.join("sub").exists());
        assert!(!uncache(
            &cache.join("never.pdf"),
            &stamps.join("never.pdf")
        ));
    }

    /// A method the host's server lacks fails as itself at every call, and the window is told
    /// once that the server is older than it: the readers that do without an answer say nothing.
    #[test]
    fn a_method_the_host_lacks_is_said_once() {
        use super::*;
        let dir = tempfile::tempdir().unwrap();
        let (vault, vault_events) = crate::Local::open_at(
            dir.path(),
            &dir.path().join("index.db"),
            VaultConfig::default(),
        )
        .unwrap();
        let (server_in, client_out) = std::io::pipe().unwrap();
        let (client_in, server_out) = std::io::pipe().unwrap();
        let server = std::thread::spawn(move || {
            crate::rpc::serve_local(
                vault,
                vault_events,
                server_in,
                server_out,
                crate::rpc::SILENCE,
            )
        });
        let (events, heard) = std::sync::mpsc::channel();
        let client = Client::new(
            Box::new(client_out),
            Box::new(client_in),
            events.clone(),
            Box::new(|| {}),
        );
        let url = ssh::parse("ssh://box/srv/vault").unwrap();
        let remote = Remote {
            ctl: ssh::control_path(&url),
            root: RwLock::new(url.path.clone()),
            url,
            config: Mutex::new(VaultConfig::default()),
            ghost: Mutex::new(true),
            words: Mutex::new(true),
            hellos: Mutex::new(()),
            client: Mutex::new(Some(Arc::new(client))),
            docs: Mutex::new(HashMap::new()),
            sections: Mutex::new(HashMap::new()),
            unindexed: Mutex::new(BTreeSet::new()),
            unknown: Mutex::new(BTreeSet::new()),
            forwards: Mutex::new(Vec::new()),
            state: Arc::new(Mutex::new(State::Connected)),
            child: Mutex::new(None),
            events,
        };
        for _ in 0..2 {
            let e = remote.call::<()>("nonesuch", json!([])).unwrap_err();
            assert_eq!(e, Error::UnknownMethod("nonesuch".to_string()));
        }
        drop(remote);
        server.join().unwrap();
        let said: Vec<String> = heard
            .try_iter()
            .filter_map(|e| match e {
                Event::Error(said) => Some(said),
                _ => None,
            })
            .collect();
        assert_eq!(
            said,
            ["The host's accent-cli has no method nonesuch: run make server"]
        );
    }

    /// A renamed file's cached copy goes where the host put the file, into a folder the cache
    /// does not have yet; nothing cached is nothing to move.
    #[test]
    fn a_cached_copy_follows_a_rename() {
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("a.pdf"), dir.path().join("new/b.pdf"));
        std::fs::write(&from, "pdf").unwrap();
        carry(&from, &to);
        assert_eq!(std::fs::read_to_string(&to).unwrap(), "pdf");
        assert!(!from.exists());

        let never = dir.path().join("elsewhere/c.pdf");
        carry(&from, &never);
        assert!(!never.parent().unwrap().exists());
    }

    /// A second fetch or push of one file waits for the first to write its stamp, and then reads
    /// that stamp rather than the one before it.
    #[test]
    fn a_stamp_is_held_by_one_transfer_at_a_time() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes/a.pdf");
        let first = Stamp::hold(&path).unwrap();
        assert_eq!(first.read(), None);

        let (tx, rx) = std::sync::mpsc::channel();
        let waiting = path.clone();
        std::thread::spawn(move || {
            let second = Stamp::hold(&waiting).unwrap();
            tx.send(second.read()).unwrap();
        });
        assert!(rx.recv_timeout(Duration::from_millis(200)).is_err());

        let etag = |n| crate::Etag {
            mtime_ns: n,
            size: n as u64,
            ino: n as u64,
        };
        let long = Stamped {
            host: etag(1_000_000_000_000),
            copy: etag(1_000_000_000_000),
            landing: Some((etag(1_000_000_000_000), etag(1_000_000_000_000))),
        };
        let short = Stamped {
            host: etag(1),
            copy: etag(2),
            landing: None,
        };
        first.set(&long).unwrap();
        // Written in place, so a shorter one leaves nothing of the longer behind.
        first.set(&short).unwrap();
        drop(first);
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)).unwrap(),
            Some(short)
        );
    }

    /// A copy written since it was stamped holds what the host has not had, which no fetch may
    /// overwrite; one moved along with its stamp, as a rename carries it, is still the same copy.
    #[test]
    fn a_copy_written_since_its_stamp_is_unsent() {
        let dir = tempfile::tempdir().unwrap();
        let (dest, moved) = (dir.path().join("a.pdf"), dir.path().join("b/a.pdf"));
        std::fs::write(&dest, "fetched").unwrap();
        let fetched = crate::Etag::of(&dest).unwrap();
        let stamped = Some(Stamped {
            host: fetched,
            copy: fetched,
            landing: None,
        });
        assert!(!unsent(&dest, stamped));
        assert!(!unsent(&dest, None));

        carry(&dest, &moved);
        assert!(!unsent(&moved, stamped));

        // A save replaces the file by a rename, as the render thread's does.
        let saved = dir.path().join("b/.a.pdf.tmp");
        std::fs::write(&saved, "drawn on").unwrap();
        std::fs::rename(&saved, &moved).unwrap();
        assert!(unsent(&moved, stamped));
    }

    /// A write-back whose commit landed on the host after the window stopped waiting for the
    /// answer is found there by the next push, the host's file having the etag of the file it
    /// staged, and is no edit of someone else's to go beside as a conflict copy.
    #[test]
    fn a_commit_answered_too_late_is_found_landed() {
        let etag = |n| crate::Etag {
            mtime_ns: n,
            size: n as u64,
            ino: n as u64,
        };
        let (fetched, staged, drawn, theirs) = (etag(1), etag(2), etag(3), etag(4));
        let waiting = Stamped {
            host: fetched,
            copy: fetched,
            landing: Some((staged, drawn)),
        };
        let landed = Stamped {
            host: staged,
            copy: drawn,
            landing: None,
        };
        assert_eq!(waiting.settled(staged), landed);
        // Never landed, or landed and then written over by someone else: the stamp as it was.
        for current in [fetched, theirs] {
            let settled = waiting.settled(current);
            assert_eq!((settled.host, settled.landing), (fetched, None));
        }
        // An old stamp, written before there was a landing to keep, still reads.
        let old: Stamped = serde_json::from_value(serde_json::json!({
            "host": fetched,
            "copy": fetched,
        }))
        .unwrap();
        assert_eq!(old.landing, None);
    }

    /// The copy a refused upload leaves behind keeps its extension, so whatever reads that kind
    /// of file still opens it, and it never lands on the name a fetch writes.
    #[test]
    fn a_kept_copy_is_named_beside_the_one_it_came_from() {
        assert_eq!(kept_path(Path::new("/c/a.pdf")), Path::new("/c/a.kept.pdf"));
        assert_eq!(kept_path(Path::new("/c/a")), Path::new("/c/a.kept"));
        assert_ne!(kept_path(Path::new("/c/a.pdf")), Path::new("/c/a.pdf"));
    }

    /// The conflict copy sits in the original's folder, under the original's extension, so the
    /// tree lists it beside what it came from and it opens in the same reader.
    #[test]
    fn an_edited_copy_is_named_beside_the_original() {
        assert_eq!(edited_name("a/doc.pdf", 1), "a/doc (edited).pdf");
        assert_eq!(edited_name("a/doc.pdf", 2), "a/doc (edited 2).pdf");
        assert_eq!(edited_name("doc", 1), "doc (edited)");
        // A dot in a folder's name is not the file's extension.
        assert_eq!(edited_name("a.d/doc", 1), "a.d/doc (edited)");
    }

    /// A copy landed without Replace keeps what holds the name, a dangling link included, and
    /// takes its `.part` away either way.
    #[test]
    fn a_download_without_replace_never_lands_on_a_taken_name() {
        let dir = tempfile::tempdir().unwrap();
        let (part, dest) = (dir.path().join("a.pdf.part"), dir.path().join("a.pdf"));
        let write_part = || std::fs::write(&part, "mine").unwrap();
        std::fs::write(&dest, "theirs").unwrap();
        write_part();
        assert!(matches!(
            land(&part, &dest, false),
            Err(crate::Error::Core(accent_core::Error::AlreadyExists(_)))
        ));
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), "theirs");
        assert!(!part.exists());

        let dangling = dir.path().join("b.pdf");
        std::os::unix::fs::symlink("gone", &dangling).unwrap();
        write_part();
        assert!(land(&part, &dangling, false).is_err());
        assert!(dangling.is_symlink());

        write_part();
        land(&part, &dir.path().join("c.pdf"), false).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("c.pdf")).unwrap(),
            "mine"
        );
        write_part();
        land(&part, &dest, true).unwrap();
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), "mine");
        assert!(!part.exists());

        // Where the name cannot be linked to, the rename keeps what holds it just the same.
        write_part();
        let refused = rename_new(&part, &dangling).unwrap_err();
        assert_eq!(refused.kind(), std::io::ErrorKind::AlreadyExists);
        assert!(dangling.is_symlink());
        rename_new(&part, &dir.path().join("d.pdf")).unwrap();
        assert!(!part.exists());
    }
}

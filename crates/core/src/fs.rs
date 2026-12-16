//! Safe reads and atomic saves for Syncthing-synced, symlinked vaults.
//!
//! An etag from the last read prevents saving over external changes and lets the UI offer a
//! diff.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, Read as _, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};

use crate::{Error, Result};

/// Cheap identity of a file's content, taken from `stat(2)`.
///
/// `ino` is part of it on purpose: every save replaces the file via rename, so a save by us or
/// by Syncthing changes the inode even when mtime granularity would hide the write.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Etag {
    pub mtime_ns: i64,
    pub size: u64,
    pub ino: u64,
}

impl Etag {
    /// Stat `path`, following symlinks (the vault may link notes in from elsewhere).
    pub fn of(path: &Path) -> Result<Etag> {
        let meta = std::fs::metadata(path).map_err(|e| Error::io(path.display(), e))?;
        Ok(Etag::from_meta(&meta))
    }

    /// The etag of a file already open, which a path could have been renamed away from since.
    pub fn from_meta(m: &std::fs::Metadata) -> Etag {
        Etag {
            mtime_ns: m.mtime() * 1_000_000_000 + m.mtime_nsec(),
            size: m.size(),
            ino: m.ino(),
        }
    }
}

/// What a file holds, as a digest of its bytes: the etag says a file was written, this says
/// whether what it holds changed. Syncthing setting a file's mtime, or the same bytes written
/// again, moves the etag alone.
pub type Digest = blake3::Hash;

pub fn digest(bytes: &str) -> Digest {
    blake3::hash(bytes.as_bytes())
}

/// Open a regular file and take its etag from the handle before reading. This keeps bytes and
/// etag tied to the same inode across renames; concurrent in-place writes cause a refused save.
///
/// Nonblocking open rejects FIFOs without waiting for a writer; devices and other non-regular
/// files are also rejected.
fn open_stamped(path: &Path) -> io::Result<(std::fs::File, std::fs::Metadata)> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    Ok((file, meta))
}

/// The bytes of the file at `path` and its etag, taken as [`open_stamped`] takes it, or the
/// file's size as the error when it holds more than `cap` bytes (`None` reads it whole). The cap
/// holds while reading, so a file that grows past it mid-read is too large too, never read to
/// wherever it ends.
fn read_capped(path: &Path, cap: Option<u64>) -> io::Result<Result<(Vec<u8>, Etag), u64>> {
    let (file, meta) = open_stamped(path)?;
    let cap = cap.unwrap_or(u64::MAX);
    if meta.size() > cap {
        return Ok(Err(meta.size()));
    }
    let mut bytes = Vec::with_capacity(meta.size() as usize);
    (&file)
        .take(cap.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > cap {
        return Ok(Err(file.metadata()?.size()));
    }
    Ok(Ok((bytes, Etag::from_meta(&meta))))
}

/// Read a note and the etag to hand back to [`write_note`]. A file over [`MAX_TEXT`], or one that
/// is not UTF-8, is [`Error::Invalid`].
pub fn read_note(path: &Path) -> Result<(String, Etag)> {
    read_note_within(path, Some(MAX_TEXT))
}

/// [`read_note`] capped at `cap` bytes in place of [`MAX_TEXT`], or not at all, as
/// [`read_text_within`] reads a tab's file: its bytes as they are, line endings and all.
pub fn read_note_within(path: &Path, cap: Option<u64>) -> Result<(String, Etag)> {
    let read = read_capped(path, cap).map_err(|e| Error::io(path.display(), e))?;
    let (bytes, etag) = read.map_err(|_| {
        Error::Invalid(format!(
            "the file is larger than {} MiB",
            cap.unwrap_or_default() / (1024 * 1024)
        ))
    })?;
    let text = String::from_utf8(bytes)
        .map_err(|e| Error::Invalid(format!("the file is not UTF-8: {e}")))?;
    Ok((text, etag))
}

/// Biggest file we will pull into memory as text; anything larger stays closed.
pub const MAX_TEXT: u64 = 16 * 1024 * 1024;

/// What a file turned out to be when we tried to open it as text.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Read {
    Text(Text),
    Binary { size: u64 },
    TooLarge { size: u64 },
}

/// A file that decoded as text, together with what had to be changed to get there.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Text {
    pub text: String,
    pub etag: Etag,
    /// The file uses CRLF on disk; `text` holds it normalised to `\n`.
    pub crlf: bool,
    /// The bytes were not valid UTF-8 and were decoded with replacement characters, so what is
    /// in `text` no longer round-trips to the original file.
    pub lossy: bool,
}

/// Read any file as text, saying so when it is binary or too big to hold. The etag is taken as
/// [`read_note`] takes it.
pub fn read_text(path: &Path) -> Result<Read> {
    read_text_within(path, Some(MAX_TEXT))
}

/// [`read_text`] with a cap of `cap` bytes in place of [`MAX_TEXT`], or none: what a tab opens
/// with, as Preferences → File Size Limit or Open Anyway sets it.
pub fn read_text_within(path: &Path, cap: Option<u64>) -> Result<Read> {
    let (bytes, etag) = match read_capped(path, cap).map_err(|e| Error::io(path.display(), e))? {
        Ok(read) => read,
        Err(size) => return Ok(Read::TooLarge { size }),
    };
    // A NUL byte is the same "this is not text" test `grep` and `git` use.
    if bytes.contains(&0) {
        return Ok(Read::Binary {
            size: bytes.len() as u64,
        });
    }
    let (text, lossy) = match String::from_utf8(bytes) {
        Ok(text) => (text, false),
        Err(e) => (String::from_utf8_lossy(&e.into_bytes()).into_owned(), true),
    };
    let crlf = text.contains("\r\n");
    let text = if crlf {
        text.replace("\r\n", "\n")
    } else {
        text
    };
    Ok(Read::Text(Text {
        text,
        etag,
        crlf,
        lossy,
    }))
}

impl Text {
    /// The [`digest`] of the file as an editor writes it back, CRLF put back on every line: the
    /// bytes read, but for a file of mixed line endings, and what a write of this text leaves.
    pub fn digest(&self) -> Digest {
        match self.crlf {
            true => digest(&for_disk(&self.text, true, false)),
            false => digest(&self.text),
        }
    }
}

/// The inverse of [`read_text`]: put an editor buffer back into the shape the file had.
///
/// Stripping runs first so the CRLF pass cannot re-insert a `\r` that stripping would then keep.
pub fn for_disk(text: &str, crlf: bool, strip_trailing: bool) -> String {
    let stripped = if strip_trailing {
        // `split_inclusive` keeps each line's own newline, so a missing final one stays missing.
        text.split_inclusive('\n')
            .map(|line| match line.strip_suffix('\n') {
                Some(body) => format!("{}\n", body.trim_end_matches([' ', '\t'])),
                None => line.trim_end_matches([' ', '\t']).to_string(),
            })
            .collect()
    } else {
        text.to_string()
    };
    if crlf {
        stripped.replace('\n', "\r\n")
    } else {
        stripped
    }
}

/// Write `text` to `path` atomically, refusing the save if the file changed since `expected`.
///
/// Passing `expected: None` forces the write (the "overwrite anyway" branch in the UI).
/// Returns the etag of the file just written, ready for the next save.
pub fn write_note(path: &Path, text: &str, expected: Option<Etag>) -> Result<Etag> {
    write_bytes(path, text.as_bytes(), expected)
}

/// Atomic byte save sharing [`write_note`]'s etag checks, symlink resolution and ownership
/// preservation.
///
/// The etag is checked after writing and syncing, immediately before rename. [`turn`] serialises
/// this check and rename within the process, so only one save with a given etag succeeds.
/// Another process can still replace the file between check and rename; Linux offers no
/// conditional replacement rename.
pub fn write_bytes(path: &Path, bytes: &[u8], expected: Option<Etag>) -> Result<Etag> {
    write_with(path, Gate::Etag(expected), |tmp| tmp.write_all(bytes))
}

/// Write `text` to `path` atomically where nothing is, as a save over a note deleted under its
/// tab writes it back, making the folders it was in again where they went with it: a file made
/// there meanwhile, a dangling link included, refuses the write with [`Error::ChangedOnDisk`]
/// and keeps what it holds.
pub fn write_new(path: &Path, text: &str) -> Result<Etag> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| Error::io(path.display(), e))?;
    }
    write_with(path, Gate::Free, |tmp| tmp.write_all(text.as_bytes()))
}

/// A PDF saved as [`write_bytes`] saves one: the first `base_len` bytes of `base`, the file its
/// document was read from, then `section`, the editing session's incremental update.
///
/// `base` is read at explicit offsets and its file offset never moves, so nothing else reading it
/// is disturbed; on Linux the copy is `copy_file_range`, a reflink on btrfs and XFS. The file is
/// still replaced whole, never appended to in place, so a crash leaves the old one.
pub fn write_appended(
    path: &Path,
    base: &std::fs::File,
    base_len: u64,
    section: &[u8],
    expected: Option<Etag>,
) -> Result<Etag> {
    write_with(path, Gate::Etag(expected), |tmp| {
        copy_range(base, tmp, base_len)?;
        tmp.write_all(section)
    })
}

/// What an atomic save may land on: the file an etag names, any with `None`, or a free name.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Gate {
    Etag(Option<Etag>),
    Free,
}

/// The body of every atomic save: `fill` writes the temp file, which is synced and renamed to
/// `path` where `gate` lets it land.
fn write_with(
    path: &Path,
    gate: Gate,
    fill: impl FnOnce(&mut std::fs::File) -> io::Result<()>,
) -> Result<Etag> {
    let failed = |e| Error::io(path.display(), e);
    // Resolve symlinks first: writing through a link must replace the link *target*, otherwise the
    // rename below would silently turn a symlinked note into a regular file in the vault.
    let canonical = canonical_target(path).map_err(failed)?;
    let parent = canonical
        .parent()
        .ok_or_else(|| Error::Invalid(format!("{} has no parent", path.display())))?;

    let existing = std::fs::metadata(&canonical).ok();
    let mut tmp = temp_file(parent, existing.as_ref(), ".accent-").map_err(failed)?;
    fill(tmp.as_file_mut()).map_err(failed)?;
    tmp.as_file().sync_all().map_err(failed)?;

    if let Some(m) = &existing {
        keep_owner(tmp.path(), m, &canonical);
    }

    // A temporary that does not land is removed as `temp` drops.
    let (file, temp) = tmp.into_parts();
    land(&temp, &canonical, path, gate)?;
    let _ = temp.keep();
    Ok(Etag::from_meta(&file.metadata().map_err(failed)?))
}

/// Rename `tmp`, a synced temporary beside `canonical`, over it where `gate` lets it land, the
/// check and the rename under one [`turn`]. Errors name `path`.
fn land(tmp: &Path, canonical: &Path, path: &Path, gate: Gate) -> Result<()> {
    let _turn = turn(canonical);
    // ponytail: no directory fsync after the rename. The rename itself is atomic, so a crash can
    // only lose the whole save, never half of it. Add `File::open(parent)?.sync_all()` here if
    // crash-consistency (as opposed to torn-write safety) ever matters.
    let landed = match gate {
        Gate::Etag(expected) => {
            if let Some(exp) = expected {
                unchanged(canonical, path, exp)?;
            }
            std::fs::rename(tmp, canonical)
        }
        Gate::Free => rename_new(tmp, canonical),
    };
    // A free name taken meanwhile is a change on disk, as a moved etag is.
    landed.map_err(|e| match std::fs::metadata(canonical) {
        Ok(m) if e.kind() == io::ErrorKind::AlreadyExists => Error::ChangedOnDisk {
            current: Etag::from_meta(&m),
        },
        _ => Error::io(path.display(), e),
    })
}

/// The first `len` bytes of `from` written at `to`'s position: in the kernel where it can,
/// otherwise through [`copy_by_reads`]. `from`'s own offset is left where it was.
fn copy_range(from: &std::fs::File, to: &mut std::fs::File, len: u64) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        let mut at: libc::off64_t = 0;
        while (at as u64) < len {
            let rest = (len - at as u64).min(1 << 30) as usize;
            // SAFETY: both descriptors are open files borrowed for the call; `at` is a live
            // offset the kernel reads and advances in place of `from`'s own, and a null output
            // offset writes at `to`'s position, which is what the section is written after.
            let n = unsafe {
                libc::copy_file_range(
                    from.as_raw_fd(),
                    &mut at,
                    to.as_raw_fd(),
                    std::ptr::null_mut(),
                    rest,
                    0,
                )
            };
            match n {
                0 => return Err(io::ErrorKind::UnexpectedEof.into()),
                n if n > 0 => {}
                // Another file system, or one that cannot: what is left goes by reads.
                _ if at == 0 => return copy_by_reads(from, to, len),
                _ => return Err(io::Error::last_os_error()),
            }
        }
        Ok(())
    }
    #[cfg(not(target_os = "linux"))]
    copy_by_reads(from, to, len)
}

/// The first `len` bytes of `from` written at `to`'s position, read at explicit offsets (`pread`).
fn copy_by_reads(from: &std::fs::File, to: &mut std::fs::File, len: u64) -> io::Result<()> {
    use std::os::unix::fs::FileExt;
    let mut buf = vec![0; 1 << 20];
    let mut at = 0;
    while at < len {
        let want = buf.len().min((len - at) as usize);
        let n = from.read_at(&mut buf[..want], at)?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        to.write_all(&buf[..n])?;
        at += n as u64;
    }
    Ok(())
}

/// Land `staged`, an upload streamed into an `.accent-` file beside `path`'s target or a save sent
/// in parts ([`stage`]), on that target where `gate` lets it, as [`write_bytes`] or [`write_new`]
/// lands a save: an upload checked when it lands, not when it starts. `staged` is removed
/// whatever the answer.
pub fn commit(path: &Path, staged: &str, gate: Gate) -> Result<Etag> {
    // A bare name of our own temporaries: nothing else is ever renamed or removed.
    if !staged.starts_with(".accent-") || staged.contains('/') {
        return Err(Error::Invalid(format!("{staged} is not a staged upload")));
    }
    let failed = |e| Error::io(path.display(), e);
    let canonical = canonical_target(path).map_err(failed)?;
    let tmp = canonical.with_file_name(staged);
    let landed = (|| {
        let file = std::fs::File::open(&tmp).map_err(failed)?;
        file.sync_all().map_err(failed)?;
        if let Ok(m) = std::fs::metadata(&canonical) {
            keep_owner(&tmp, &m, &canonical);
        }
        land(&tmp, &canonical, path, gate)?;
        Ok(Etag::from_meta(&file.metadata().map_err(failed)?))
    })();
    if landed.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    landed
}

/// Append `text` to `staged`, a save sent in parts beside `path`'s target that holds `at` bytes so
/// far, or start one where `staged` is `None`, for [`commit`] to land: a save too long for one
/// request to a host. Answers the staged file. A part that does not follow on from the one before,
/// or cannot be written, removes it, and starting one sweeps the folder of the staged files a
/// commit never reached ([`STALE`]).
pub fn stage(path: &Path, staged: Option<&str>, at: u64, text: &str) -> Result<PathBuf> {
    let failed = |e| Error::io(path.display(), e);
    let canonical = canonical_target(path).map_err(failed)?;
    let (mut file, tmp) = match staged {
        Some(staged) => {
            if !staged.starts_with(".accent-") || staged.contains('/') {
                return Err(Error::Invalid(format!("{staged} is not a staged upload")));
            }
            let tmp = canonical.with_file_name(staged);
            let file = std::fs::OpenOptions::new().append(true).open(&tmp);
            (file.map_err(failed)?, tmp)
        }
        // With the mode a save's temporary has, which a new file keeps, and named as a staged
        // upload is, so that the sweep of those a commit never reached takes it too.
        None => {
            let parent = canonical
                .parent()
                .ok_or_else(|| Error::Invalid(format!("{} has no parent", path.display())))?;
            let existing = std::fs::metadata(&canonical).ok();
            let tmp = temp_file(parent, existing.as_ref(), STAGED).map_err(failed)?;
            let (file, tmp) = tmp.keep().map_err(|e| failed(e.error))?;
            sweep_staged(parent, file.metadata().map_err(failed)?.uid());
            (file, tmp)
        }
    };
    let appended = file.metadata().and_then(|m| match m.len() == at {
        true => file.write_all(text.as_bytes()),
        false => Err(io::Error::other(format!(
            "a part of a save at byte {at} came to a file of {} bytes",
            m.len()
        ))),
    });
    if let Err(e) = appended {
        let _ = std::fs::remove_file(&tmp);
        return Err(failed(e));
    }
    Ok(tmp)
}

/// What a staged upload's or a save in parts' file is named from, which the sweep of those a
/// commit never reached looks for.
const STAGED: &str = ".accent-up-";

/// How long a staged file goes unwritten before a sweep takes it for one whose commit never came,
/// its link or its server lost. No live one does: `cat` writes an upload as it arrives, and the
/// server of a save in parts keeps it fresh ([`freshen`]). The host's shell sweeps after the same
/// hour (`ssh::stage_cmd`).
pub const STALE: std::time::Duration = std::time::Duration::from_secs(3600);

/// Remove the files in `dir` that [`STAGED`] names and `uid` owns, regular ones only and links not
/// followed, last written more than [`STALE`] ago: what a commit never reached.
fn sweep_staged(dir: &Path, uid: u32) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if !entry.file_name().to_string_lossy().starts_with(STAGED) {
            continue;
        }
        let stale = entry.metadata().is_ok_and(|m| {
            let age = m.modified().ok().and_then(|t| t.elapsed().ok());
            m.is_file() && m.uid() == uid && age.is_some_and(|age| age > STALE)
        });
        if stale {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Mark the staged file at `path` written now, so that no sweep takes it: what the server of a
/// save in parts does while it holds one.
pub fn freshen(path: &Path) {
    let file = std::fs::OpenOptions::new().append(true).open(path);
    let _ = file.and_then(|f| f.set_modified(std::time::SystemTime::now()));
}

/// Put the first `len` bytes of `path`'s target before `staged`, an upload streamed beside it,
/// where the target still has `expected`'s etag and those bytes have the [`digest`] `digest` (in
/// hex): a write-back that sent only what follows bytes the file has, which [`commit`] then lands.
/// Answers the staged file's etag, or `None` where those bytes are not the window's. `staged` is
/// removed unless it is answered.
pub fn prefix_staged(
    path: &Path,
    staged: &str,
    expected: Etag,
    len: u64,
    digest: &str,
) -> Result<Option<Etag>> {
    if !staged.starts_with(".accent-") || staged.contains('/') {
        return Err(Error::Invalid(format!("{staged} is not a staged upload")));
    }
    let failed = |e| Error::io(path.display(), e);
    let canonical = canonical_target(path).map_err(failed)?;
    let tmp = canonical.with_file_name(staged);
    let prefixed = (|| {
        let file = std::fs::File::open(&canonical).map_err(failed)?;
        let meta = file.metadata().map_err(failed)?;
        if Etag::from_meta(&meta) != expected {
            return Err(Error::ChangedOnDisk {
                current: Etag::from_meta(&meta),
            });
        }
        let mut read = blake3::Hasher::new();
        io::copy(&mut (&file).take(len), &mut read).map_err(failed)?;
        if read.finalize().to_hex().as_str() != digest {
            return Ok(None);
        }
        let parent = canonical.parent().unwrap_or(Path::new("."));
        let mut whole = temp_file(parent, Some(&meta), ".accent-").map_err(failed)?;
        copy_range(&file, whole.as_file_mut(), len).map_err(failed)?;
        let mut section = std::fs::File::open(&tmp).map_err(failed)?;
        io::copy(&mut section, whole.as_file_mut()).map_err(failed)?;
        whole.persist(&tmp).map_err(|e| failed(e.error))?;
        Ok(Some(Etag::of(&tmp)?))
    })();
    if !matches!(prefixed, Ok(Some(_))) {
        let _ = std::fs::remove_file(&tmp);
    }
    prefixed
}

/// Give `tmp` the mode and owner of `existing`, the file it is to replace.
fn keep_owner(tmp: &Path, existing: &std::fs::Metadata, canonical: &Path) {
    // Neither is allowed to fail the save. exFAT, SMB and Android's FUSE `/sdcard` have no
    // POSIX mode to set and answer `chmod` with EPERM or ENOTSUP; a note the user could open
    // there must still be one they can save. chown likewise only works as root or when we
    // already own the file, which on a single-user vault we do.
    if let Err(e) = std::fs::set_permissions(tmp, existing.permissions()) {
        tracing::debug!("{}: keeping the temp file's mode: {e}", canonical.display());
    }
    let _ = std::os::unix::fs::chown(tmp, Some(existing.uid()), Some(existing.gid()));
}

/// Refuse unless the file at `canonical` still has `expected`'s etag. Called holding [`turn`],
/// which the rename after it needs too.
fn unchanged(canonical: &Path, path: &Path, expected: Etag) -> Result<()> {
    match std::fs::metadata(canonical) {
        Ok(m) if Etag::from_meta(&m) != expected => Err(Error::ChangedOnDisk {
            current: Etag::from_meta(&m),
        }),
        Ok(_) => Ok(()),
        // Gone before the save: nothing is written over a file nobody has seen go.
        Err(_) => Err(Error::NotFound(path.display().to_string())),
    }
}

/// Create a save temporary named from `prefix` in `parent` with `existing`'s mode, or 0666 for a
/// new file, subject to umask. This keeps private content private while allowing new files to
/// inherit normal shared-vault permissions. Existing permissions removed by umask are restored
/// before rename.
fn temp_file(
    parent: &Path,
    existing: Option<&std::fs::Metadata>,
    prefix: &str,
) -> io::Result<tempfile::NamedTempFile> {
    let mode = existing.map_or(0o666, |m| m.mode() & 0o777);
    tempfile::Builder::new()
        .prefix(prefix)
        .permissions(std::fs::Permissions::from_mode(mode))
        .tempfile_in(parent)
}

/// Serialise a file's etag check and rename within this process, excluding writes and fsync.
/// Fixed lock stripes avoid a path-lock registry; collisions wait only for another check and
/// rename.
fn turn(canonical: &Path) -> MutexGuard<'static, ()> {
    static TURNS: [Mutex<()>; 64] = [const { Mutex::new(()) }; 64];
    let mut hash = DefaultHasher::new();
    canonical.hash(&mut hash);
    // The lock guards no data, so a save that panicked holding it left nothing to distrust.
    TURNS[hash.finish() as usize % TURNS.len()]
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// Create a new note, refusing to clobber an existing file. Missing parent directories are created.
///
/// `File::create_new` claims the name in one syscall, so two writers racing for the same new note
/// cannot both believe they won it. The content then goes through [`write_note`], which is what
/// gives a brand new note the same atomic-rename guarantees as every later save.
pub fn create_note(path: &Path, text: &str) -> Result<Etag> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| Error::io(parent.display(), e))?;
    }
    // AlreadyExists if the name is taken.
    std::fs::File::create_new(path).map_err(|e| Error::io(path.display(), e))?;
    write_note(path, text, None)
}

/// Move a file or directory without overwriting an existing target, as [`rename_new`] moves it.
/// Symlinks themselves move, preserving external targets. Cross-mount moves fail with `EXDEV`.
pub fn rename(from: &Path, to: &Path) -> Result<()> {
    rename_new(from, to).map_err(|e| match e.kind() {
        io::ErrorKind::AlreadyExists => Error::AlreadyExists(to.display().to_string()),
        _ => Error::io(from.display(), e),
    })
}

/// Rename `from` to `to` unless something holds `to`, a dangling link included. The rename itself
/// refuses a taken name (`renameat2`'s `RENAME_NOREPLACE`, `renamex_np`'s `RENAME_EXCL` on macOS),
/// so a file made there a moment before is never written over.
///
/// Where the filesystem or the kernel cannot refuse it (NFS, a FUSE daemon without the flag, Linux
/// before 3.15, SMB on macOS), a check goes first instead, which a file made in between still beats.
pub fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let c = |path: &Path| std::ffi::CString::new(path.as_os_str().as_bytes());
    let (c_from, c_to) = (c(from)?, c(to)?);
    #[cfg(test)]
    if let Some(take) = BEFORE_RENAME.take() {
        take(to);
    }
    // SAFETY: both paths are NUL-terminated and outlive the call. The system call goes direct,
    // since the musl a static `accent-cli` links has no `renameat2` wrapper.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let (done, unsupported) = unsafe {
        let (at, flags) = (libc::AT_FDCWD, libc::RENAME_NOREPLACE);
        let (old, new) = (c_from.as_ptr(), c_to.as_ptr());
        let done = libc::syscall(libc::SYS_renameat2, at, old, at, new, flags);
        (done, [libc::EINVAL, libc::ENOSYS])
    };
    // SAFETY: as above.
    #[cfg(target_os = "macos")]
    let (done, unsupported) = unsafe {
        let done = libc::renamex_np(c_from.as_ptr(), c_to.as_ptr(), libc::RENAME_EXCL);
        (done, [libc::ENOTSUP])
    };
    if done == 0 {
        return Ok(());
    }
    let e = io::Error::last_os_error();
    if !unsupported.contains(&e.raw_os_error().unwrap_or_default()) {
        return Err(e);
    }
    if to.symlink_metadata().is_ok() {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    std::fs::rename(from, to)
}

#[cfg(test)]
thread_local! {
    /// What a test has happen right before [`rename_new`]'s rename: another program taking `to`.
    static BEFORE_RENAME: std::cell::Cell<Option<fn(&Path)>> = const { std::cell::Cell::new(None) };
}

/// Whether the symlink `link`, inside a folder being copied whole whose real path is `root`, is
/// copied as the file it names: only a file inside that folder is. One leading out would copy what
/// nobody chose, and one to a folder may be a loop; those stay behind, as a dangling one does.
pub fn links_inside(link: &Path, root: &Path) -> bool {
    link.canonicalize()
        .is_ok_and(|target| target.starts_with(root) && target.is_file())
}

/// What copying a file or a folder carries, by path below it with `/` between names, `""` being
/// the path itself: the folders to make, parents first, and the files to copy. A file is the
/// walk of one, `""`.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Walked {
    pub dirs: Vec<String>,
    pub files: Vec<String>,
    /// Folders that could not be read.
    pub unread: Vec<String>,
}

/// Walk `src` for a copy of it. Everything there is carried, dot-named files included, as GNOME
/// Files copies a folder; a symbolic link only as the file it names inside `src`
/// ([`links_inside`]), so no link leads the walk out of it or round a loop.
pub fn walk_copy(src: &Path) -> Walked {
    let mut walked = Walked::default();
    match src.is_dir() {
        true => {
            let root = src.canonicalize().unwrap_or_else(|_| src.to_path_buf());
            walk_into(&mut walked, &root, src, "");
        }
        false => walked.files.push(String::new()),
    }
    walked
}

fn walk_into(walked: &mut Walked, root: &Path, dir: &Path, rel: &str) {
    let mut entries: Vec<PathBuf> = match std::fs::read_dir(dir) {
        Ok(entries) => entries.flatten().map(|e| e.path()).collect(),
        Err(_) => return walked.unread.push(rel.to_string()),
    };
    entries.sort();
    walked.dirs.push(rel.to_string());
    for path in entries {
        let (Some(name), Some(dir)) = (path.file_name(), copy_entry(&path, root)) else {
            continue;
        };
        let name = name.to_string_lossy();
        let below = match rel {
            "" => name.into_owned(),
            rel => format!("{rel}/{name}"),
        };
        match dir {
            true => walk_into(walked, root, &path, &below),
            false => walked.files.push(below),
        }
    }
}

/// What a copy of the folder whose real path is `root` carries of the entry at `path` in it:
/// `Some(true)` a folder to walk into, `Some(false)` a file, a link only as the file it names
/// inside `root` ([`links_inside`]), and `None` nothing.
pub fn copy_entry(path: &Path, root: &Path) -> Option<bool> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if meta.is_dir() {
        Some(true)
    } else if meta.is_file() || (meta.is_symlink() && links_inside(path, root)) {
        Some(false)
    } else {
        None
    }
}

/// `canonicalize()`, but tolerating a file that does not exist yet by resolving its parent.
fn canonical_target(path: &Path) -> io::Result<PathBuf> {
    match path.canonicalize() {
        Ok(p) => Ok(p),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let name = path.file_name().ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "path has no file name")
            })?;
            let parent = match path.parent() {
                Some(p) if !p.as_os_str().is_empty() => p,
                _ => Path::new("."),
            };
            Ok(parent.canonicalize()?.join(name))
        }
        Err(e) => Err(e),
    }
}

/// `.syncthing.Note.md.tmp` / `~syncthing~Note.md.tmp`: a partial download, never a note.
pub fn is_syncthing_temp(name: &str) -> bool {
    (name.starts_with(".syncthing.") && name.ends_with(".tmp")) || name.starts_with("~syncthing~")
}

/// `Note.sync-conflict-20260903-101500-ABCDEFG.md`: a real file, but not a note of its own.
pub fn is_sync_conflict(name: &str) -> bool {
    name.contains(".sync-conflict-")
}

/// `Note.sync-conflict-20260903-101500-ABCDEFG.md` -> `Note.md`.
pub fn conflict_original(name: &str) -> Option<String> {
    let (stem, rest) = name.split_once(".sync-conflict-")?;
    // Syncthing appends its marker before the extension, so whatever follows the last dot of the
    // marker is the original extension.
    Some(match rest.rfind('.') {
        Some(dot) => format!("{stem}{}", &rest[dot..]),
        None => stem.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn roundtrip_returns_fresh_etag() {
        let dir = tempfile::tempdir().unwrap();
        let note = dir.path().join("Note.md");
        std::fs::write(&note, "one").unwrap();

        let (text, etag) = read_note(&note).unwrap();
        assert_eq!(text, "one");

        let new_etag = write_note(&note, "two", Some(etag)).unwrap();
        assert_ne!(new_etag, etag, "atomic replace must produce a new inode");

        let (text, read_back) = read_note(&note).unwrap();
        assert_eq!(text, "two");
        assert_eq!(read_back, new_etag);
    }

    #[test]
    fn read_text_classifies_binary_and_normalises_crlf() {
        let dir = tempfile::tempdir().unwrap();

        let bin = dir.path().join("bin");
        std::fs::write(&bin, b"a\0b").unwrap();
        match read_text(&bin).unwrap() {
            Read::Binary { size } => assert_eq!(size, 3),
            other => panic!("expected Binary, got {other:?}"),
        }

        let dos = dir.path().join("dos.md");
        std::fs::write(&dos, "x\r\ny").unwrap();
        match read_text(&dos).unwrap() {
            Read::Text(t) => {
                assert!(t.crlf);
                assert!(!t.lossy);
                assert_eq!(t.text, "x\ny");
            }
            other => panic!("expected Text, got {other:?}"),
        }

        let broken = dir.path().join("broken.md");
        std::fs::write(&broken, [0xff, b'a']).unwrap();
        match read_text(&broken).unwrap() {
            Read::Text(t) => {
                assert!(t.lossy);
                assert!(!t.crlf);
                assert!(t.text.ends_with('a'));
            }
            other => panic!("expected Text, got {other:?}"),
        }
    }

    #[test]
    fn reads_hold_the_cap_and_refuse_special_files() {
        let dir = tempfile::tempdir().unwrap();
        let big = dir.path().join("big.md");
        // Sparse, so the test writes nothing to disk.
        std::fs::File::create(&big)
            .unwrap()
            .set_len(MAX_TEXT + 1)
            .unwrap();
        assert!(matches!(read_note(&big), Err(Error::Invalid(_))));
        assert!(
            matches!(read_text(&big).unwrap(), Read::TooLarge { size } if size == MAX_TEXT + 1)
        );
        // Open Anyway lifts the cap.
        assert!(matches!(
            read_text_within(&big, None).unwrap(),
            Read::Binary { size } if size == MAX_TEXT + 1
        ));

        // Opening a FIFO nobody writes to for reading would wait forever.
        let fifo = dir.path().join("fifo.md");
        let name = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        assert!(matches!(read_note(&fifo), Err(Error::Invalid(_))));
        assert!(read_text(&fifo).is_err());
    }

    #[test]
    fn a_read_digests_the_bytes_a_write_of_it_leaves() {
        let dir = tempfile::tempdir().unwrap();
        let note = dir.path().join("Note.md");
        for bytes in ["a\nb\n", "a\r\nb\r\n"] {
            std::fs::write(&note, bytes).unwrap();
            let Read::Text(text) = read_text(&note).unwrap() else {
                panic!("expected Text");
            };
            assert_eq!(text.digest(), digest(bytes));
        }
    }

    #[test]
    fn for_disk_strips_and_restores_crlf() {
        assert_eq!(for_disk("a  \nb\t\n", true, true), "a\r\nb\r\n");
        assert_eq!(for_disk("a  \nb\t\n", false, false), "a  \nb\t\n");
    }

    /// An appended save is the base's first bytes and the section, read from the file the base
    /// was opened as however often the path has been replaced since, leaving that file's offset
    /// where it was; it is etag-gated like any save, and the reads that stand in for the kernel's
    /// copy write the same bytes.
    #[test]
    fn an_appended_save_is_the_base_and_its_section() {
        use std::io::{Seek, SeekFrom};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("paper.pdf");
        std::fs::write(&path, "base bytes|old section").unwrap();
        let first = Etag::of(&path).unwrap();
        let mut base = std::fs::File::open(&path).unwrap();
        base.seek(SeekFrom::Start(3)).unwrap();

        let saved = write_appended(&path, &base, 10, b"+one", Some(first)).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"base bytes+one");
        write_appended(&path, &base, 10, b"+two", Some(saved)).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"base bytes+two");
        assert_eq!(
            base.stream_position().unwrap(),
            3,
            "the base's offset stays"
        );
        let stale = write_appended(&path, &base, 10, b"+three", Some(saved));
        assert!(
            matches!(stale, Err(Error::ChangedOnDisk { .. })),
            "{stale:?}"
        );

        let mut by_reads = tempfile::tempfile().unwrap();
        copy_by_reads(&base, &mut by_reads, 10).unwrap();
        by_reads.seek(SeekFrom::Start(0)).unwrap();
        let mut copied = String::new();
        by_reads.read_to_string(&mut copied).unwrap();
        assert_eq!(copied, "base bytes");
    }

    #[test]
    fn stale_etag_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let note = dir.path().join("Note.md");
        std::fs::write(&note, "one").unwrap();

        let (_, stale) = read_note(&note).unwrap();
        write_note(&note, "someone else", None).unwrap();

        match write_note(&note, "mine", Some(stale)) {
            Err(Error::ChangedOnDisk { current }) => assert_ne!(current, stale),
            other => panic!("expected ChangedOnDisk, got {other:?}"),
        }
        assert_eq!(std::fs::read_to_string(&note).unwrap(), "someone else");
    }

    #[test]
    fn of_saves_holding_one_etag_only_the_first_lands() {
        let dir = tempfile::tempdir().unwrap();
        let note = dir.path().join("Note.md");
        std::fs::write(&note, "zero").unwrap();
        let (_, etag) = read_note(&note).unwrap();

        let start = std::sync::Barrier::new(8);
        let landed = std::thread::scope(|s| {
            let saves: Vec<_> = (0..8)
                .map(|i| {
                    let (note, start) = (&note, &start);
                    s.spawn(move || {
                        start.wait();
                        write_note(note, &i.to_string(), Some(etag))
                    })
                })
                .collect();
            saves
                .into_iter()
                .map(|save| match save.join().unwrap() {
                    Ok(_) => 1,
                    Err(Error::ChangedOnDisk { .. }) => 0,
                    Err(e) => panic!("{e}"),
                })
                .sum::<usize>()
        });
        assert_eq!(landed, 1);
    }

    /// An upload staged beside a file lands over it, through its link and keeping its mode, only
    /// while it has the etag the upload was sent for; refused, the staged bytes go and the file
    /// stays as it is. Nothing but an `.accent-` file beside it is ever taken as staged.
    #[test]
    fn a_staged_upload_lands_only_over_the_file_it_was_sent_for() {
        let dir = tempfile::tempdir().unwrap();
        let (real, link) = (dir.path().join("real.pdf"), dir.path().join("link.pdf"));
        std::fs::write(&real, "old").unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o640)).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let stage = |name: &str, bytes: &str| std::fs::write(dir.path().join(name), bytes).unwrap();
        let sent_for = Etag::of(&real).unwrap();

        stage(".accent-up-1", "new");
        let landed = commit(&link, ".accent-up-1", Gate::Etag(Some(sent_for))).unwrap();
        assert_eq!(landed, Etag::of(&real).unwrap());
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "new");
        assert!(link.is_symlink());
        let mode = std::fs::metadata(&real).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o640);

        stage(".accent-up-2", "mine");
        assert!(matches!(
            commit(&link, ".accent-up-2", Gate::Etag(Some(sent_for))),
            Err(Error::ChangedOnDisk { current }) if current == landed
        ));
        stage(".accent-up-3", "mine");
        assert!(matches!(
            commit(
                &dir.path().join("gone.pdf"),
                ".accent-up-3",
                Gate::Etag(Some(landed))
            ),
            Err(Error::NotFound(_))
        ));
        for name in ["link.pdf", "../real.pdf", ".accent-/../link.pdf"] {
            assert!(matches!(
                commit(&real, name, Gate::Etag(Some(landed))),
                Err(Error::Invalid(_))
            ));
        }
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "new");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    /// A write-back that sent only what follows the bytes the file has gets those bytes put
    /// before it, through the file's link, where they are the ones the window has and the file is
    /// the one it was sent for; otherwise the staged bytes go and the file stays as it is.
    #[test]
    fn a_staged_section_follows_the_files_own_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let (real, link) = (dir.path().join("real.pdf"), dir.path().join("link.pdf"));
        std::fs::write(&real, "base|old section").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let stage = |name: &str| std::fs::write(dir.path().join(name), "new section").unwrap();
        let sent_for = Etag::of(&real).unwrap();
        let base = digest("base|").to_hex().to_string();

        stage(".accent-up-1");
        let other = digest("BASE|").to_hex().to_string();
        assert_eq!(
            prefix_staged(&link, ".accent-up-1", sent_for, 5, &other).unwrap(),
            None
        );
        stage(".accent-up-2");
        let gone = Etag {
            size: 1,
            ..sent_for
        };
        assert!(matches!(
            prefix_staged(&link, ".accent-up-2", gone, 5, &base),
            Err(Error::ChangedOnDisk { current }) if current == sent_for
        ));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);

        stage(".accent-up-3");
        let staged = prefix_staged(&link, ".accent-up-3", sent_for, 5, &base).unwrap();
        assert_eq!(staged, Etag::of(&dir.path().join(".accent-up-3")).ok());
        let landed = commit(&link, ".accent-up-3", Gate::Etag(Some(sent_for))).unwrap();
        assert_eq!(Some(landed), staged);
        assert_eq!(std::fs::read_to_string(&real).unwrap(), "base|new section");
    }

    #[test]
    fn write_through_symlink_replaces_the_target() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("real.md");
        let link = dir.path().join("link.md");
        std::fs::write(&target, "one").unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();

        let (_, etag) = read_note(&link).unwrap();
        write_note(&link, "two", Some(etag)).unwrap();

        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "two");
        assert_eq!(std::fs::read_to_string(&link).unwrap(), "two");
    }

    #[test]
    fn mode_is_preserved() {
        let dir = tempfile::tempdir().unwrap();
        let note = dir.path().join("Note.md");
        std::fs::write(&note, "one").unwrap();
        std::fs::set_permissions(&note, std::fs::Permissions::from_mode(0o600)).unwrap();

        write_note(&note, "two", None).unwrap();

        let mode = std::fs::metadata(&note).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "saved file kept the original mode");
    }

    #[test]
    fn a_private_file_is_written_through_a_private_temp_file() {
        let dir = tempfile::tempdir().unwrap();
        let note = dir.path().join("Note.md");
        std::fs::write(&note, "one").unwrap();
        std::fs::set_permissions(&note, std::fs::Permissions::from_mode(0o600)).unwrap();

        let tmp = temp_file(
            dir.path(),
            Some(&std::fs::metadata(&note).unwrap()),
            ".accent-",
        )
        .unwrap();
        let mode = tmp.as_file().metadata().unwrap().permissions().mode();
        assert_eq!(
            mode & 0o077,
            0,
            "the bytes are readable to others: {mode:o}"
        );
    }

    #[test]
    fn a_new_file_gets_the_mode_a_new_note_gets() {
        let dir = tempfile::tempdir().unwrap();
        let (note, image) = (dir.path().join("New.md"), dir.path().join("New.png"));
        create_note(&note, "hello").unwrap();
        write_bytes(&image, b"png", None).unwrap();

        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&image), mode(&note));
    }

    #[test]
    fn creates_new_file() {
        let dir = tempfile::tempdir().unwrap();
        let note = dir.path().join("New.md");

        let etag = write_note(&note, "hello", None).unwrap();
        assert_eq!(std::fs::read_to_string(&note).unwrap(), "hello");
        assert_eq!(etag, Etag::of(&note).unwrap());

        // No temp files left behind.
        let leftovers: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(leftovers, vec!["New.md".to_string()]);
    }

    #[test]
    fn create_note_refuses_existing_and_creates_parents() {
        let dir = tempfile::tempdir().unwrap();
        let note = dir.path().join("sub/deep/New.md");

        let etag = create_note(&note, "hello").unwrap();
        assert_eq!(std::fs::read_to_string(&note).unwrap(), "hello");
        assert_eq!(etag, Etag::of(&note).unwrap());

        match create_note(&note, "other") {
            Err(e) => assert!(matches!(e, Error::AlreadyExists(_)), "{e}"),
            Ok(_) => panic!("clobbered an existing note"),
        }
        assert_eq!(std::fs::read_to_string(&note).unwrap(), "hello");

        let leftovers: Vec<_> = std::fs::read_dir(note.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(leftovers, vec!["New.md".to_string()]);
    }

    #[test]
    fn rename_refuses_overwrite_and_moves_the_symlink_not_its_target() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("real.md");
        let link = dir.path().join("link.md");
        std::fs::write(&target, "one").unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();

        match rename(&link, &target) {
            Err(e) => assert!(matches!(e, Error::AlreadyExists(_)), "{e}"),
            Ok(()) => panic!("overwrote an existing file"),
        }

        let moved = dir.path().join("moved.md");
        rename(&link, &moved).unwrap();
        assert!(
            std::fs::symlink_metadata(&moved)
                .unwrap()
                .file_type()
                .is_symlink(),
            "the link itself must move, not its target"
        );
        assert!(std::fs::symlink_metadata(&link).is_err());
        assert!(target.exists(), "the target stayed where it was");
        assert_eq!(std::fs::read_to_string(&moved).unwrap(), "one");
    }

    /// A name another program takes right before the rename is refused by the rename itself, for
    /// a vault's moves (`Local::rename`, here and on a host) and a remote transfer's landing alike.
    #[test]
    fn rename_refuses_a_name_taken_just_before_it() {
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("a.md"), dir.path().join("b.md"));
        std::fs::write(&from, "moved").unwrap();

        BEFORE_RENAME.set(Some(|to| std::fs::write(to, "theirs").unwrap()));
        assert!(matches!(rename(&from, &to), Err(Error::AlreadyExists(_))));
        assert_eq!(std::fs::read_to_string(&to).unwrap(), "theirs");
        assert_eq!(std::fs::read_to_string(&from).unwrap(), "moved");
    }

    /// A write where nothing is refuses a file made just before it lands, as a change on disk,
    /// and leaves no temporary behind.
    #[test]
    fn a_write_where_nothing_is_refuses_a_file_made_meanwhile() {
        let dir = tempfile::tempdir().unwrap();
        let note = dir.path().join("Note.md");
        assert_eq!(write_new(&note, "mine").unwrap(), Etag::of(&note).unwrap());

        let other = dir.path().join("Other.md");
        BEFORE_RENAME.set(Some(|to| std::fs::write(to, "theirs").unwrap()));
        let refused = write_new(&other, "mine");
        assert!(
            matches!(refused, Err(Error::ChangedOnDisk { .. })),
            "{refused:?}"
        );
        assert_eq!(std::fs::read_to_string(&other).unwrap(), "theirs");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn expected_etag_on_missing_file_is_not_found() {
        let dir = tempfile::tempdir().unwrap();
        let ghost = Etag {
            mtime_ns: 1,
            size: 1,
            ino: 1,
        };
        match write_note(&dir.path().join("Gone.md"), "x", Some(ghost)) {
            Err(Error::NotFound(_)) => {}
            other => panic!("expected NotFound, got {other:?}"),
        }
    }

    #[test]
    fn name_helpers() {
        assert!(is_syncthing_temp(".syncthing.Note.md.tmp"));
        assert!(is_syncthing_temp("~syncthing~Note.md.tmp"));
        assert!(!is_syncthing_temp("Note.md"));
        assert!(!is_syncthing_temp(".syncthing.Note.md"));

        assert!(is_sync_conflict(
            "Note.sync-conflict-20260903-101500-ABCDEFG.md"
        ));
        assert!(!is_sync_conflict("Note.md"));

        assert_eq!(
            conflict_original("Note.sync-conflict-20260903-101500-ABCDEFG.md").as_deref(),
            Some("Note.md")
        );
        assert_eq!(
            conflict_original("a.b.sync-conflict-20260903-101500-ABCDEFG.md").as_deref(),
            Some("a.b.md")
        );
        assert_eq!(
            conflict_original("README.sync-conflict-20260903-101500-ABCDEFG").as_deref(),
            Some("README")
        );
        assert_eq!(conflict_original("Note.md"), None);
    }

    /// A folder is walked into folders to make and files to copy, below it. A link is carried only
    /// as the file it names inside the folder: one out of it, or to a folder, which may be a loop,
    /// is left out.
    #[test]
    fn a_folder_is_walked_as_its_folders_and_files() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("Photos");
        std::fs::create_dir_all(src.join("sub")).unwrap();
        std::fs::create_dir(src.join("empty")).unwrap();
        std::fs::write(src.join("a.png"), "a").unwrap();
        std::fs::write(src.join("sub/b.png"), "b").unwrap();
        std::fs::write(tmp.path().join("outside.png"), "o").unwrap();
        symlink("a.png", src.join("inside.png")).unwrap();
        symlink("../outside.png", src.join("out.png")).unwrap();
        symlink(".", src.join("loop")).unwrap();

        let walked = walk_copy(&src);
        assert_eq!(walked.dirs, ["", "empty", "sub"]);
        assert_eq!(walked.files, ["a.png", "inside.png", "sub/b.png"]);
        assert!(walked.unread.is_empty());
        // A file is the walk of one.
        assert_eq!(walk_copy(&src.join("a.png")).files, [""]);
    }
}

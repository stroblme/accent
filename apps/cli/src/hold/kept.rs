//! Shell output kept across a restart (DESIGN.md, Terminal): a file per shell, named by its id,
//! in a folder only its user can enter. The holder writes one only while that folder exists, so
//! the folder is the switch: the app makes it for its own shells (`kept_dir` of its state
//! directory) and takes it away again, and `attach --keep` makes this machine's for a host's.

use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use super::screen::KEPT_MAX;

/// How long a host keeps a shell's output unwritten: nothing sweeps a host's shells.
const RETAIN: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// Whether shell `id` may name a file: accent's ids are 16 hex digits, and only its shells are
/// kept.
pub fn valid(id: &str) -> bool {
    id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

/// This machine's folder for the output `attach --keep` keeps, under its own state directory.
pub fn own() -> PathBuf {
    accent_core::config::kept_dir(&accent_core::config::xdg("XDG_STATE_HOME", ".local/state"))
}

/// Make `dir` for `attach --keep`, private, and delete what it has kept longer than [`RETAIN`].
pub fn make(dir: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    if !private(dir) {
        let why = format!("{} is not a private directory of this user", dir.display());
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, why));
    }
    for entry in fs::read_dir(dir)?.flatten() {
        let old = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .is_ok_and(|at| at.elapsed().unwrap_or_default() > RETAIN);
        if old {
            let _ = fs::remove_file(entry.path());
        }
    }
    Ok(())
}

/// Whether `dir` is a folder of this user's that no one else can enter, and not a symlink.
pub fn private(dir: &Path) -> bool {
    // SAFETY: `getuid` takes nothing and cannot fail.
    let uid = unsafe { libc::getuid() };
    fs::symlink_metadata(dir)
        .is_ok_and(|meta| meta.is_dir() && meta.uid() == uid && meta.mode() & 0o077 == 0)
}

/// Keep `bytes` as shell `id`'s output in `dir`, whole or not at all, if `dir` is there.
pub fn write(dir: &Path, id: &str, bytes: &[u8]) -> io::Result<()> {
    if !private(dir) {
        return Ok(());
    }
    let temp = dir.join(format!(".{id}.tmp"));
    let mut file = OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .mode(0o600)
        .open(&temp)?;
    file.write_all(bytes)?;
    file.sync_data()?;
    fs::rename(temp, dir.join(id))
}

/// Shell `id`'s output kept in `dir`, and when it was kept.
pub fn read(dir: &Path, id: &str) -> Option<(Vec<u8>, SystemTime)> {
    if !private(dir) {
        return None;
    }
    let file = File::open(dir.join(id)).ok()?;
    let when = file.metadata().and_then(|meta| meta.modified()).ok()?;
    let mut bytes = Vec::new();
    file.take(KEPT_MAX as u64).read_to_end(&mut bytes).ok()?;
    Some((bytes, when))
}

/// Delete shell `id`'s output kept in `dir`; an id no shell of accent's has names no file.
pub fn remove(dir: &Path, id: &str) {
    if valid(id) {
        let _ = fs::remove_file(dir.join(id));
    }
}

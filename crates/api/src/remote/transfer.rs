//! Downloads from the host, a file or a whole folder streamed over ssh into a `.part` of its own
//! beside where it goes, and landed at its name only once all of it has come.

use std::io::{BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::atomic::{AtomicU64, Ordering};

use super::{cached, numbered};
use crate::link;
use crate::{Error, Result};

/// How much of a file a transfer moves between two reports of how far it has got.
const CHUNK: usize = 256 * 1024;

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
pub(super) fn receive_from(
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
///
/// [`ssh::tree_cmd`]: crate::ssh::tree_cmd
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
///
/// [`ssh::tree_cmd`]: crate::ssh::tree_cmd
pub(super) fn receive_tree(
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

#[cfg(test)]
mod tests {
    use super::{land, receive_from, receive_tree};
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

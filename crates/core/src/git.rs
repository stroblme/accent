//! Git status, history and staging for vault repositories.
//!
//! Uses the user's git binary to honour hooks, signing, LFS and configuration. Operations are
//! synchronous; callers must run them off the main thread to avoid dropped frames.

mod lanes;
mod proc;

pub use lanes::{lanes, log};
pub use proc::{FETCH_TIMEOUT, TRANSFER_TIMEOUT, interrupt, running, set_askpass};

use std::borrow::Borrow;
use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};

use crate::Error;
use proc::{bounded, checked, command, finished, network, run};
use serde::{Deserialize, Serialize};

// ----------------------------------------------------------------- data types

/// One repository the vault touches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Repo {
    pub root: PathBuf,
    pub git_dir: PathBuf,
    pub name: String,
}

/// One comparison of a file with git: what the Git pane opens for a row, and what a session
/// keeps of it to open it again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comparison {
    pub repo: Repo,
    /// Repository-relative, which is what git is asked with.
    pub rel: String,
    /// Vault key, which is what the working tree is read by and the tab is keyed by.
    pub key: String,
    pub sides: Sides,
}

/// Which two things a comparison compares.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Sides {
    /// HEAD against the index: what this commit would add. `orig` is the path a staged rename
    /// or copy came from, which is the one HEAD has.
    Staged { orig: Option<String> },
    /// The index against the file on disk: what is not staged yet.
    Worktree,
    /// The index against nothing: a file deleted from the working tree, which has no tab to
    /// compare inside, so this is a tab of its own the way a staged change is.
    Deleted,
    /// One commit against its first parent, which is what a file under an expanded history row
    /// shows. `parent` is `None` on a root commit, whose left side is simply empty. `orig` is the
    /// path a rename or copy came from, which is the one the parent has.
    Commit {
        oid: String,
        parent: Option<String>,
        orig: Option<String>,
    },
    /// A file git left unmerged, between its current side (`:2`) and its incoming one (`:3`): a
    /// merge, in the file's own tab.
    Merge,
}

/// Where HEAD is and how far it has drifted from its upstream.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Branch {
    /// `None` in a repository with no commits yet.
    pub oid: Option<String>,
    /// `None` when HEAD is detached.
    pub head: Option<String>,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
}

/// One path `git status` had something to say about.
///
/// `x` and `y` are porcelain's two state columns — index and worktree — with `.` for "unchanged"
/// and `?` for untracked, which is how the [`Status`] filters below tell the three lists apart.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Entry {
    pub path: String,
    /// Where a rename or copy came from.
    pub orig: Option<String>,
    pub x: char,
    pub y: char,
    pub unmerged: bool,
    pub submodule: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    pub branch: Branch,
    pub entries: Vec<Entry>,
    /// Ignored paths, as git reports them: a directory an ignore pattern matches is one entry with
    /// a trailing slash rather than a row per file inside it.
    pub ignored: Vec<String>,
    /// A merge stopped part way and is waiting for a commit or an abort.
    pub merging: bool,
    /// A rebase stopped part way — one started in a terminal, since a Sync merges — and is
    /// waiting for a continue or an abort.
    pub rebasing: bool,
}

impl Status {
    /// Paths with a merge still to resolve. Nothing can be committed while this is non-empty.
    pub fn conflicts(&self) -> impl Iterator<Item = &Entry> {
        self.entries.iter().filter(|e| e.unmerged)
    }

    /// Paths with something in the index, ready to go into the next commit.
    pub fn staged(&self) -> impl Iterator<Item = &Entry> {
        self.entries
            .iter()
            .filter(|e| !e.unmerged && e.x != '.' && e.x != '?')
    }

    /// Paths changed in the worktree but not staged, plus untracked files.
    pub fn changes(&self) -> impl Iterator<Item = &Entry> {
        self.entries
            .iter()
            .filter(|e| !e.unmerged && (e.y != '.' || e.x == '?'))
    }

    /// Whether any tracked or untracked change exists. Uses all `entries` so change indicators
    /// agree with the Git pane; ignored paths do not count.
    pub fn dirty(&self) -> bool {
        !self.entries.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Commit {
    pub id: String,
    pub parents: Vec<String>,
    /// Decorations: the branches and tags pointing here, HEAD's first (see [`lanes::parse_refs`]).
    pub refs: Vec<Ref>,
    /// The author's name and email as `git log` gives them, `.mailmap` applied.
    pub author: String,
    pub email: String,
    /// Author time, unix seconds.
    pub time: i64,
    pub summary: String,
    /// Everything after the subject and its blank line. Empty for a one-line message.
    pub body: String,
}

/// One decoration on a commit.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Ref {
    /// As git shortens it: `main`, `origin/main`, `v1`, `HEAD` for a detached HEAD, or `stash`.
    pub name: String,
    pub kind: RefKind,
    /// HEAD is here: this is the branch it is on, or HEAD itself where it is detached.
    pub head: bool,
}

/// What a [`Ref`] is, in the order a commit lists them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum RefKind {
    /// A detached HEAD, which names no branch.
    Head,
    LocalBranch,
    RemoteBranch,
    Tag,
    /// `refs/stash`, whose commits `log --all` walks like any other ref's.
    Stash,
}

/// A commit placed on the history graph: which column it sits in, and which columns the edges
/// entering and leaving it occupy. See [`lanes()`] for what the three edge lists mean.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct LogRow {
    pub commit: Commit,
    pub column: usize,
    /// Columns whose edge comes down into this commit from the rows above.
    pub above: Vec<usize>,
    /// Columns this commit's parent edges leave in, `below[0]` being its own column.
    pub below: Vec<usize>,
    /// Columns of unrelated branches passing this row untouched.
    pub through: Vec<usize>,
    /// The branch this commit's column draws: the first by kind and name of the decorations
    /// reaching it down first parents (see [`lanes()`]). `None` for a line of history no branch or
    /// tag names.
    pub lane: Option<String>,
    /// The names of the columns meeting at this commit that its lane does not carry on: the
    /// branches that forked here.
    pub forks: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Submodule {
    pub path: String,
    pub oid: String,
    /// `git submodule status`' first column: ` ` in sync, `-` uninitialised, `+` at another
    /// commit than the superproject records, `U` conflicted.
    pub state: char,
    pub describe: Option<String>,
}

// ------------------------------------------------------------------- discovery

/// The repository containing `dir`, if any.
pub fn toplevel(dir: &Path) -> Result<Option<Repo>, Error> {
    let out = match run(
        dir,
        &["rev-parse", "--show-toplevel", "--absolute-git-dir"],
        true,
    ) {
        Ok(out) => out,
        Err(Error::Git(msg)) if msg.contains("not a git repository") => return Ok(None),
        Err(e) => return Err(e),
    };
    let text = String::from_utf8_lossy(&out);
    let mut lines = text.lines();
    match (lines.next(), lines.next()) {
        (Some(root), Some(git_dir)) => Ok(Some(repo(PathBuf::from(root), PathBuf::from(git_dir)))),
        _ => Ok(None),
    }
}

/// The repository rooted *at* `dir`, if `dir` is one itself.
pub fn nested(dir: &Path) -> Result<Option<Repo>, Error> {
    // A linked worktree and a submodule both have `.git` as a *file* pointing at the real git
    // directory, so this stats the entry instead of asking whether a directory is there.
    if std::fs::symlink_metadata(dir.join(".git")).is_err() {
        return Ok(None);
    }
    let out = match run(dir, &["rev-parse", "--absolute-git-dir"], true) {
        Ok(out) => out,
        Err(Error::Git(msg)) if msg.contains("not a git repository") => return Ok(None),
        Err(e) => return Err(e),
    };
    let git_dir = String::from_utf8_lossy(&out).trim().to_string();
    if git_dir.is_empty() {
        return Ok(None);
    }
    // `dir` is kept exactly as the index gave it to us and is never canonicalised: a vault reaches
    // repositories through directory symlinks on purpose, and a resolved root would no longer
    // match the paths the rest of the app is holding.
    Ok(Some(repo(dir.to_path_buf(), PathBuf::from(git_dir))))
}

/// Discover the repository containing `vault_root` and repositories rooted in indexed
/// directories. Discovery errors omit rows rather than interrupting vault startup.
pub fn discover(vault_root: &Path, dirs: &[PathBuf]) -> Vec<Repo> {
    let top = match toplevel(vault_root) {
        Ok(top) => top,
        // No git binary at all: the whole feature is simply absent, and saying so once beats one
        // failed subprocess per indexed directory.
        Err(Error::NotFound(_)) => {
            tracing::debug!("no git binary on PATH; the vault has no repositories");
            return Vec::new();
        }
        Err(e) => {
            tracing::debug!("git discovery at the vault root: {e}");
            None
        }
    };

    let mut seen: HashSet<PathBuf> = top.iter().map(|r| r.git_dir.clone()).collect();
    let mut found: Vec<Repo> = Vec::new();
    for dir in dirs {
        match nested(dir) {
            Ok(Some(repo)) if seen.insert(repo.git_dir.clone()) => found.push(repo),
            Ok(_) => {}
            Err(e) => tracing::debug!("git discovery in {}: {e}", dir.display()),
        }
    }
    found.sort_by(|a, b| a.name.cmp(&b.name));
    // The vault's own repository leads: it is the one the user means by "the repository".
    top.into_iter().chain(found).collect()
}

/// Make `root` a repository, as `git init` does, unless it is in one already: there `git init`
/// would make a second repository nested in the first, or reinitialize it for nothing.
pub fn init(root: &Path) -> Result<(), Error> {
    if let Some(repo) = toplevel(root)? {
        let at = repo.root.display();
        return Err(Error::Git(format!(
            "it is already in the repository at {at}"
        )));
    }
    run(root, &["init", "--quiet"], false).map(drop)
}

fn repo(root: PathBuf, git_dir: PathBuf) -> Repo {
    let name = match root.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => root.display().to_string(),
    };
    Repo {
        root,
        git_dir,
        name,
    }
}

// ---------------------------------------------------------------------- status

/// List untracked files individually with `-uall` so each can be opened or staged; nested
/// repositories remain single directory entries.
///
/// `--ignored=matching` reports pattern-matched directories once without traversing large build
/// trees. File-pattern matches such as `*.log` remain individual entries.
pub fn status(repo: &Repo) -> Result<Status, Error> {
    let out = run(
        &repo.root,
        &[
            "status",
            "--porcelain=v2",
            "-z",
            "--branch",
            "--untracked-files=all",
            "--ignored=matching",
        ],
        true,
    )?;
    Ok(Status {
        merging: merging(repo),
        rebasing: rebasing(repo),
        ..parse_status(&out)
    })
}

/// Untracked paths Discard would trash under `dir` (`""` for the repository). Use git's default
/// grouping so an entirely untracked folder can go as one path.
///
/// Keep nested repositories and folders containing them, including ignored ones. List those
/// folders' files individually (`-uall`). A worktree's `.git` file counts as a repository.
pub fn untracked(repo: &Repo, dir: &str) -> Result<Vec<String>, Error> {
    let mut found = Vec::new();
    for path in untracked_as(repo, dir, "normal")? {
        match path.ends_with('/') && holds_git(&repo.root.join(&path)) {
            false => found.push(path),
            true => found.extend(
                untracked_as(repo, &path, "all")?
                    .into_iter()
                    .filter(|p| !p.ends_with('/')),
            ),
        }
    }
    Ok(found)
}

/// The untracked paths under `dir` as `--untracked-files=<mode>` names them.
fn untracked_as(repo: &Repo, dir: &str, mode: &str) -> Result<Vec<String>, Error> {
    let mode = format!("--untracked-files={mode}");
    let mut args = vec!["status", "--porcelain=v2", "-z", &mode];
    if !dir.is_empty() {
        args.extend(["--", dir]);
    }
    let out = run(&repo.root, &args, true)?;
    Ok(parse_status(&out)
        .entries
        .into_iter()
        .filter(|e| e.x == '?')
        .map(|e| e.path)
        .collect())
}

/// Whether a `.git` lies in `dir` or anywhere below it. Symlinks are not followed: trashing one
/// takes the link, not what it points at.
fn holds_git(dir: &Path) -> bool {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .any(|e| {
            e.file_name() == ".git"
                || (e.file_type().is_ok_and(|t| t.is_dir()) && holds_git(&e.path()))
        })
}

/// Whether a merge is under way, which porcelain does not say: git keeps `MERGE_HEAD` for exactly
/// as long as one is waiting to be committed or aborted.
fn merging(repo: &Repo) -> bool {
    repo.git_dir.join("MERGE_HEAD").exists()
}

/// Whether a rebase is under way, read the way `git status` reads it: `rebase-merge/` for the
/// default backend, `rebase-apply/` for the `apply` one — unless `applying` is in it, which makes
/// it a `git am`. Both live in the worktree's own git dir, which is what `git_dir` is.
fn rebasing(repo: &Repo) -> bool {
    let apply = repo.git_dir.join("rebase-apply");
    repo.git_dir.join("rebase-merge").exists()
        || (apply.exists() && !apply.join("applying").exists())
}

/// Parse `git status --porcelain=v2 -z --branch` with its `--ignored` records.
///
/// Paths arrive as raw bytes under `-z` (no quoting), so one that is not UTF-8 comes through
/// lossily rather than being dropped: a note the user can see must not go missing from the list.
fn parse_status(bytes: &[u8]) -> Status {
    let mut status = Status::default();
    let mut tokens = bytes.split(|b| *b == 0).filter(|t| !t.is_empty());
    while let Some(token) = tokens.next() {
        let line = String::from_utf8_lossy(token);
        match line.split_at_checked(2) {
            Some(("# ", rest)) => header(rest, &mut status.branch),
            Some(("1 ", _)) => status.entries.extend(entry(&line, 9)),
            Some(("2 ", _)) => {
                if let Some(mut e) = entry(&line, 10) {
                    // The one real trap in this format: under `-z` a rename is *two* tokens, the
                    // record and then the original path on its own. Not consuming it here would
                    // turn every rename into a second, bogus entry.
                    e.orig = tokens
                        .next()
                        .map(|t| String::from_utf8_lossy(t).into_owned());
                    status.entries.push(e);
                }
            }
            Some(("u ", _)) => {
                if let Some(mut e) = entry(&line, 11) {
                    e.unmerged = true;
                    status.entries.push(e);
                }
            }
            Some(("? ", path)) => status.entries.push(Entry {
                path: path.to_string(),
                orig: None,
                x: '?',
                y: '?',
                unmerged: false,
                submodule: false,
            }),
            Some(("! ", path)) => status.ignored.push(path.to_string()),
            // A header we do not know about, or a record type added by a future git.
            _ => {}
        }
    }
    status
}

fn header(rest: &str, branch: &mut Branch) {
    let Some((key, value)) = rest.split_once(' ') else {
        return;
    };
    match key {
        "branch.oid" => branch.oid = (value != "(initial)").then(|| value.to_string()),
        "branch.head" => branch.head = (value != "(detached)").then(|| value.to_string()),
        "branch.upstream" => branch.upstream = Some(value.to_string()),
        "branch.ab" => {
            for field in value.split_whitespace() {
                let Some((sign, count)) = field.split_at_checked(1) else {
                    continue;
                };
                let count = count.parse().unwrap_or(0);
                match sign {
                    "+" => branch.ahead = count,
                    "-" => branch.behind = count,
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

/// One `1`/`2`/`u` record. `fields` counts the space-separated fields the record type has,
/// including its leading letter; the path is the last of them, and `splitn` is what keeps a path
/// containing spaces in one piece.
fn entry(line: &str, fields: usize) -> Option<Entry> {
    let parts: Vec<&str> = line.splitn(fields, ' ').collect();
    if parts.len() < fields {
        return None;
    }
    let mut xy = parts[1].chars();
    Some(Entry {
        path: parts[fields - 1].to_string(),
        orig: None,
        x: xy.next()?,
        y: xy.next()?,
        unmerged: false,
        // `<sub>` is `N...` for a file and `S<c><m><u>` when the entry is a submodule commit.
        submodule: parts[2].starts_with('S'),
    })
}

// ------------------------------------------------------------------ the remote

/// Refresh configured remote-tracking refs without touching the worktree, updating behind counts
/// and upstream history. Safe for timer use, bounded by [`FETCH_TIMEOUT`], and stopped on window
/// close through [`interrupt`].
pub fn fetch(repo: &Repo) -> Result<String, Error> {
    let cmd = network(&repo.root, &["fetch"], false);
    let out = bounded(cmd, None, FETCH_TIMEOUT, "fetch", Some(&repo.root))?;
    Ok(transcribe(out))
}

/// Commit IDs upstream has but HEAD does not: what a pull would bring in.
///
/// `HEAD..@{upstream}` fails for a detached HEAD, no upstream, or no commits; callers check
/// [`Branch`] and request IDs only when `behind` is nonzero.
pub fn incoming(repo: &Repo) -> Result<Vec<String>, Error> {
    let out = run(&repo.root, &["rev-list", "HEAD..@{upstream}"], true)?;
    Ok(String::from_utf8_lossy(&out)
        .lines()
        .map(str::to_string)
        .collect())
}

// ----------------------------------------------------------------- submodules

/// List submodules from `git submodule status`. A missing `.gitmodules` avoids a subprocess
/// unless the index may hold gitlinks. [`gitlinks`] also provides a fallback when status fails,
/// retaining unmapped entries.
pub fn submodules(repo: &Repo) -> Result<Vec<Submodule>, Error> {
    if !repo.root.join(".gitmodules").exists() {
        return match may_hold_gitlink(&repo.git_dir) {
            true => gitlinks(repo),
            false => Ok(Vec::new()),
        };
    }
    let out = match run(&repo.root, &["submodule", "status"], true) {
        Err(Error::Git(e)) => {
            tracing::debug!("git submodule status: {e}");
            return gitlinks(repo);
        }
        out => out?,
    };
    Ok(String::from_utf8_lossy(&out)
        .lines()
        .filter_map(parse_submodule)
        .collect())
}

/// Check index bytes for gitlink mode 0o160000 (`00 00 e0 00`), including a split index's shared
/// file. Absence avoids `ls-files`; false positives only cost the subprocess it would otherwise
/// skip.
fn may_hold_gitlink(git_dir: &Path) -> bool {
    let gitlink = [0, 0, 0xe0, 0];
    std::fs::read_dir(git_dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            let name = e.file_name();
            name == "index" || name.to_string_lossy().starts_with("sharedindex.")
        })
        .any(|e| {
            std::fs::read(e.path()).is_ok_and(|b| memchr::memmem::find(&b, &gitlink).is_some())
        })
}

/// The gitlinks the index holds, as `git submodule status` lists submodules: ` ` where the folder
/// holds its repository, `-` where nobody has checked it out, `U` while it is conflicted.
fn gitlinks(repo: &Repo) -> Result<Vec<Submodule>, Error> {
    let out = run(&repo.root, &["ls-files", "--stage", "-z"], true)?;
    let mut subs = out
        .split(|b| *b == 0)
        .filter_map(|record| {
            let record = String::from_utf8_lossy(record);
            // `<mode> <oid> <stage>\t<path>`
            let (meta, path) = record.split_once('\t')?;
            let mut fields = meta.split(' ');
            let (mode, oid, stage) = (fields.next()?, fields.next()?, fields.next()?);
            if mode != "160000" {
                return None;
            }
            let state = match (stage, repo.root.join(path).join(".git").exists()) {
                ("0", true) => ' ',
                ("0", false) => '-',
                _ => 'U',
            };
            Some(Submodule {
                path: path.to_string(),
                oid: oid.to_string(),
                state,
                describe: None,
            })
        })
        .collect::<Vec<_>>();
    // A conflicted one is a record per stage.
    subs.dedup_by(|a, b| a.path == b.path);
    Ok(subs)
}

/// `<state><oid> <path>` with an optional ` (<describe>)` tail.
fn parse_submodule(line: &str) -> Option<Submodule> {
    let mut chars = line.chars();
    let state = chars.next()?;
    if !matches!(state, ' ' | '-' | '+' | 'U') {
        return None;
    }
    let (oid, rest) = chars.as_str().split_once(' ')?;
    // A submodule path may contain spaces, so the optional tail is taken off the end.
    let (path, describe) = match rest.strip_suffix(')').and_then(|r| r.rsplit_once(" (")) {
        Some((path, describe)) => (path, Some(describe.to_string())),
        None => (rest, None),
    };
    Some(Submodule {
        path: path.to_string(),
        oid: oid.to_string(),
        state,
        describe,
    })
}

// -------------------------------------------------------------- read and write

/// One file a commit changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangedFile {
    /// git's status letter: `A`, `M`, `D`, `R`, `C` or `T`.
    pub letter: char,
    pub path: String,
    /// Where a rename or copy came from: the path the parent has the file under.
    pub orig: Option<String>,
}

/// What one commit changed, a row per file.
///
/// `-m --first-parent` is what makes a merge answer at all — plain `git show` prints nothing for
/// one, and `-m` alone prints a diff against every parent in turn. A root commit needs no special
/// case: every file in it comes back as `A`.
pub fn changed_files(repo: &Repo, oid: &str) -> Result<Vec<ChangedFile>, Error> {
    let out = run(
        &repo.root,
        &[
            "show",
            "--format=",
            "--name-status",
            "-z",
            "-m",
            "--first-parent",
            oid,
        ],
        true,
    )?;
    Ok(parse_name_status(&out))
}

/// Parse `--name-status -z`: a status token, then its path — except a rename or a copy, whose
/// token is followed by *two* paths, the old one first. That is the same trap [`parse_status`]
/// handles for porcelain records, and it gets the same answer: the new path is the one the row is
/// about, and the old one is where the parent's side of it is read.
fn parse_name_status(bytes: &[u8]) -> Vec<ChangedFile> {
    let lossy = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    let mut files = Vec::new();
    let mut tokens = bytes.split(|b| *b == 0).filter(|t| !t.is_empty());
    while let Some(token) = tokens.next() {
        let Some(letter) = String::from_utf8_lossy(token).chars().next() else {
            continue;
        };
        let Some(path) = tokens.next() else {
            break;
        };
        let (path, orig) = match letter {
            'R' | 'C' => match tokens.next() {
                Some(new) => (new, Some(lossy(path))),
                None => (path, None),
            },
            _ => (path, None),
        };
        files.push(ChangedFile {
            letter,
            path: lossy(path),
            orig,
        });
    }
    files
}

/// One version of a file, as a diff can use it.
///
/// Text or not: every caller decides that first and shows a message instead of a screen of
/// noise, so the test belongs where the bytes are rather than in each of them. It is the same
/// NUL test `grep` and `git` use, and it is what lets this cross a wire as a string.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Blob {
    Text(String),
    Binary,
}

impl Blob {
    fn of(bytes: &[u8]) -> Blob {
        match bytes.contains(&0) {
            true => Blob::Binary,
            false => Blob::Text(String::from_utf8_lossy(bytes).into_owned()),
        }
    }

    /// The text, or "" for a binary: a caller that has already said its piece about binaries can
    /// carry on without a second match.
    pub fn text(&self) -> &str {
        match self {
            Blob::Text(t) => t,
            Blob::Binary => "",
        }
    }
}

/// Read `path` at `rev`, returning `None` if the file is absent. Empty `rev` reads the index;
/// `:1`, `:2` and `:3` read conflict base, ours and theirs, with absent stages also returning
/// `None`.
pub fn show(repo: &Repo, rev: &str, path: &str) -> Result<Option<Blob>, Error> {
    Ok(show_bytes(repo, rev, path)?.map(|bytes| Blob::of(&bytes)))
}

/// [`show`]'s bytes as they are, for a picture a diagram names at a revision.
///
/// Unborn HEAD and new files are normal absence cases. Other revisions are first resolved to a
/// commit so an invalid object remains an error rather than looking like a missing path.
pub fn show_bytes(repo: &Repo, rev: &str, path: &str) -> Result<Option<Vec<u8>>, Error> {
    let stage = matches!(rev, ":1" | ":2" | ":3");
    let object = match rev {
        // Stage 0 spelled out: git takes a `:` followed by anything but a letter or a digit for
        // pathspec magic, so a `:.gitignore` the index lacks fails as an unknown revision rather
        // than as a path that is not in the index.
        "" => format!(":0:{path}"),
        _ if stage => format!("{rev}:{path}"),
        rev => format!("{rev}^{{commit}}:{path}"),
    };
    match run(&repo.root, &["show", &object], true) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(Error::Git(msg))
            if msg.contains("does not exist")
                || msg.contains("exists on disk, but not in")
                || (stage && msg.contains("but not at stage")) =>
        {
            Ok(None)
        }
        Err(Error::Git(msg)) if rev == "HEAD" && msg.contains("invalid object name") => Ok(None),
        Err(e) => Err(e),
    }
}

/// A repository's branches, each list in the order [`branches`] gives.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Branches {
    pub local: Vec<String>,
    /// Remote-tracking branches, `origin/main` and so on, as the last fetch left them.
    pub remote: Vec<String>,
    /// The local branch HEAD is on; `None` when it is detached or its branch has no commit yet.
    /// [`Status`] says the same, and this is what the pane falls back on when a status did not
    /// come back.
    pub head: Option<String>,
    /// The repository's default branch, by its local name: the one `origin/HEAD` points at, else
    /// a local `main` or `master`. The history's lanes take its name first ([`lanes()`]).
    pub default: Option<String>,
}

/// The repository's local and remote-tracking branches, in one `for-each-ref`: those HEAD was on
/// most recently first, the rest by their tip's commit date, newest first.
pub fn branches(repo: &Repo) -> Result<Branches, Error> {
    let out = run(
        &repo.root,
        &[
            "for-each-ref",
            "--sort=-committerdate",
            "--format=%(refname)%00%(symref)%00%(HEAD)",
            "refs/heads/",
            "refs/remotes/",
        ],
        true,
    )?;
    // A HEAD with no reflog, an unborn branch's, has no recent checkout to put first.
    let reflog = run(
        &repo.root,
        &[
            "reflog",
            "show",
            "--format=%gs",
            "--grep-reflog=checkout: moving from ",
            "HEAD",
        ],
        true,
    );
    Ok(parse_branches(&out, &reflog.unwrap_or_default()))
}

/// The names HEAD was on, most recent first, from its reflog's `checkout: moving from X to Y`
/// subjects, newest first: each entry is the last time on `Y`, then on `X`, which also places the
/// branch a repository started on. A detached HEAD's commit names no branch and matches none.
fn recently_checked_out(reflog: &[u8]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for line in String::from_utf8_lossy(reflog).lines() {
        let moved = line.strip_prefix("checkout: moving from ");
        let Some((from, to)) = moved.and_then(|m| m.rsplit_once(" to ")) else {
            continue;
        };
        for name in [to, from] {
            if !names.iter().any(|n| n == name) {
                names.push(name.to_string());
            }
        }
    }
    names
}

/// Parse `<refname> NUL <symref> NUL <HEAD>` lines. Whole ref names rather than `refname:short`,
/// which is the only way a local branch called `origin/x` stays apart from the remote one. A
/// symbolic ref — `origin/HEAD`, which a clone sets — names another branch rather than being one,
/// so it is no branch of the lists, and `origin/HEAD`'s is the default branch. `%(HEAD)` is `*` on
/// the branch HEAD is on and a space everywhere else.
///
/// The names in `reflog` ([`recently_checked_out`]) go first, in its order; the rest keep the
/// lines' own.
fn parse_branches(bytes: &[u8], reflog: &[u8]) -> Branches {
    let mut branches = Branches::default();
    for line in String::from_utf8_lossy(bytes).lines() {
        let mut fields = line.split('\0');
        let (Some(name), Some(symref)) = (fields.next(), fields.next()) else {
            continue;
        };
        if !symref.is_empty() {
            if name == "refs/remotes/origin/HEAD" {
                branches.default = symref
                    .strip_prefix("refs/remotes/origin/")
                    .map(String::from);
            }
            continue;
        }
        if let Some(local) = name.strip_prefix("refs/heads/") {
            if fields.next() == Some("*") {
                branches.head = Some(local.to_string());
            }
            branches.local.push(local.to_string());
        } else if let Some(remote) = name.strip_prefix("refs/remotes/") {
            branches.remote.push(remote.to_string());
        }
    }
    if branches.default.is_none() {
        let local = |name: &&str| branches.local.iter().any(|l| l == name);
        branches.default = ["main", "master"].into_iter().find(local).map(String::from);
    }
    let recent = recently_checked_out(reflog);
    let rank = |name: &String| recent.iter().position(|r| r == name).unwrap_or(usize::MAX);
    // Stable, so the rest keep their order.
    branches.local.sort_by_key(rank);
    branches.remote.sort_by_key(rank);
    branches
}

/// Move HEAD to a local branch.
///
/// `switch` and not `checkout`: it takes branches alone, so a name that also happens to be a file
/// or a tag cannot quietly detach HEAD instead. Whether the switch is safe is git's decision, not
/// ours — it refuses where the working tree would be clobbered, and that refusal is the answer.
pub fn checkout(repo: &Repo, branch: &str) -> Result<(), Error> {
    switch(repo, &["switch", "--", branch])
}

/// Make a local branch of a remote-tracking one (`origin/x`) and move HEAD to it, the way
/// `git switch --track` does: git names it after the remote branch and sets it as the upstream.
/// A local branch of that name already there is git's refusal, like every other.
pub fn track(repo: &Repo, remote: &str) -> Result<(), Error> {
    switch(repo, &["switch", "--track", "--", remote])
}

/// Move HEAD onto one commit, detached, which is how a past state is looked at without a branch
/// being moved. Git refuses this too where the working tree would be clobbered.
pub fn checkout_commit(repo: &Repo, oid: &str) -> Result<(), Error> {
    switch(repo, &["switch", "--detach", oid])
}

/// Create `name` at HEAD, checking it out as it is created when `checkout` is set, which is what
/// `git switch -c` does. The name is git's to validate: both spellings refuse one that is not a
/// legal ref, and their refusal is the answer.
pub fn create_branch(repo: &Repo, name: &str, checkout: bool) -> Result<(), Error> {
    let args: &[&str] = match checkout {
        true => &["switch", "-c"],
        false => &["branch", "--"],
    };
    switch(repo, &[args, &[name]].concat())
}

/// `typed` as a branch name git takes, made the way VS Code makes one: whatever `git
/// check-ref-format --branch` refuses — whitespace and control characters, `~ ^ : ? * [ \`, `..`,
/// `@{`, an empty component, one starting with `.` or ending in `.lock`, a trailing `.` — becomes
/// a dash, a run of dashes one dash, and the name neither starts nor ends with one. Empty where
/// nothing in `typed` can name a branch.
pub fn branch_name(typed: &str) -> String {
    // One pass can uncover another refusal (`a.-` loses its dash and ends in a dot), so it runs
    // until nothing moves. Each change shortens the name or turns a character into a dash, and
    // none undoes either, so it ends.
    let mut name = typed.to_string();
    loop {
        let next = branch_name_pass(&name);
        if next == name {
            return name;
        }
        name = next;
    }
}

fn branch_name_pass(name: &str) -> String {
    let dashed: String = name
        .chars()
        .map(|c| match c {
            '~' | '^' | ':' | '?' | '*' | '[' | '\\' => '-',
            c if c.is_whitespace() || c.is_control() => '-',
            c => c,
        })
        .collect();
    let dashed = dashed.replace("..", "-").replace("@{", "-{");
    let mut joined = dashed
        .split('/')
        .filter(|part| !part.is_empty())
        .map(|part| {
            let part = match part.strip_prefix('.') {
                Some(rest) => format!("-{rest}"),
                None => part.to_string(),
            };
            match part.strip_suffix(".lock") {
                Some(stem) => format!("{stem}-lock"),
                None => part,
            }
        })
        .collect::<Vec<_>>()
        .join("/");
    if joined.ends_with('.') || joined == "@" {
        joined.pop();
        joined.push('-');
    }
    let mut out = String::with_capacity(joined.len());
    for c in joined.chars() {
        if !(c == '-' && out.ends_with('-')) {
            out.push(c);
        }
    }
    out.trim_matches('-').to_string()
}

/// One of the commands above, bounded like the commit: checking files out runs the user's own
/// programs too, a `post-checkout` hook and smudge filters such as LFS's, which download.
fn switch(repo: &Repo, args: &[&str]) -> Result<(), Error> {
    let cmd = command(&repo.root, args, false);
    bounded(cmd, None, TRANSFER_TIMEOUT, args[0], None)?;
    Ok(())
}

/// Delete a local branch. Unless `force`, a branch with commits HEAD lacks is
/// [`Error::NotMerged`]; one HEAD has goes, as nothing is lost. HEAD is the measure rather than
/// `git branch -d`'s, which takes a branch's upstream where it has one: a published branch HEAD
/// lacks would go, and one HEAD has but its upstream lacks would be refused.
pub fn delete_branch(repo: &Repo, name: &str, force: bool) -> Result<(), Error> {
    let branch = format!("refs/heads/{name}");
    if !force && !is_ancestor(repo, &branch, "HEAD")? {
        return Err(Error::NotMerged {
            branch: name.to_string(),
            kept: remote_with(repo, &branch)?,
        });
    }
    run(&repo.root, &["branch", "-D", "--", name], false)?;
    Ok(())
}

/// Whether `commit` is in the history of `of`. git answers 1 for "no" and more for an error.
fn is_ancestor(repo: &Repo, commit: &str, of: &str) -> Result<bool, Error> {
    let out = command(
        &repo.root,
        &["merge-base", "--is-ancestor", commit, of],
        true,
    )
    .stdin(Stdio::null())
    .output()
    .map_err(|e| Error::io("git", e))?;
    match out.status.code() {
        Some(1) => Ok(false),
        _ => checked(out).map(|_| true),
    }
}

/// The first remote-tracking branch whose history holds `commit`, leaving out symbolic ones such
/// as `origin/HEAD`, which name another branch.
fn remote_with(repo: &Repo, commit: &str) -> Result<Option<String>, Error> {
    let out = run(
        &repo.root,
        &[
            "for-each-ref",
            "--contains",
            commit,
            "--format=%(refname:short)%00%(symref)",
            "refs/remotes",
        ],
        true,
    )?;
    Ok(String::from_utf8_lossy(&out).lines().find_map(|line| {
        let (name, symref) = line.split_once('\0')?;
        symref.is_empty().then(|| name.to_string())
    }))
}

/// What a merge did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Merge {
    /// HEAD already had everything the branch has.
    UpToDate,
    /// HEAD moved onto the branch and no commit was made.
    FastForward,
    /// A merge commit joins the two.
    Commit,
    /// The merge stopped on these paths and waits for a commit or an abort.
    Conflicts(Vec<String>),
}

/// Merge a branch into HEAD, the way `git merge` would in a terminal.
///
/// No `--ff` or `--no-ff`: git's default applies, and so does the user's own `merge.ff`. Whether
/// the working tree allows a merge is git's call too. The answer is read off the repository
/// afterwards rather than off git's wording, which would also have to be read off stdout, where
/// git reports a conflict.
///
/// Bounded like [`commit`], because a merge commit runs the same hooks.
pub fn merge(repo: &Repo, branch: &str) -> Result<Merge, Error> {
    let (before, under_way) = (rev(repo, "HEAD"), merging(repo));
    let cmd = command(&repo.root, &["merge", "--no-edit", "--", branch], false);
    if let Err(e) = bounded(cmd, None, TRANSFER_TIMEOUT, "merge", None) {
        // Stopped part way rather than refused: the conflicts are what is left to do. A merge
        // left waiting with none — a hook that refused its commit — has only git's words to say.
        if under_way || !merging(repo) {
            return Err(e);
        }
        let conflicts: Vec<String> = status(repo)?
            .conflicts()
            .map(|entry| entry.path.clone())
            .collect();
        return match conflicts.is_empty() {
            true => Err(e),
            false => Ok(Merge::Conflicts(conflicts)),
        };
    }
    // Compared with the branch rather than by counting HEAD's parents: a fast-forward onto a
    // branch whose tip is itself a merge commit would count two as well.
    let after = rev(repo, "HEAD");
    Ok(if after == before {
        Merge::UpToDate
    } else if after == rev(repo, branch) {
        Merge::FastForward
    } else {
        Merge::Commit
    })
}

/// Give up the merge under way and put the repository back where it was before it started.
pub fn merge_abort(repo: &Repo) -> Result<(), Error> {
    run(&repo.root, &["merge", "--abort"], false)?;
    Ok(())
}

/// How far a `git rebase --continue` got.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Rebase {
    /// Every commit is replayed and the branch is back.
    Done,
    /// It stopped again before the end: on these conflicts of the next commit, or on none where
    /// the rebase itself asked to stop (an `edit` in an interactive one).
    Stopped(Vec<String>),
}

/// Carry on with the rebase under way, once its conflicts are resolved and staged. Each commit
/// keeps its own message: `GIT_EDITOR=true` takes the one git offers where it would open an editor.
///
/// Bounded like [`merge`], and read off the repository the same way: a stop on the next commit's
/// conflicts is where the rebase is, not a refusal.
pub fn rebase_continue(repo: &Repo) -> Result<Rebase, Error> {
    let mut cmd = command(&repo.root, &["rebase", "--continue"], false);
    cmd.env("GIT_EDITOR", "true");
    let done = bounded(cmd, None, TRANSFER_TIMEOUT, "rebase", None);
    if !rebasing(repo) {
        return done.map(|_| Rebase::Done);
    }
    let conflicts: Vec<String> = status(repo)?
        .conflicts()
        .map(|entry| entry.path.clone())
        .collect();
    match (done, conflicts.is_empty()) {
        (Err(e), true) => Err(e),
        _ => Ok(Rebase::Stopped(conflicts)),
    }
}

/// Give up the rebase under way and put the branch back where it was before it started.
pub fn rebase_abort(repo: &Repo) -> Result<(), Error> {
    run(&repo.root, &["rebase", "--abort"], false)?;
    Ok(())
}

/// The commit `spec` names, or `None` where it names none — an unborn HEAD, a missing branch.
fn rev(repo: &Repo, spec: &str) -> Option<String> {
    let out = run(
        &repo.root,
        &["rev-parse", "--verify", "--quiet", spec],
        true,
    )
    .ok()?;
    Some(String::from_utf8_lossy(&out).trim().to_string())
}

pub fn stage(repo: &Repo, paths: &[impl Borrow<str>]) -> Result<(), Error> {
    write(repo, &["add"], paths)
}

/// Take paths back out of the index.
///
/// `restore --staged` restores them from HEAD, so a repository whose first commit has not been
/// made yet needs the other spelling: with nothing to restore from, every index entry is an
/// addition and removing it is exactly "unstage". `--cached` touches nothing on disk, `-r` lets a
/// directory row be unstaged as one path, and `-f` is load-bearing — the safety check refuses a
/// path whose index content differs from both the worktree and HEAD, and with no HEAD that would
/// be any file edited after it was staged.
pub fn unstage(repo: &Repo, paths: &[impl Borrow<str>]) -> Result<(), Error> {
    match unborn(repo) {
        true => write(repo, &["rm", "--cached", "-r", "-f", "-q"], paths),
        false => write(repo, &["restore", "--staged"], paths),
    }
}

/// Whether HEAD points at a branch that has no commit yet. `--quiet` makes git exit non-zero
/// without a message rather than complain on stderr.
fn unborn(repo: &Repo) -> bool {
    run(
        &repo.root,
        &["rev-parse", "--verify", "--quiet", "HEAD"],
        true,
    )
    .is_err()
}

pub fn discard(repo: &Repo, paths: &[impl Borrow<str>]) -> Result<(), Error> {
    write(repo, &["restore", "--worktree"], paths)
}

/// Replace the index content of `path` without changing the worktree, for staging or unstaging
/// selected lines.
///
/// Writes the computed text as a blob and updates its index entry, avoiding patch
/// reconstruction. Buffer `
/// ` endings are restored to the file's endings before `--path` applies git's clean filters and
/// conversions. Existing mode is retained; new entries are regular files. Conflicted paths are
/// refused to avoid resolving them implicitly.
///
/// Bounded because clean filters can run user programs.
pub fn stage_text(repo: &Repo, path: &str, text: &str) -> Result<(), Error> {
    // `<mode> <oid> <stage>\t<path>`, a line per stage; `:(literal)` keeps a `[` in a name from
    // matching other files.
    let spec = format!(":(literal){path}");
    let entry = run(&repo.root, &["ls-files", "--stage", "--", &spec], true)?;
    let entry = String::from_utf8_lossy(&entry);
    let mut fields = entry.split_whitespace();
    let (mode, stage) = (
        fields.next().unwrap_or("100644"),
        fields.nth(1).unwrap_or("0"),
    );
    if stage != "0" {
        return Err(Error::Git(format!("{path} has a merge conflict")));
    }
    let crlf =
        std::fs::read(repo.root.join(path)).is_ok_and(|b| b.windows(2).any(|w| w == b"\r\n"));
    let text = match crlf {
        true => text.replace('\n', "\r\n"),
        false => text.to_string(),
    };
    let cmd = command(
        &repo.root,
        &["hash-object", "-w", "--stdin", &format!("--path={path}")],
        false,
    );
    let out = bounded(cmd, Some(text.as_bytes()), TRANSFER_TIMEOUT, "stage", None)?;
    let oid = String::from_utf8_lossy(&out.stdout);
    let info = format!("{mode},{},{path}", oid.trim());
    run(
        &repo.root,
        &["update-index", "--add", "--cacheinfo", &info],
        false,
    )?;
    Ok(())
}

/// Send paths as NUL-separated stdin to avoid command-line size limits and interpreting
/// filenames as options. Accepts borrowed or owned strings without caller conversion.
fn write(repo: &Repo, verb: &[&str], paths: &[impl Borrow<str>]) -> Result<(), Error> {
    let args = [verb, &["--pathspec-from-file=-", "--pathspec-file-nul"]].concat();
    let mut child = command(&repo.root, &args, false)
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| Error::io("git", e))?;
    let (pipe, list) = (child.stdin.take(), paths.join("\0"));
    // On a thread, so that git's output is read while the list goes in: either pipe may fill.
    // The pipe closing as the thread ends is what tells git the list is complete.
    std::thread::spawn(move || pipe.map(|mut pipe| pipe.write_all(list.as_bytes())));
    checked(child.wait_with_output().map_err(|e| Error::io("git", e))?)?;
    Ok(())
}

/// Commit staged content and return the short commit id. The message is passed through stdin
/// without argument-size limits.
///
/// `all` uses `git commit -a`, including tracked changes and deletions while leaving untracked
/// files alone. An empty message uses the merge message, stripping commented conflict lines;
/// elsewhere git refuses it.
///
/// Bounded so a hanging user hook cannot hold the worker and Commit button indefinitely.
pub fn commit(repo: &Repo, message: &str, all: bool) -> Result<String, Error> {
    let args: &[&str] = match all {
        true => &["commit", "-a"],
        false => &["commit"],
    };
    let (from, stdin): (&[&str], _) = match message.trim().is_empty() {
        true => (&["--no-edit", "--cleanup=strip"], None),
        false => (&["-F", "-"], Some(message.as_bytes())),
    };
    let cmd = command(&repo.root, &[args, from].concat(), false);
    let out = finished(cmd, stdin, TRANSFER_TIMEOUT, "commit", None)?;
    if !out.status.success() && out.stderr.trim_ascii().is_empty() {
        return Err(Error::Git(silent_refusal(&out.stdout)));
    }
    checked(out)?;
    let out = run(&repo.root, &["rev-parse", "--short", "HEAD"], true)?;
    Ok(String::from_utf8_lossy(&out).trim().to_string())
}

/// Why git refused a commit with nothing on stderr: the verdict ending the status it printed on
/// stdout ("nothing to commit, working tree clean"), less its `(use "git add" …)` hint; or a hook,
/// the one refusal git prints nothing at all for.
fn silent_refusal(stdout: &[u8]) -> String {
    let text = String::from_utf8_lossy(stdout);
    match text.lines().map(str::trim).rfind(|line| !line.is_empty()) {
        Some(verdict) => verdict.split(" (").next().unwrap_or(verdict).to_string(),
        None => "a hook refused it".to_string(),
    }
}

/// A Sync's second half. A push can be stopped part way ([`interrupt`]): the remote takes it
/// whole or not at all.
///
/// A branch that has never been pushed has no ref to push onto, so there the push is publishing
/// it.
pub fn push(repo: &Repo) -> Result<String, Error> {
    if upstream(repo).is_none() {
        return publish(repo);
    }
    transcript(repo, &["push"], true)
}

/// Pull before pushing during Sync. Pull cannot be interrupted because its merge rewrites the
/// worktree.
///
/// Sync always merges with `--no-rebase`, overriding `pull.rebase` and `pull.ff`, including
/// `only`, without rewriting existing commits. Conflicts use the pane's existing resolution
/// flow.
///
/// Both halves always run: background behind counts may be stale. With no upstream, pull does
/// nothing and push publishes the branch. Separate calls let window close wait for pull but
/// interrupt push (DESIGN.md, States).
pub fn pull(repo: &Repo) -> Result<String, Error> {
    if upstream(repo).is_none() {
        return Ok(String::new());
    }
    transcript(repo, &["pull", "--no-rebase"], false)
}

/// Where the current branch's upstream is, if it has one. `None` covers a detached HEAD and a
/// repository with no commits as well: neither has an upstream to sync with.
fn upstream(repo: &Repo) -> Option<String> {
    let out = run(
        &repo.root,
        &[
            "rev-parse",
            "--abbrev-ref",
            "--symbolic-full-name",
            "@{upstream}",
        ],
        true,
    )
    .ok()?;
    let name = String::from_utf8_lossy(&out).trim().to_string();
    (!name.is_empty()).then_some(name)
}

/// The remote a branch with no upstream should be published to, decided the way git itself decides
/// it: the only remote when there is exactly one, and `origin` when there are several.
///
/// Several remotes and no `origin` is a choice, not a default, so this refuses and names them
/// rather than picking one — pushing a branch to the wrong host is not something an automatic
/// guess should be allowed to do.
fn default_remote(repo: &Repo) -> Result<String, Error> {
    let out = run(&repo.root, &["remote"], true)?;
    let text = String::from_utf8_lossy(&out);
    let remotes: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .collect();
    match remotes.as_slice() {
        [] => Err(Error::Git(
            "this repository has no remote, so there is nowhere to publish the branch".to_string(),
        )),
        [only] => Ok(only.to_string()),
        many if many.contains(&"origin") => Ok("origin".to_string()),
        many => Err(Error::Git(format!(
            "this branch has no upstream and there are several remotes ({}) with no `origin`: \
             push it to the one you mean with `git push -u <remote> HEAD`",
            many.join(", ")
        ))),
    }
}

/// Push a branch that has no upstream and record the remote copy as its upstream, so that the
/// next sync is an ordinary pull and push. VS Code calls this Publish Branch and reaches it from
/// the same control.
///
/// `HEAD` rather than the branch name so nothing here has to parse one: git resolves it to the
/// branch it is on, and refuses if it is on none.
fn publish(repo: &Repo) -> Result<String, Error> {
    let remote = default_remote(repo)?;
    transcript(repo, &["push", "--set-upstream", &remote, "HEAD"], true)
}

/// Return the transfer transcript with stderr, including git's ref summary. Bounded by
/// [`TRANSFER_TIMEOUT`]; `stoppable` permits interruption on window close. These user-requested
/// transfers may prompt for a passphrase through [`network`].
fn transcript(repo: &Repo, args: &[&str], stoppable: bool) -> Result<String, Error> {
    let cmd = network(&repo.root, args, true);
    let what = args.first().copied().unwrap_or("transfer");
    let root = stoppable.then_some(repo.root.as_path());
    let out = bounded(cmd, None, TRANSFER_TIMEOUT, what, root)?;
    Ok(transcribe(out))
}

/// Both streams in the order a terminal would have shown them.
fn transcribe(out: Output) -> String {
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    text.trim().to_string()
}

#[cfg(test)]
mod tests;

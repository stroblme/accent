//! `accent-cli sandbox`: a command, an agent's, under bubblewrap, which shows it the folders
//! `agent_dirs` lists of the vault and none of the rest, nor what accent keeps about the vault
//! elsewhere (DESIGN.md, MCP). It fails closed: without a scope, or without a bubblewrap that
//! runs, nothing runs.

use std::ffi::{OsStr, OsString};
use std::os::unix::fs::DirBuilderExt as _;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use accent_core::config::{config_path, vault_hash, xdg};
use accent_core::scope::Scope;
use anyhow::{Context as _, Result, anyhow};

/// The Flatpak's data folder under the home folder, as the app's id names it.
const FLATPAK_DATA: &str = ".var/app/io.github.stroblme.Accent";

/// What the sandbox hides or swaps, outside the vault.
struct Places {
    /// Temporary folders, a held terminal's socket and an ssh link's among what they hold.
    tmp: Vec<PathBuf>,
    /// `$XDG_RUNTIME_DIR`: the session bus, the document portal, ssh links.
    runtime: Option<PathBuf>,
    /// accent's sessions, MCP jobs and the shells' kept output.
    state: PathBuf,
    /// accent's index of every vault, swapped for `agent`, the agent's own of what it is shown.
    cache: PathBuf,
    agent: PathBuf,
    /// The ghost text's index of every vault, merl's cache folder, which holds every note.
    ghost: PathBuf,
    /// Where the Flatpak has run, its own index, sessions and merl cache: the app keeps them in its
    /// folder, while its shells, and so this sandbox, run on the host.
    flatpak: Vec<PathBuf>,
    /// accent's config, the scope among it, which the agent must not widen.
    config: PathBuf,
    /// Repositories above the vault root, a `.git` folder or file each.
    gits: Vec<PathBuf>,
}

impl Places {
    /// The places for the vault at `root`, those a mask goes over made first: one made later
    /// would show through the sandbox's view of `/`.
    fn here(root: &Path) -> Result<Places> {
        let tmp_dir = std::env::temp_dir();
        let mut tmp = vec![PathBuf::from("/tmp")];
        if !tmp_dir.starts_with("/tmp") {
            tmp.push(tmp_dir);
        }
        let runtime = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute() && p.is_dir());
        let state = xdg("XDG_STATE_HOME", ".local/state").join("accent");
        let cache = xdg("XDG_CACHE_HOME", ".cache").join("accent");
        let agent = cache.join("agent").join(vault_hash(root));
        let ghost = xdg("XDG_CACHE_HOME", ".cache").join("merl");
        let flatpak = std::env::var_os("HOME")
            .map(|h| Path::new(&h).join(FLATPAK_DATA))
            .filter(|d| d.is_dir())
            .map_or_else(Vec::new, |d| {
                ["cache/accent", ".local/state/accent", "cache/merl"]
                    .map(|f| d.join(f))
                    .to_vec()
            });
        for dir in [&state, &agent, &ghost].into_iter().chain(&flatpak) {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)
                .with_context(|| format!("cannot make {}", dir.display()))?;
        }
        let config = config_path()
            .parent()
            .context("config.toml has no folder")?
            .to_path_buf();
        let gits = root
            .ancestors()
            .skip(1)
            .map(|a| a.join(".git"))
            .filter(|g| g.symlink_metadata().is_ok())
            .collect();
        Ok(Places {
            tmp,
            runtime,
            state,
            cache,
            agent,
            ghost,
            flatpak,
            config,
            gits,
        })
    }
}

/// The folders of `scope` to bind into the sandbox: those that are real folders of `root`, no
/// symlink on the way, as a bind follows one into whatever it names, and none inside another.
fn shown(root: &Path, scope: &Scope) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = scope
        .dirs()
        .iter()
        .map(|d| root.join(d))
        .filter(|p| p.is_dir() && p.canonicalize().is_ok_and(|real| &real == p))
        .collect();
    dirs.sort();
    dirs.dedup_by(|inner, outer| inner.starts_with(outer));
    dirs
}

/// bubblewrap's arguments: the system as it is, with its own processes, the places masked, the
/// vault an empty folder with the shown folders bound in, and the command at its root.
fn argv(root: &Path, dirs: &[PathBuf], places: &Places, command: &[OsString]) -> Vec<OsString> {
    let mut argv: Vec<OsString> = Vec::new();
    let mut add = |args: &[&OsStr]| argv.extend(args.iter().map(|a| a.to_os_string()));
    let s = |s: &'static str| OsStr::new(s);
    add(&[s("--dev-bind"), s("/"), s("/"), s("--unshare-pid")]);
    add(&[s("--proc"), s("/proc")]);
    for dir in places
        .tmp
        .iter()
        .chain(&places.runtime)
        .chain([&places.state, &places.ghost])
        .chain(&places.flatpak)
    {
        add(&[s("--tmpfs"), dir.as_os_str()]);
    }
    add(&[
        s("--bind"),
        places.agent.as_os_str(),
        places.cache.as_os_str(),
    ]);
    add(&[
        s("--ro-bind"),
        places.config.as_os_str(),
        places.config.as_os_str(),
    ]);
    for git in &places.gits {
        match git.is_dir() {
            true => add(&[s("--tmpfs"), git.as_os_str()]),
            false => add(&[s("--ro-bind"), s("/dev/null"), git.as_os_str()]),
        }
    }
    add(&[s("--tmpfs"), root.as_os_str()]);
    for dir in dirs {
        add(&[s("--bind"), dir.as_os_str(), dir.as_os_str()]);
    }
    add(&[s("--chdir"), root.as_os_str(), s("--")]);
    argv.extend(command.iter().cloned());
    argv
}

/// Run `command` in the sandbox of the vault at `vault`, in place of this process.
pub fn run(vault: &Path, command: &[OsString]) -> Result<()> {
    let root = vault
        .canonicalize()
        .with_context(|| format!("cannot find the vault {}", vault.display()))?;
    let scope = Scope::require(&root)?;
    let places = Places::here(&root)?;
    let err = Command::new("bwrap")
        .args(argv(&root, &shown(&root, &scope), &places, command))
        .exec();
    Err(anyhow!("cannot run bubblewrap (bwrap): {err}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_vault_is_masked_after_everything_else_and_its_folders_bound_last() {
        let places = Places {
            tmp: vec!["/tmp".into(), "/var/tmp/me".into()],
            runtime: Some("/run/user/1".into()),
            state: "/h/.local/state/accent".into(),
            cache: "/h/.cache/accent".into(),
            agent: "/h/.cache/accent/agent/ab".into(),
            ghost: "/h/.cache/merl".into(),
            flatpak: vec![
                "/h/f/cache/accent".into(),
                "/h/f/.local/state/accent".into(),
            ],
            config: "/h/.config/accent".into(),
            gits: vec!["/h/.git".into()],
        };
        let dirs = ["/h/v/A".into(), "/h/v/B/c".into()];
        let argv = argv(Path::new("/h/v"), &dirs, &places, &["claude".into()]);
        let line = argv
            .iter()
            .map(|a| a.to_str().unwrap())
            .collect::<Vec<_>>()
            .join(" ");
        assert_eq!(
            line,
            "--dev-bind / / --unshare-pid --proc /proc --tmpfs /tmp --tmpfs /var/tmp/me \
             --tmpfs /run/user/1 --tmpfs /h/.local/state/accent --tmpfs /h/.cache/merl \
             --tmpfs /h/f/cache/accent --tmpfs /h/f/.local/state/accent \
             --bind /h/.cache/accent/agent/ab /h/.cache/accent \
             --ro-bind /h/.config/accent /h/.config/accent --ro-bind /dev/null /h/.git \
             --tmpfs /h/v --bind /h/v/A /h/v/A --bind /h/v/B/c /h/v/B/c --chdir /h/v -- claude"
        );
    }

    #[test]
    fn only_real_folders_are_bound_and_none_twice() {
        let tmp = std::env::temp_dir().join(format!("accent-sandbox-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        let root = tmp.canonicalize().unwrap();
        for dir in ["A/b", "Private", "C"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        std::os::unix::fs::symlink(root.join("Private"), root.join("Link")).unwrap();
        std::fs::write(root.join("file"), "").unwrap();
        let scope = Scope::new(&["A/b", "A", "Link", "file", "Gone", "C"].map(String::from));
        let dirs = shown(&root, &scope);
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(dirs, [root.join("A"), root.join("C")]);
    }
}

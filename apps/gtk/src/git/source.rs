//! Git calls for a vault or the directory of a focused shell.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use accent_api::git::{self, Repo};
use accent_api::git_remote::RemoteGit;
use accent_api::{Result, Vault};

#[derive(Clone)]
pub(crate) enum Source {
    Vault(Arc<Vault>),
    Local(PathBuf),
    Remote { git: Box<RemoteGit>, cwd: PathBuf },
    Empty,
}

impl Source {
    pub fn same_location(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Vault(a), Self::Vault(b)) => Arc::ptr_eq(a, b),
            (Self::Local(a), Self::Local(b)) => a == b,
            (Self::Remote { git: a, cwd: x }, Self::Remote { git: b, cwd: y }) => {
                a.url() == b.url() && x == y
            }
            (Self::Empty, Self::Empty) => true,
            _ => false,
        }
    }

    pub fn key_root(&self) -> PathBuf {
        match self {
            Self::Vault(vault) => vault.root(),
            // Loose file keys are absolute even when the shell sits inside its repository.
            Self::Local(_) | Self::Remote { .. } => PathBuf::new(),
            Self::Empty => PathBuf::new(),
        }
    }

    pub fn is_remote(&self) -> bool {
        match self {
            Self::Vault(vault) => vault.is_remote(),
            Self::Remote { .. } => true,
            _ => false,
        }
    }

    pub fn repos(&self) -> Result<Vec<Repo>> {
        #[cfg(feature = "bench")]
        crate::bench::hold(&crate::bench::SLOW_GIT_MS);
        match self {
            Self::Vault(vault) => vault.repos(),
            Self::Local(cwd) => Ok(git::toplevel(cwd)?.into_iter().collect()),
            Self::Remote { git, cwd } => Ok(git.repo_at(cwd)?.into_iter().collect()),
            Self::Empty => Ok(Vec::new()),
        }
    }

    /// A comparison's worktree side is repository-relative for shell sources.
    pub fn read_text(&self, repo: &Repo, rel: &str) -> Result<accent_api::fs::Read> {
        match self {
            Self::Vault(vault) => {
                let key = super::vault_key(&vault.root(), repo, rel);
                if Path::new(&key).is_absolute() {
                    if vault.is_remote() {
                        return Err(accent_core::Error::Invalid(
                            "the file is outside the remote vault".into(),
                        )
                        .into());
                    }
                    Ok(accent_core::fs::read_text(Path::new(&key))?)
                } else {
                    vault.read_text(&key)
                }
            }
            Self::Local(_) => Ok(accent_core::fs::read_text(&repo.root.join(rel))?),
            Self::Remote { git, .. } => git.read_text(repo, rel),
            Self::Empty => Err(unavailable()),
        }
    }

    pub fn read(&self, repo: &Repo, rel: &str) -> Result<(String, accent_api::Etag)> {
        match self {
            Self::Vault(vault) => {
                let key = super::vault_key(&vault.root(), repo, rel);
                if Path::new(&key).is_absolute() {
                    if vault.is_remote() {
                        return Err(accent_core::Error::Invalid(
                            "the file is outside the remote vault".into(),
                        )
                        .into());
                    }
                    Ok(accent_core::fs::read_note(Path::new(&key))?)
                } else {
                    vault.read(&key)
                }
            }
            Self::Local(_) => Ok(accent_core::fs::read_note(&repo.root.join(rel))?),
            Self::Remote { git, .. } => git.read(repo, rel),
            Self::Empty => Err(unavailable()),
        }
    }

    pub fn exists(&self, key: &str) -> bool {
        match self {
            Self::Vault(vault) => vault.exists(key),
            Self::Local(_) => Path::new(key).exists(),
            Self::Remote { .. } | Self::Empty => false,
        }
    }
}

fn unavailable() -> accent_api::Error {
    accent_core::Error::Invalid("no focused Git repository".into()).into()
}

/// `accent_api::git_ops!`'s rows as [`Source`]'s methods, each asked where the source's files are.
macro_rules! git_methods {
    // `ref` and `rel` arguments are borrowed.
    (@fty val $t:ty) => { $t };
    (@fty $kind:tt $t:ty) => { &$t };
    ($(
        $(#[$doc:meta])*
        $name:ident = $core:ident ($repo:ident : ref Repo $(, $arg:ident : $kind:tt $t:ty)*)
            -> $out:ty $(, bounded by $bound:expr)?;
    )*) => {
        impl Source {
            $(
                $(#[$doc])*
                pub fn $name(&self, $repo: &Repo $(, $arg: git_methods!(@fty $kind $t))*)
                    -> Result<$out>
                {
                    #[cfg(feature = "bench")]
                    crate::bench::hold(&crate::bench::SLOW_GIT_MS);
                    match self {
                        Self::Vault(vault) => vault.$name($repo $(, $arg)*),
                        Self::Local(_) => Ok(git::$core($repo $(, $arg)*)?),
                        Self::Remote { git, .. } => git.$name($repo $(, $arg)*),
                        Self::Empty => Err(unavailable()),
                    }
                }
            )*
        }
    };
}

accent_api::git_ops!(git_methods);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_shell_source_finds_only_its_cwd_repository() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("project");
        std::fs::create_dir_all(repo.join("nested")).unwrap();
        assert!(
            std::process::Command::new("git")
                .args(["init", "-q"])
                .current_dir(&repo)
                .status()
                .unwrap()
                .success()
        );
        let source = Source::Local(repo.join("nested"));
        let found = source.repos().unwrap().remove(0);
        assert_eq!(found.root, repo);
        std::fs::write(repo.join("a.md"), "a").unwrap();
        assert!(
            source
                .git_status(&found)
                .unwrap()
                .entries
                .iter()
                .any(|entry| entry.path == "a.md")
        );
        assert_eq!(
            super::super::vault_key(&source.key_root(), &found, "a.md"),
            repo.join("a.md").to_string_lossy()
        );
        assert!(source.same_location(&Source::Local(repo.join("nested"))));
        assert!(!source.same_location(&Source::Local(repo.clone())));
        assert!(
            Source::Local(tmp.path().to_path_buf())
                .repos()
                .unwrap()
                .is_empty()
        );
    }
}

//! `accent-cli sandbox` as an agent meets it: a real bubblewrap around a real shell, which sees
//! the folders `agent_dirs` lists and nothing else accent keeps. Skipped where bubblewrap does
//! not run, as on a host whose user namespaces are off.

use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

/// A vault with a shown and a hidden folder and a repository, beside scratch XDG folders, a
/// held terminal's socket and a runtime folder, all under one short folder in `/tmp`.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str, dirs: Option<&str>) -> Scratch {
        let dir = PathBuf::from(format!("/tmp/accent-sbx-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let write = |rel: &str, text: &str| {
            let path = dir.join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write("vault/Public/p.md", "shown\n");
        write("vault/Private/s.md", "hidden\n");
        write("vault/root.md", "hidden\n");
        write("vault/.git/HEAD", "ref: refs/heads/main\n");
        write("tmp/accent-1000/hold-3.sock", "");
        write("runtime/bus", "");
        write("cache/accent/0123.db", "the whole vault's index\n");
        write("cache/merl/0123/index", "every note\n");
        write(
            ".var/app/io.github.stroblme.Accent/cache/merl/0123/index",
            "every note\n",
        );
        write("state/accent/0123.json", "a session\n");
        let root = dir.join("vault").canonicalize().unwrap();
        let config = match dirs {
            Some(dirs) => format!(
                "[vaults.{:?}]\nagent_dirs = {dirs}\n",
                root.to_str().unwrap()
            ),
            None => String::new(),
        };
        write("config/accent/config.toml", &config);
        Scratch(dir)
    }

    /// `accent-cli sandbox` running `argv` on the vault.
    fn run(&self, argv: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_accent-cli"))
            .arg("sandbox")
            .arg("--vault")
            .arg(self.0.join("vault"))
            .arg("--")
            .args(argv)
            .env("XDG_CONFIG_HOME", self.0.join("config"))
            .env("XDG_CACHE_HOME", self.0.join("cache"))
            .env("XDG_STATE_HOME", self.0.join("state"))
            .env("XDG_RUNTIME_DIR", self.0.join("runtime"))
            .env("TMPDIR", self.0.join("tmp"))
            .env("HOME", &self.0)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    /// What `sh -c line` prints in the sandbox, failing the test if it fails.
    fn sh(&self, line: &str) -> String {
        let out = self.run(&["/bin/sh", "-c", line]);
        let said = String::from_utf8_lossy(&out.stdout).into_owned();
        let why = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{line}: {said} {why}");
        said
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn bwrap_runs() -> bool {
    let runs = Command::new("bwrap")
        .args([
            "--dev-bind",
            "/",
            "/",
            "--unshare-pid",
            "--proc",
            "/proc",
            "true",
        ])
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !runs {
        eprintln!("skipped: bubblewrap does not run here");
    }
    runs
}

#[test]
fn a_sandbox_shows_the_scope_alone() {
    if !bwrap_runs() {
        return;
    }
    let s = Scratch::new("scope", Some(r#"["Public"]"#));
    let x = &s.0;
    assert_eq!(
        s.sh("pwd; ls -A"),
        format!("{}\nPublic\n", x.join("vault").display())
    );
    assert_eq!(s.sh("cat Public/p.md"), "shown\n");
    for gone in ["Private/s.md", "root.md", ".git/HEAD"] {
        assert!(
            !s.run(&["/bin/cat", gone]).status.success(),
            "{gone} was read"
        );
    }
    // A held terminal's socket, the session's runtime folder, sessions, the index and the ghost
    // text's, the Flatpak's too, are gone; the index the agent's MCP server makes is its own.
    let listed = s.sh(&format!(
        "ls -A {0}/tmp {0}/runtime {0}/state/accent {0}/cache/accent {0}/cache/merl \
         {0}/.var/app/io.github.stroblme.Accent/cache/merl 2>&1; true",
        x.display()
    ));
    assert!(
        !listed.contains("hold-3") && !listed.contains("bus") && !listed.contains("0123"),
        "{listed}"
    );
    s.sh("echo made > Public/new.md");
    assert_eq!(
        std::fs::read_to_string(x.join("vault/Public/new.md")).unwrap(),
        "made\n"
    );
    s.sh("echo made > \"$XDG_CACHE_HOME/accent/agent.db\"");
    let agent: Vec<_> = std::fs::read_dir(x.join("cache/accent/agent"))
        .unwrap()
        .flatten()
        .collect();
    assert_eq!(agent.len(), 1);
    assert!(agent[0].path().join("agent.db").exists());
    // The scope is not the agent's to widen.
    let config = x.join("config/accent/config.toml");
    let widen = format!("echo 'agent_dirs = []' > {}", config.display());
    assert!(!s.run(&["/bin/sh", "-c", &widen]).status.success());
    assert!(std::fs::read_to_string(&config).unwrap().contains("Public"));

    // Inside, MCP serves jobs, the files showing nothing more than the scope.
    let mcp = s.run(&[
        env!("CARGO_BIN_EXE_accent-cli"),
        "mcp",
        "--vault",
        x.join("vault").to_str().unwrap(),
        "--allow-jobs",
    ]);
    let said = String::from_utf8_lossy(&mcp.stderr);
    assert!(!said.contains("--allow-jobs is refused"), "{said}");
}

#[test]
fn no_scope_runs_nothing() {
    if !bwrap_runs() {
        return;
    }
    let s = Scratch::new("none", None);
    let out = s.run(&["/bin/sh", "-c", "touch ran"]);
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("agent_dirs"));
    assert!(!s.0.join("vault/ran").exists());
}

#[test]
fn an_empty_scope_shows_an_empty_vault() {
    if !bwrap_runs() {
        return;
    }
    let s = Scratch::new("empty", Some("[]"));
    assert_eq!(s.sh("ls -A"), "");
}

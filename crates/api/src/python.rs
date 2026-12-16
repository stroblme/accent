//! Python environments available to a vault's notebooks and source files.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::language::{Server, Task, remote_task_then};
use crate::vault::Backend;
use crate::{Local, Result, Vault};

const PROBE_TIMEOUT: Duration = Duration::from_secs(3);

/// A Python command selectable for this vault.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Environment {
    pub command: Vec<String>,
    pub label: String,
}

/// The available commands, the current choice, and a project setting that overrides Pyright.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Environments {
    pub choices: Vec<Environment>,
    pub selected: Vec<String>,
    pub pyright_override: Option<String>,
}

impl Vault {
    /// Find Python environments on the machine holding this vault, for `rel`'s project.
    pub fn python_environments(&self, rel: &str) -> Task<Environments> {
        match &self.backend {
            Backend::Local(v) => {
                let (root, cfg, rel) = (v.root().to_path_buf(), v.config(), rel.to_string());
                Task::blocking(move || discover(&root, &rel, &cfg))
            }
            Backend::Remote(r) => remote_task_then(
                r.clone(),
                "python_environments",
                json!([rel]),
                Duration::from_secs(30),
                |_, answer| Ok(answer),
            ),
        }
    }
}

pub(crate) fn dispatch(vault: &Local, method: &str, p: &Value) -> Option<Result<Value>> {
    (method == "python_environments").then(|| {
        let rel: String = crate::rpc::arg(p, 0)?;
        crate::rpc::answer(discover(vault.root(), &rel, &vault.config()))
    })
}

fn discover(
    root: &Path,
    rel: &str,
    cfg: &accent_core::config::VaultConfig,
) -> Result<Environments> {
    let at = Local::join(root, rel)?;
    let selected = cfg.debug.python.clone();
    let mut commands = Vec::new();
    commands.push(selected.clone());
    commands.push(vec!["python3".into()]);
    for venv in venvs(root) {
        let python = venv.join("bin/python");
        if python.symlink_metadata().is_ok() {
            let python = python.strip_prefix(root).unwrap_or(&python);
            commands.push(vec![python.to_string_lossy().into_owned()]);
        }
    }
    commands.sort();
    commands.dedup();
    let mut choices: Vec<Environment> = commands
        .into_iter()
        .filter(|command| !command.is_empty())
        .map(|command| Environment {
            label: command.join(" "),
            command,
        })
        .collect();
    choices.insert(
        0,
        Environment {
            command: Vec::new(),
            label: "Use default Python configuration".into(),
        },
    );
    let pyright = matches!(
        crate::language::server(&cfg.lsp, "python3"),
        Some(Server::External { argv, .. })
            if argv.first().and_then(|name| Path::new(name).file_name())
                .is_some_and(|name| name == "pyright-langserver")
    );
    let pyright_override = pyright.then(|| project_override(root, &at)).flatten();
    Ok(Environments {
        choices,
        selected,
        pyright_override,
    })
}

/// The virtual environments in the vault: a folder with a `pyvenv.cfg`, or named `.venv` or
/// `venv`, outside the folders no environment is kept in.
pub(crate) fn venvs(root: &Path) -> Vec<PathBuf> {
    let (mut found, mut dirs) = (Vec::new(), vec![root.to_path_buf()]);
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            let path = entry.path();
            let name = entry.file_name();
            if path.join("pyvenv.cfg").is_file() || name == ".venv" || name == "venv" {
                found.push(path);
            } else if !matches!(
                name.to_str(),
                Some(".git" | ".trash" | "node_modules" | "target" | ".lake")
            ) {
                dirs.push(path);
            }
        }
    }
    found
}

/// Whether `command` runs and cannot import ipykernel. One that does not answer in time says
/// nothing.
pub(crate) fn lacks_ipykernel(root: &Path, command: &[String]) -> bool {
    lacks_ipykernel_within(root, command, PROBE_TIMEOUT)
}

fn lacks_ipykernel_within(root: &Path, command: &[String], timeout: Duration) -> bool {
    let Some(mut check) = python_command(root, command) else {
        return false;
    };
    check.args(["-c", "import ipykernel"]);
    run_within(check, timeout, false).is_some_and(|(status, _)| !status.success())
}

/// Resolve a wrapper command to the interpreter it actually starts, for Pyright and Jedi.
pub(crate) fn executable(root: &Path, command: &[String]) -> Option<String> {
    match command {
        [python] if Path::new(python).is_absolute() => return Some(python.clone()),
        // A name is looked for here, but in the Flatpak on the host's `PATH`, below.
        [python] if !python.contains('/') && crate::flatpak::sandbox().is_none() => {
            return std::env::var_os("PATH")
                .and_then(|paths| {
                    std::env::split_paths(&paths)
                        .map(|dir| dir.join(python))
                        .find(|path| path.is_file())
                })
                .map(|path| path.to_string_lossy().into_owned());
        }
        _ => {}
    }
    let mut check = python_command(root, command)?;
    check.args(["-c", "import sys; print(sys.executable)"]);
    let (status, output) = run_within(check, PROBE_TIMEOUT, true)?;
    status
        .success()
        .then(|| String::from_utf8(output).ok())
        .flatten()
        .map(|path| path.trim().to_string())
        .filter(|path| Path::new(path).is_absolute())
}

fn python_command(root: &Path, command: &[String]) -> Option<Command> {
    let (python, args) = command.split_first()?;
    let python = if python.contains('/') && Path::new(python).is_relative() {
        root.join(python).to_string_lossy().into_owned()
    } else {
        python.clone()
    };
    // In the Flatpak the host's Python, found on the user's `PATH` as a kernel's is.
    let argv = [vec![python], args.to_vec()].concat();
    let argv = match crate::flatpak::sandbox() {
        Some(_) => crate::flatpak::on_host(argv, root, &[]),
        None => argv,
    };
    let mut check = Command::new(&argv[0]);
    check.args(&argv[1..]).current_dir(root);
    Some(check)
}

/// `command`'s exit and, with `capture`, the start of its stdout; `None` where it did not start
/// or did not end within `timeout`, when its process group is killed.
pub(crate) fn run_within(
    mut command: Command,
    timeout: Duration,
    capture: bool,
) -> Option<(std::process::ExitStatus, Vec<u8>)> {
    use std::io::Read;
    use std::os::fd::AsRawFd;
    use std::os::unix::process::CommandExt;

    command
        .stdin(Stdio::null())
        .stdout(if capture {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stderr(Stdio::null())
        .process_group(0);
    let mut child = command.spawn().ok()?;
    let until = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let mut output = Vec::new();
                if let Some(mut stdout) = child.stdout.take() {
                    let fd = stdout.as_raw_fd();
                    // A wrapper may exit while a descendant still owns stdout. Reading the
                    // answer must not wait for that descendant after the command has ended.
                    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
                    if flags < 0
                        || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0
                    {
                        return None;
                    }
                    let mut bytes = [0; 4096];
                    match stdout.read(&mut bytes) {
                        Ok(n) => output.extend_from_slice(&bytes[..n]),
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                        Err(_) => return None,
                    }
                }
                return Some((status, output));
            }
            Ok(None) if Instant::now() >= until => {
                // Wrappers such as `uv run` may have started Python in the same group.
                unsafe { libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL) };
                let _ = child.wait();
                return None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

fn project_override(root: &Path, file: &Path) -> Option<String> {
    for dir in file
        .parent()?
        .ancestors()
        .take_while(|dir| dir.starts_with(root))
    {
        let pyrightconfig = dir.join("pyrightconfig.json");
        let pyproject = dir.join("pyproject.toml");
        let (config, venv) = if pyrightconfig.is_file() {
            let settings: Value =
                serde_json::from_str(&std::fs::read_to_string(&pyrightconfig).ok()?).ok()?;
            (
                pyrightconfig,
                pyright_venv(|key| settings.get(key).is_some()),
            )
        } else if pyproject.is_file() {
            let table: toml::Table = std::fs::read_to_string(&pyproject).ok()?.parse().ok()?;
            // A pyproject.toml with no pyright table leaves the question to the folders above.
            match table.get("tool").and_then(|tool| tool.get("pyright")) {
                Some(settings) => (pyproject, pyright_venv(|key| settings.get(key).is_some())),
                None => continue,
            }
        } else {
            continue;
        };
        let rel = config.strip_prefix(root).ok()?;
        return venv.then(|| rel.to_string_lossy().into_owned());
    }
    None
}

/// Whether pyright's settings name a virtual environment, `has` saying which keys they hold.
fn pyright_venv(has: impl Fn(&str) -> bool) -> bool {
    has("venv") && has("venvPath")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn lists_a_nested_python_environment_without_ipykernel() {
        let root = tempfile::tempdir().unwrap();
        let env = root.path().join("project/.venv/bin");
        std::fs::create_dir_all(&env).unwrap();
        std::fs::write(root.path().join("project/code.py"), "print(1)").unwrap();
        // A Python without ipykernel, which a script, the debugger and language analysis do
        // without.
        std::os::unix::fs::symlink("/bin/false", env.join("python")).unwrap();

        let found = discover(
            root.path(),
            "project/code.py",
            &accent_core::config::VaultConfig::default(),
        )
        .unwrap();
        assert!(found.selected.is_empty());
        assert!(found.choices.iter().any(|env| env.command.is_empty()));
        assert!(
            found
                .choices
                .iter()
                .any(|env| env.command == ["project/.venv/bin/python"])
        );
    }

    #[test]
    fn project_config_override_is_named() {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("project");
        std::fs::create_dir_all(&project).unwrap();
        std::fs::write(
            project.join("pyproject.toml"),
            "[tool.pyright]\nvenvPath = '.'\nvenv = '.venv'\n",
        )
        .unwrap();
        assert_eq!(
            project_override(root.path(), &project.join("code.py")),
            Some("project/pyproject.toml".into())
        );
        // One with no pyright table of its own leaves it to the folder above.
        std::fs::create_dir(project.join("sub")).unwrap();
        std::fs::write(
            project.join("sub/pyproject.toml"),
            "[project]\nname = 'sub'\n",
        )
        .unwrap();
        assert_eq!(
            project_override(root.path(), &project.join("sub/code.py")),
            Some("project/pyproject.toml".into())
        );
        std::fs::write(
            project.join("pyrightconfig.json"),
            r#"{"typeCheckingMode": "basic"}"#,
        )
        .unwrap();
        assert_eq!(
            project_override(root.path(), &project.join("code.py")),
            None
        );
        std::fs::write(
            project.join("pyrightconfig.json"),
            r#"{"venvPath": ".", "venv": ".venv"}"#,
        )
        .unwrap();
        assert_eq!(
            project_override(root.path(), &project.join("code.py")),
            Some("project/pyrightconfig.json".into())
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_multi_argument_python_command_reports_its_executable() {
        let root = tempfile::tempdir().unwrap();
        let shim = root.path().join("python-shim");
        std::fs::write(
            &shim,
            "[ \"$1\" = --isolated ] || exit 1\n[ \"$2\" = -c ] || exit 1\nprintf '/tmp/python-from-shim\\n'\n",
        )
        .unwrap();
        // Read by `sh`, never executed itself: a child another test thread forks meanwhile holds
        // this process's write descriptor until it execs, and executing the script then fails
        // with ETXTBSY.
        let command = ["/bin/sh", &*shim.to_string_lossy(), "--isolated"].map(String::from);
        assert_eq!(
            executable(root.path(), &command),
            Some("/tmp/python-from-shim".into())
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_hung_python_probe_ends_within_its_budget() {
        use std::os::unix::fs::PermissionsExt;

        let root = tempfile::tempdir().unwrap();
        let shim = root.path().join("python-shim");
        std::fs::write(&shim, "#!/bin/sh\nsleep 5\n").unwrap();
        std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755)).unwrap();
        let start = std::time::Instant::now();
        assert!(!lacks_ipykernel_within(
            root.path(),
            &[shim.to_string_lossy().into_owned()],
            Duration::from_millis(100),
        ));
        assert!(start.elapsed() < Duration::from_secs(2));
    }
}

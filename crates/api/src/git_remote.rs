//! Git for a held SSH shell, without opening a vault or index on its host, and the list of git
//! calls (`git_ops!`) it shares with a vault.

use std::io::Read as _;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};

use accent_core::{fs, git};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::vault::Backend;
use crate::{Error, Etag, Event, Repo, Result, Vault, link, rpc, ssh};

/// One held shell's SSH host. Calls are synchronous and belong on workers.
#[derive(Clone)]
pub struct RemoteGit {
    url: ssh::Url,
    link: ssh::Url,
    ctl: PathBuf,
    ready: Arc<AtomicBool>,
    #[cfg(test)]
    command_for_test: Option<Vec<String>>,
}

impl RemoteGit {
    /// Refused where this machine has no server to upload.
    pub fn new(url: ssh::Url) -> Result<Self> {
        link::server()?;
        let (link, ctl) = Self::link_of(&url);
        Ok(Self {
            link,
            ctl,
            url,
            ready: Arc::new(AtomicBool::new(false)),
            #[cfg(test)]
            command_for_test: None,
        })
    }

    fn link_of(url: &ssh::Url) -> (ssh::Url, PathBuf) {
        let link = link::host(url);
        let ctl = ssh::control_path(&link);
        (link, ctl)
    }

    pub fn url(&self) -> &ssh::Url {
        &self.url
    }

    /// Resolve the live, absolute cwd reported by the holder on its host.
    pub fn repo_at(&self, cwd: &Path) -> Result<Option<Repo>> {
        self.call("repo_at", json!([cwd]), rpc::DEADLINE)
    }

    fn call<T: DeserializeOwned>(
        &self,
        method: &str,
        params: Value,
        deadline: std::time::Duration,
    ) -> Result<T> {
        if !self.ready.load(Ordering::Acquire) {
            // A background Git refresh must not raise an SSH passphrase dialog. The held shell
            // already established the master; reconnecting that shell is the explicit prompt.
            link::prepare(&self.link, &self.ctl, true, &|_, _| ())?;
            self.ready.store(true, Ordering::Release);
        }
        // Only a fixed command enters the remote shell; paths travel as JSON on stdin. The server
        // is the one last made ready on the host, which a reconnect since may have changed and
        // whose upload swept the one before.
        let server = ssh::server_path(&link::prepared(&self.link)?);
        let argv = ssh::run(&self.link, &self.ctl, &format!("{server} git-rpc"));
        #[cfg(test)]
        let argv = self.command_for_test.clone().unwrap_or(argv);
        let mut child = link::command(&argv)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(link::no_ssh)?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| Error::Remote("ssh has no stderr".into()))?;
        let stderr = std::thread::spawn(move || {
            let mut stderr = stderr;
            let mut bytes = Vec::new();
            let mut chunk = [0; 8192];
            while let Ok(n) = stderr.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                let keep = n.min((64 * 1024usize).saturating_sub(bytes.len()));
                bytes.extend_from_slice(&chunk[..keep]);
            }
            String::from_utf8_lossy(&bytes).trim().to_string()
        });
        let input = child
            .stdin
            .take()
            .ok_or_else(|| Error::Remote("ssh has no stdin".into()))?;
        let output = child
            .stdout
            .take()
            .ok_or_else(|| Error::Remote("ssh has no stdout".into()))?;
        let (events, _unread) = channel::<Event>();
        let client = Arc::new(rpc::Client::new(
            Box::new(input),
            Box::new(output),
            events,
            Box::new(|| {}),
        ));
        // Client::call_tracked writes synchronously before its own receive timeout starts.
        // Bound the write too, as the call is, by how long the host has been quiet, then kill
        // SSH to release a blocked pipe writer.
        let (sent, received) = channel();
        let worker = {
            let client = client.clone();
            let method = method.to_string();
            std::thread::spawn(move || {
                let answer = client.call_tracked::<Value>(
                    &method,
                    params,
                    &std::sync::Mutex::new(None),
                    deadline,
                );
                let _ = sent.send(answer);
            })
        };
        let answer = loop {
            match received.recv_timeout(deadline.saturating_sub(client.quiet())) {
                Ok(answer) => break answer,
                Err(RecvTimeoutError::Timeout) if client.quiet() < deadline => {}
                Err(RecvTimeoutError::Timeout) => {
                    break Err(Error::Remote(format!("{method} timed out")));
                }
                Err(RecvTimeoutError::Disconnected) => {
                    break Err(Error::Lost("the request worker closed".into()));
                }
            }
        };
        // A timeout must not leave a writer or reader waiting on the SSH child.
        let _ = child.kill();
        let status = child.wait();
        client.close();
        client.join();
        let _ = worker.join();
        let said = stderr.join().unwrap_or_default();
        if matches!(&answer, Err(Error::Offline(_) | Error::Lost(_)))
            && !status.is_ok_and(|status| status.success())
        {
            self.ready.store(false, Ordering::Release);
            if !said.is_empty() {
                return Err(Error::Remote(said));
            }
        }
        answer.and_then(|value| {
            serde_json::from_value(value).map_err(|e| {
                Error::Protocol(format!("{method} answered something unreadable: {e}"))
            })
        })
    }

    pub fn read(&self, repo: &Repo, rel: &str) -> Result<(String, Etag)> {
        self.call("read", json!([repo, rel]), rpc::DEADLINE)
    }
    pub fn read_text(&self, repo: &Repo, rel: &str) -> Result<fs::Read> {
        self.call("read_text", json!([repo, rel]), rpc::DEADLINE)
    }

    /// Permanently remove only paths Git still reports as untracked on the host.
    pub fn remove_untracked(&self, repo: &Repo, paths: &[String]) -> Result<()> {
        self.call("remove_untracked", json!([repo, paths]), rpc::DEADLINE)
    }
}

/// The git calls on a repository, which a vault, a held shell's host and the window's Git pane all
/// offer, one row each. `git_ops!(callback)` hands every row, docs and all, to `callback!` as
/// `name = core_fn(repo: ref Repo, arg: kind Type, …) -> Answer, bounded by Extra;`.
///
/// An argument is `val`, sent as it is, `ref`, borrowed and sent owned (`str` as `String`), or
/// `rel`, a `ref` path or list of paths in the repository, which a held shell's host refuses where
/// one leads out. `bounded by` is the host's own timeout, which a remote caller waits for on top of
/// `rpc::DEADLINE`.
#[doc(hidden)]
#[macro_export]
macro_rules! git_ops {
    ($callback:ident) => {
        $callback! {
            git_status = status(repo: ref Repo) -> $crate::git::Status;
            git_untracked = untracked(repo: ref Repo, dir: rel str) -> Vec<String>;
            /// Fetch one page of history. The UI retains commits and computes
            /// [`git::lanes`] locally because lane assignment needs all preceding commits.
            git_log = log(repo: ref Repo, skip: val usize, limit: val usize)
                -> Vec<$crate::git::Commit>;
            git_show = show(repo: ref Repo, rev: ref str, path: rel str)
                -> Option<$crate::git::Blob>;
            /// A picture a diagram names, read at a revision: bytes as they are, which
            /// [`git::Blob`] has none of for a binary.
            git_show_bytes = show_bytes(repo: ref Repo, rev: ref str, path: rel str)
                -> Option<Vec<u8>>;
            git_changed_files = changed_files(repo: ref Repo, oid: ref str)
                -> Vec<$crate::git::ChangedFile>;
            git_submodules = submodules(repo: ref Repo) -> Vec<$crate::git::Submodule>;
            git_branches = branches(repo: ref Repo) -> $crate::git::Branches;
            git_checkout = checkout(repo: ref Repo, branch: ref str) -> (),
                bounded by $crate::git::TRANSFER_TIMEOUT;
            git_track = track(repo: ref Repo, remote: ref str) -> (),
                bounded by $crate::git::TRANSFER_TIMEOUT;
            git_checkout_commit = checkout_commit(repo: ref Repo, oid: ref str) -> (),
                bounded by $crate::git::TRANSFER_TIMEOUT;
            git_create_branch = create_branch(repo: ref Repo, name: ref str, checkout: val bool)
                -> (), bounded by $crate::git::TRANSFER_TIMEOUT;
            git_delete_branch = delete_branch(repo: ref Repo, name: ref str, force: val bool) -> ();
            git_merge = merge(repo: ref Repo, branch: ref str) -> $crate::git::Merge,
                bounded by $crate::git::TRANSFER_TIMEOUT;
            git_merge_abort = merge_abort(repo: ref Repo) -> ();
            /// A rebase stopped part way, carried on or given up.
            git_rebase_continue = rebase_continue(repo: ref Repo) -> $crate::git::Rebase,
                bounded by $crate::git::TRANSFER_TIMEOUT;
            git_rebase_abort = rebase_abort(repo: ref Repo) -> ();
            git_stage = stage(repo: ref Repo, paths: rel [String]) -> ();
            git_unstage = unstage(repo: ref Repo, paths: rel [String]) -> ();
            git_discard = discard(repo: ref Repo, paths: rel [String]) -> ();
            /// What Stage and Unstage Selected Lines write.
            git_stage_text = stage_text(repo: ref Repo, path: rel str, text: ref str) -> (),
                bounded by $crate::git::TRANSFER_TIMEOUT;
            git_commit = commit(repo: ref Repo, message: ref str, all: val bool) -> String,
                bounded by $crate::git::TRANSFER_TIMEOUT;
            /// A Sync's two halves, asked for one after the other so the window knows which is
            /// running.
            git_pull = pull(repo: ref Repo) -> String, bounded by $crate::git::TRANSFER_TIMEOUT;
            git_push = push(repo: ref Repo) -> String, bounded by $crate::git::TRANSFER_TIMEOUT;
            /// Bring the remote-tracking refs up to date.
            git_fetch = fetch(repo: ref Repo) -> String, bounded by $crate::git::FETCH_TIMEOUT;
            /// The oids a pull would bring in. Asked only where [`git::Status`] says there are
            /// any.
            git_incoming = incoming(repo: ref Repo) -> Vec<String>;
        }
    };
}

/// [`git_ops!`]'s rows as [`RemoteGit`]'s methods and [`Vault`]'s, and as [`dispatch_git`], which
/// answers them where the files are.
macro_rules! git_calls {
    // What one argument is, on the façade, on the wire, and at the call the host makes; `ref` and
    // `rel` are borrowed.
    (@fty val $t:ty) => { $t };
    (@fty $kind:tt $t:ty) => { &$t };
    (@wty val $t:ty) => { $t };
    (@wty $kind:tt $t:ty) => { <$t as ToOwned>::Owned };
    (@pass val $n:ident) => { $n };
    (@pass $kind:tt $n:ident) => { &$n };

    // A held shell's host refuses a `rel` argument leading out of the repository, as `rpc::args!`
    // refuses one that does not read. A `rel` of any other type matches no arm, so it cannot go
    // unchecked.
    (@inside rel str $n:ident) => {
        if let Err(e) = relative(&$n) {
            return Some(Err(e));
        }
    };
    (@inside rel [String] $n:ident) => {
        if let Err(e) = $n.iter().try_for_each(|path| relative(path)) {
            return Some(Err(e));
        }
    };
    (@inside ref $t:tt $n:ident) => {};
    (@inside val $t:tt $n:ident) => {};

    // How long a remote caller waits: the host's own bound, if it has one, and a round trip.
    (@deadline) => { rpc::DEADLINE };
    (@deadline $bound:expr) => { rpc::DEADLINE + $bound };

    ($(
        $(#[$doc:meta])*
        $name:ident = $core:ident ($repo:ident : ref Repo $(, $arg:ident : $kind:tt $t:tt)*)
            -> $ret:ty $(, bounded by $bound:expr)?;
    )*) => {
        impl RemoteGit {
            $(
                $(#[$doc])*
                pub fn $name(&self, $repo: &Repo $(, $arg: git_calls!(@fty $kind $t))*)
                    -> Result<$ret>
                {
                    self.call(
                        stringify!($name),
                        json!([$repo $(, $arg)*]),
                        git_calls!(@deadline $($bound)?),
                    )
                }
            )*
        }

        // The repositories belong to the machine the files are on, so every one of these runs
        // there: the `git` binary the user configured, with their hooks and their credential
        // helper.
        impl Vault {
            $(
                $(#[$doc])*
                pub fn $name(&self, $repo: &Repo $(, $arg: git_calls!(@fty $kind $t))*)
                    -> Result<$ret>
                {
                    match &self.backend {
                        Backend::Local(_) => git::$core($repo $(, $arg)*).map_err(Error::from),
                        Backend::Remote(r) => r.call_within(
                            stringify!($name),
                            json!([$repo $(, $arg)*]),
                            git_calls!(@deadline $($bound)?),
                        ),
                    }
                }
            )*
        }

        /// Answer one of the rows, or `None` for another method. `held`, for a held shell's host,
        /// first refuses a repository that is not where the call says and a `rel` argument
        /// leading out of it.
        pub(crate) fn dispatch_git(method: &str, p: &Value, held: bool) -> Option<Result<Value>> {
            $(
                if method == stringify!($name) {
                    rpc::args!(p; $repo: Repo $(, $arg: git_calls!(@wty $kind $t))*);
                    if held {
                        if let Err(e) = validate_repo(&$repo) {
                            return Some(Err(e));
                        }
                        $(git_calls!(@inside $kind $t $arg);)*
                    }
                    return Some(rpc::answer(
                        git::$core(&$repo $(, git_calls!(@pass $kind $arg))*),
                    ));
                }
            )*
            None
        }
    };
}

git_ops!(git_calls);

fn validate_repo(repo: &Repo) -> Result<()> {
    if !repo.root.is_absolute() || !repo.git_dir.is_absolute() {
        return Err(
            accent_core::Error::Invalid("Git repository paths must be absolute".into()).into(),
        );
    }
    let actual = git::toplevel(&repo.root)?
        .ok_or_else(|| accent_core::Error::NotFound(repo.root.display().to_string()))?;
    if actual.root != repo.root || actual.git_dir != repo.git_dir {
        return Err(
            accent_core::Error::Invalid("Git repository changed on the host".into()).into(),
        );
    }
    Ok(())
}

fn relative(path: &str) -> Result<()> {
    if !Path::new(path).is_absolute()
        && Path::new(path)
            .components()
            .all(|part| matches!(part, Component::Normal(_) | Component::CurDir))
    {
        Ok(())
    } else {
        Err(accent_core::Error::Invalid(format!("path leaves the repository: {path}")).into())
    }
}

fn file(repo: &Repo, rel: &str) -> Result<Option<PathBuf>> {
    relative(rel)?;
    let root = repo
        .root
        .canonicalize()
        .map_err(|e| accent_core::Error::io(repo.root.display(), e))?;
    let path = root.join(rel);
    let real = match path.canonicalize() {
        Ok(real) => Some(real),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            // A missing path is only "absent" after its nearest existing ancestor is known to
            // be inside the repo. A dangling symlink in a parent may otherwise escape later.
            let ancestor = path
                .ancestors()
                .skip(1)
                .find_map(|part| part.canonicalize().ok())
                .ok_or_else(|| accent_core::Error::NotFound(rel.into()))?;
            if !ancestor.starts_with(&root) {
                return Err(accent_core::Error::Invalid(format!(
                    "path leaves the repository: {rel}"
                ))
                .into());
            }
            None
        }
        Err(error) => return Err(accent_core::Error::io(path.display(), error).into()),
    };
    if real.as_ref().is_some_and(|real| !real.starts_with(&root)) {
        return Err(
            accent_core::Error::Invalid(format!("path leaves the repository: {rel}")).into(),
        );
    }
    Ok(real)
}

/// Answer one JSON-RPC call from stdin, then let the process exit.
pub fn serve_once(mut input: impl std::io::BufRead, mut output: impl std::io::Write) -> Result<()> {
    let request: Value = loop {
        let mut line = String::new();
        if input
            .read_line(&mut line)
            .map_err(|e| Error::Remote(e.to_string()))?
            == 0
        {
            return Err(Error::Lost("the request stream closed".into()));
        }
        let request: Value =
            serde_json::from_str(&line).map_err(|e| Error::Protocol(e.to_string()))?;
        if request.get("id").is_some() {
            break request;
        }
    };
    let id = request.get("id").cloned().unwrap_or(Value::Null);
    let method = request
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let params = request.get("params").cloned().unwrap_or(Value::Null);
    let reply = match dispatch(method, &params) {
        Ok(value) => json!({"jsonrpc": "2.0", "id": id, "result": value}),
        Err(error) => json!({"jsonrpc": "2.0", "id": id, "error": rpc::to_wire(&error)}),
    };
    serde_json::to_writer(&mut output, &reply).map_err(|e| Error::Protocol(e.to_string()))?;
    writeln!(output).map_err(|e| Error::Remote(e.to_string()))?;
    Ok(())
}

fn dispatch(method: &str, p: &Value) -> Result<Value> {
    if let Some(answer) = dispatch_git(method, p, true) {
        return answer;
    }
    match method {
        "repo_at" => {
            let cwd: PathBuf = rpc::arg(p, 0)?;
            if !cwd.is_absolute() {
                return Err(
                    accent_core::Error::Invalid("shell cwd must be absolute".into()).into(),
                );
            }
            rpc::answer(git::toplevel(&cwd))
        }
        "remove_untracked" => Err(accent_core::Error::Invalid(
            "Remote untracked deletion is unavailable; remove files in the shell".into(),
        )
        .into()),
        "read" | "read_text" => {
            let repo: Repo = rpc::arg(p, 0)?;
            let rel: String = rpc::arg(p, 1)?;
            validate_repo(&repo)?;
            let path = file(&repo, &rel)?.ok_or(accent_core::Error::NotFound(rel))?;
            match method {
                "read" => rpc::answer(fs::read_note(&path)),
                _ => rpc::answer(fs::read_text(&path)),
            }
        }
        _ => Err(Error::UnknownMethod(method.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn remote_git_uses_the_held_shells_host_master() {
        let at = ssh::parse("ssh://user@example.org/projects/repo").unwrap();
        let (link, ctl) = RemoteGit::link_of(&at);
        assert_eq!(link, link::host(&at));
        assert_eq!(ctl, ssh::control_path(&link));
        assert_ne!(ctl, ssh::control_path(&at));
    }

    #[test]
    fn host_discovers_ancestor_repo_and_rejects_outside_paths() {
        let root = tempfile::tempdir().unwrap();
        let repo = root.path().join("repo");
        std::fs::create_dir_all(repo.join("nested")).unwrap();
        assert!(
            Command::new("git")
                .args(["init", "-q"])
                .current_dir(&repo)
                .status()
                .unwrap()
                .success()
        );
        std::fs::write(repo.join("a.md"), "hello\n").unwrap();

        let found: Option<Repo> =
            serde_json::from_value(dispatch("repo_at", &json!([repo.join("nested")])).unwrap())
                .unwrap();
        let found = found.unwrap();
        assert_eq!(found.root, repo);
        let status: crate::Status =
            serde_json::from_value(dispatch("git_status", &json!([found.clone()])).unwrap())
                .unwrap();
        assert!(status.entries.iter().any(|entry| entry.path == "a.md"));

        let read: fs::Read =
            serde_json::from_value(dispatch("read_text", &json!([found.clone(), "a.md"])).unwrap())
                .unwrap();
        assert!(matches!(read, fs::Read::Text(_)));
        assert!(dispatch("read_text", &json!([found.clone(), "../outside.md"])).is_err());
        let mut forged = found;
        forged.git_dir = root.path().join("wrong");
        assert!(dispatch("git_status", &json!([forged])).is_err());
    }

    #[test]
    fn one_request_round_trip_stages_a_file_and_preserves_typed_errors() {
        let root = tempfile::tempdir().unwrap();
        assert!(
            Command::new("git")
                .args(["init", "-q"])
                .current_dir(root.path())
                .status()
                .unwrap()
                .success()
        );
        std::fs::write(root.path().join("a.md"), "hello\n").unwrap();
        let repo: Repo =
            serde_json::from_value(dispatch("repo_at", &json!([root.path()])).unwrap()).unwrap();
        let ask = |method: &str, params: Value| {
            let mut out = Vec::new();
            let request = json!({"jsonrpc":"2.0","id":7,"method":method,"params":params});
            serve_once(std::io::Cursor::new(format!("{request}\n")), &mut out).unwrap();
            let answer: Value = serde_json::from_slice(&out).unwrap();
            assert_eq!(answer["id"], 7);
            answer
        };
        let staged = ask("git_stage", json!([repo.clone(), ["a.md"]]));
        assert_eq!(staged["result"], Value::Null);
        let status: crate::Status =
            serde_json::from_value(ask("git_status", json!([repo.clone()]))["result"].clone())
                .unwrap();
        assert!(status.staged().any(|entry| entry.path == "a.md"));
        let refused = ask("git_stage", json!([repo, ["../outside.md"]]));
        let error: Error = serde_json::from_value(refused["error"]["data"].clone()).unwrap();
        assert!(matches!(error, Error::Core(accent_core::Error::Invalid(_))));
    }

    /// Every path a git call takes is refused where it leads out of the repository.
    #[test]
    fn host_refuses_a_path_out_of_the_repository_in_every_call_taking_one() {
        let root = tempfile::tempdir().unwrap();
        assert!(
            Command::new("git")
                .args(["init", "-q"])
                .current_dir(root.path())
                .status()
                .unwrap()
                .success()
        );
        let repo = git::toplevel(root.path()).unwrap().unwrap();
        for (method, params) in [
            ("git_untracked", json!([repo, "../x"])),
            ("git_show", json!([repo, "HEAD", "../x"])),
            ("git_show_bytes", json!([repo, "HEAD", "/x"])),
            ("git_stage", json!([repo, ["a.md", "../x"]])),
            ("git_unstage", json!([repo, ["../x"]])),
            ("git_discard", json!([repo, ["/x"]])),
            ("git_stage_text", json!([repo, "../x", "text"])),
        ] {
            let refused = dispatch(method, &params).unwrap_err();
            assert!(
                matches!(&refused, Error::Core(accent_core::Error::Invalid(why))
                    if why.starts_with("path leaves the repository")),
                "{method}: {refused:?}"
            );
        }
    }

    #[test]
    fn one_shot_server_ignores_heartbeat_before_a_request() {
        let root = tempfile::tempdir().unwrap();
        let ping = json!({"jsonrpc":"2.0","method":"ping"});
        let ask = json!({"jsonrpc":"2.0","id":7,"method":"repo_at","params":[root.path()]});
        let mut out = Vec::new();
        serve_once(std::io::Cursor::new(format!("{ping}\n{ask}\n")), &mut out).unwrap();
        let reply: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(reply["id"], 7);
        assert!(reply.get("result").is_some());
    }

    #[test]
    fn host_refuses_a_dangling_symlink_to_outside_before_read() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        assert!(
            Command::new("git")
                .args(["init", "-q"])
                .current_dir(root.path())
                .status()
                .unwrap()
                .success()
        );
        std::os::unix::fs::symlink(outside.path(), root.path().join("link")).unwrap();
        let repo = git::toplevel(root.path()).unwrap().unwrap();
        assert!(dispatch("read_text", &json!([repo.clone(), "link/later.md"])).is_err());
        std::fs::write(outside.path().join("later.md"), "outside").unwrap();
        assert!(dispatch("read_text", &json!([repo, "link/later.md"])).is_err());
    }

    #[test]
    fn client_heartbeat_and_request_share_a_one_shot_server() {
        use std::io::Write;
        use std::os::unix::net::UnixStream;

        let root = tempfile::tempdir().unwrap();
        let (client_read, server_write) = UnixStream::pair().unwrap();
        let (server_read, mut client_write) = UnixStream::pair().unwrap();
        // Force the notification to arrive first, regardless of the heartbeat thread's order.
        client_write
            .write_all(b"{\"jsonrpc\":\"2.0\",\"method\":\"ping\"}\n")
            .unwrap();
        let server = std::thread::spawn(move || {
            serve_once(std::io::BufReader::new(server_read), server_write)
        });
        let (events, _unread) = channel::<Event>();
        let client = rpc::Client::new(
            Box::new(client_write),
            Box::new(client_read),
            events,
            Box::new(|| {}),
        );
        let answer: Option<Repo> = client.call("repo_at", json!([root.path()])).unwrap();
        assert!(answer.is_none());
        client.shutdown();
        server.join().unwrap().unwrap();
    }

    #[test]
    fn remote_call_deadline_includes_a_blocked_request_write() {
        let link = ssh::parse("ssh://example.org/").unwrap();
        // Prepared already, as `ready` says: no server build need be on this machine.
        link::made_ready(&link.authority(), "0123456789abcdef");
        let remote = RemoteGit {
            url: link.clone(),
            link,
            ctl: PathBuf::new(),
            ready: Arc::new(AtomicBool::new(true)),
            command_for_test: Some(vec![
                "python3".into(),
                "-c".into(),
                "import time; time.sleep(2)".into(),
            ]),
        };
        let began = std::time::Instant::now();
        // Past a pipe's 64 KiB, so the write blocks, and no more: its serialisation is timed too,
        // and an unoptimised build's 8 MiB took 0.3 s of CPU, past the bound on a busy machine.
        let result: Result<Value> = remote.call(
            "git_stage_text",
            json!(["x".repeat(1024 * 1024)]),
            std::time::Duration::from_millis(100),
        );
        assert!(result.is_err());
        assert!(
            began.elapsed() < std::time::Duration::from_secs(1),
            "blocked for {:?}",
            began.elapsed()
        );
    }

    #[test]
    fn remote_untracked_removal_is_unavailable() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        assert!(
            Command::new("git")
                .args(["init", "-q"])
                .current_dir(root.path())
                .status()
                .unwrap()
                .success()
        );
        std::fs::write(root.path().join("loose.md"), "keep").unwrap();
        std::fs::write(outside.path().join("outside.md"), "keep").unwrap();
        std::os::unix::fs::symlink(
            outside.path().join("outside.md"),
            root.path().join("link.md"),
        )
        .unwrap();
        let repo = git::toplevel(root.path()).unwrap().unwrap();
        let result = dispatch("remove_untracked", &json!([repo, ["loose.md", "link.md"]]));
        assert!(result.is_err());
        assert!(root.path().join("loose.md").exists());
        assert!(root.path().join("link.md").exists());
        assert_eq!(
            std::fs::read_to_string(outside.path().join("outside.md")).unwrap(),
            "keep"
        );
    }
}

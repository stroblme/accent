//! `accent-cli mcp` as a client meets it: a real process, spoken to in JSON-RPC lines on its
//! stdin, in both of the protocol's lifecycles, and gone once its stdin is.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

/// Create an isolated vault with an external symlink and private index, config, and cache directories.
struct Scratch {
    dir: PathBuf,
    /// The server's `TMPDIR`, which a job's stop socket goes in: short and under `/tmp` whatever
    /// the caller's `TMPDIR` is, as a unix socket's path is at most 108 bytes.
    tmp: PathBuf,
}

impl Scratch {
    fn new(name: &str) -> Scratch {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!("accent-mcp-{}-{name}", std::process::id()));
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let tmp = PathBuf::from(format!("/tmp/accent-mcp-{}-{n}", std::process::id()));
        for left in [&dir, &tmp] {
            let _ = std::fs::remove_dir_all(left);
        }
        std::fs::create_dir_all(&tmp).unwrap();
        for sub in [
            "vault/Templates",
            "outside",
            "config",
            "cache",
            "state",
            "home",
        ] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
        }
        let write = |rel: &str, text: &str| std::fs::write(dir.join(rel), text).unwrap();
        write(
            "vault/a.md",
            "# Title\nintro\n## Part\nbody about kumquat [[b]]\n",
        );
        write("vault/b.md", "#tag\nsee [[a#Part]]\n");
        write(
            "vault/Templates/Day.md",
            "---\naccent-target: Days/{{title}}.md\n---\n# Made\n",
        );
        write("outside/secret.md", "secret kumquat\n");
        std::os::unix::fs::symlink(dir.join("outside"), dir.join("vault/link")).unwrap();
        Scratch { dir, tmp }
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.dir.join("vault").join(rel)).unwrap()
    }

    fn exists(&self, rel: &str) -> bool {
        self.dir.join(rel).exists()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
        let _ = std::fs::remove_dir_all(&self.tmp);
    }
}

/// The server process and its pipe ends.
struct Client {
    child: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
    id: u64,
}

impl Client {
    fn start(scratch: &Scratch, args: &[&str]) -> Client {
        Client::start_with(scratch, args, &[])
    }

    /// [`start`](Self::start) with these variables set as well.
    fn start_with(scratch: &Scratch, args: &[&str], env: &[(&str, &std::ffi::OsStr)]) -> Client {
        let mut child = Command::new(env!("CARGO_BIN_EXE_accent-cli"))
            .arg("mcp")
            .arg("--vault")
            .arg(scratch.dir.join("vault"))
            .arg("--db")
            .arg(scratch.dir.join("index.db"))
            .args(args)
            .env("XDG_CONFIG_HOME", scratch.dir.join("config"))
            .env("XDG_CACHE_HOME", scratch.dir.join("cache"))
            .env("XDG_STATE_HOME", scratch.dir.join("state"))
            .env("TMPDIR", &scratch.tmp)
            // A held terminal runs `$SHELL` under `$HOME` from this environment: a plain `sh` in
            // a scratch home, never the developer's shell and its startup files.
            .env("SHELL", "/bin/sh")
            .env("HOME", scratch.dir.join("home"))
            .env_remove("ENV")
            // A test never draws on the screen it runs on: `render_diagram` finds no display.
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .env("GDK_BACKEND", "x11")
            .envs(env.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("accent-cli must be built");
        Client {
            input: child.stdin.take(),
            output: BufReader::new(child.stdout.take().unwrap()),
            child,
            id: 0,
        }
    }

    /// The 2025-11-25 lifecycle: `initialize`, then the notification that ends it.
    fn initialize(&mut self) -> Value {
        let init = self.ask(
            "initialize",
            json!({"protocolVersion": "2025-11-25", "capabilities": {},
                   "clientInfo": {"name": "test", "version": "0"}}),
        );
        self.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        init
    }

    fn send(&mut self, msg: Value) {
        let input = self.input.as_mut().unwrap();
        writeln!(input, "{msg}").unwrap();
        input.flush().unwrap();
    }

    /// Send a request and read until its response arrives.
    fn ask(&mut self, method: &str, params: Value) -> Value {
        self.id += 1;
        let id = self.id;
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        loop {
            let mut line = String::new();
            assert!(
                self.output.read_line(&mut line).unwrap() > 0,
                "the server closed its stdout"
            );
            let msg: Value = serde_json::from_str(&line)
                .unwrap_or_else(|e| panic!("not JSON on stdout: {line:?} {e}"));
            if msg["id"] == id {
                return msg;
            }
        }
    }

    /// Extract a tool response's text blocks and error flag.
    fn call(&mut self, tool: &str, args: Value) -> (Vec<String>, bool) {
        let msg = self.ask("tools/call", json!({"name": tool, "arguments": args}));
        let result = &msg["result"];
        let texts = result["content"]
            .as_array()
            .unwrap_or_else(|| panic!("no content: {msg}"))
            .iter()
            .map(|c| c["text"].as_str().unwrap_or_default().to_string())
            .collect();
        (texts, result["isError"] == true)
    }

    /// Close stdin and wait for the server to exit.
    fn close(mut self) {
        drop(self.input.take());
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if let Some(status) = self.child.try_wait().unwrap() {
                assert!(status.success(), "mcp exited with {status}");
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        panic!("mcp outlived its stdin");
    }
}

#[test]
fn jobs_survive_mcp_disconnect_and_offer_paged_output() {
    let scratch = Scratch::new("jobs");
    let mut client = Client::start(&scratch, &["--allow-jobs"]);
    client.initialize();
    let (started, error) = client.call(
        "start_job",
        json!({"cwd": "", "argv": ["/bin/sh", "-c", "printf 'first\\n'; sleep 3; printf 'second\\n'"]}),
    );
    assert!(!error, "{started:?}");
    let id = serde_json::from_str::<Value>(&started[0]).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    client.close();

    let mut client = Client::start(&scratch, &["--allow-jobs"]);
    client.initialize();
    let (listed, error) = client.call("list_jobs", json!({}));
    assert!(!error, "{listed:?}");
    assert!(listed[0].contains(&id));
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let (read, error) = client.call("read_job", json!({"id": id, "offset": 0, "limit": 6}));
        assert!(!error, "{read:?}");
        let read: Value = serde_json::from_str(&read[0]).unwrap();
        if read["state"] == "exited" {
            assert_eq!(read["output"], "first\n");
            assert_eq!(read["next_offset"], 6);
            let (rest, error) =
                client.call("read_job", json!({"id": id, "offset": 6, "limit": 100}));
            assert!(!error, "{rest:?}");
            let rest: Value = serde_json::from_str(&rest[0]).unwrap();
            assert_eq!(rest["output"], "second\n");
            assert_eq!(rest["eof"], true);
            break;
        }
        assert!(Instant::now() < deadline, "job did not exit: {read}");
        std::thread::sleep(Duration::from_millis(50));
    }
    client.close();
}

/// A `TMPDIR` that puts a job's stop socket past a unix socket's 107 bytes is named in the error
/// `start_job` answers, rather than a job that never runs.
#[test]
fn a_job_whose_stop_socket_cannot_be_bound_is_refused() {
    let scratch = Scratch::new("job-long-tmp");
    let long = scratch.tmp.join("t".repeat(80));
    std::fs::create_dir_all(&long).unwrap();
    let env = [("TMPDIR", long.as_os_str())];
    let mut client = Client::start_with(&scratch, &["--allow-jobs"], &env);
    client.initialize();
    let (said, error) = client.call("start_job", json!({"cwd": "", "argv": ["/bin/true"]}));
    assert!(error, "{said:?}");
    assert!(
        said[0].contains("too long") && said[0].contains("TMPDIR"),
        "{said:?}"
    );
    client.close();
}

#[test]
fn terminal_survives_mcp_disconnect_and_accepts_input_on_reconnect() {
    let scratch = Scratch::new("terminal");
    let mut client = Client::start(&scratch, &["--allow-jobs"]);
    client.initialize();
    let (started, error) = client.call("start_terminal", json!({"cwd": ""}));
    assert!(!error, "{started:?}");
    let started: Value = serde_json::from_str(&started[0]).unwrap();
    let id = started["id"].as_str().unwrap().to_string();
    assert!(
        started["attach_command"]
            .as_str()
            .unwrap()
            .contains(" attach --existing --vault ")
    );
    assert!(
        started["attach_command"]
            .as_str()
            .unwrap()
            .ends_with(&format!(" '{id}'"))
    );
    assert_eq!(started["run_on"], "host");
    client.close();

    let mut client = Client::start(&scratch, &["--allow-jobs"]);
    client.initialize();
    let (listed, error) = client.call("list_terminals", json!({}));
    assert!(!error, "{listed:?}");
    assert!(listed[0].contains(&id));
    let (sent, error) = client.call(
        "send_terminal",
        json!({"id": id, "input": "printf 'mcp-pty-ok\\n' > terminal-result; printf done\\n\n"}),
    );
    assert!(!error, "{sent:?}");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let (read, error) = client.call("read_terminal", json!({"id": id, "offset": 0}));
        assert!(!error, "{read:?}");
        let read: Value = serde_json::from_str(&read[0]).unwrap();
        if scratch.exists("vault/terminal-result")
            && read["output"].as_str().unwrap().contains("done")
        {
            assert!(read["next_offset"].as_u64().unwrap() > 0);
            break;
        }
        assert!(Instant::now() < deadline, "terminal gave no output: {read}");
        std::thread::sleep(Duration::from_millis(20));
    }
    let (stopped, error) = client.call("stop_terminal", json!({"id": id}));
    assert!(!error, "{stopped:?}");
    client.close();
}

#[test]
fn stop_job_ends_the_process_group() {
    let scratch = Scratch::new("job-stop");
    let mut client = Client::start(&scratch, &["--allow-jobs"]);
    client.initialize();
    let (started, error) = client.call(
        "start_job",
        json!({"cwd": "", "argv": ["/bin/sh", "-c", "(sleep 2; printf leaked > marker) & wait"]}),
    );
    assert!(!error, "{started:?}");
    let id = serde_json::from_str::<Value>(&started[0]).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let (stopped, error) = client.call("stop_job", json!({"id": id}));
    assert!(!error, "{stopped:?}");
    let stopped: Value = serde_json::from_str(&stopped[0]).unwrap();
    assert_eq!(stopped["state"], "stopped");
    std::thread::sleep(Duration::from_millis(2300));
    assert!(
        !scratch.exists("vault/marker"),
        "a child escaped the stopped group"
    );
    client.close();
}

#[test]
fn stop_job_kills_a_descendant_that_ignores_term() {
    let scratch = Scratch::new("job-stubborn-child");
    let mut client = Client::start(&scratch, &["--allow-jobs"]);
    client.initialize();
    let (started, error) = client.call(
        "start_job",
        json!({"cwd": "", "argv": ["/bin/sh", "-c", "(trap '' TERM; printf ready > ready; sleep 2; printf leaked > marker) & wait"]}),
    );
    assert!(!error, "{started:?}");
    let id = serde_json::from_str::<Value>(&started[0]).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let ready_by = Instant::now() + Duration::from_secs(2);
    while !scratch.exists("vault/ready") {
        assert!(Instant::now() < ready_by, "the descendant did not start");
        std::thread::sleep(Duration::from_millis(20));
    }
    let (stopped, error) = client.call("stop_job", json!({"id": id}));
    assert!(!error, "{stopped:?}");
    let stopped: Value = serde_json::from_str(&stopped[0]).unwrap();
    assert_eq!(stopped["state"], "stopped");
    std::thread::sleep(Duration::from_millis(2300));
    assert!(
        !scratch.exists("vault/marker"),
        "a TERM-ignoring child survived"
    );
    client.close();
}

#[test]
fn stale_running_job_is_interrupted_and_old_results_are_pruned() {
    let scratch = Scratch::new("job-reboot");
    let root = scratch.dir.join("vault").canonicalize().unwrap();
    let name = accent_api::ssh::hash_of(root.to_string_lossy().as_bytes());
    let base = scratch.dir.join("state/accent/jobs").join(name);
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&base)
        .unwrap();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    for (id, state, finished) in [
        ("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "running", None),
        (
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
            "exited",
            Some(now - 8 * 24 * 60 * 60),
        ),
    ] {
        let dir = base.join(id);
        std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        std::fs::write(dir.join("output.log"), "partial\n").unwrap();
        std::fs::write(
            dir.join("meta.json"),
            json!({"id": id, "cwd": "", "state": state, "started": now - 8 * 24 * 60 * 60,
                "finished": finished, "exit_code": null, "error": null,
                "socket": scratch.dir.join("missing.sock")})
            .to_string(),
        )
        .unwrap();
    }
    let incomplete = base.join("cccccccccccccccccccccccccccccccc");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&incomplete)
        .unwrap();
    let mut client = Client::start(&scratch, &["--allow-jobs"]);
    client.initialize();
    let (listed, error) = client.call("list_jobs", json!({}));
    assert!(!error, "{listed:?}");
    let listed: Value = serde_json::from_str(&listed[0]).unwrap();
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert_eq!(listed[0]["state"], "interrupted");
    assert!(!base.join("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb").exists());
    client.close();
}

#[test]
fn job_output_is_capped_and_reports_truncation() {
    let scratch = Scratch::new("job-cap");
    let mut client = Client::start(&scratch, &["--allow-jobs"]);
    client.initialize();
    let (started, error) = client.call(
        "start_job",
        json!({"cwd": "", "argv": ["/bin/sh", "-c", "dd if=/dev/zero bs=1048576 count=17 2>/dev/null"]}),
    );
    assert!(!error, "{started:?}");
    let id = serde_json::from_str::<Value>(&started[0]).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let (read, error) = client.call("read_job", json!({"id": id, "offset": 0, "limit": 10}));
        assert!(!error, "{read:?}");
        let read: Value = serde_json::from_str(&read[0]).unwrap();
        if read["state"] == "exited" {
            assert_eq!(read["truncated"], true);
            assert_eq!(read["base_offset"], 8388608);
            assert_eq!(read["gap"], 8388608);
            assert_eq!(read["next_offset"], 8388618);
            assert_eq!(read["output"].as_str().unwrap().len(), 10);
            let (last, error) = client.call(
                "read_job",
                json!({"id": id, "offset": 17825782, "limit": 10}),
            );
            assert!(!error, "{last:?}");
            let last: Value = serde_json::from_str(&last[0]).unwrap();
            assert_eq!(last["next_offset"], 17825792);
            assert_eq!(last["gap"], 0);
            assert_eq!(last["eof"], true);
            break;
        }
        assert!(Instant::now() < deadline, "job did not exit: {read}");
        std::thread::sleep(Duration::from_millis(50));
    }
    client.close();
}

#[test]
fn job_read_keeps_multibyte_characters_whole_at_small_page_limits() {
    let scratch = Scratch::new("job-utf8");
    let mut client = Client::start(&scratch, &["--allow-jobs"]);
    client.initialize();
    let (started, error) = client.call(
        "start_job",
        json!({"cwd": "", "argv": ["/bin/sh", "-c", "printf '€Z'"]}),
    );
    assert!(!error, "{started:?}");
    let id = serde_json::from_str::<Value>(&started[0]).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let (first, error) = client.call("read_job", json!({"id": id, "offset": 0, "limit": 1}));
        assert!(!error, "{first:?}");
        let first: Value = serde_json::from_str(&first[0]).unwrap();
        if first["state"] == "exited" {
            assert_eq!(first["output"], "€");
            assert_eq!(first["next_offset"], 3);
            let (rest, error) = client.call("read_job", json!({"id": id, "offset": 3, "limit": 1}));
            assert!(!error, "{rest:?}");
            let rest: Value = serde_json::from_str(&rest[0]).unwrap();
            assert_eq!(rest["output"], "Z");
            assert_eq!(rest["next_offset"], 4);
            break;
        }
        assert!(Instant::now() < deadline, "job did not exit: {first}");
        std::thread::sleep(Duration::from_millis(20));
    }
    client.close();
}

#[test]
fn jobs_require_opt_in_and_refuse_outside_cwd() {
    let scratch = Scratch::new("job-gates");
    let mut plain = Client::start(&scratch, &[]);
    plain.initialize();
    assert!(!names(&plain.ask("tools/list", json!({}))).contains(&"start_job".into()));
    assert!(!names(&plain.ask("tools/list", json!({}))).contains(&"start_terminal".into()));
    plain.close();

    let mut limited = Client::start(&scratch, &["--allow-jobs", "--read-only"]);
    limited.initialize();
    let tools = names(&limited.ask("tools/list", json!({})));
    assert!(tools.contains(&"list_jobs".into()));
    assert!(tools.contains(&"read_job".into()));
    assert!(tools.contains(&"list_terminals".into()));
    assert!(tools.contains(&"read_terminal".into()));
    assert!(!tools.contains(&"start_job".into()));
    assert!(!tools.contains(&"stop_job".into()));
    assert!(!tools.contains(&"start_terminal".into()));
    assert!(!tools.contains(&"send_terminal".into()));
    assert!(!tools.contains(&"stop_terminal".into()));
    limited.close();

    let mut allowed = Client::start(&scratch, &["--allow-jobs"]);
    allowed.initialize();
    // `--read-only` keeps exactly the tools that say they only read.
    let all = allowed.ask("tools/list", json!({}));
    let mut reading: Vec<String> = all["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| t["annotations"]["readOnlyHint"] == true)
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect();
    reading.sort();
    assert_eq!(reading, tools);
    let (_, error) = allowed.call("start_job", json!({"cwd": "link", "argv": ["/bin/true"]}));
    assert!(error);
    let (_, error) = allowed.call("start_job", json!({"cwd": "", "argv": []}));
    assert!(error);
    allowed.close();
}

fn names(list: &Value) -> Vec<String> {
    let mut names: Vec<String> = list["result"]["tools"]
        .as_array()
        .unwrap_or_else(|| panic!("no tools: {list}"))
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect();
    names.sort();
    names
}

const READ_TOOLS: [&str; 11] = [
    "explore",
    "list_backlinks",
    "list_dir",
    "list_tags",
    "missing_notes",
    "pdf_annotations",
    "read_note",
    "recent_changes",
    "render_diagram",
    "resolve_link",
    "search_notes",
];

#[test]
fn mcp_answers_after_initialize_and_holds_to_the_vault() {
    let scratch = Scratch::new("init");
    let mut c = Client::start(&scratch, &[]);
    let init = c.initialize();
    assert_eq!(init["result"]["protocolVersion"], "2025-11-25", "{init}");

    let tools = names(&c.ask("tools/list", json!({})));
    for tool in READ_TOOLS {
        assert!(
            tools.contains(&tool.to_string()),
            "{tool} missing: {tools:?}"
        );
    }

    // The symlinked note says kumquat too, and is no part of the vault an agent is shown.
    let (hits, error) = c.call("search_notes", json!({"query": "kumquat"}));
    assert!(!error, "{hits:?}");
    let hits: Value = serde_json::from_str(&hits[0]).unwrap();
    assert_eq!(hits.as_array().unwrap().len(), 1, "{hits}");
    assert_eq!(hits[0]["path"], "a.md");
    assert_eq!(hits[0]["line"], 4);
    // The shorter symlinked note ranks first; the limit counts only what is shown.
    let (hits, _) = c.call("search_notes", json!({"query": "kumquat", "limit": 1}));
    assert!(hits[0].contains(r#""path":"a.md""#), "{hits:?}");
    // A qualifier alone lists its files with no place in them, and one it cannot read says why.
    let (hits, error) = c.call("search_notes", json!({"query": "#tag"}));
    assert!(!error, "{hits:?}");
    let hits: Value = serde_json::from_str(&hits[0]).unwrap();
    assert_eq!(hits.as_array().unwrap().len(), 1, "{hits}");
    assert_eq!(
        (&hits[0]["path"], &hits[0]["line"]),
        (&json!("b.md"), &Value::Null)
    );
    assert_eq!(hits[0]["snippet"], "");
    let (said, error) = c.call("search_notes", json!({"query": "kind:pfd"}));
    assert!(error && said[0].contains("is not a kind"), "{said:?}");

    let (read, error) = c.call("read_note", json!({"path": "a.md", "heading": "part"}));
    assert!(!error, "{read:?}");
    let head: Value = serde_json::from_str(&read[0]).unwrap();
    assert!(head["etag"].is_string(), "{head}");
    assert_eq!(read[1], "body about kumquat [[b]]\n");

    for path in ["../a.md", "link/secret.md", "/etc/passwd", ".git/config"] {
        let (said, error) = c.call("read_note", json!({"path": path}));
        assert!(error, "{path} was read: {said:?}");
    }

    let (link, _) = c.call("resolve_link", json!({"target": "[[a#Part|here]]"}));
    assert_eq!(link[0], r#"{"line":3,"path":"a.md"}"#);
    c.close();
}

/// The 2026-07-28 lifecycle has no `initialize`: every request says its version and the client's
/// capabilities in its `_meta`.
#[test]
fn mcp_answers_a_client_that_never_initializes() {
    let scratch = Scratch::new("stateless");
    let mut c = Client::start(&scratch, &[]);
    let meta = json!({"io.modelcontextprotocol/protocolVersion": "2026-07-28",
                      "io.modelcontextprotocol/clientCapabilities": {}});
    let list = c.ask("tools/list", json!({"_meta": meta}));
    let tools = names(&list);
    for tool in READ_TOOLS {
        assert!(
            tools.contains(&tool.to_string()),
            "{tool} missing: {tools:?}"
        );
    }
    let read = c.ask(
        "tools/call",
        json!({"name": "read_note", "arguments": {"path": "b.md"}, "_meta": meta}),
    );
    assert_eq!(read["result"]["content"][1]["text"], scratch.read("b.md"));
    c.close();
}

/// Writes reject stale etags and external symlink targets; overwrites require an etag.
#[test]
fn mcp_writes_only_over_what_it_read() {
    let scratch = Scratch::new("write");
    let mut c = Client::start(&scratch, &[]);
    c.initialize();
    assert_eq!(names(&c.ask("tools/list", json!({}))).len(), 14);

    let (read, _) = c.call("read_note", json!({"path": "a.md"}));
    let etag = serde_json::from_str::<Value>(&read[0]).unwrap()["etag"].clone();
    let patch = json!({"path": "a.md", "heading": "Part", "mode": "replace",
                       "content": "new body", "etag": etag});
    // Once the index is up, a write is in it by the time the call answers.
    c.call("search_notes", json!({"query": "kumquat"}));
    let (said, error) = c.call("patch_note", patch.clone());
    assert!(!error, "{said:?}");
    let patched = "# Title\nintro\n## Part\nnew body\n";
    assert_eq!(scratch.read("a.md"), patched);
    let (hits, _) = c.call("search_notes", json!({"query": "new body"}));
    assert!(hits[0].contains(r#""path":"a.md""#), "{hits:?}");
    let (said, error) = c.call("patch_note", patch);
    assert!(error && said[0].contains("changed since"), "{said:?}");
    assert_eq!(scratch.read("a.md"), patched);

    let (said, error) = c.call(
        "write_note",
        json!({"path": "new/n.md", "content": "fresh\n"}),
    );
    assert!(!error && said[0].contains(r#""created":true"#), "{said:?}");
    assert_eq!(scratch.read("new/n.md"), "fresh\n");
    let (said, error) = c.call("write_note", json!({"path": "a.md", "content": "gone\n"}));
    assert!(
        error,
        "an existing note was overwritten without its etag: {said:?}"
    );
    let (_, error) = c.call("write_note", json!({"path": "link/x.md", "content": "x"}));
    assert!(error && !scratch.exists("outside/x.md"));

    let (said, error) = c.call(
        "create_note_from_template",
        json!({"template": "Templates/Day.md"}),
    );
    assert!(!error, "{said:?}");
    assert_eq!(said[0], r#"{"created":true,"path":"Days/Day.md"}"#);
    assert_eq!(scratch.read("Days/Day.md"), "# Made\n");
    c.close();
}

/// No alias reaches into `.git`: a symlink to the folder, to a file in it or to a file not there
/// yet is refused for reads, for writes over what is there and for new files, as the plain path
/// is, and nothing in it is listed.
#[test]
fn mcp_keeps_out_of_git_through_any_alias() {
    let scratch = Scratch::new("git");
    let vault = scratch.dir.join("vault");
    std::fs::create_dir_all(vault.join(".git/hooks")).unwrap();
    let config = "[core]\n\tbare = false\n# quince\n";
    std::fs::write(vault.join(".git/config"), config).unwrap();
    let link = |target: &str, name: &str| {
        std::os::unix::fs::symlink(vault.join(target), vault.join(name)).unwrap()
    };
    link(".git", "g");
    link(".git/config", "cfg");
    link(".git/hooks/post-commit", "hook");
    let mut c = Client::start(&scratch, &[]);
    c.initialize();

    for path in ["g/config", "cfg"] {
        let (said, error) = c.call("read_note", json!({"path": path}));
        assert!(error, "{path} was read: {said:?}");
        let patch = json!({"path": path, "mode": "append", "content": "x"});
        let (said, error) = c.call("patch_note", patch);
        assert!(error, "{path} was patched: {said:?}");
        // The etag the file has, so that only the path stands between the write and the file.
        let m = std::fs::metadata(vault.join(".git/config")).unwrap();
        let mtime_ns = m.mtime() * 1_000_000_000 + m.mtime_nsec();
        let etag = format!("{mtime_ns}-{}-{}", m.size(), m.ino());
        let write = json!({"path": path, "content": "x", "etag": etag});
        let (said, error) = c.call("write_note", write);
        assert!(error, "{path} was written: {said:?}");
    }
    assert_eq!(scratch.read(".git/config"), config);
    for (path, lands) in [
        ("g/new.md", ".git/new.md"),
        ("hook", ".git/hooks/post-commit"),
    ] {
        let (said, error) = c.call("write_note", json!({"path": path, "content": "x"}));
        assert!(error, "{path} was made: {said:?}");
        assert!(!vault.join(lands).exists(), "{lands} was made");
    }

    let (said, _) = c.call("search_notes", json!({"query": "quince"}));
    assert_eq!(said[0], "[]");
    let (said, _) = c.call("list_dir", json!({}));
    for path in ["g", "cfg"] {
        let row = format!(r#""path":"{path}""#);
        assert!(!said[0].contains(&row), "{path} was listed: {said:?}");
    }
    c.close();
}

/// A tag that only a file a symlink brings in from outside carries is not listed, and one it
/// shares with the vault counts the vault's uses alone, every use once.
#[test]
fn list_tags_counts_only_the_files_it_shows() {
    let scratch = Scratch::new("tags");
    let write = |rel: &str, text: &str| std::fs::write(scratch.dir.join(rel), text).unwrap();
    write("vault/c.md", "#shared and #shared again\n");
    write("outside/tagged.md", "#outsider #shared\n");
    let mut c = Client::start(&scratch, &[]);
    c.initialize();

    let (said, error) = c.call("list_tags", json!({}));
    assert!(!error, "{said:?}");
    assert_eq!(
        said[0],
        r#"[{"count":2,"tag":"shared"},{"count":1,"tag":"tag"}]"#
    );
    let (said, _) = c.call("list_tags", json!({"tag": "outsider"}));
    assert_eq!(said[0], "[]");
    c.close();
}

/// What a file a symlink brings in from outside writes is in no list or count: its highlights,
/// the notes it alone links to, its links in, its declarations and its templates; and a link
/// to it leads nowhere.
#[test]
fn mcp_counts_and_quotes_only_the_files_it_shows() {
    let scratch = Scratch::new("counts");
    let write = |rel: &str, text: &str| std::fs::write(scratch.dir.join(rel), text).unwrap();
    write("vault/p.pdf", "%PDF-1.4\n%%EOF\n");
    write(
        "vault/z.md",
        "[[p.pdf#page=2&selection=0,0,0,4|mine]]\n[[Later]]\n",
    );
    write(
        "outside/hl.md",
        "[[p.pdf#page=1&selection=0,0,0,5|secret quote]]\n[[Hidden]]\n[[a]]\n",
    );
    write("vault/y.md", "[[secret]]\n");
    write("vault/lib.rs", "fn tally() -> u8 {\n    1\n}\n");
    write("outside/ext.rs", "fn tally() -> u8 {\n    2\n}\n");
    write("vault/Templates/Plain.md", "# Plain\n");
    write("outside/tpl.md", "# Ext\n");
    std::os::unix::fs::symlink(
        scratch.dir.join("outside/tpl.md"),
        scratch.dir.join("vault/Templates/Ext.md"),
    )
    .unwrap();
    let mut c = Client::start(&scratch, &[]);
    c.initialize();

    // The external highlight sorts first, and its quote stays with it.
    let (said, _) = c.call("pdf_annotations", json!({"path": "p.pdf"}));
    assert_eq!(
        said[0],
        r#"[{"line":1,"note":"z.md","page":2,"quote":"mine"}]"#
    );
    // `Hidden` sorts first too, and the one listed is the only one there is.
    let (said, _) = c.call("missing_notes", json!({"limit": 1}));
    assert_eq!(
        said,
        [r#"[{"linked_from":[{"line":2,"path":"z.md"}],"path":"Later.md"}]"#]
    );
    let (said, _) = c.call("explore", json!({"query": "a.md"}));
    assert!(
        said[0].contains("Backlinks:\n  `b.md`:2  see [[a#Part]]\n```"),
        "{}",
        said[0]
    );
    let (said, _) = c.call("explore", json!({"query": "y.md"}));
    assert!(
        said[0].contains("Links out:\n  1 → secret (missing)\n"),
        "{}",
        said[0]
    );
    let (said, _) = c.call("explore", json!({"query": "tally"}));
    assert!(said[0].contains("- `tally` fn (lib.rs:1)"), "{}", said[0]);
    assert!(!said[0].contains("declarations share"), "{}", said[0]);
    let (said, error) = c.call(
        "create_note_from_template",
        json!({"template": "Templates/Plain.md"}),
    );
    assert!(error && said[0].contains("Templates/Plain.md"), "{said:?}");
    assert!(!said[0].contains("Ext.md"), "{said:?}");
    c.close();
}

/// A search's qualifiers count no link a file from outside writes: `linked-from:` it leads
/// nowhere, its highlights mark no PDF, and either left out with a `-` leaves nothing out.
#[test]
fn search_qualifiers_read_only_the_links_of_files_it_shows() {
    let scratch = Scratch::new("qualifiers");
    let write = |rel: &str, text: &str| std::fs::write(scratch.dir.join(rel), text).unwrap();
    write("vault/p.pdf", "%PDF-1.4\n%%EOF\n");
    write("vault/q.pdf", "%PDF-1.4\n%%EOF\n");
    write("vault/z.md", "[[q.pdf#page=1&selection=0,0,0,4|mine]]\n");
    write(
        "outside/hl.md",
        "[[a]]\n[[p.pdf#page=1&selection=0,0,0,6|theirs]]\n",
    );
    let mut c = Client::start(&scratch, &[]);
    c.initialize();
    let mut paths = |query: &str| {
        let (said, error) = c.call("search_notes", json!({"query": query}));
        assert!(!error, "{query}: {said:?}");
        let rows: Value = serde_json::from_str(&said[0]).unwrap();
        let mut paths: Vec<String> = rows
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["path"].as_str().unwrap().to_string())
            .collect();
        paths.sort();
        paths
    };

    assert_eq!(paths("linked-from:a"), ["b.md"]);
    assert!(paths("linked-from:hl").is_empty());
    assert_eq!(
        paths("kind:note -linked-from:hl"),
        ["Templates/Day.md", "a.md", "b.md", "z.md"]
    );
    assert_eq!(paths("has:highlights"), ["q.pdf", "z.md"]);
    assert_eq!(paths("kind:pdf -has:highlights"), ["p.pdf"]);
    c.close();
}

/// Explore ranks linked notes, returns whole cards for explicit paths, and respects its budget.
#[test]
fn explore_ranks_by_links_and_answers_a_path_with_its_card() {
    let scratch = Scratch::new("explore");
    let write = |rel: &str, text: &str| std::fs::write(scratch.dir.join("vault").join(rel), text);
    write("plain.md", "quince\n").unwrap();
    write("x.md", "quince [[linked]]\n").unwrap();
    write("y.md", "quince [[linked]]\n").unwrap();
    let long = "a longer note that says more about other things than fruit ".repeat(4);
    write("linked.md", &format!("{long}quince\n")).unwrap();
    let big: String = (1..=500).map(|n| format!("quince line {n}\n")).collect();
    write("big.md", &big).unwrap();
    let mut c = Client::start(&scratch, &[]);
    c.initialize();

    let (said, error) = c.call("explore", json!({"query": "quince"}));
    assert!(!error, "{said:?}");
    let at = |rel: &str| said[0].find(&format!("### `{rel}`"));
    assert!(
        at("linked.md").unwrap() < at("plain.md").unwrap(),
        "{}",
        said[0]
    );

    let (said, _) = c.call("explore", json!({"query": "a.md"}));
    let card = &said[0];
    for row in [
        "### `a.md` — Title (4 lines)",
        "Outline:\n  1  # Title\n  3  ## Part\n",
        "Links out:\n  4 → `b.md`\n",
        "Backlinks:\n  `b.md`:2  see [[a#Part]]\n",
        "1\t# Title\n2\tintro\n3\t## Part\n4\tbody about kumquat [[b]]\n",
    ] {
        assert!(card.contains(row), "{row:?} not in {card}");
    }

    let (said, _) = c.call("explore", json!({"query": "big.md", "max_chars": 4000}));
    assert!(said[0].len() <= 4000, "{} chars", said[0].len());
    assert!(said[0].contains("(cut: read_note `big.md`"), "{}", said[0]);
    c.close();
}

#[test]
fn explore_notebook_lines_match_searchable_cell_sources() {
    let scratch = Scratch::new("notebook-explore");
    std::fs::write(
        scratch.dir.join("vault/analysis.ipynb"),
        r#"{"nbformat":4,"cells":[{"cell_type":"markdown","source":["alpha\n"]},{"cell_type":"code","source":["needle line\n"],"outputs":[{"text":"hidden output"}]}],"metadata":{"name":"hidden metadata"}}"#,
    )
    .unwrap();
    let mut c = Client::start(&scratch, &[]);
    c.initialize();

    let (hits, error) = c.call("search_notes", json!({"query": "needle"}));
    assert!(!error, "{hits:?}");
    let hits: Value = serde_json::from_str(&hits[0]).unwrap();
    assert_eq!(hits[0]["path"], "analysis.ipynb");
    assert_eq!(hits[0]["line"], 3);

    for query in ["needle", "analysis.ipynb"] {
        let (said, error) = c.call("explore", json!({"query": query}));
        assert!(!error, "{said:?}");
        assert!(said[0].contains("3\tneedle line"), "{}", said[0]);
        assert!(!said[0].contains("hidden output"), "{}", said[0]);
        assert!(!said[0].contains("hidden metadata"), "{}", said[0]);
    }
    for args in [
        json!({"path": "analysis.ipynb"}),
        json!({"path": "analysis.ipynb", "view": "sources"}),
    ] {
        let (source, error) = c.call("read_note", args);
        assert!(!error, "{source:?}");
        let head: Value = serde_json::from_str(&source[0]).unwrap();
        assert_eq!(head["view"], "sources");
        assert!(head.get("etag").is_none(), "{head}");
        assert_eq!(source[1], "alpha\n\nneedle line\n");
        let (said, error) = c.call(
            "write_note",
            json!({"path": "analysis.ipynb", "content": source[1]}),
        );
        assert!(error && said[0].contains("pass the etag"), "{said:?}");
    }
    let (raw, error) = c.call(
        "read_note",
        json!({"path": "analysis.ipynb", "view": "raw"}),
    );
    assert!(!error, "{raw:?}");
    let head: Value = serde_json::from_str(&raw[0]).unwrap();
    assert!(head["etag"].is_string());
    assert!(raw[1].contains("hidden output"), "{}", raw[1]);
    let (_, error) = c.call(
        "write_note",
        json!({"path": "analysis.ipynb", "content": raw[1], "etag": head["etag"]}),
    );
    assert!(!error);
    c.close();
}

/// An org file's outline, heading sections and anchors are read as org writes them.
#[test]
fn org_headings_are_outlined_read_and_resolved() {
    let scratch = Scratch::new("org");
    std::fs::write(
        scratch.dir.join("vault/plan.org"),
        "#+TITLE: Plan\n* TODO Goals :work:\ngoal\n** Sub\nsub\n* Later\nlater\n",
    )
    .unwrap();
    let mut c = Client::start(&scratch, &[]);
    c.initialize();

    let (read, error) = c.call("read_note", json!({"path": "plan.org", "heading": "goals"}));
    assert!(!error, "{read:?}");
    assert_eq!(read[1], "goal\n** Sub\nsub\n");
    let (link, _) = c.call("resolve_link", json!({"target": "plan.org#Later"}));
    assert_eq!(link[0], r#"{"line":6,"path":"plan.org"}"#);
    let (said, _) = c.call("list_dir", json!({}));
    let rows: Value = serde_json::from_str(&said[0]).unwrap();
    let plan = rows
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["path"] == "plan.org");
    assert_eq!(plan.unwrap()["title"], "Plan", "{rows}");
    let (said, _) = c.call("explore", json!({"query": "plan.org"}));
    let card = &said[0];
    for row in [
        "### `plan.org` — Plan (7 lines)",
        "Tags: #work\n",
        "Outline:\n  2  * Goals\n  4  ** Sub\n  6  * Later\n",
        "```org\n",
    ] {
        assert!(card.contains(row), "{row:?} not in {card}");
    }
    c.close();
}

/// Explore shows named declarations, callers, callees, test reachability, paths, and file outlines.
/// By name a call is one in the declaration's language, a variable of its name none, and a type
/// is referenced and implemented.
#[test]
fn explore_follows_code_by_name() {
    let scratch = Scratch::new("code");
    let write = |rel: &str, text: &str| std::fs::write(scratch.dir.join("vault").join(rel), text);
    write(
        "lib.rs",
        "pub struct Index;\n\nimpl Index {\n    /// Finds the links.\n    pub fn backlinks(&self) -> \
         usize {\n        helper()\n    }\n}\n\nfn helper() -> usize {\n    1\n}\n\n\
         #[cfg(test)]\nmod tests {\n    #[test]\n    fn counts() {\n        \
         assert_eq!(super::Index.backlinks(), 1);\n    }\n}\n",
    )
    .unwrap();
    write(
        "use.rs",
        "fn caller(ix: &Index) -> usize {\n    ix.backlinks()\n}\n\nfn other() -> usize {\n    \
         let helper = 2;\n    helper\n}\n\npub trait Counts {}\nimpl Counts for Index {}\n",
    )
    .unwrap();
    write("Use.kt", "fun use(): Int = helper()\n").unwrap();
    let mut c = Client::start(&scratch, &[]);
    c.initialize();

    let (said, error) = c.call("explore", json!({"query": "Index::backlinks helper"}));
    assert!(!error, "{said:?}");
    for row in [
        "- `Index::backlinks` method (lib.rs:5) — 2 calls in 2 files; tested by `counts` \
         (lib.rs)\n  lib.rs:18 (counts) assert_eq!(super::Index.backlinks(), 1);\n  use.rs:2 \
         (caller) ix.backlinks()\n  calls `helper`\n",
        "- `helper` fn (lib.rs:10) — 1 call; tested via `backlinks` (lib.rs)\n  lib.rs:6 \
         (Index::backlinks) helper()\n",
        "**Call paths**\n- `Index::backlinks` → `helper`",
        "4\t    /// Finds the links.\n5\t    pub fn backlinks(&self) -> usize {",
    ] {
        assert!(said[0].contains(row), "{row:?} not in {}", said[0]);
    }

    let (said, _) = c.call("explore", json!({"query": "Counts"}));
    let row = "- `Counts` trait (use.rs:10) — no references found; no tests found within 3 caller \
               hops\n  subtypes `Index` (use.rs:11)\n";
    assert!(said[0].contains(row), "{}", said[0]);
    let (said, _) = c.call("explore", json!({"query": "Index::nothing"}));
    assert!(
        said[0].contains("Nothing is declared as `Index::nothing`."),
        "{}",
        said[0]
    );

    let (said, _) = c.call("explore", json!({"query": "lib.rs"}));
    assert!(
        said[0].contains(
            "Outline:\n  1  struct Index\n  5  method Index::backlinks\n  10  fn helper\n  \
             15  mod tests\n  17  fn counts\n"
        ),
        "{}",
        said[0]
    );
    c.close();
}

/// Use `build-aux/fake-lsp.py` to test precise language-server callers and a trait's
/// implementations, and fallback when a server is unavailable, still loading or answers nothing.
#[test]
fn explore_asks_the_language_server_when_precise() {
    let scratch = Scratch::new("precise");
    let write = |rel: &str, text: &str| std::fs::write(scratch.dir.join(rel), text).unwrap();
    write(
        "vault/lib.rs",
        "pub struct Index;\n\nimpl Index {\n    pub fn backlinks(&self) -> usize {\n        \
         helper()\n    }\n}\n\nfn helper() -> usize {\n    1\n}\n\n#[cfg(test)]\nmod tests {\n    \
         #[test]\n    fn counts() {\n        assert_eq!(super::Index.backlinks(), 1);\n    }\n}\n",
    );
    write(
        "vault/other.rs",
        "pub struct Other;\n\nimpl Other {\n    pub fn backlinks(&self) -> usize {\n        0\n    \
         }\n}\n\nfn caller(o: &Other) -> usize {\n    o.backlinks()\n}\n",
    );
    write(
        "vault/tool.py",
        "def tally():\n    return 0\n\ndef use():\n    return tally()\n",
    );
    write(
        "vault/shape.rs",
        "pub trait Shape {}\n\npub struct Circle;\n\nimpl Shape for Circle {}\n\n\
         pub trait Round: Shape {}\n\npub trait Area {}\n\nimpl Area for Circle {}\n",
    );
    // 0-based lines: `backlinks` is called by `counts` and calls `helper`; `Shape` is implemented
    // for `Circle`, and the server says nothing implements `Area`.
    write(
        "calls.json",
        r#"{"lib.rs:3": {"incoming": [["lib.rs", 15, "counts", [16]]],
                         "outgoing": [["lib.rs", 8, "helper", [4]]]},
            "lib.rs:8": {"incoming": [["lib.rs", 3, "backlinks", [4]]]},
            "lib.rs:15": {"outgoing": [["lib.rs", 3, "backlinks", [16]]]},
            "shape.rs:0": {"implementations": [["shape.rs", 4, "Circle"]]},
            "shape.rs:8": {"implementations": []}}"#,
    );
    let fake = concat!(env!("CARGO_MANIFEST_DIR"), "/../../build-aux/fake-lsp.py");
    let calls = scratch.dir.join("calls.json");
    std::fs::create_dir_all(scratch.dir.join("config/accent")).unwrap();
    // Keyed by the canonical root, as `config::vault_key` keys it: macOS's temp dir is under the
    // `/var -> /private/var` link.
    write(
        "config/accent/config.toml",
        &format!(
            "[vaults.{:?}.lsp.servers]\nrust = [\"python3\", {fake:?}, \"--calls\", {:?}, \
             \"--loading\", \"2\"]\npython3 = [\"accent-no-such-server\"]\n",
            scratch.dir.join("vault").canonicalize().unwrap(),
            calls,
        ),
    );
    let mut c = Client::start(&scratch, &[]);
    c.initialize();

    let query = "Index::backlinks helper";
    let (said, _) = c.call("explore", json!({"query": query}));
    let by_name = "- `Index::backlinks` method (lib.rs:4) — 2 calls in 2 files; tested by \
                   `counts` (lib.rs); 2 declarations share this name";
    assert!(said[0].contains(by_name), "{}", said[0]);

    let (said, error) = c.call("explore", json!({"query": query, "precise": true}));
    assert!(!error, "{said:?}");
    for row in [
        "**Blast radius** (precise: by the language servers' call hierarchy)\n",
        "- `Index::backlinks` method (lib.rs:4) — 1 call; tested by `counts` (lib.rs)\n  \
         lib.rs:17 (counts) assert_eq!(super::Index.backlinks(), 1);\n  calls `helper`\n",
        "- `helper` fn (lib.rs:9) — 1 call; tested via `backlinks` (lib.rs)\n  lib.rs:5 \
         (Index::backlinks) helper()\n",
        "**Call paths**\n- `Index::backlinks` → `helper`",
    ] {
        assert!(said[0].contains(row), "{row:?} not in {}", said[0]);
    }

    // By name a trait's subtypes are its subtraits too; the server's are its `impl` blocks, and
    // where it answers nothing the scanner's rows stand, said to be by name.
    let (said, _) = c.call("explore", json!({"query": "Shape"}));
    let row = "  subtypes `Circle` (shape.rs:5), `Round` (shape.rs:7)\n";
    assert!(said[0].contains(row), "{row:?} not in {}", said[0]);
    let (said, _) = c.call("explore", json!({"query": "Shape Area", "precise": true}));
    for row in [
        "  subtypes `Circle` (shape.rs:5)\n",
        "  subtypes `Circle` (shape.rs:11); by name\n",
    ] {
        assert!(said[0].contains(row), "{row:?} not in {}", said[0]);
    }

    let (said, _) = c.call("explore", json!({"query": "tally", "precise": true}));
    for row in [
        "precise: accent-no-such-server is not installed, name-based callers shown\n",
        "- `tally` fn (tool.py:1) — 1 call; no tests found within 3 caller hops; by name",
    ] {
        assert!(said[0].contains(row), "{row:?} not in {}", said[0]);
    }
    c.close();
}

/// List folders, recently changed files, and unresolved links.
#[test]
fn mcp_lists_folders_recent_files_and_missing_notes() {
    let scratch = Scratch::new("lists");
    std::fs::write(
        scratch.dir.join("vault/c.md"),
        "[[Later]]\nand [[Later#Part]]\n",
    )
    .unwrap();
    // The symlinked note is the newest, which `recent_changes` must skip and still fill its limit.
    std::fs::File::options()
        .write(true)
        .open(scratch.dir.join("outside/secret.md"))
        .unwrap()
        .set_modified(std::time::SystemTime::now() + Duration::from_secs(60))
        .unwrap();
    let mut c = Client::start(&scratch, &[]);
    c.initialize();

    let (said, error) = c.call("list_dir", json!({}));
    assert!(!error, "{said:?}");
    let rows: Value = serde_json::from_str(&said[0]).unwrap();
    let paths: Vec<&str> = rows
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["path"].as_str().unwrap())
        .collect();
    // Folders first, and nothing a symlink brings in from outside.
    assert_eq!(paths, ["Templates", "a.md", "b.md", "c.md"], "{rows}");
    assert_eq!(rows[1]["kind"], "note");
    assert_eq!(rows[1]["title"], "Title");
    assert!(
        rows[1]["modified"].as_str().unwrap().ends_with('Z'),
        "{rows}"
    );
    let (said, error) = c.call("list_dir", json!({"path": "link"}));
    assert!(error, "a folder outside the vault was listed: {said:?}");

    let (said, _) = c.call("recent_changes", json!({"limit": 2}));
    let rows: Value = serde_json::from_str(&said[0]).unwrap();
    assert_eq!(rows.as_array().unwrap().len(), 2, "{rows}");

    let (said, _) = c.call("missing_notes", json!({}));
    assert_eq!(
        said[0],
        r#"[{"linked_from":[{"line":1,"path":"c.md"},{"line":2,"path":"c.md"}],"path":"Later.md"}]"#
    );
    c.close();
}

/// A page is drawn by the app beside `accent-cli`; with no display, or no app, the tool says that
/// rather than hanging, and a page or file it cannot be is refused before anything is started.
#[test]
fn render_diagram_says_why_it_cannot_draw() {
    let scratch = Scratch::new("render");
    let diagram = r#"<mxfile><diagram name="One" id="1"><mxGraphModel><root><mxCell id="0"/>
        </root></mxGraphModel></diagram><diagram id="2"><mxGraphModel><root><mxCell id="0"/>
        </root></mxGraphModel></diagram></mxfile>"#;
    std::fs::write(scratch.dir.join("vault/flow.drawio"), diagram).unwrap();
    let mut c = Client::start(&scratch, &["--read-only"]);
    c.initialize();
    let (said, error) = c.call("render_diagram", json!({"path": "a.md"}));
    assert!(
        error && said[0].contains("not a draw.io diagram"),
        "{said:?}"
    );
    let (said, error) = c.call(
        "render_diagram",
        json!({"path": "flow.drawio", "page": "Two"}),
    );
    assert!(error && said[0].contains(r#""One", "Page 2""#), "{said:?}");
    // Pages count from 1, as the page list numbers them.
    for page in [0, 3] {
        let (said, error) = c.call(
            "render_diagram",
            json!({"path": "flow.drawio", "page": page}),
        );
        assert!(
            error && said[0].contains(&format!("no page {page}")),
            "{said:?}"
        );
    }
    let started = Instant::now();
    let (said, error) = c.call(
        "render_diagram",
        json!({"path": "flow.drawio", "page": "Page 2"}),
    );
    assert!(error && said[0].contains("accent app"), "{said:?}");
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "{:?}",
        started.elapsed()
    );
    c.close();
}

#[test]
fn read_only_leaves_the_writing_tools_out() {
    let scratch = Scratch::new("read-only");
    let mut c = Client::start(&scratch, &["--read-only"]);
    c.initialize();
    assert_eq!(names(&c.ask("tools/list", json!({}))), READ_TOOLS);
    c.close();
}

/// A one-line Helvetica page per entry, as `accent_core::pdf_text`'s tests write theirs.
fn text_pdf(pages: &[&str]) -> Vec<u8> {
    let n = pages.len();
    let kids: Vec<String> = (0..n).map(|i| format!("{} 0 R", 4 + 2 * i)).collect();
    let mut objs = vec![
        "<</Type/Catalog/Pages 2 0 R>>".to_string(),
        format!("<</Type/Pages/Kids[{}]/Count {n}>>", kids.join(" ")),
        "<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>".to_string(),
    ];
    for (i, text) in pages.iter().enumerate() {
        let content = format!("BT /F1 12 Tf 20 60 Td ({text}) Tj ET");
        objs.push(format!(
            "<</Type/Page/Parent 2 0 R/MediaBox[0 0 300 100]\
             /Resources<</Font<</F1 3 0 R>>>>/Contents {} 0 R>>",
            5 + 2 * i
        ));
        objs.push(format!(
            "<</Length {}>>stream\n{content}\nendstream",
            content.len()
        ));
    }
    let mut out = String::from("%PDF-1.4\n");
    let mut offsets = Vec::new();
    for (i, o) in objs.iter().enumerate() {
        offsets.push(out.len());
        out.push_str(&format!("{} 0 obj\n{o}\nendobj\n", i + 1));
    }
    let xref = out.len();
    out.push_str(&format!(
        "xref\n0 {}\n0000000000 65535 f \n",
        objs.len() + 1
    ));
    for off in &offsets {
        out.push_str(&format!("{off:010} 00000 n \n"));
    }
    out.push_str(&format!(
        "trailer\n<</Size {}/Root 1 0 R>>\nstartxref\n{xref}\n%%EOF\n",
        objs.len() + 1
    ));
    out.into_bytes()
}

/// A host's server reads PDFs with `pdftotext` when its `PATH` has one; without, it reads none and
/// leaves them unread, so the next server on a `PATH` that has one does. A read and `explore` give
/// that text by page.
#[test]
fn pdf_pages_are_search_rows_once_pdftotext_is_on_the_path() {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let Some(accent_core::pdf_text::Extractor::Pdftotext(exe)) =
        accent_core::pdf_text::pdftotext_on(&path)
    else {
        return eprintln!("skipping: no pdftotext on PATH");
    };
    let scratch = Scratch::new("pdf-text");
    std::fs::write(
        scratch.dir.join("vault/paper.pdf"),
        text_pdf(&["intro", "the quokka count"]),
    )
    .unwrap();
    let rows = |c: &mut Client| -> Value {
        let (hits, error) = c.call("search_notes", json!({"query": "quokka"}));
        assert!(!error, "{hits:?}");
        serde_json::from_str(&hits[0]).unwrap()
    };

    // No libpdfium either, which a workspace build links into this `accent-cli` too.
    let empty = scratch.dir.join("bin");
    std::fs::create_dir_all(&empty).unwrap();
    let no_pdfium = ("ACCENT_PDFIUM_DIR", empty.as_os_str());
    let mut c = Client::start_with(&scratch, &[], &[("PATH", empty.as_os_str()), no_pdfium]);
    c.initialize();
    // The walk is over once a search answers; give the pass a moment it would have used.
    rows(&mut c);
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(rows(&mut c), json!([]));
    let (read, error) = c.call("read_note", json!({"path": "paper.pdf"}));
    assert!(!error && read[1].contains("no text"), "{read:?}");
    c.close();

    let bin = exe.parent().unwrap().as_os_str();
    let mut c = Client::start_with(&scratch, &[], &[("PATH", bin), no_pdfium]);
    c.initialize();
    let deadline = Instant::now() + Duration::from_secs(20);
    let hits = loop {
        let hits = rows(&mut c);
        if hits.as_array().is_some_and(|a| !a.is_empty()) || Instant::now() > deadline {
            break hits;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    assert_eq!(hits[0]["path"], "paper.pdf", "{hits}");
    assert_eq!(hits[0]["page"], 2, "{hits}");
    assert_eq!(hits[0]["line"], Value::Null, "{hits}");
    assert_eq!(hits[0]["snippet"], "the «quokka» count", "{hits}");

    // Read and explored as its indexed text, each page under its marker.
    let (read, error) = c.call("read_note", json!({"path": "paper.pdf"}));
    assert!(!error, "{read:?}");
    assert_eq!(read[0], r#"{"kind":"pdf","pages":2,"path":"paper.pdf"}"#);
    assert_eq!(
        read[1],
        "--- page 1 ---\nintro\n--- page 2 ---\nthe quokka count\n"
    );
    let (said, error) = c.call("explore", json!({"query": "quokka"}));
    assert!(!error, "{said:?}");
    let card = &said[0];
    assert!(
        card.contains("3\t--- page 2 ---\n4\tthe quokka count\n") && !card.contains("2\tintro"),
        "{card}"
    );
    c.close();
}

/// Scope `scratch`'s vault to `dirs` in its config.toml.
fn scope(scratch: &Scratch, dirs: &str) {
    let root = scratch.dir.join("vault").canonicalize().unwrap();
    std::fs::create_dir_all(scratch.dir.join("config/accent")).unwrap();
    std::fs::write(
        scratch.dir.join("config/accent/config.toml"),
        format!(
            "[vaults.{:?}]\nagent_dirs = {dirs}\n",
            root.to_str().unwrap()
        ),
    )
    .unwrap();
}

/// A tool's answer about `hidden`, with `hidden` written as `as_if`: what a missing path gets.
fn answer_about(c: &mut Client, tool: &str, args: Value, hidden: &str, as_if: &str) -> String {
    let (said, error) = c.call(tool, args);
    format!("{error} {said:?}").replace(hidden, as_if)
}

#[test]
fn a_scope_shows_its_folders_alone_and_hides_the_rest_as_missing() {
    let scratch = Scratch::new("scope");
    let write = |rel: &str, text: &str| {
        let path = scratch.dir.join("vault").join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write(
        "Public/p.md",
        "#pub kumquat [[s]] [[Private/s]] [[Public/Gone]]\n",
    );
    write("Private/s.md", "#secret kumquat [[p]] [[Hidden gone]]\n");
    write("Work/shared/w.md", "kumquat\n");
    write("Work/hidden.md", "kumquat\n");
    write("Templates/Shown.md", "secret template\n");
    std::os::unix::fs::symlink("../Private", scratch.dir.join("vault/Public/alias")).unwrap();
    scope(&scratch, r#"["Public", "Work/shared"]"#);
    let mut c = Client::start(&scratch, &[]);
    let init = c.initialize();
    let said = init["result"]["instructions"].as_str().unwrap();
    assert!(
        said.ends_with(
            "folders of the vault, and anything else is not there for it: Public, Work/shared."
        ),
        "{said}"
    );

    let paths = |said: &[String]| -> Vec<String> {
        let rows: Value = serde_json::from_str(&said[0]).unwrap();
        rows.as_array()
            .unwrap()
            .iter()
            .map(|r| r["path"].as_str().unwrap().to_string())
            .collect()
    };
    let (said, _) = c.call("list_dir", json!({}));
    assert_eq!(paths(&said), ["Public", "Work"]);
    let (said, _) = c.call("list_dir", json!({"path": "Work"}));
    assert_eq!(paths(&said), ["Work/shared"]);
    let (said, _) = c.call(
        "search_notes",
        json!({"query": "kumquat", "include_ignored": true}),
    );
    let mut hits = paths(&said);
    hits.sort();
    assert_eq!(hits, ["Public/p.md", "Work/shared/w.md"]);
    let (said, _) = c.call("list_tags", json!({}));
    assert!(
        said[0].contains("pub") && !said[0].contains("secret"),
        "{said:?}"
    );
    let (said, _) = c.call("list_backlinks", json!({"path": "Public/p.md"}));
    assert!(!said[0].contains("Private"), "{said:?}");
    let (said, _) = c.call("missing_notes", json!({}));
    assert!(
        said[0].contains("Gone") && !said[0].contains("Hidden"),
        "{said:?}"
    );
    let (said, _) = c.call("resolve_link", json!({"target": "[[s]]"}));
    assert_eq!(said[0], r#"{"path":null}"#);
    let (said, _) = c.call("explore", json!({"query": "kumquat secret"}));
    // A link to a hidden note reads as one to a missing note.
    let said = said.concat();
    assert!(said.contains("Private/s (missing)"), "{said}");
    assert!(
        !said.contains("#secret") && !said.contains("Work/hidden"),
        "{said}"
    );

    // A hidden file is answered as one that is not there, through a symlink too.
    for (hidden, as_if) in [
        ("Private/s.md", "Private/none.md"),
        ("Work/hidden.md", "Work/none.md"),
        ("Public/alias/s.md", "Public/alias/none.md"),
        ("Templates/Shown.md", "Templates/None.md"),
    ] {
        for (tool, key) in [
            ("read_note", "path"),
            ("list_backlinks", "path"),
            ("pdf_annotations", "path"),
        ] {
            let real = answer_about(&mut c, tool, json!({key: hidden}), hidden, as_if);
            let none = answer_about(&mut c, tool, json!({key: as_if}), hidden, as_if);
            assert_eq!(real, none, "{tool} {hidden}");
            assert!(
                !real.contains("kumquat") && !real.contains("template"),
                "{real}"
            );
        }
        // Explore's words find what the visible notes say about the path, and no card of it.
        let (said, _) = c.call("explore", json!({"query": hidden}));
        assert!(!said.concat().contains(&format!("`{hidden}`")), "{said:?}");
        let (said, error) = c.call("write_note", json!({"path": hidden, "content": "x"}));
        assert!(error, "{said:?}");
    }
    let real = answer_about(
        &mut c,
        "create_note_from_template",
        json!({"template": "Shown", "path": "Public/n.md"}),
        "Shown",
        "None",
    );
    let none = answer_about(
        &mut c,
        "create_note_from_template",
        json!({"template": "None", "path": "Public/n.md"}),
        "Shown",
        "None",
    );
    assert_eq!(real, none);
    assert_eq!(
        scratch.read("Private/s.md"),
        "#secret kumquat [[p]] [[Hidden gone]]\n"
    );
    assert_eq!(scratch.read("Work/hidden.md"), "kumquat\n");
    assert!(!scratch.exists("vault/Public/n.md") && !scratch.exists("vault/Work/new.md"));
    let (said, error) = c.call("write_note", json!({"path": "Work/new.md", "content": "x"}));
    assert!(error, "{said:?}");
    let (said, error) = c.call(
        "write_note",
        json!({"path": "Public/new.md", "content": "x"}),
    );
    assert!(!error, "{said:?}");
    c.close();
}

#[test]
fn a_scoped_vault_refuses_jobs_and_a_config_it_cannot_read() {
    let scratch = Scratch::new("scope-refusals");
    let refused = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_accent-cli"))
            .arg("mcp")
            .arg("--vault")
            .arg(scratch.dir.join("vault"))
            .arg("--db")
            .arg(scratch.dir.join("index.db"))
            .args(args)
            .env("XDG_CONFIG_HOME", scratch.dir.join("config"))
            .env("XDG_CACHE_HOME", scratch.dir.join("cache"))
            .env("XDG_STATE_HOME", scratch.dir.join("state"))
            .env("TMPDIR", &scratch.tmp)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        (!out.status.success()).then(|| String::from_utf8_lossy(&out.stderr).into_owned())
    };
    scope(&scratch, r#"["Templates"]"#);
    let why = refused(&["--allow-jobs"]).expect("jobs were served in a scoped vault");
    assert!(why.contains("--allow-jobs is refused"), "{why}");
    std::fs::write(
        scratch.dir.join("config/accent/config.toml"),
        "agent_dirs = [",
    )
    .unwrap();
    assert!(
        refused(&[]).is_some(),
        "a config that does not parse served the whole vault"
    );
    assert!(
        scratch.exists("config/accent/config.toml"),
        "the config was moved aside"
    );
}

#[test]
fn an_empty_scope_shows_nothing() {
    let scratch = Scratch::new("scope-empty");
    scope(&scratch, "[]");
    let mut c = Client::start(&scratch, &[]);
    let init = c.initialize();
    let said = init["result"]["instructions"].as_str().unwrap();
    assert!(
        said.ends_with("This agent is shown nothing of the vault: no folder is listed for it.")
    );
    let (said, _) = c.call("list_dir", json!({}));
    assert_eq!(said[0], "[]");
    let (said, error) = c.call("read_note", json!({"path": "a.md"}));
    assert!(error, "{said:?}");
    let (said, _) = c.call(
        "search_notes",
        json!({"query": "kumquat", "include_ignored": true}),
    );
    assert_eq!(said[0], "[]");
    c.close();
}

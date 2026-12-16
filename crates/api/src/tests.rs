//! Shared vault fixtures and event waits. Separate temporary vault and index directories
//! keep tests away from the user's cache.

use crate::*;
use std::path::Path;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};
use tempfile::TempDir;

/// Long enough for a 300 ms watcher debounce plus a reconcile of a handful of files.
pub(crate) const BUDGET: Duration = Duration::from_secs(10);

/// A vault and index in separate temporary directories. `vault` drops first so its
/// worker stops before the directories disappear.
pub(crate) struct Fixture {
    pub(crate) vault: Vault,
    pub(crate) events: Receiver<Event>,
    pub(crate) root: TempDir,
    pub(crate) _cache: TempDir,
}

impl Fixture {
    pub(crate) fn open(cfg: VaultConfig) -> Fixture {
        Fixture::open_dir(tempfile::tempdir().unwrap(), cfg)
    }

    /// Open `root` and wait until it is indexed and watched. Existing files model
    /// changes synced while accent was closed.
    pub(crate) fn open_dir(root: TempDir, cfg: VaultConfig) -> Fixture {
        let cache = tempfile::tempdir().unwrap();
        let (vault, events) =
            Vault::open_at(root.path(), &cache.path().join("index.db"), cfg).unwrap();
        let f = Fixture {
            vault,
            events,
            root,
            _cache: cache,
        };
        assert!(
            f.wait(|e| matches!(e, Event::Reconciled(_))).is_some(),
            "the initial reconcile never finished"
        );
        f
    }

    pub(crate) fn write(&self, rel: &str, text: &str) {
        let path = self.vault.root().join(rel);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(path, text).unwrap();
    }

    pub(crate) fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.vault.root().join(rel)).unwrap()
    }

    pub(crate) fn wait(&self, pred: impl Fn(&Event) -> bool) -> Option<Event> {
        wait_for(&self.events, pred, BUDGET)
    }
}

/// Drain events until one matches, or the budget runs out.
pub(crate) fn wait_for(
    rx: &Receiver<Event>,
    pred: impl Fn(&Event) -> bool,
    budget: Duration,
) -> Option<Event> {
    let deadline = Instant::now() + budget;
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match rx.recv_timeout(left) {
            Ok(e) if pred(&e) => return Some(e),
            Ok(_) => {}
            Err(_) => return None,
        }
    }
    None
}

/// Poll index state, which changes without an event of its own.
pub(crate) fn poll_until(mut f: impl FnMut() -> bool, budget: Duration) -> bool {
    let deadline = Instant::now() + budget;
    while Instant::now() < deadline {
        if f() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    f()
}

/// Whether this machine's `python3` has debugpy, which the debugger's end-to-end tests need.
pub(crate) fn has_debugpy() -> bool {
    std::process::Command::new("python3")
        .args(["-c", "import debugpy"])
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Whether this machine's `python3` has ipykernel, which the kernels' end-to-end tests need.
pub(crate) fn has_ipykernel() -> bool {
    std::process::Command::new("python3")
        .args(["-c", "import ipykernel"])
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// A debug adapter that needs no debugpy, for what happens around the protocol: `python3`
/// answering every request with an empty success but `evaluate`, which it never answers, like a
/// console running `while True: pass`. In its folder it leaves a file named for each request it
/// reads, answers nothing while a `hold` file is there, and leaves `ended` once its input closes.
pub(crate) fn fake_adapter() -> accent_core::config::DebugConfig {
    const ADAPTER: &str = r#"
import json, os, sys, time
seq = 0
while True:
    length = 0
    while line := sys.stdin.buffer.readline():
        if line == b"\r\n":
            break
        name, _, value = line.partition(b":")
        if name.strip().lower() == b"content-length":
            length = int(value)
    if not line:
        break
    request = json.loads(sys.stdin.buffer.read(length))
    open(request["command"], "w").close()
    while os.path.exists("hold"):
        time.sleep(0.01)
    if request["command"] == "evaluate":
        continue
    seq += 1
    answer = json.dumps({"seq": seq, "type": "response", "request_seq": request["seq"],
                         "command": request["command"], "success": True, "body": {}}).encode()
    sys.stdout.buffer.write(b"Content-Length: %d\r\n\r\n" % len(answer) + answer)
    sys.stdout.buffer.flush()
open("ended", "w").close()
"#;
    let argv = ["python3", "-c", ADAPTER].map(String::from).to_vec();
    accent_core::config::DebugConfig {
        adapters: [("python3".to_string(), argv)].into(),
        ..Default::default()
    }
}

pub(crate) fn names(rows: &[FileRow]) -> Vec<String> {
    rows.iter().map(|r| r.rel_path.clone()).collect()
}

pub(crate) const CONFLICT: &str = "Note.sync-conflict-20260903-101500-ABCDEFG.md";

/// An unwatched [`Local`] on `root`, its index in the folder `index`.
pub(crate) fn unwatched(root: &Path, index: &Path) -> (Local, Receiver<Event>) {
    Local::open_with(root, &index.join("index.db"), VaultConfig::default(), false).unwrap()
}

/// A PDF of one Helvetica line a page, written by hand as `accent_core::pdf_text`'s tests
/// write theirs.
pub(crate) fn text_pdf(pages: &[&str]) -> Vec<u8> {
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
    pdf_of(&objs)
}

/// A PDF of `objs`, numbered from 1 in their order with the catalog first, and the
/// cross-reference table a reader finds them by.
pub(crate) fn pdf_of(objs: &[impl AsRef<str>]) -> Vec<u8> {
    let mut out = String::from("%PDF-1.4\n");
    let mut offsets = Vec::new();
    for (i, o) in objs.iter().enumerate() {
        offsets.push(out.len());
        out.push_str(&format!("{} 0 obj\n{}\nendobj\n", i + 1, o.as_ref()));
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

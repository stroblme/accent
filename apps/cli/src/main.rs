//! Headless vault queries, MCP serving, remote RPC, and held shells. Queries update the
//! cache index using the app's scan policy.

mod hold;
mod jobs;
mod mcp;
mod sandbox;

use accent_api::{Event, Progress, ReconcileStats, Vault, VaultConfig};
use accent_core::index::{Phase, default_db_path};
use accent_core::walk::{self, ScanOptions};
use anyhow::Result;
use clap::{Parser, Subcommand};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Instant;

#[derive(Parser)]
#[command(
    name = "accent-cli",
    version,
    about = "accent vault index and query CLI, and the holder of its terminals' shells"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(clap::Args, Clone)]
struct Common {
    /// Vault root directory.
    #[arg(long)]
    vault: PathBuf,
    /// Index database. Defaults to `$XDG_CACHE_HOME/accent/<hash-of-vault-path>.db`
    #[arg(long)]
    db: Option<PathBuf>,
}

impl Common {
    fn db_path(&self) -> PathBuf {
        self.db
            .clone()
            .unwrap_or_else(|| default_db_path(&self.vault))
    }

    /// Open and reconcile the vault index using the app's scan policy, reporting progress.
    /// Stop watching when the command ends.
    fn open(&self, progress: impl Fn(Progress)) -> Result<(Vault, ReconcileStats)> {
        let (vault, events) =
            Vault::open_unwatched_at(&self.vault, &self.db_path(), VaultConfig::default())?;
        for event in events {
            match event {
                Event::Progress(p) => progress(p),
                Event::Reconciled(stats) => return Ok((vault, stats)),
                Event::Error(e) => anyhow::bail!(e),
                _ => {}
            }
        }
        anyhow::bail!("the vault stopped before its index was up to date")
    }
}

#[derive(Subcommand)]
enum Cmd {
    /// Reconcile the index with the vault.
    Index {
        #[command(flatten)]
        common: Common,
        /// Print progress after each batch.
        #[arg(long)]
        progress: bool,
    },
    /// Scan the vault without updating the database.
    Scan {
        #[command(flatten)]
        common: Common,
        /// List paths rejected by symlink rules.
        #[arg(long)]
        show_skipped: bool,
    },
    /// Search indexed file text.
    Search {
        #[command(flatten)]
        common: Common,
        /// The text to find as typed, case and accents aside, and qualifiers: #tag, tag:a,b,
        /// path:, kind:pdf, links:, linked-from:, has:highlights, modified:>7d, with - before one
        /// or before a "quoted text" to leave it out. Quote a #tag for the shell.
        query: Vec<String>,
        #[arg(long, default_value_t = 20)]
        limit: usize,
        /// Include files ignored by Git.
        #[arg(long)]
        all: bool,
    },
    /// List notes linking to a file.
    Backlinks {
        #[command(flatten)]
        common: Common,
        rel_path: String,
    },
    /// List tags and use counts.
    Tags {
        #[command(flatten)]
        common: Common,
    },
    /// Summarise index contents.
    Stats {
        #[command(flatten)]
        common: Common,
    },
    /// Serve a vault over stdio JSON-RPC for the desktop's SSH remote backend. Exit when stdin
    /// closes, or after 90 s without messages from a client that has pinged, so dropped links do
    /// not leave servers behind.
    Serve {
        /// Vault root directory.
        #[arg(long)]
        vault: PathBuf,
        /// Index database. Defaults to `$XDG_CACHE_HOME/accent/<hash-of-vault-path>.db`
        #[arg(long)]
        db: Option<PathBuf>,
    },
    /// Serve one index-free Git request for a held SSH shell over stdio.
    GitRpc,
    /// Serve a local vault over stdio MCP. Expose indexed reads and etag-checked writes
    /// until stdin closes. Run on the host for a remote vault.
    Mcp {
        #[command(flatten)]
        common: Common,
        /// Expose read-only MCP tools.
        #[arg(long)]
        read_only: bool,
        /// Permit durable command jobs on this machine under the vault's directory.
        #[arg(long)]
        allow_jobs: bool,
    },
    /// Internal detached supervisor for one MCP job.
    #[command(hide = true)]
    JobRun {
        #[arg(long)]
        vault: PathBuf,
        id: String,
    },
    /// Run one shell holder per user and machine. It exits after the last shell, or after ten
    /// idle seconds if no shell was started.
    Hold,
    /// Attach this terminal to a held shell, starting holder and shell if needed. Closing the
    /// terminal detaches. Exit with the shell status, 0 on detach, or 254 on failure
    /// (reserving 255 for SSH).
    Attach {
        /// Attach only to an existing shell, one scoped to --vault or else started by --owner;
        /// never start a replacement.
        #[arg(long)]
        existing: bool,
        /// Host vault root whose MCP shells --existing may attach to.
        #[arg(long, requires = "existing")]
        vault: Option<PathBuf>,
        /// Starting directory for a new shell; defaults to the current directory.
        #[arg(long)]
        cwd: Option<PathBuf>,
        /// Owner shown by `held`; Accent passes its state directory for startup cleanup.
        #[arg(long, default_value = "")]
        owner: String,
        /// A command line a new shell runs, as a login shell, in place of its prompt, ending
        /// with it.
        #[arg(long, conflicts_with = "existing")]
        run: Option<String>,
        /// Run --run in `accent-cli sandbox` of the vault at --cwd.
        #[arg(long, requires = "run")]
        sandbox: bool,
        /// Keep the shell's output across a restart, in this machine's state directory, while
        /// attaches say so.
        #[arg(long, conflicts_with_all = ["existing", "run"])]
        keep: bool,
        id: String,
    },
    /// Run a command, an agent's, under bubblewrap at the vault root, shown only the folders
    /// `agent_dirs` lists for the vault in config.toml, without the vault's repository, accent's
    /// index, sessions and held terminals, or the session's runtime folder. Refuse to run without
    /// such a list or without bubblewrap.
    Sandbox {
        /// Vault root directory.
        #[arg(long)]
        vault: PathBuf,
        /// The command and its arguments.
        #[arg(last = true, required = true)]
        command: Vec<OsString>,
    },
    /// End a held shell and its jobs. Pending attaches with this ID are cancelled.
    Kill { id: String },
    /// Keep none of a held shell's output across a restart from now on, and delete what was kept.
    Forget { id: String },
    /// List held shells as JSON lines.
    Held,
    /// Share one held terminal with the MCP server for a vault.
    Share {
        id: String,
        #[arg(long)]
        vault: PathBuf,
    },
    /// Revoke a held terminal's MCP share.
    Revoke { id: String },
    /// Print and clear the shell's last OSC 52 copy as base64.
    Clip { id: String },
}

fn main() -> Result<()> {
    // `ghost`, hidden: the merl compiled in, the LSP server ghost text runs as `merl-rt` would, so
    // nothing of ours runs before it.
    if std::env::args_os().nth(1).is_some_and(|arg| arg == "ghost") {
        std::process::exit(merl_sys::run(std::env::args_os().skip(1)));
    }
    accent_core::malloc::tune();
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "accent_cli=info,accent_core=info".into()),
        )
        .with_writer(std::io::stderr)
        .init();
    // A vault served from here (`serve` on a remote host) runs its ghost text as this binary's.
    if let Ok(exe) = std::env::current_exe() {
        accent_api::language::set_cli(exe);
    }

    match Cli::parse().cmd {
        Cmd::Index { common, progress } => {
            let t = Instant::now();
            let (_vault, stats) = common.open(|p| {
                if progress && p.phase == Phase::Index {
                    eprintln!("  indexing {}/{}", p.done, p.total);
                }
            })?;
            let total_ms = t.elapsed().as_millis();
            let db = common.db_path();
            println!("db            {}", db.display());
            println!("scanned       {}", stats.scanned);
            println!("unchanged     {}", stats.unchanged);
            println!("added         {}", stats.added);
            println!("updated       {}", stats.updated);
            println!(
                "touched       {}  (stat changed, content hash equal)",
                stats.touched
            );
            println!("removed       {}", stats.removed);
            println!("aliases       {}", stats.aliases);
            println!("conflicts     {}", stats.conflicts);
            println!("skipped links {}", stats.skipped_symlinks);
            println!("bytes read    {}", stats.bytes_read);
            println!("scan          {} ms", stats.scan_ms);
            println!(
                "reconcile     {} ms  (of which scan {} ms)",
                total_ms, stats.scan_ms
            );
            if let Ok(m) = std::fs::metadata(&db) {
                println!("db size       {} KiB", m.len() / 1024);
            }
        }
        Cmd::Scan {
            common,
            show_skipped,
        } => {
            let t = Instant::now();
            // The walk the vault's worker makes, without the index it would write.
            let r = walk::scan(&common.vault, &ScanOptions::default());
            let ms = t.elapsed().as_millis();
            let dirs = r
                .files
                .iter()
                .filter(|f| f.kind == walk::FileKind::Dir)
                .count();
            let md = r
                .files
                .iter()
                .filter(|f| f.kind == walk::FileKind::Markdown)
                .count();
            let conflicts = r
                .files
                .iter()
                .filter(|f| f.kind == walk::FileKind::Conflict)
                .count();
            println!("entries    {}  ({dirs} dirs, {md} markdown)", r.files.len());
            println!("aliases    {}", r.aliases.len());
            println!("conflicts  {conflicts}");
            println!("skipped    {}", r.skipped.len());
            println!("scan       {ms} ms");
            if show_skipped {
                for s in &r.skipped {
                    println!("  skip  {}  ({})", s.path.display(), s.reason);
                }
                for a in &r.aliases {
                    println!("  alias {}  -> {}", a.rel_path, a.target_rel_path);
                }
            }
        }
        Cmd::Search {
            common,
            query,
            limit,
            all,
        } => {
            let (vault, _) = common.open(|_| {})?;
            // A row is an occurrence, so a file says itself once per match: the line is what
            // tells two of its rows apart, and a PDF's page, written as a link to it is.
            for h in vault.search(&query.join(" "), limit, all)? {
                let at = match (h.page, h.line) {
                    (Some(page), _) => format!("#page={page}"),
                    (None, line) => line.map(|l| format!(":{l}")).unwrap_or_default(),
                };
                println!("{}{at}\n  {}", h.rel_path, h.snippet.replace('\n', " "));
            }
        }
        Cmd::Backlinks { common, rel_path } => {
            let (vault, _) = common.open(|_| {})?;
            for b in vault.backlinks(&rel_path)? {
                println!("{}  [{}..{}]", b.src_rel_path, b.byte_start, b.byte_end);
            }
        }
        Cmd::Tags { common } => {
            let (vault, _) = common.open(|_| {})?;
            for (name, count) in vault.tags()? {
                println!("{count:>6}  #{name}");
            }
        }
        Cmd::Stats { common } => {
            let (vault, _) = common.open(|_| {})?;
            println!("{}", serde_json::to_string_pretty(&vault.stats()?)?);
        }
        Cmd::Serve { vault, db } => {
            // Logging must not go anywhere near stdout: that is the protocol. Stdin unlocked,
            // because the server reads it on a thread of its own.
            accent_api::rpc::serve(&vault, db.as_deref(), std::io::stdin(), std::io::stdout())?;
        }
        Cmd::GitRpc => {
            accent_api::git_remote::serve_once(std::io::stdin().lock(), std::io::stdout().lock())?
        }
        // Logging goes to stderr: stdout is the protocol.
        Cmd::Mcp {
            common,
            read_only,
            allow_jobs,
        } => mcp::run(&common.vault, &common.db_path(), read_only, allow_jobs)?,
        Cmd::JobRun { vault, id } => jobs::supervise(&vault, &id)?,
        Cmd::Hold => hold::daemon::run()?,
        Cmd::Attach {
            existing,
            vault,
            cwd,
            owner,
            run,
            sandbox,
            keep,
            id,
        } => std::process::exit(match (existing, vault) {
            (true, Some(vault)) => hold::client::attach_vault(&id, &vault),
            (true, None) => hold::client::attach_existing(&id, Path::new("/"), &owner),
            (false, _) => hold::client::attach(&id, cwd, &owner, run, sandbox, keep),
        }),
        Cmd::Sandbox { vault, command } => sandbox::run(&vault, &command)?,
        Cmd::Kill { id } => hold::client::kill(&id)?,
        Cmd::Forget { id } => hold::client::forget(&id)?,
        Cmd::Held => hold::client::held()?,
        Cmd::Share { id, vault } => hold::client::share(&id, &vault)?,
        Cmd::Revoke { id } => hold::client::revoke(&id)?,
        Cmd::Clip { id } => hold::clip::take(&id)?,
    }
    Ok(())
}

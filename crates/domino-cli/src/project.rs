//! `domino-mcp project ...`: project files, status, sync and watch mode on the command line.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use clap::Subcommand;
use domino_core::ops::project::{self, LoadedProject};
use domino_core::{Access, Worker};
use domino_mcp_server::config::LoadedConfig;
use domino_mcp_server::registry::Registry;
use serde_json::{Value, json};

/// The real stdout: the Notes runtime prints console messages to the process's stdout, which
/// [`run`] redirects to stderr so that output (and `--json`) stays clean.
static OUT: std::sync::OnceLock<std::sync::Mutex<Box<dyn std::io::Write + Send>>> = std::sync::OnceLock::new();

macro_rules! say {
    ($($t:tt)*) => {{
        let line = format!($($t)*);
        match OUT.get() {
            Some(m) => {
                let mut w = m.lock().unwrap_or_else(|e| e.into_inner());
                let _ = writeln!(w, "{line}");
                let _ = w.flush();
            }
            None => println!("{line}"),
        }
    }};
}

#[derive(Subcommand)]
pub enum ProjectCommand {
    /// Create domino-project.toml for a database and export its design into the project.
    Init {
        /// Project directory (default: the current directory).
        dir: Option<PathBuf>,
        /// Database to sync with: local path or server!!path.
        #[arg(long, short)]
        database: String,
        /// Project name (default: the directory name).
        #[arg(long)]
        name: Option<String>,
        /// Source root relative to the project directory.
        #[arg(long, default_value = "src")]
        source_root: String,
        /// Replace an existing domino-project.toml.
        #[arg(long)]
        overwrite: bool,
        /// Only write the project file; do not export the design.
        #[arg(long)]
        no_export: bool,
        /// Print the JSON result.
        #[arg(long)]
        json: bool,
    },
    /// Show what a sync would do, without writing.
    Status {
        /// Project file or directory (default: the current directory).
        #[arg(long, short)]
        project: Option<PathBuf>,
        /// push, pull or both (default: from the project file).
        #[arg(long)]
        direction: Option<String>,
        /// skip, files or database (default: from the project file).
        #[arg(long)]
        conflicts: Option<String>,
        /// Include unified diffs.
        #[arg(long)]
        diffs: bool,
        /// Print the JSON result.
        #[arg(long)]
        json: bool,
    },
    /// Sync the project with its database; --watch keeps syncing as files change.
    Sync {
        /// Project file or directory (default: the current directory).
        #[arg(long, short)]
        project: Option<PathBuf>,
        /// push, pull or both (default: from the project file).
        #[arg(long)]
        direction: Option<String>,
        /// skip, files or database (default: from the project file).
        #[arg(long)]
        conflicts: Option<String>,
        /// Propagate deletions (overrides sync.delete).
        #[arg(long, overrides_with = "no_delete")]
        delete: bool,
        /// Do not propagate deletions (overrides sync.delete).
        #[arg(long)]
        no_delete: bool,
        /// Report the plan without writing.
        #[arg(long)]
        dry_run: bool,
        /// Keep running: sync whenever files change (and, for pull/both, the database design).
        #[arg(long, short)]
        watch: bool,
        /// Print JSON results.
        #[arg(long)]
        json: bool,
    },
}

fn absolute(p: Option<PathBuf>) -> PathBuf {
    let p = p.unwrap_or_else(|| PathBuf::from("."));
    let p = if p.is_absolute() { p } else { std::env::current_dir().map(|d| d.join(&p)).unwrap_or(p) };
    // Drop `.` components: the filesystem policy refuses `..` and wants clean paths.
    p.components().filter(|c| !matches!(c, std::path::Component::CurDir)).collect()
}

pub fn run(loaded: LoadedConfig, cmd: ProjectCommand) -> ExitCode {
    if let Ok(f) = domino_mcp_server::stdio::take_protocol_stdout() {
        let _ = OUT.set(std::sync::Mutex::new(Box::new(f)));
    }
    let registry = Registry::new(loaded.server.clone());
    let worker = Worker::start(loaded.core);
    let code = match cmd {
        ProjectCommand::Init { dir, database, name, source_root, overwrite, no_export, json } => {
            let args = json!({
                "project_dir": absolute(dir).display().to_string(),
                "database_path": database,
                "name": name,
                "source_root": source_root,
                "overwrite": overwrite,
                "export": !no_export,
            });
            let out = registry.execute(&worker, "project_init", args);
            if json || !out.success {
                print_json(&out.envelope);
            } else {
                let d = &out.envelope["data"];
                say!("created {}", d["project_file"].as_str().unwrap_or_default());
                if d["export"].is_object() {
                    print_sync(&d["export"]);
                }
                for s in d["next_steps"].as_array().into_iter().flatten() {
                    say!("next: {}", s.as_str().unwrap_or_default());
                }
            }
            exit(out.success)
        }
        ProjectCommand::Status { project, direction, conflicts, diffs, json } => {
            let args = json!({
                "project_path": absolute(project).display().to_string(),
                "direction": direction,
                "conflicts": conflicts,
                "include_diffs": diffs,
            });
            let out = registry.execute(&worker, "project_status", args);
            if json || !out.success {
                print_json(&out.envelope);
            } else {
                print_sync(&out.envelope["data"]);
                if diffs {
                    for a in out.envelope["data"]["actions"].as_array().into_iter().flatten() {
                        for f in a["files"].as_array().into_iter().flatten() {
                            if let Some(d) = f["diff"].as_str() {
                                say!("{d}");
                            }
                        }
                    }
                }
            }
            exit(out.success)
        }
        ProjectCommand::Sync { project, direction, conflicts, delete, no_delete, dry_run, watch, json } => {
            let opts = SyncOpts {
                project: absolute(project),
                direction,
                conflicts,
                delete: if delete { Some(true) } else if no_delete { Some(false) } else { None },
                dry_run,
                json,
            };
            if watch { watch_loop(&registry, &worker, &opts) } else { exit(sync_once(&registry, &worker, &opts, &[]).is_some()) }
        }
    };
    worker.shutdown();
    code
}

fn exit(ok: bool) -> ExitCode {
    if ok { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

fn print_json(v: &Value) {
    say!("{}", serde_json::to_string_pretty(v).unwrap_or_default());
}

/// Human-readable summary of a project_sync / project_status result.
fn print_sync(d: &Value) {
    let dry = d["dry_run"].as_bool().unwrap_or(false);
    let summary: BTreeMap<String, u64> = d["summary"].as_object().map(|m| m.iter().map(|(k, v)| (k.clone(), v.as_u64().unwrap_or(0))).collect()).unwrap_or_default();
    let unchanged = d["by_status"]["unchanged"].as_u64().unwrap_or(0);
    let parts: Vec<String> = summary.iter().map(|(k, v)| format!("{v} {k}")).collect();
    say!(
        "{} {} ({}): {}{}",
        if dry { "plan for" } else { "synced" },
        d["database_path"].as_str().unwrap_or_default(),
        d["direction"].as_str().unwrap_or_default(),
        if parts.is_empty() { "nothing to do".to_string() } else { parts.join(", ") },
        if unchanged > 0 { format!("; {unchanged} unchanged") } else { String::new() }
    );
    for a in d["actions"].as_array().into_iter().flatten() {
        let e = &a["element"];
        let what = match a["file"].as_str() {
            Some(f) => format!("{} '{}' ({f})", e["design_type"].as_str().unwrap_or_default(), e["name"].as_str().unwrap_or_default()),
            None => format!("{} '{}'", e["design_type"].as_str().unwrap_or_default(), e["name"].as_str().unwrap_or_default()),
        };
        let outcome = a["outcome"].as_str().map(|o| format!(" [{o}]")).unwrap_or_default();
        let reason = a["reason"].as_str().map(|r| format!(" - {r}")).unwrap_or_default();
        say!("  {:<12} {:<20} {what}{outcome}{reason}", a["action"].as_str().unwrap_or_default(), a["status"].as_str().unwrap_or_default());
        for m in a["messages"].as_array().into_iter().flatten() {
            say!("               {}", m.as_str().unwrap_or_default());
        }
    }
    for f in d["ignored_files"].as_array().into_iter().flatten() {
        say!("  ignored      {} - {}", f["file"].as_str().unwrap_or_default(), f["reason"].as_str().unwrap_or_default());
    }
    for w in d["warnings"].as_array().into_iter().flatten() {
        say!("warning: {}", w.as_str().unwrap_or_default());
    }
}

struct SyncOpts {
    project: PathBuf,
    direction: Option<String>,
    conflicts: Option<String>,
    delete: Option<bool>,
    dry_run: bool,
    json: bool,
}

/// Runs one sync; returns the result data, or None on failure (already reported).
fn sync_once(registry: &Registry, worker: &Worker, o: &SyncOpts, paths: &[PathBuf]) -> Option<Value> {
    let args = json!({
        "project_path": o.project.display().to_string(),
        "direction": o.direction,
        "conflicts": o.conflicts,
        "delete": o.delete,
        "dry_run": o.dry_run,
        "paths": paths.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
    });
    let out = registry.execute(worker, "project_sync", args);
    if o.json || !out.success {
        print_json(&out.envelope);
    } else {
        print_sync(&out.envelope["data"]);
    }
    out.success.then(|| out.envelope["data"].clone())
}

type Fingerprint = BTreeMap<PathBuf, (u64, Option<SystemTime>)>;

/// Size and modification time of every file directly in a layout directory, plus the manifest
/// and the project file.
fn scan(p: &LoadedProject) -> Fingerprint {
    let mut out = Fingerprint::new();
    let mut add = |path: PathBuf| {
        if let Ok(m) = std::fs::metadata(&path) {
            if m.is_file() {
                out.insert(path, (m.len(), m.modified().ok()));
            }
        }
    };
    add(p.file.clone());
    add(p.manifest_path.clone());
    for (dir, _) in p.layout.directories() {
        if let Ok(rd) = std::fs::read_dir(p.root.join(&dir)) {
            for e in rd.flatten() {
                add(e.path());
            }
        }
    }
    out
}

fn changed(a: &Fingerprint, b: &Fingerprint) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = a.iter().filter(|(k, x)| b.get(*k) != Some(x)).map(|(k, _)| k.clone()).collect();
    v.extend(b.keys().filter(|k| !a.contains_key(*k)).cloned());
    v.sort();
    v.dedup();
    v
}

fn stamp() -> String {
    let secs = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    format!("{:02}:{:02}:{:02}", (secs / 3600) % 24, (secs / 60) % 60, secs % 60)
}

fn design_modified(worker: &Worker, db: &str) -> Option<String> {
    let db = db.to_string();
    worker.call(move |s| s.with_db(&db, Access::Read, |_, d| d.identity())).ok()?.ok()?.design_modified
}

/// Sets a flag on Ctrl-C so the loop can stop between syncs and shut the runtime down cleanly.
fn interrupt_flag() -> Arc<AtomicBool> {
    let flag = Arc::new(AtomicBool::new(false));
    let f = flag.clone();
    std::thread::spawn(move || {
        if let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() {
            let _ = rt.block_on(tokio::signal::ctrl_c());
            f.store(true, Ordering::SeqCst);
        }
    });
    flag
}

fn sleep_unless(flag: &AtomicBool, d: Duration) -> bool {
    let end = Instant::now() + d;
    while Instant::now() < end {
        if flag.load(Ordering::SeqCst) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50).min(end - Instant::now()));
    }
    !flag.load(Ordering::SeqCst)
}

fn watch_loop(registry: &Registry, worker: &Worker, o: &SyncOpts) -> ExitCode {
    let file = project::project_file_path(&o.project);
    let mut p = match project::load(&file) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("error: {}", e.message);
            return ExitCode::from(2);
        }
    };
    let stop = interrupt_flag();
    say!("[{}] watching {} -> {} (Ctrl-C to stop)", stamp(), p.root.display(), p.database_path);
    let mut last_db = sync_once(registry, worker, o, &[]).and_then(|d| d["design_modified"].as_str().map(str::to_string));
    let mut last = scan(&p);
    let mut last_poll = Instant::now();
    let direction = o.direction.clone().unwrap_or_else(|| serde_json::to_value(p.config.sync.direction).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default());
    loop {
        if !sleep_unless(&stop, Duration::from_millis(p.config.watch.interval_ms.max(100))) {
            break;
        }
        let mut now = scan(&p);
        if now != last {
            // Wait until the files are quiet (editors and Git write in bursts).
            loop {
                if !sleep_unless(&stop, Duration::from_millis(p.config.watch.debounce_ms)) {
                    break;
                }
                let again = scan(&p);
                if again == now {
                    break;
                }
                now = again;
            }
            if stop.load(Ordering::SeqCst) {
                break;
            }
            let paths = changed(&last, &now);
            let full = paths.iter().any(|x| *x == p.file || *x == p.manifest_path);
            if paths.contains(&p.file) {
                match project::load(&file) {
                    Ok(np) => p = np,
                    Err(e) => {
                        eprintln!("[{}] error: {} (keeping the previous project settings)", stamp(), e.message);
                    }
                }
            }
            say!("[{}] {} file(s) changed", stamp(), paths.len());
            let res = sync_once(registry, worker, o, if full { &[] } else { &paths });
            if let Some(d) = res {
                last_db = d["design_modified"].as_str().map(str::to_string).or(last_db);
            }
            last = scan(&p);
            continue;
        }
        let poll = p.config.watch.database_poll_seconds;
        if direction != "push" && poll > 0 && last_poll.elapsed() >= Duration::from_secs(poll) {
            last_poll = Instant::now();
            let m = design_modified(worker, &p.database_path);
            if m.is_some() && m != last_db {
                say!("[{}] database design changed", stamp());
                if let Some(d) = sync_once(registry, worker, o, &[]) {
                    last_db = d["design_modified"].as_str().map(str::to_string).or(m);
                }
                last = scan(&p);
            }
        }
    }
    say!("[{}] stopped", stamp());
    ExitCode::SUCCESS
}

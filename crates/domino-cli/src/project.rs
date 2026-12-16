//! `domino-mcp project ...`: project files, status, sync and watch mode on the command line.

use std::collections::{BTreeMap, HashSet};
use std::io::{IsTerminal as _, Write as _};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use clap::Subcommand;
use console::Style;
use domino_core::ops::project::{self, LoadedProject};
use domino_core::{Access, Worker};
use domino_mcp_server::config::LoadedConfig;
use domino_mcp_server::registry::Registry;
use serde_json::{Value, json};

/// The real stdout: the Notes runtime prints console messages to the process's stdout, which
/// [`run`] redirects to stderr so that output (and `--json`) stays clean.
static OUT: std::sync::OnceLock<std::sync::Mutex<Out>> = std::sync::OnceLock::new();
/// Whether output to [`OUT`] is styled (a console, and NO_COLOR unset).
static COLOR: AtomicBool = AtomicBool::new(false);

macro_rules! say {
    ($($t:tt)*) => {{
        let line = format!($($t)*);
        match OUT.get() {
            Some(m) => {
                let mut w = m.lock().unwrap_or_else(|e| e.into_inner());
                let _ = w.write_all(format!("{line}\n").as_bytes());
                let _ = w.flush();
            }
            None => println!("{line}"),
        }
    }};
}

/// The preserved stdout. Text goes to a console as UTF-16 (whatever its code page), to files
/// and pipes as UTF-8.
struct Out {
    file: std::fs::File,
    console: bool,
}

impl Out {
    fn new(file: std::fs::File) -> Out {
        let console = is_console(&file);
        Out { file, console }
    }
}

#[cfg(windows)]
fn is_console(f: &std::fs::File) -> bool {
    use std::os::windows::io::AsRawHandle;
    let mut mode = 0;
    // SAFETY: querying the mode of a handle this process owns.
    unsafe { windows_sys::Win32::System::Console::GetConsoleMode(f.as_raw_handle() as _, &mut mode) != 0 }
}

#[cfg(not(windows))]
fn is_console(f: &std::fs::File) -> bool {
    f.is_terminal()
}

impl std::io::Write for Out {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        #[cfg(windows)]
        if self.console {
            use std::os::windows::io::AsRawHandle;
            let wide: Vec<u16> = String::from_utf8_lossy(buf).encode_utf16().collect();
            let mut done = 0u32;
            // SAFETY: writes a valid UTF-16 buffer to a console handle this process owns.
            let ok = unsafe { windows_sys::Win32::System::Console::WriteConsoleW(self.file.as_raw_handle() as _, wide.as_ptr() as _, wide.len() as u32, &mut done, std::ptr::null()) };
            return if ok != 0 { Ok(buf.len()) } else { Err(std::io::Error::last_os_error()) };
        }
        self.file.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

fn paint(style: &Style, text: impl std::fmt::Display) -> String {
    if COLOR.load(Ordering::Relaxed) { style.clone().force_styling(true).apply_to(text).to_string() } else { text.to_string() }
}

// ---------------------------------------------------------------------------------------------
// Logging
// ---------------------------------------------------------------------------------------------

/// Log lines with a symbol per level (✗ error, ⚠ warning, › progress) instead of timestamps.
struct Pretty;

impl<S, N> tracing_subscriber::fmt::FormatEvent<S, N> for Pretty
where
    S: tracing::Subscriber + for<'a> tracing_subscriber::registry::LookupSpan<'a>,
    N: for<'a> tracing_subscriber::fmt::FormatFields<'a> + 'static,
{
    fn format_event(&self, ctx: &tracing_subscriber::fmt::FmtContext<'_, S, N>, mut w: tracing_subscriber::fmt::format::Writer<'_>, event: &tracing::Event<'_>) -> std::fmt::Result {
        let (symbol, style) = match *event.metadata().level() {
            tracing::Level::ERROR => ("✗", Style::new().red().bold()),
            tracing::Level::WARN => ("⚠", Style::new().yellow()),
            tracing::Level::INFO => ("›", Style::new().cyan()),
            _ => ("·", Style::new().dim()),
        };
        write!(w, "{} ", style.for_stderr().apply_to(symbol))?;
        ctx.field_format().format_fields(w.by_ref(), event)?;
        writeln!(w)
    }
}

/// Logging of the project commands: to stderr, with symbols and colors.
pub fn init_logging(level: &str) {
    use tracing_subscriber::EnvFilter;
    let filter = EnvFilter::try_from_env("DOMINO_MCP_LOG").unwrap_or_else(|_| EnvFilter::new(level));
    let _ = tracing_subscriber::fmt().with_env_filter(filter).with_writer(std::io::stderr).with_ansi(false).event_format(Pretty).try_init();
}

// ---------------------------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------------------------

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
    /// Sync the project with its database; --watch keeps syncing as files change. In a
    /// terminal it asks about renames and deletions it cannot decide.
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
        /// Answer: OLD=NEW, the element whose file was OLD was renamed to the new file NEW.
        #[arg(long, value_name = "OLD=NEW")]
        rename: Vec<String>,
        /// Answer: this new file is a new element (not a rename).
        #[arg(long = "new", value_name = "FILE")]
        new_file: Vec<String>,
        /// Answer: propagate the deletion of the element of this file.
        #[arg(long, value_name = "FILE")]
        delete_file: Vec<String>,
        /// Answer: undo the deletion of the element of this file.
        #[arg(long, value_name = "FILE")]
        restore: Vec<String>,
        /// Never ask; leave undecided renames and deletions for later.
        #[arg(long)]
        no_input: bool,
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
        let out = Out::new(f);
        COLOR.store(out.console && std::env::var_os("NO_COLOR").is_none(), Ordering::Relaxed);
        let _ = OUT.set(std::sync::Mutex::new(out));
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
                say!("{} created {}", paint(&Style::new().green(), "✓"), d["project_file"].as_str().unwrap_or_default());
                if d["export"].is_object() {
                    print_sync(&d["export"]);
                }
                for s in d["next_steps"].as_array().into_iter().flatten() {
                    say!("{} {}", paint(&Style::new().cyan(), "→"), s.as_str().unwrap_or_default());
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
        ProjectCommand::Sync { project, direction, conflicts, delete, no_delete, dry_run, watch, rename, new_file, delete_file, restore, no_input, json } => {
            let mut decisions = Vec::new();
            for r in &rename {
                match r.split_once('=') {
                    Some((from, to)) => decisions.push(json!({"decision": "rename", "from": from, "to": to})),
                    None => {
                        eprintln!("error: --rename takes OLD=NEW, got '{r}'");
                        return ExitCode::from(2);
                    }
                }
            }
            decisions.extend(new_file.iter().map(|f| json!({"decision": "create", "file": f})));
            decisions.extend(delete_file.iter().map(|f| json!({"decision": "delete", "file": f})));
            decisions.extend(restore.iter().map(|f| json!({"decision": "restore", "file": f})));
            let interactive = !no_input && !json && !dry_run && std::io::stdin().is_terminal() && console::Term::stderr().is_term();
            let opts = SyncOpts {
                project: absolute(project),
                direction,
                conflicts,
                delete: if delete { Some(true) } else if no_delete { Some(false) } else { None },
                dry_run,
                json,
                interactive,
                decisions,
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

// ---------------------------------------------------------------------------------------------
// Output
// ---------------------------------------------------------------------------------------------

/// Symbol and style of an action.
fn action_mark(action: &str) -> (&'static str, Style) {
    match action {
        "import" => ("↑", Style::new().cyan()),
        "create" => ("+", Style::new().green()),
        "rename" => ("~", Style::new().yellow()),
        "export" => ("↓", Style::new().blue()),
        "move" => ("→", Style::new().magenta()),
        "delete" | "remove_files" => ("×", Style::new().red()),
        "forget" => ("−", Style::new().dim()),
        _ => ("·", Style::new().dim()),
    }
}

fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}

/// Human-readable summary of a project_sync / project_status result.
fn print_sync(d: &Value) {
    let dry = d["dry_run"].as_bool().unwrap_or(false);
    let summary: BTreeMap<String, u64> = d["summary"].as_object().map(|m| m.iter().map(|(k, v)| (k.clone(), v.as_u64().unwrap_or(0))).collect()).unwrap_or_default();
    let unchanged = d["by_status"]["unchanged"].as_u64().unwrap_or(0);
    let failed = summary.keys().any(|k| k.ends_with("_failed"));
    let parts: Vec<String> = summary.iter().map(|(k, v)| format!("{v} {}", k.replace('_', " "))).collect();
    let (mark, style) = if failed {
        ("✗", Style::new().red().bold())
    } else if dry {
        ("●", Style::new().cyan())
    } else {
        ("✓", Style::new().green())
    };
    say!(
        "{} {} {} {}{}{}",
        paint(&style, mark),
        if dry { "plan for" } else { "synced" },
        paint(&Style::new().bold(), s(d, "database_path")),
        paint(&Style::new().dim(), format!("({})", s(d, "direction"))),
        if parts.is_empty() { " · nothing to do".to_string() } else { format!(" · {}", parts.join(", ")) },
        if unchanged > 0 { paint(&Style::new().dim(), format!(" · {unchanged} unchanged")) } else { String::new() }
    );
    for a in d["actions"].as_array().into_iter().flatten() {
        let e = &a["element"];
        let action = s(a, "action");
        let (sym, st) = action_mark(action);
        let file = a["file"].as_str().map(|f| paint(&Style::new().dim(), format!(" {f}"))).unwrap_or_default();
        let outcome = match a["outcome"].as_str() {
            Some("done") => format!(" {}", paint(&Style::new().green(), "✓")),
            Some("failed") => format!(" {}", paint(&Style::new().red().bold(), "✗ failed")),
            Some(o) => format!(" {}", paint(&Style::new().dim(), o.replace('_', " "))),
            None => String::new(),
        };
        let reason = a["reason"].as_str().map(|r| paint(&Style::new().dim(), format!(" — {r}"))).unwrap_or_default();
        say!("  {} {:<6} {} {}{file}{outcome}{reason}", paint(&st, sym), paint(&st, action.replace("remove_files", "remove")), paint(&Style::new().dim(), s(e, "design_type")), s(e, "name"));
        for m in a["messages"].as_array().into_iter().flatten() {
            say!("           {}", paint(&Style::new().dim(), m.as_str().unwrap_or_default()));
        }
    }
    for f in d["ignored_files"].as_array().into_iter().flatten() {
        say!("  {} {} {}", paint(&Style::new().dim(), "? ignored"), s(f, "file"), paint(&Style::new().dim(), format!("— {}", s(f, "reason"))));
    }
    for w in d["warnings"].as_array().into_iter().flatten() {
        say!("{} {}", paint(&Style::new().yellow(), "⚠"), w.as_str().unwrap_or_default());
    }
}

/// Lists the open questions with the flags that answer them.
fn print_questions(qs: &[Value]) {
    for q in qs {
        match s(q, "kind") {
            "rename_or_create" => {
                say!("{} {} is new: a renamed element or a new one?", paint(&Style::new().yellow().bold(), "?"), s(q, "file"));
                for c in q["candidates"].as_array().into_iter().flatten() {
                    say!("    --rename \"{}={}\"  ({}, {:.0}% similar)", s(c, "file"), s(q, "file"), s(&c["element"], "name"), c["similarity"].as_f64().unwrap_or(0.0) * 100.0);
                }
                say!("    --new \"{}\"", s(q, "file"));
            }
            _ => {
                let e = &q["element"];
                let where_ = if s(q, "deleted_in") == "files" { "its file was removed" } else { "it was deleted in the database" };
                say!("{} {} '{}': {where_}. Delete or restore it?", paint(&Style::new().yellow().bold(), "?"), s(e, "design_type"), s(e, "name"));
                say!("    --delete-file \"{0}\"  or  --restore \"{0}\"", s(q, "file"));
            }
        }
    }
}

/// Asks the questions in the terminal; returns the decisions made.
fn ask(qs: &[Value]) -> Vec<Value> {
    use dialoguer::Select;
    use dialoguer::theme::ColorfulTheme;
    let theme = ColorfulTheme::default();
    let mut out = Vec::new();
    let mut taken: HashSet<String> = HashSet::new();
    for q in qs {
        let file = s(q, "file");
        match s(q, "kind") {
            "rename_or_create" => {
                let cands: Vec<&Value> = q["candidates"].as_array().into_iter().flatten().filter(|c| !taken.contains(s(c, "file"))).collect();
                let mut items: Vec<String> = cands
                    .iter()
                    .map(|c| format!("~ rename   '{}' → {file}  ({}, {:.0}% similar)", s(&c["element"], "name"), s(c, "file"), c["similarity"].as_f64().unwrap_or(0.0) * 100.0))
                    .collect();
                items.push(format!("+ create   a new element from {file}"));
                items.push("  skip     decide later".into());
                let Ok(i) = Select::with_theme(&theme).with_prompt(format!("{file} is new. Was an element renamed?")).items(&items).default(0).interact() else { break };
                if i < cands.len() {
                    taken.insert(s(cands[i], "file").to_string());
                    out.push(json!({"decision": "rename", "from": s(cands[i], "file"), "to": file}));
                } else if i == cands.len() {
                    out.push(json!({"decision": "create", "file": file}));
                }
            }
            _ => {
                let e = &q["element"];
                let what = format!("{} '{}'", s(e, "design_type"), s(e, "name"));
                let (prompt, items) = if s(q, "deleted_in") == "files" {
                    (format!("The file of {what} was removed ({file})."), [format!("× delete   remove {what} from the database"), format!("↺ restore  write {file} again from the database"), "  skip     decide later".to_string()])
                } else {
                    (format!("{what} was deleted in the database."), [format!("× remove   delete {file}"), format!("↺ restore  re-create {what} from {file}"), "  skip     decide later".to_string()])
                };
                let Ok(i) = Select::with_theme(&theme).with_prompt(prompt).items(&items).default(2).interact() else { break };
                match i {
                    0 => out.push(json!({"decision": "delete", "file": file})),
                    1 => out.push(json!({"decision": "restore", "file": file})),
                    _ => {}
                }
            }
        }
    }
    out
}

struct SyncOpts {
    project: PathBuf,
    direction: Option<String>,
    conflicts: Option<String>,
    delete: Option<bool>,
    dry_run: bool,
    json: bool,
    /// Ask the sync's questions in the terminal.
    interactive: bool,
    decisions: Vec<Value>,
}

fn sync_call(registry: &Registry, worker: &Worker, o: &SyncOpts, paths: &[PathBuf], decisions: &[Value]) -> Option<Value> {
    let args = json!({
        "project_path": o.project.display().to_string(),
        "direction": o.direction,
        "conflicts": o.conflicts,
        "delete": o.delete,
        "dry_run": o.dry_run,
        "paths": paths.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
        "decisions": decisions,
    });
    let out = registry.execute(worker, "project_sync", args);
    if o.json || !out.success {
        print_json(&out.envelope);
    } else {
        print_sync(&out.envelope["data"]);
    }
    out.success.then(|| out.envelope["data"].clone())
}

/// Runs one sync, then (in a terminal) asks its questions and syncs the answers; returns the
/// last result data, or None on failure (already reported).
fn sync_once(registry: &Registry, worker: &Worker, o: &SyncOpts, paths: &[PathBuf]) -> Option<Value> {
    let mut d = sync_call(registry, worker, o, paths, &o.decisions)?;
    // Questions already put to the user (answered or skipped): not asked again.
    let mut asked: HashSet<(String, String)> = HashSet::new();
    loop {
        let qs: Vec<Value> = d["questions"].as_array().into_iter().flatten().filter(|q| !asked.contains(&(s(q, "kind").to_string(), s(q, "file").to_string()))).cloned().collect();
        if qs.is_empty() || o.json {
            return Some(d);
        }
        if !o.interactive {
            print_questions(&qs);
            return Some(d);
        }
        asked.extend(qs.iter().map(|q| (s(q, "kind").to_string(), s(q, "file").to_string())));
        let answers = ask(&qs);
        if answers.is_empty() {
            return Some(d);
        }
        // Each sync applies the answers it gets, so a round sends only its own. An answer can
        // raise a question (a file created rather than renamed leaves the old element without
        // files): sync again and ask what is new.
        d = sync_call(registry, worker, o, paths, &answers)?;
    }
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
    say!("{} watching {} → {} {}", paint(&Style::new().cyan(), "◉"), p.root.display(), p.database_path, paint(&Style::new().dim(), "(Ctrl-C to stop)"));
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
            say!("{} {} {} file(s) changed", paint(&Style::new().dim(), stamp()), paint(&Style::new().cyan(), "●"), paths.len());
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
                say!("{} {} database design changed", paint(&Style::new().dim(), stamp()), paint(&Style::new().cyan(), "●"));
                if let Some(d) = sync_once(registry, worker, o, &[]) {
                    last_db = d["design_modified"].as_str().map(str::to_string).or(m);
                }
                last = scan(&p);
            }
        }
    }
    say!("{} {} stopped", paint(&Style::new().dim(), stamp()), paint(&Style::new().cyan(), "◉"));
    ExitCode::SUCCESS
}

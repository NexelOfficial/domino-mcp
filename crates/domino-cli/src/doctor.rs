//! `domino-mcp doctor`: read-only diagnosis of the local Notes/Domino runtime.

use std::process::ExitCode;

use domino_core::runtime::{self, BinaryArch};
use domino_core::{ErrorCode, Worker};
use domino_mcp_server::config::LoadedConfig;
use serde_json::json;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Level {
    Ok,
    Warn,
    Fail,
    Info,
}

struct Check {
    level: Level,
    name: &'static str,
    detail: String,
}

pub fn run(loaded: LoadedConfig, as_json: bool) -> ExitCode {
    let mut checks: Vec<Check> = Vec::new();
    let mut push = |level, name, detail: String| checks.push(Check { level, name, detail });

    push(Level::Info, "application", format!("domino-mcp {} ({} {})", env!("CARGO_PKG_VERSION"), std::env::consts::OS, BinaryArch::current().name()));
    match &loaded.source {
        Some(p) => push(Level::Info, "configuration", format!("loaded {}", p.display())),
        None => push(Level::Info, "configuration", "none (defaults)".into()),
    }

    // 1. Discovery (no loading yet).
    let location = runtime::discover(&loaded.core.runtime);
    match &location {
        Ok(loc) => push(Level::Ok, "runtime library", format!("{} (found via {:?})", loc.library_path.display(), loc.source)),
        Err(e) => push(Level::Fail, "runtime library", e.message.clone()),
    }
    if let Ok(path) = std::env::var("PATH") {
        let lib = domino_sys_name();
        let on_path = std::env::split_paths(&path).any(|d| d.is_absolute() && d.join(lib).is_file());
        push(
            if on_path { Level::Ok } else { Level::Warn },
            "PATH",
            if on_path {
                "the Notes program directory is on PATH".into()
            } else {
                "the Notes program directory is not on PATH; discovery fell back to other locations. MCP clients started from the desktop may inherit a different PATH than your terminal".into()
            },
        );
    }

    // 2. Architecture and version from the file itself.
    if let Ok(loc) = &location {
        match runtime::binary_arch(&loc.library_path) {
            Ok(arch) if arch == BinaryArch::current() => push(Level::Ok, "architecture", format!("runtime is {}, matching this executable", arch.name())),
            Ok(arch) => push(
                Level::Fail,
                "architecture",
                format!("runtime is {} but this executable is {}; a {} build of domino-mcp is required", arch.name(), BinaryArch::current().name(), arch.name()),
            ),
            Err(e) => push(Level::Fail, "architecture", format!("cannot read runtime binary header: {e}")),
        }
        match runtime::library_version(&loc.library_path) {
            Some(v) if v.at_least(12, 0, 2) => push(Level::Ok, "runtime version", format!("{} (minimum 12.0.2)", v.display)),
            Some(v) => push(Level::Fail, "runtime version", format!("{} is older than the supported minimum 12.0.2", v.display)),
            None => push(Level::Warn, "runtime version", "version resource not readable; version-dependent features are detected by symbol".into()),
        }
        let ini_candidates = [loc.program_dir.join("notes.ini")];
        if let Some(ini) = &loaded.core.runtime.notes_ini {
            push(if ini.is_file() { Level::Ok } else { Level::Fail }, "notes.ini", format!("configured: {}", ini.display()));
        } else if let Some(found) = ini_candidates.iter().find(|p| p.is_file()) {
            push(Level::Ok, "notes.ini", format!("{}", found.display()));
        } else {
            push(Level::Info, "notes.ini", "not in the program directory; the runtime resolves it (multi-user installs keep it in the user data directory)".into());
        }
    }

    // 3. Load + initialize on a worker thread (the same path the server uses).
    let mut identity_name = None;
    if location.is_ok() {
        let worker = Worker::start(loaded.core.clone());
        let st = worker.startup().clone();
        match &st.error {
            None => push(Level::Ok, "initialization", format!("NotesInitExtended succeeded in {} ms", st.init_duration_ms)),
            Some(e) => {
                let hint = match e.code {
                    ErrorCode::IncompatibleRuntimeArchitecture => "",
                    ErrorCode::AuthenticationRequired => " The Notes ID requires a password that could not be supplied non-interactively.",
                    _ => " Check that Notes has been set up at least once for this user (notes.ini, ID file and data directory exist).",
                };
                push(Level::Fail, "initialization", format!("{}{}", e.message, hint));
            }
        }
        let missing: Vec<&str> = st.symbols.iter().filter(|s| s.required && !s.available).map(|s| s.name).collect();
        if !st.symbols.is_empty() {
            if missing.is_empty() {
                push(Level::Ok, "required API symbols", format!("{} required functions present", st.symbols.iter().filter(|s| s.required).count()));
            } else {
                push(Level::Fail, "required API symbols", format!("missing: {}", missing.join(", ")));
            }
            let optional_missing: Vec<String> = st.symbols.iter().filter(|s| !s.required && !s.available).map(|s| format!("{} ({})", s.name, s.used_for)).collect();
            if optional_missing.is_empty() {
                push(Level::Ok, "optional API symbols", "all present".into());
            } else {
                push(Level::Warn, "optional API symbols", format!("unavailable: {}", optional_missing.join(", ")));
            }
        }
        if let Some(rt) = &st.runtime {
            push(Level::Info, "data directory", rt.data_dir.clone().unwrap_or_else(|| "unknown".into()));
        }
        match (&st.identity, &st.identity_error) {
            (Some(id), _) => {
                identity_name = Some(id.canonical_name.clone());
                push(Level::Ok, "identity", id.canonical_name.clone())
            }
            (None, Some(e)) => push(Level::Fail, "identity", e.message.clone()),
            _ => {}
        }
        if st.initialized {
            push(
                Level::Info,
                "authentication",
                "operations that need the private key (signing, server sessions) can need the ID password. When the Notes client shares its password with other Notes programs (the Notes security setting), no prompt appears. Otherwise the runtime may prompt for it, which an MCP client cannot answer: run a signing or server operation once with `domino-mcp call` in a terminal to see whether a prompt appears. A refused or aborted password is reported as AUTHENTICATION_REQUIRED".into(),
            );
        }
        worker.shutdown();
    }

    let failed = checks.iter().any(|c| c.level == Level::Fail);
    if as_json {
        let list: Vec<_> = checks
            .iter()
            .map(|c| json!({"check": c.name, "status": match c.level { Level::Ok => "ok", Level::Warn => "warn", Level::Fail => "fail", Level::Info => "info" }, "detail": c.detail}))
            .collect();
        println!("{}", serde_json::to_string_pretty(&json!({"healthy": !failed, "identity": identity_name, "checks": list})).unwrap_or_default());
    } else {
        for c in &checks {
            let tag = match c.level {
                Level::Ok => "[ ok ]",
                Level::Warn => "[warn]",
                Level::Fail => "[FAIL]",
                Level::Info => "[info]",
            };
            println!("{tag} {:<22} {}", c.name, c.detail);
        }
        println!();
        println!("{}", if failed { "Problems found." } else { "The Notes runtime is usable." });
    }
    if failed { ExitCode::FAILURE } else { ExitCode::SUCCESS }
}

fn domino_sys_name() -> &'static str {
    if cfg!(windows) { "nnotes.dll" } else { "libnotes.so" }
}

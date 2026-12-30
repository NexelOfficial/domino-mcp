//! `domino-mcp`: native HCL Domino MCP server and diagnostics CLI.

mod docs;
mod doctor;
mod project;
mod tooldoc;

use std::io::Write as _;
use std::io::Read;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use clap::{Parser, Subcommand};
use domino_core::Worker;
use domino_mcp_server::config::{self, LoadedConfig, LoggingSection};
use domino_mcp_server::registry::Registry;
use domino_mcp_server::{DominoServer, serve_stdio};

#[derive(Parser)]
#[command(name = "domino-mcp", version, about = "Native HCL Notes/Domino MCP server (STDIO) built on the Domino C API")]
struct Cli {
    /// Optional configuration file (default: %APPDATA%\domino-mcp\config.toml or
    /// ~/.config/domino-mcp/config.toml when present, or DOMINO_MCP_CONFIG).
    #[arg(long, global = true)]
    config: Option<PathBuf>,
    /// Log level override (error, warn, info, debug, trace).
    #[arg(long, global = true)]
    log_level: Option<String>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Run the MCP server over STDIO (the default when no command is given).
    Serve,
    /// Diagnose the Notes runtime, architecture, configuration and identity. Changes nothing.
    Doctor {
        #[arg(long)]
        json: bool,
    },
    /// Print version information.
    Version,
    /// Print runtime capabilities and the design capability matrix as JSON.
    Capabilities,
    /// List available tools.
    Tools {
        /// Print full definitions including input schemas as JSON.
        #[arg(long)]
        json: bool,
        /// Print the Markdown tool reference (docs/mcp-tools.md).
        #[arg(long, conflicts_with = "json")]
        markdown: bool,
    },
    /// Projects: sync a source tree (for example a Git working copy) with a database.
    Project {
        #[command(subcommand)]
        command: project::ProjectCommand,
    },
    /// Write the generated documentation pages (tool, CLI and project file reference).
    Docs {
        /// The documentation directory.
        #[arg(long, default_value = "docs")]
        out: PathBuf,
    },
    /// Run one tool outside MCP and print the JSON response.
    Call {
        /// Tool name, e.g. database_get_info.
        tool: String,
        /// JSON file with the tool arguments (`-` for stdin).
        #[arg(long, short)]
        input: Option<PathBuf>,
        /// Tool arguments as inline JSON.
        #[arg(long, short, conflicts_with = "input")]
        args: Option<String>,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let loaded = match config::load(cli.config.as_deref()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    let command = cli.command.unwrap_or(Command::Serve);
    #[cfg(target_os = "linux")]
    if !matches!(command, Command::Version | Command::Tools { .. } | Command::Docs { .. }) {
        if let Err(e) = domino_core::runtime::ensure_environment(&loaded.core.runtime) {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    }
    match command {
        Command::Serve => serve(loaded, cli.log_level),
        Command::Doctor { json } => {
            init_logging(&loaded.logging, cli.log_level.as_deref().or(Some("warn")));
            doctor::run(loaded, json)
        }
        Command::Version => {
            println!("domino-mcp {}", env!("CARGO_PKG_VERSION"));
            println!("platform: {} {}", std::env::consts::OS, std::env::consts::ARCH);
            println!("C API baseline: Notes/Domino 12.0.2 (bindings generated from the 14.5.1 Toolkit headers)");
            ExitCode::SUCCESS
        }
        Command::Capabilities => {
            init_logging(&loaded.logging, cli.log_level.as_deref().or(Some("warn")));
            call_tool(loaded, "runtime_get_capabilities", serde_json::json!({}))
        }
        Command::Tools { json, markdown } => {
            let registry = Registry::new(loaded.server.clone());
            if markdown {
                print!("{}", tooldoc::markdown(&registry));
            } else if json {
                let defs: Vec<_> = registry
                    .tools()
                    .iter()
                    .map(|t| {
                        serde_json::json!({
                            "name": t.name,
                            "description": t.description,
                            "effect": t.effect,
                            "idempotent": t.idempotent,
                            "database_scoped": t.database_scoped,
                            "requires_features": t.features.iter().map(|f| f.key()).collect::<Vec<_>>(),
                            "input_schema": *t.input_schema,
                        })
                    })
                    .collect();
                println!("{}", serde_json::to_string_pretty(&defs).unwrap_or_default());
            } else {
                for t in registry.tools() {
                    let effect = match t.effect {
                        domino_mcp_server::registry::Effect::ReadOnly => "read",
                        domino_mcp_server::registry::Effect::Write => "write",
                        domino_mcp_server::registry::Effect::Destructive => "destructive",
                    };
                    let first = t.description.split(". ").next().unwrap_or_default();
                    println!("{:<34} {:<12} {}", t.name, effect, first);
                }
                println!("\n{} tools", registry.tools().len());
            }
            ExitCode::SUCCESS
        }
        Command::Project { command } => {
            // info: progress of long exports and comparisons (large or remote designs).
            let level = cli.log_level.as_deref().unwrap_or("warn,domino_core::ops::srcctl=info,domino_core::ops::project=info");
            if loaded.logging.file.is_none() && !loaded.logging.format.eq_ignore_ascii_case("json") {
                project::init_logging(level);
            } else {
                init_logging(&loaded.logging, Some(level));
            }
            project::run(loaded, command)
        }
        Command::Docs { out } => {
            let registry = Registry::new(loaded.server.clone());
            match docs::write_all(&registry, &out) {
                Ok(files) => {
                    for f in files {
                        println!("{f}");
                    }
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        Command::Call { tool, input, args } => {
            init_logging(&loaded.logging, cli.log_level.as_deref().or(Some("warn")));
            let text = match (input, args) {
                (Some(p), _) if p.as_os_str() == "-" => {
                    let mut s = String::new();
                    if let Err(e) = std::io::stdin().read_to_string(&mut s) {
                        eprintln!("error: cannot read stdin: {e}");
                        return ExitCode::from(2);
                    }
                    s
                }
                (Some(p), _) => match std::fs::read_to_string(&p) {
                    Ok(s) => s,
                    Err(e) => {
                        eprintln!("error: cannot read {}: {e}", p.display());
                        return ExitCode::from(2);
                    }
                },
                (None, Some(a)) => a,
                (None, None) => "{}".to_string(),
            };
            let value: serde_json::Value = match serde_json::from_str(&text) {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("error: arguments are not valid JSON: {e}");
                    return ExitCode::from(2);
                }
            };
            call_tool(loaded, &tool, value)
        }
    }
}

fn call_tool(loaded: LoadedConfig, tool: &str, args: serde_json::Value) -> ExitCode {
    let registry = Registry::new(loaded.server.clone());
    if registry.get(tool).is_none() {
        eprintln!("error: unknown tool '{tool}' (see `domino-mcp tools`)");
        return ExitCode::from(2);
    }
    // Keep the JSON result on stdout clean: runtime console messages (for example database
    // consistency checks) go to stderr.
    let mut out: Box<dyn std::io::Write> = match domino_mcp_server::stdio::take_protocol_stdout() {
        Ok(f) => Box::new(f),
        Err(_) => Box::new(std::io::stdout()),
    };
    let worker = Worker::start(loaded.core);
    let outcome = registry.execute(&worker, tool, args);
    worker.shutdown();
    let _ = writeln!(out, "{}", serde_json::to_string_pretty(&outcome.envelope).unwrap_or_default());
    let _ = out.flush();
    if outcome.success { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

fn serve(loaded: LoadedConfig, log_level: Option<String>) -> ExitCode {
    // Claim stdout for the protocol before anything (including the Notes runtime) can print.
    let protocol_out = match domino_mcp_server::stdio::take_protocol_stdout() {
        Ok(f) => f,
        Err(e) => {
            eprintln!("error: cannot set up the STDIO transport: {e}");
            return ExitCode::FAILURE;
        }
    };
    init_logging(&loaded.logging, log_level.as_deref());
    if let Some(src) = &loaded.source {
        tracing::info!(config = %src.display(), "configuration loaded");
    }
    let registry = Arc::new(Registry::new(loaded.server.clone()));
    let worker = Arc::new(Worker::start(loaded.core));
    match &worker.startup().error {
        Some(e) => tracing::error!(error = %e, "Notes runtime unavailable; tools will report this error"),
        None => tracing::info!(
            identity = worker.startup().identity.as_ref().map(|i| i.canonical_name.as_str()).unwrap_or("?"),
            version = worker.startup().library_version.as_ref().map(|v| v.display.as_str()).unwrap_or("?"),
            "Notes runtime initialized"
        ),
    }
    let runtime = match tokio::runtime::Builder::new_multi_thread().enable_all().worker_threads(2).build() {
        Ok(r) => r,
        Err(e) => {
            tracing::error!(error = %e, "cannot start async runtime");
            return ExitCode::FAILURE;
        }
    };
    let server = DominoServer::new(registry, worker.clone());
    let result = runtime.block_on(async move {
        tokio::select! {
            r = serve_stdio(server, protocol_out) => r,
            _ = tokio::signal::ctrl_c() => {
                tracing::info!("interrupted");
                Ok(())
            }
        }
    });
    runtime.shutdown_timeout(std::time::Duration::from_secs(5));
    match Arc::try_unwrap(worker) {
        Ok(w) => w.shutdown(),
        Err(arc) => drop(arc),
    }
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!(error = %e, "server error");
            ExitCode::FAILURE
        }
    }
}

fn init_logging(cfg: &LoggingSection, level_override: Option<&str>) {
    use tracing_subscriber::EnvFilter;
    let level = level_override.unwrap_or(&cfg.level).to_string();
    let filter = EnvFilter::try_from_env("DOMINO_MCP_LOG").unwrap_or_else(|_| EnvFilter::new(level));
    let builder = tracing_subscriber::fmt().with_env_filter(filter).with_target(false);
    let file = cfg.file.as_ref().and_then(|p| {
        if let Some(parent) = p.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        std::fs::OpenOptions::new().create(true).append(true).open(p).ok()
    });
    let json = cfg.format.eq_ignore_ascii_case("json");
    let _ = match (file, json) {
        (Some(f), true) => builder.json().with_writer(std::sync::Mutex::new(f)).with_ansi(false).try_init(),
        (Some(f), false) => builder.with_writer(std::sync::Mutex::new(f)).with_ansi(false).try_init(),
        (None, true) => builder.json().with_writer(std::io::stderr).try_init(),
        (None, false) => builder.with_writer(std::io::stderr).with_ansi(false).try_init(),
    };
}

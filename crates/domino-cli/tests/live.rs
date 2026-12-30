//! End-to-end test against the local Notes/Domino runtime, through the MCP STDIO protocol.
//!
//! Skipped unless `DOMINO_MCP_LIVE_TESTS=1`. It needs a working 64-bit Notes or Domino
//! installation whose ID can sign without a password prompt (see docs/installation.md).
//!
//! Everything happens in a new temporary directory: the test creates its own scratch database
//! there, imports the design in `fixtures/dxl`, and deletes the database and directory at the end.
//! It never opens any other database.
//!
//! ```text
//! DOMINO_MCP_LIVE_TESTS=1 cargo test -p domino-cli --test live -- --nocapture
//! ```
//!
//! On Linux, or for an ID with a password, `DOMINO_MCP_LIVE_NOTES_INI` and
//! `DOMINO_MCP_LIVE_PASSWORD_FILE` set `[domino] notes_ini` and `password_file`.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

const IDLE_TIMEOUT_SECONDS: u64 = 2;
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(180);

fn enabled() -> bool {
    std::env::var("DOMINO_MCP_LIVE_TESTS").is_ok_and(|v| v == "1")
}

/// Forward-slash form of an absolute path, as tools and the configuration accept it.
fn slash(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

/// A new directory under the system temp directory, removed on drop.
struct ScratchDir(PathBuf);

impl ScratchDir {
    fn new() -> Self {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("domino-mcp-live-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create scratch directory");
        ScratchDir(dir)
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Minimal MCP client over the server's STDIO.
struct Client {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<String>,
    next_id: u64,
}

impl Client {
    fn start(config: &Path, stderr_log: &Path) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_domino-mcp"))
            .arg("serve")
            .arg("--config")
            .arg(config)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(std::fs::File::create(stderr_log).expect("create stderr log"))
            .spawn()
            .expect("start domino-mcp");
        let stdout = child.stdout.take().unwrap();
        let (tx, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let stdin = child.stdin.take();
        let mut c = Client { child, stdin, lines, next_id: 1 };
        let init = c.request(
            "initialize",
            json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "domino-mcp-live-test", "version": "0" } }),
        );
        assert!(init["result"]["serverInfo"]["name"].is_string(), "initialize failed: {init}");
        c.send(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
        c
    }

    fn send(&mut self, msg: &Value) {
        let stdin = self.stdin.as_mut().expect("stdin open");
        writeln!(stdin, "{msg}").expect("write to server");
        stdin.flush().expect("flush");
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        let deadline = Instant::now() + RESPONSE_TIMEOUT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let line = self.lines.recv_timeout(left).unwrap_or_else(|_| panic!("no response to {method} within {RESPONSE_TIMEOUT:?}"));
            let msg: Value = serde_json::from_str(&line).unwrap_or_else(|e| panic!("stdout carried a non-JSON line ({e}): {line}"));
            if msg["id"] == json!(id) {
                return msg;
            }
        }
    }

    /// Calls a tool and returns the response envelope.
    fn call(&mut self, tool: &str, args: Value) -> Value {
        let r = self.request("tools/call", json!({ "name": tool, "arguments": args }));
        assert!(r.get("error").is_none(), "{tool}: protocol error {}", r["error"]);
        let env = r["result"]["structuredContent"].clone();
        assert!(env.is_object(), "{tool}: no structured content in {r}");
        assert_eq!(env["operation"], tool);
        env
    }

    /// Calls a tool that must succeed and returns its `data`.
    fn ok(&mut self, tool: &str, args: Value) -> Value {
        let env = self.call(tool, args);
        assert_eq!(env["success"], true, "{tool} failed: {}", env["error"]);
        env["data"].clone()
    }

    /// Calls a tool that must fail and returns the error code.
    fn err(&mut self, tool: &str, args: Value) -> String {
        let env = self.call(tool, args);
        assert_eq!(env["success"], false, "{tool} unexpectedly succeeded: {}", env["data"]);
        env["error"]["code"].as_str().unwrap_or_default().to_string()
    }

    /// Closes stdin and waits for the server to exit.
    fn shutdown(mut self) -> std::process::ExitStatus {
        drop(self.stdin.take());
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            if let Some(status) = self.child.try_wait().expect("wait for server") {
                return status;
            }
            assert!(Instant::now() < deadline, "server did not exit within 60 s after stdin closed");
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        if let Ok(None) = self.child.try_wait() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap().join("fixtures/dxl")
}

#[test]
fn live_end_to_end() {
    if !enabled() {
        eprintln!("skipped: set DOMINO_MCP_LIVE_TESTS=1 to run against the local Notes runtime");
        return;
    }
    let scratch = ScratchDir::new();
    let dir = scratch.0.clone();
    let fixtures = std::path::absolute(fixtures()).unwrap();
    let config = dir.join("config.toml");
    let domino: String = [("notes_ini", "DOMINO_MCP_LIVE_NOTES_INI"), ("password_file", "DOMINO_MCP_LIVE_PASSWORD_FILE")]
        .iter()
        .filter_map(|(key, var)| std::env::var(var).ok().map(|value| format!("{key} = '{value}'\n")))
        .collect();
    std::fs::write(
        &config,
        format!(
            "[domino]\n{domino}\n[cache]\nidle_timeout_seconds = {IDLE_TIMEOUT_SECONDS}\n\n\
             [features]\nagent_execution = true\n\n\
             [snapshots]\nenabled = true\ndirectory = '{snap}'\n\n\
             [filesystem]\nallowed_dirs = ['{dir}', '{fx}']\n\n\
             [safety]\nconfirm_destructive = true\n",
            snap = slash(&dir.join("snapshots")),
            dir = slash(&dir),
            fx = slash(&fixtures),
        ),
    )
    .unwrap();

    let mut c = Client::start(&config, &dir.join("server.stderr.log"));

    // Tool catalogue.
    let tools = c.request("tools/list", json!({}));
    let names: Vec<&str> = tools["result"]["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
    for t in ["runtime_get_info", "database_create", "design_update_source", "application_export_source", "agent_run"] {
        assert!(names.contains(&t), "tool {t} missing");
    }

    let info = c.ok("runtime_get_info", json!({}));
    assert!(info.is_object());

    // A new scratch database inside the scratch directory.
    let db = slash(&dir.join("live.nsf"));
    c.ok("database_create", json!({ "database_path": db, "title": "domino-mcp live test" }));

    // Replication state: reported, changed without touching the replica ID, and set on a new copy.
    let before = c.ok("database_get_info", json!({ "database_path": db }));
    assert_eq!(before["replication_state"], "enabled");
    for state in ["disabled", "never", "enabled"] {
        let updated = c.ok("database_update", json!({ "database_path": db, "replication_state": state }));
        assert_eq!(updated["replication_state"], state);
        // Read again through a new handle.
        c.ok("database_close", json!({ "database_path": db }));
        let info = c.ok("database_get_info", json!({ "database_path": db }));
        assert_eq!(info["replication_state"], state);
        assert_eq!(info["replica_id"], before["replica_id"]);
        assert_eq!(info["title"], before["title"]);
    }
    let copy = slash(&dir.join("replica.nsf"));
    let copied = c.ok(
        "database_copy",
        json!({ "database_path": db, "destination_path": copy, "replica": true, "replication_state": "disabled" }),
    );
    assert_eq!(copied["info"]["replication_state"], "disabled");
    assert_eq!(copied["info"]["replica_id"], before["replica_id"]);
    assert_eq!(c.ok("database_get_info", json!({ "database_path": db }))["replication_state"], "enabled");
    c.ok("database_delete", json!({ "database_path": copy, "confirm": true }));

    // Design from the fixtures; the library first, because the form uses it.
    for (design_type, file) in [
        ("script_library", "scriptlibrary-contactutils.dxl"),
        ("form", "form-contact.dxl"),
        ("view", "view-contacts.dxl"),
        ("agent", "agent-count-contacts.dxl"),
        ("agent", "agent-mark-reviewed.dxl"),
    ] {
        let d = c.ok("design_create", json!({ "database_path": db, "design_type": design_type, "input_path": slash(&fixtures.join(file)) }));
        assert_eq!(d["element"]["design_type"], design_type, "{file}");
    }
    let v = c.ok("application_validate_design", json!({ "database_path": db }));
    assert_eq!(v["errors"], 0, "validation: {v}");

    // Selector rules.
    assert_eq!(c.err("design_get", json!({ "database_path": db, "design_type": "view", "name": "Contact" })), "DESIGN_NOT_FOUND");
    let form = c.ok("design_get", json!({ "database_path": db, "name": "contact", "design_type": "form" }));
    let form_unid = form["unid"].as_str().unwrap().to_string();

    // Documents, computed fields, views and searches.
    let d = c.ok(
        "document_create",
        json!({ "database_path": db, "form": "Contact", "compute_with_form": true,
                "items": { "Name": "Ada Example", "Email": "ada@example.com", "Company": "Example Ltd" } }),
    );
    assert_eq!(d["compute_with_form"]["valid"], true);
    let doc = c.ok("document_get", json!({ "database_path": db, "unid": d["unid"] }));
    assert_eq!(doc["items"]["DisplayName"], "Ada Example (Example Ltd)");
    assert_eq!(
        c.err("document_create", json!({ "database_path": db, "form": "Contact", "compute_with_form": true, "items": { "Name": "" } })),
        "INVALID_PARAMETER",
        "input validation must reject an empty name"
    );
    let entries = c.ok("view_get_entries", json!({ "database_path": db, "view": "contacts" }));
    assert_eq!(entries["count"], 1);
    assert_eq!(entries["entries"][0]["values"]["Name"], "Ada Example");
    assert_eq!(c.ok("search_formula", json!({ "database_path": db, "formula": "Form = \"Contact\"" }))["count"], 1);
    assert_eq!(c.ok("dql_query", json!({ "database_path": db, "query": "Name = 'Ada Example'" }))["count"], 1);

    // Source edits: dry run, revision checks, compile failure, verified save.
    let lib = json!({ "database_path": db, "design_type": "script_library", "name": "ContactUtils" });
    let src = c.ok("design_get_source", lib.clone());
    let rev = src["element"]["revision"].as_str().unwrap().to_string();
    let edit = |old: &str, new: &str, extra: Value| {
        let mut a = lib.clone();
        a.as_object_mut().unwrap().extend(json!({ "operation": "replace_text", "old_text": old, "new_text": new }).as_object().unwrap().clone());
        a.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        a
    };
    let dry = c.ok("design_update_source", edit("at + 1", "at + 2", json!({ "dry_run": true })));
    assert_eq!(dry["source_saved"], false);
    assert!(dry["diff"].as_str().unwrap().contains("at + 2"));
    assert_eq!(c.err("design_update_source", edit("End Function", "End Functio", json!({}))), "COMPILATION_FAILED");
    let up = c.ok("design_update_source", edit("at + 1", "at + 2", json!({ "expected_revision": rev })));
    assert_eq!(up["design_verified"], true);
    assert_eq!(up["compilation"]["status"], "compiled");
    assert_eq!(up["runtime_verified"], false);
    assert_eq!(c.err("design_update_source", edit("at + 2", "at + 3", json!({ "expected_revision": rev }))), "REVISION_CONFLICT");

    // Raw design writes are off by default.
    assert_eq!(
        c.err("document_set_item", json!({ "database_path": db, "unid": form_unid, "name": "X", "value": "y" })),
        "FEATURE_DISABLED"
    );

    // Signing and running an agent.
    assert_eq!(c.err("agent_run", json!({ "database_path": db, "name": "countcontacts" })), "ACCESS_DENIED", "unsigned agents must be refused");
    let signed = c.ok("design_sign", json!({ "database_path": db, "design_types": ["agent"] }));
    assert_eq!(signed["failed"].as_array().map(Vec::len), Some(0), "signing: {signed}");
    let run = c.ok("agent_run", json!({ "database_path": db, "name": "countcontacts" }));
    assert_eq!(run["output"].as_str().unwrap().trim(), "contacts: 1");

    // Source control round trip.
    let out = dir.join("src");
    let src_args = json!({ "database_path": db, "output_dir": slash(&out) });
    let ex = c.ok("application_export_source", src_args.clone());
    assert!(ex["exported"].as_u64().unwrap() >= 5, "export: {ex}");
    let again = c.ok("application_export_source", src_args);
    assert_eq!(again["files_written"].as_array().map(Vec::len), Some(0), "re-export must be byte-identical: {again}");
    let in_args = json!({ "database_path": db, "input_dir": slash(&out) });
    let diff = c.ok("application_diff", in_args.clone());
    assert_eq!(diff["summary"].as_object().unwrap().keys().collect::<Vec<_>>(), vec!["unchanged"], "diff: {}", diff["summary"]);

    let manifest: Value = serde_json::from_str(&std::fs::read_to_string(out.join("manifest.json")).unwrap()).unwrap();
    let file = manifest["elements"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["name"] == "ContactUtils")
        .and_then(|e| e["units"][0]["file"].as_str())
        .expect("ContactUtils source file in manifest")
        .to_string();
    let path = out.join(&file);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("at + 2"));
    std::fs::write(&path, text.replace("at + 2", "at + 1")).unwrap();

    let diff = c.ok("application_diff", in_args.clone());
    assert_eq!(diff["summary"]["modified_in_files"], 1, "diff: {}", diff["summary"]);
    let preview = c.ok("application_import_preview", in_args.clone());
    assert_eq!(preview["summary"]["update"], 1, "preview: {}", preview["summary"]);
    let imported = c.ok("application_import_source", in_args.clone());
    let action = &imported["actions"][0];
    assert_eq!(action["outcome"], "updated", "import: {imported}");
    assert_eq!(action["verified"], true, "import: {imported}");
    let src = c.ok("design_get_source", lib.clone());
    assert!(src["units"][0]["text"].as_str().unwrap().contains("at + 1"));
    let diff = c.ok("application_diff", in_args);
    assert_eq!(diff["summary"].as_object().unwrap().keys().collect::<Vec<_>>(), vec!["unchanged"], "diff: {}", diff["summary"]);

    // Snapshots were taken before the replacements and can be listed.
    let snaps = c.ok("design_list_snapshots", json!({ "database_path": db }));
    assert!(snaps["count"].as_u64().unwrap() >= 1);

    // Idle handles close after the configured timeout.
    let first = c.call("database_get_info", json!({ "database_path": db }));
    assert_eq!(first["metadata"]["idle_timeout_seconds"], IDLE_TIMEOUT_SECONDS);
    let status = c.ok("database_get_cache_status", json!({ "database_path": db }));
    assert_eq!(status["entries"][0]["open"], true);
    std::thread::sleep(Duration::from_millis(IDLE_TIMEOUT_SECONDS * 1000 + 1500));
    let status = c.ok("database_get_cache_status", json!({ "database_path": db }));
    assert_eq!(status["entries"][0]["open"], false, "handle still open after the idle timeout: {status}");
    let reopened = c.call("database_get_info", json!({ "database_path": db }));
    assert_eq!(reopened["metadata"]["database_handle_reused"], false);

    // Deletion needs confirmation here (confirm_destructive) and removes the file.
    assert_eq!(c.err("database_delete", json!({ "database_path": db })), "INVALID_PARAMETER");
    c.ok("database_delete", json!({ "database_path": db, "confirm": true }));
    assert!(!dir.join("live.nsf").exists());

    let status = c.shutdown();
    assert!(status.success(), "server exit status {status}");
}

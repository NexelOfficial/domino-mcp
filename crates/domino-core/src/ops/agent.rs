//! Agent tools: information, compilation, enable/disable and (opt-in) execution.
//!
//! Agents are never run as a side effect of any other operation. `agent_run` runs with
//! `AGENT_SECURITY_ON` (the signer's restrictions apply) and without `AGENT_REOPEN_DB` (the
//! database stays open with the current identity's access): it never raises privileges.

use serde::{Deserialize, Serialize};

use crate::database::Database;
use crate::design::element::{self, DesignEntry, SignatureInfo};
use crate::design::structure::{self, AgentStructure};
use crate::design::DesignType;
use crate::dxl::{ExportFormat, Exporter};
use crate::error::{DominoError, ErrorCode, Result, check};
use crate::idtable::IdTable;
use crate::item::ItemValue;
use crate::note::{Note, NoteRef};
use crate::runtime::api;
use crate::{Access, Session};

use super::design::{check_revision, repair_import_artifacts, open_full, reread, selector};
use super::source::{CompileResult, compile_element};

fn yes() -> bool {
    true
}

fn resolve_agent(db: &Database, name: &Option<String>, unid: &Option<String>, note_id: &Option<String>) -> Result<DesignEntry> {
    let e = element::resolve(db, &selector(Some(DesignType::Agent), name, unid, note_id))?;
    if e.design_type != DesignType::Agent {
        return Err(DominoError::invalid(format!("'{}' is a {}, not an agent", e.name, e.design_type)));
    }
    Ok(e)
}

fn assist_flags(note: &Note) -> String {
    note.get_text("$AssistFlags", "").unwrap_or_default()
}

fn agent_dxl(s: &Session, note: &Note) -> Result<String> {
    Exporter::new(ExportFormat::Dxl, s.config.max_content_bytes.max(16 << 20))?.export_note(note)
}

/// Manual triggers (actions menu, agent list) have no enabled state that matters.
fn is_manual(trigger: Option<&str>) -> bool {
    matches!(trigger, Some("actionsmenu" | "agentlist"))
}

// ---------------------------------------------------------------------------------------------
// agent_get_info
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AgentArgs {
    pub database_path: String,
    /// Agent name or alias (case-insensitive).
    pub name: Option<String>,
    pub unid: Option<String>,
    pub note_id: Option<String>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct AgentInfo {
    pub element: DesignEntry,
    #[serde(flatten)]
    pub agent: AgentStructure,
    /// Raw `$AssistFlags` (E enabled, H hidden, P private, s run as signer, ...).
    pub assist_flags: String,
    /// Last run recorded in this replica (`$AssistLastRun`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_run: Option<String>,
    /// Documents processed by the last run (`$AssistDocCount`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_run_document_count: Option<u64>,
    /// Runs on behalf of this name instead of the signer (`$OnBehalfOf`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on_behalf_of: Option<String>,
    /// Run as web user (`IsRunAsWebUser`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run_as_web_user: Option<bool>,
    /// The runtime's own view of the enabled state (`AgentIsEnabled`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub native_enabled: Option<bool>,
    pub signature: SignatureInfo,
    pub notes: Vec<String>,
}

/// Open agent handle (`AgentOpen` / `AgentClose`).
struct AgentHandle(domino_sys::HAGENT);

impl AgentHandle {
    fn open(db: &Database, note_id: u32) -> Result<AgentHandle> {
        let mut h: domino_sys::HAGENT = std::ptr::null_mut();
        // SAFETY: valid database handle and output pointer.
        check(unsafe { api().AgentOpen(db.handle(), note_id, &mut h) }, || "AgentOpen".into())?;
        Ok(AgentHandle(h))
    }
}

impl Drop for AgentHandle {
    fn drop(&mut self) {
        // SAFETY: handle from AgentOpen, closed once.
        unsafe { api().AgentClose(self.0) };
    }
}

fn note_id_of(e: &DesignEntry) -> Result<u32> {
    u32::from_str_radix(e.note_id.trim_start_matches("0x").trim_start_matches("NT"), 16).map_err(|_| DominoError::internal(format!("invalid note id {}", e.note_id)))
}

pub fn get_info(s: &mut Session, a: AgentArgs) -> Result<AgentInfo> {
    s.with_db(&a.database_path, Access::Read, |s, db| {
        let e = resolve_agent(db, &a.name, &a.unid, &a.note_id)?;
        let note = open_full(db, &e)?;
        let agent = structure::agent(&agent_dxl(s, &note)?)?;
        let mut notes = Vec::new();
        let (native_enabled, run_as_web_user) = match AgentHandle::open(db, note_id_of(&e)?) {
            // SAFETY: open agent handle.
            Ok(h) => (Some(unsafe { api().AgentIsEnabled(h.0) } != 0), api().IsRunAsWebUser.as_ref().ok().map(|f| unsafe { f(h.0) } != 0)),
            Err(err) => {
                notes.push(format!("AgentOpen failed ({}); native enabled state unavailable", err.message));
                (None, None)
            }
        };
        if is_manual(agent.trigger.as_deref()) {
            notes.push("manually triggered agents run when a user starts them; the enabled state applies to scheduled and event-triggered agents".into());
        }
        Ok(AgentInfo {
            assist_flags: assist_flags(&note),
            last_run: note.get_text("$AssistLastRun", ", ").filter(|s| !s.is_empty()),
            last_run_document_count: note.get_text("$AssistDocCount", "").and_then(|s| s.trim().parse::<f64>().ok()).map(|n| n as u64),
            on_behalf_of: note.get_text("$OnBehalfOf", ", ").filter(|s| !s.is_empty()),
            run_as_web_user,
            native_enabled,
            signature: element::signature(&note),
            element: e,
            agent,
            notes,
        })
    })
}

// ---------------------------------------------------------------------------------------------
// agent_compile
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AgentCompileArgs {
    pub database_path: String,
    pub name: Option<String>,
    pub unid: Option<String>,
    pub note_id: Option<String>,
    /// Save the regenerated object code when compilation succeeds (default true).
    #[serde(default = "yes")]
    pub save: bool,
}

pub fn compile(s: &mut Session, a: AgentCompileArgs) -> Result<CompileResult> {
    let access = if a.save { Access::Write } else { Access::Read };
    s.with_db(&a.database_path, access, |s, db| {
        let e = resolve_agent(db, &a.name, &a.unid, &a.note_id)?;
        compile_element(s, db, &e, a.save)
    })
}

// ---------------------------------------------------------------------------------------------
// agent_enable / agent_disable
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EnableArgs {
    pub database_path: String,
    pub name: Option<String>,
    pub unid: Option<String>,
    pub note_id: Option<String>,
    /// Sign the agent with the current Notes ID after the change (default false). Scheduled
    /// agents run with the signer's rights and only while the signature verifies.
    #[serde(default)]
    pub sign: bool,
    pub expected_revision: Option<String>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct EnableResult {
    pub element: DesignEntry,
    pub enabled: bool,
    /// False when the agent already was in the requested state (nothing saved).
    pub changed: bool,
    pub previous_revision: String,
    pub assist_flags: String,
    pub signature: SignatureInfo,
    pub warnings: Vec<String>,
}

fn set_enabled(s: &mut Session, a: EnableArgs, enable: bool) -> Result<EnableResult> {
    if a.sign && !s.config.features.signing {
        return Err(DominoError::new(
            ErrorCode::FeatureDisabled,
            "sign=true requires [features].signing = true in the configuration",
        ));
    }
    s.with_db(&a.database_path, Access::Write, |s, db| {
        let e = resolve_agent(db, &a.name, &a.unid, &a.note_id)?;
        check_revision(&e, a.expected_revision.as_deref())?;
        let note = open_full(db, &e)?;
        let agent = structure::agent(&agent_dxl(s, &note)?)?;
        let before = element::signature(&note);
        let flags = assist_flags(&note);
        let mut warnings = Vec::new();
        if is_manual(agent.trigger.as_deref()) {
            warnings.push(format!("'{}' is triggered manually ({}); enabling or disabling only affects scheduled and event-triggered agents", e.name, agent.trigger.as_deref().unwrap_or("")));
        }
        let is_enabled = flags.contains('E');
        if is_enabled == enable && !(enable && flags.contains('D')) {
            return Ok(EnableResult { previous_revision: e.revision.clone(), assist_flags: flags, signature: before, element: e, enabled: enable, changed: false, warnings });
        }
        // Enabled is the presence of 'E' (Designer leaves no 'D' on disabled agents); a legacy
        // 'D' is dropped on enable.
        let mut new_flags: String = flags.chars().filter(|c| *c != 'E' && *c != 'D').collect();
        if enable {
            new_flags.insert(0, 'E');
        }
        let item_flags = note.items_named("$AssistFlags").first().map(|i| i.flags).unwrap_or((domino_sys::ITEM_SIGN | domino_sys::ITEM_SUMMARY) as u16);
        note.set_value("$AssistFlags", &ItemValue::Text { value: new_flags.clone() }, item_flags)?;
        if a.sign {
            repair_import_artifacts(&note)?;
            note.sign()?;
        }
        note.update(0).map_err(|err| if err.code == ErrorCode::ServerUnavailable { err.with_code(ErrorCode::OutcomeUnknown) } else { err })?;
        drop(note);
        let after_e = reread(db, &e.unid)?;
        let after = open_full(db, &after_e)?;
        let written = assist_flags(&after);
        if written.contains('E') != enable {
            return Err(DominoError::new(ErrorCode::OutcomeUnknown, format!("$AssistFlags reads '{written}' after saving; the change was not verified")));
        }
        let signature = element::signature(&after);
        if let Some(w) = element::signature_warning(&e.name, &before, &signature) {
            warnings.push(w);
        }
        if enable && !a.sign && !signature.signed {
            warnings.push("the agent is not signed; a server runs scheduled agents only with a valid signature (pass sign: true or use design_sign)".into());
        }
        Ok(EnableResult { element: after_e, enabled: enable, changed: true, previous_revision: e.revision.clone(), assist_flags: written, signature, warnings })
    })
}

pub fn enable(s: &mut Session, a: EnableArgs) -> Result<EnableResult> {
    set_enabled(s, a, true)
}

pub fn disable(s: &mut Session, a: EnableArgs) -> Result<EnableResult> {
    set_enabled(s, a, false)
}

// ---------------------------------------------------------------------------------------------
// agent_run (opt-in)
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RunArgs {
    pub database_path: String,
    pub name: Option<String>,
    pub unid: Option<String>,
    pub note_id: Option<String>,
    /// Document passed as the agent's document context (NotesSession.DocumentContext), by
    /// NoteID (hex) or UNID.
    pub context_note_id: Option<String>,
    pub context_unid: Option<String>,
    /// Documents for agents that act on selected documents (NoteIDs in hex).
    #[serde(default)]
    pub selection_note_ids: Vec<String>,
    /// Native execution time limit in seconds (default 60, at most 3600).
    pub time_limit_seconds: Option<u32>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct RunResult {
    pub agent: DesignEntry,
    pub enabled: Option<bool>,
    /// completed, or failed with the native status.
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub native_status: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub native_message: Option<String>,
    /// Text the agent printed (LotusScript Print), captured in memory.
    pub output: String,
    pub output_truncated: bool,
    pub time_limit_seconds: u32,
    pub duration_ms: u64,
    pub notes: Vec<String>,
}

/// Run context (`AgentCreateRunContext` / `AgentDestroyRunContext`).
struct RunContext(domino_sys::HAGENTCTX);

impl Drop for RunContext {
    fn drop(&mut self) {
        // SAFETY: context from AgentCreateRunContext, destroyed once.
        unsafe { api().AgentDestroyRunContext(self.0) };
    }
}

const MAX_OUTPUT: usize = 1 << 20;

fn parse_note_id(s: &str) -> Result<u32> {
    u32::from_str_radix(s.trim().trim_start_matches("0x").trim_start_matches("NT"), 16).map_err(|_| DominoError::invalid(format!("invalid NoteID '{s}' (hex expected)")))
}

pub fn run(s: &mut Session, a: RunArgs) -> Result<RunResult> {
    let limit = a.time_limit_seconds.unwrap_or(60).clamp(1, 3600);
    // Write access: a run is never retried, whatever happens.
    s.with_db(&a.database_path, Access::Write, |_, db| {
        let selection_ids = a.selection_note_ids.iter().map(|id| parse_note_id(id)).collect::<Result<Vec<u32>>>()?;
        let e = resolve_agent(db, &a.name, &a.unid, &a.note_id)?;
        // Domino runs only signed agents (AgentOpen fails with "Document is not signed"); this
        // tool never signs on its own.
        if !element::signature(&open_full(db, &e)?).signed {
            return Err(DominoError::new(
                ErrorCode::AccessDenied,
                format!("agent '{}' is not signed and Domino runs only signed agents; sign it explicitly with design_sign (it then runs with the signer's rights) and run it again", e.name),
            ));
        }
        let agent = AgentHandle::open(db, note_id_of(&e)?)?;
        // SAFETY: open agent handle.
        let enabled = Some(unsafe { api().AgentIsEnabled(agent.0) } != 0);
        let context_note = if a.context_note_id.is_some() || a.context_unid.is_some() {
            Some(Note::open(db, &NoteRef::from_args(a.context_note_id.as_deref(), a.context_unid.as_deref())?, 0)?)
        } else {
            None
        };
        let mut selection = None;
        if !selection_ids.is_empty() {
            let mut t = IdTable::new()?;
            for id in selection_ids {
                t.insert(id)?;
            }
            selection = Some(t);
        }
        let mut ctx: domino_sys::HAGENTCTX = std::ptr::null_mut();
        // SAFETY: open agent handle; AGENT_SECURITY_ON applies the signer's restrictions.
        check(unsafe { api().AgentCreateRunContext(agent.0, std::ptr::null_mut(), domino_sys::AGENT_SECURITY_ON, &mut ctx) }, || "AgentCreateRunContext".into())?;
        let ctx = RunContext(ctx);
        // SAFETY: valid context.
        check(unsafe { api().AgentRedirectStdout(ctx.0, domino_sys::AGENT_REDIR_MEMORY as u16) }, || "AgentRedirectStdout".into())?;
        // SAFETY: valid context.
        check(unsafe { api().AgentSetTimeExecutionLimit(ctx.0, limit) }, || "AgentSetTimeExecutionLimit".into())?;
        if let Some(n) = &context_note {
            // SAFETY: valid context and open note handle that outlives the run.
            check(unsafe { api().AgentSetDocumentContext(ctx.0, n.handle()) }, || "AgentSetDocumentContext".into())?;
        }
        let started = std::time::Instant::now();
        // SAFETY: open agent and context; selection table (or 0); no AGENT_REOPEN_DB, so the
        // database keeps the current identity's access.
        let status = unsafe { api().AgentRun(agent.0, ctx.0, selection.as_ref().map_or(0, |t| t.handle()), 0) };
        let duration_ms = started.elapsed().as_millis() as u64;
        let (mut out_h, mut out_len): (domino_sys::DHANDLE, u32) = (0, 0);
        // SAFETY: valid context; the buffer belongs to the context.
        unsafe { api().AgentQueryStdoutBuffer(ctx.0, &mut out_h, &mut out_len) };
        let mut output = String::new();
        let mut output_truncated = false;
        if out_h != 0 && out_len > 0 {
            let len = (out_len as usize).min(MAX_OUTPUT);
            output_truncated = out_len as usize > MAX_OUTPUT;
            let lock = crate::memory::DBlockLock::new(out_h);
            // SAFETY: the locked buffer holds out_len bytes.
            let bytes = unsafe { std::slice::from_raw_parts(lock.ptr as *const u8, len) };
            let end = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
            output = crate::lmbcs::from_lmbcs(&bytes[..end]);
        }
        let code = domino_sys::err(status);
        let mut notes = vec!["ran with the signer's restrictions (AGENT_SECURITY_ON) and the current identity's database access".to_string()];
        if enabled == Some(false) {
            notes.push("the agent is disabled; it ran because it was started explicitly".into());
        }
        let (status_text, native_message) = if code == 0 {
            ("completed".to_string(), None)
        } else {
            notes.push("the agent may have changed data before it stopped; it is not run again automatically".into());
            ("failed".to_string(), crate::runtime::status_message(status))
        };
        Ok(RunResult { agent: e, enabled, status: status_text, native_status: (code != 0).then_some(code), native_message, output, output_truncated, time_limit_seconds: limit, duration_ms, notes })
    })
}

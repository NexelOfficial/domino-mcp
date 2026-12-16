use domino_core::ops::agent as ops;

use crate::registry::{Effect, Feature, Registry};

const SELECTOR: &str = "Identify the agent with name (or alias, case-insensitive), unid or note_id.";

pub fn register(r: &mut Registry) {
    r.add(
        "agent_get_info",
        Effect::ReadOnly,
        &format!(
            "Describes an agent: design metadata, language, enabled state ($AssistFlags and the runtime's own \
             AgentIsEnabled), trigger (scheduled, new mail, before/after mail arrives, document created or pasted, \
             actions menu, agent list), schedule (type, interval, times, days, run location/server), target \
             documents and search, last run time and document count in this replica, run-as-web-user and \
             on-behalf-of settings, and signature (scheduled agents run with the signer's rights). Never runs the \
             agent. {SELECTOR}"
        ),
        ops::get_info,
    );
    r.add(
        "agent_compile",
        Effect::Write,
        &format!(
            "Compiles an agent with the native compilers (LotusScript via NSFNoteLSCompileExt, formulas via \
             NSFFormulaCompile) and, with save=true (default), saves the regenerated object code when compilation \
             succeeds, which changes the revision and invalidates an existing signature. Java agents report \
             unsupported. Never runs the agent. {SELECTOR}"
        ),
        ops::compile,
    )
    .feature(Feature::DesignWrites);
    r.add(
        "agent_enable",
        Effect::Write,
        &format!(
            "Enables a scheduled or event-triggered agent (adds E to $AssistFlags). The change invalidates an existing \
             signature, and servers run scheduled agents only with a valid signature and with the signer's rights: \
             pass sign=true to sign with the current Notes ID (never done otherwise; needs the signing feature), or sign later with design_sign. \
             Never runs the agent. {SELECTOR}"
        ),
        ops::enable,
    )
    .feature(Feature::DesignWrites);
    r.add(
        "agent_disable",
        Effect::Write,
        &format!("Disables a scheduled or event-triggered agent (removes E from $AssistFlags). sign=true re-signs it (needs the signing feature). {SELECTOR}"),
        ops::disable,
    )
    .feature(Feature::DesignWrites);
    r.add(
        "agent_run",
        Effect::Destructive,
        &format!(
            "Runs an agent once, now, in this process (AgentRun) and returns what it printed. Agents can change or \
             delete data, send mail and call external systems: only run agents whose code you have read. Runs with \
             the signer's restrictions (AGENT_SECURITY_ON) and the current identity's database access; never with \
             raised privileges. Optional context document (context_note_id/context_unid) and selected documents \
             (selection_note_ids); time_limit_seconds defaults to 60. Blocks other tool calls while it runs. Never \
             retried. Requires the agent_execution feature (off by default). {SELECTOR}"
        ),
        ops::run,
    )
    .feature(Feature::AgentExecution);
}

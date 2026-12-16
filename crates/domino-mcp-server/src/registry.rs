//! The tool registry shared by the MCP server and the CLI `call` command.
//!
//! Each tool has a typed input (deserialized with serde, schema generated with schemars) and
//! runs on the Domino worker thread. Results are wrapped in a uniform envelope:
//! `{success, operation, database_path, data | error, metadata}`.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use domino_core::config::Features;
use domino_core::{DominoError, ErrorCode, Session, Worker};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

use crate::config::ServerSettings;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    ReadOnly,
    Write,
    Destructive,
}

/// Configuration switch a tool depends on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Feature {
    DocumentWrites,
    DesignWrites,
    DatabaseCreation,
    DatabaseDeletion,
    AclChanges,
    Signing,
    AgentExecution,
    RawDesignWrites,
}

impl Feature {
    pub fn enabled(self, f: &Features) -> bool {
        match self {
            Feature::DocumentWrites => f.document_writes,
            Feature::DesignWrites => f.design_writes,
            Feature::DatabaseCreation => f.database_creation,
            Feature::DatabaseDeletion => f.database_deletion,
            Feature::AclChanges => f.acl_changes,
            Feature::Signing => f.signing,
            Feature::AgentExecution => f.agent_execution,
            Feature::RawDesignWrites => f.raw_design_writes,
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            Feature::DocumentWrites => "document_writes",
            Feature::DesignWrites => "design_writes",
            Feature::DatabaseCreation => "database_creation",
            Feature::DatabaseDeletion => "database_deletion",
            Feature::AclChanges => "acl_changes",
            Feature::Signing => "signing",
            Feature::AgentExecution => "agent_execution",
            Feature::RawDesignWrites => "raw_design_writes",
        }
    }
}

type Runner = Arc<dyn Fn(&mut Session, Value) -> Result<Value, DominoError> + Send + Sync>;

#[derive(Clone)]
pub struct ToolDef {
    pub name: &'static str,
    pub description: String,
    pub effect: Effect,
    pub idempotent: bool,
    pub database_scoped: bool,
    /// Feature switches that must all be enabled.
    pub features: Vec<Feature>,
    pub input_schema: Arc<Map<String, Value>>,
    run: Runner,
}

impl ToolDef {
    pub fn feature(&mut self, f: Feature) -> &mut Self {
        if !self.features.contains(&f) {
            self.features.push(f);
        }
        self
    }
    pub fn idempotent(&mut self) -> &mut Self {
        self.idempotent = true;
        self
    }
}

/// Outcome of a tool execution.
pub struct ToolOutcome {
    pub success: bool,
    pub envelope: Value,
}

pub struct Registry {
    tools: Vec<ToolDef>,
    index: HashMap<&'static str, usize>,
    pub settings: ServerSettings,
}

pub fn schema_for<T: schemars::JsonSchema>() -> Map<String, Value> {
    let generator = schemars::generate::SchemaSettings::draft2020_12()
        .with(|s| {
            s.inline_subschemas = true;
        })
        .into_generator();
    let schema = generator.into_root_schema_for::<T>();
    let mut value = serde_json::to_value(&schema).unwrap_or_else(|_| json!({"type": "object"}));
    if let Value::Object(m) = &mut value {
        m.remove("$schema");
        m.remove("title");
        if !m.contains_key("type") {
            m.insert("type".into(), json!("object"));
        }
        if !m.contains_key("properties") {
            m.insert("properties".into(), json!({}));
        }
    }
    match value {
        Value::Object(m) => m,
        _ => Map::new(),
    }
}

impl Registry {
    pub fn new(settings: ServerSettings) -> Self {
        let mut r = Registry { tools: Vec::new(), index: HashMap::new(), settings };
        crate::tools::register_all(&mut r);
        r
    }

    /// Registers a tool with a typed input and output.
    pub fn add<I, O>(
        &mut self,
        name: &'static str,
        effect: Effect,
        description: &str,
        f: fn(&mut Session, I) -> Result<O, DominoError>,
    ) -> &mut ToolDef
    where
        I: DeserializeOwned + schemars::JsonSchema + 'static,
        O: Serialize + 'static,
    {
        let schema = schema_for::<I>();
        let database_scoped = schema
            .get("properties")
            .and_then(|p| p.get("database_path"))
            .is_some()
            && schema
                .get("required")
                .and_then(|r| r.as_array())
                .is_some_and(|r| r.iter().any(|v| v == "database_path"));
        let run: Runner = Arc::new(move |s: &mut Session, args: Value| {
            let input: I = serde_json::from_value(args)
                .map_err(|e| DominoError::invalid(format!("invalid arguments for {name}: {e}")))?;
            let out = f(s, input)?;
            serde_json::to_value(out).map_err(|e| DominoError::internal(format!("cannot serialize result: {e}")))
        });
        assert!(!self.index.contains_key(name), "duplicate tool {name}");
        self.index.insert(name, self.tools.len());
        self.tools.push(ToolDef {
            name,
            description: description.to_string(),
            effect,
            idempotent: effect == Effect::ReadOnly,
            database_scoped,
            features: Vec::new(),
            input_schema: Arc::new(schema),
            run,
        });
        self.tools.last_mut().expect("just pushed")
    }

    pub fn tools(&self) -> &[ToolDef] {
        &self.tools
    }

    pub fn get(&self, name: &str) -> Option<&ToolDef> {
        self.index.get(name).map(|&i| &self.tools[i])
    }

    /// Executes a tool on the worker thread and builds the response envelope.
    pub fn execute(&self, worker: &Worker, name: &str, args: Value) -> ToolOutcome {
        let started = Instant::now();
        let database_path = args.get("database_path").and_then(|v| v.as_str()).map(str::to_string);
        let Some(tool) = self.get(name).cloned() else {
            return failure(name, database_path, DominoError::invalid(format!("unknown tool '{name}'")), started, None);
        };
        let args = if args.is_null() { Value::Object(Map::new()) } else { args };
        let max_bytes = self.settings.max_response_bytes;
        let result = worker.call(move |s| {
            if let Some(feature) = tool.features.iter().find(|f| !f.enabled(&s.config.features)) {
                {
                    return (
                        Err(DominoError::new(
                            ErrorCode::FeatureDisabled,
                            format!("'{}' requires [features].{} = true in the configuration", tool.name, feature.key()),
                        )),
                        s.take_meta(),
                        s.cache.idle_timeout().as_secs(),
                    );
                }
            }
            let r = (tool.run)(s, args);
            (r, s.take_meta(), s.cache.idle_timeout().as_secs())
        });
        match result {
            Ok((Ok(data), meta, idle)) => {
                let envelope = json!({
                    "success": true,
                    "operation": name,
                    "database_path": database_path,
                    "data": data,
                    "metadata": {
                        "duration_ms": started.elapsed().as_millis() as u64,
                        "database_handle_reused": meta.database_handle_reused,
                        "idle_timeout_seconds": idle,
                    }
                });
                let size = envelope.to_string().len();
                if size > max_bytes {
                    return failure(
                        name,
                        database_path,
                        DominoError::new(
                            ErrorCode::ResponseTooLarge,
                            format!(
                                "the response is {size} bytes, above the {max_bytes}-byte limit; request fewer results \
                                 (limit/offset), fewer fields, or an excerpt"
                            ),
                        ),
                        started,
                        meta.database_handle_reused,
                    );
                }
                ToolOutcome { success: true, envelope }
            }
            Ok((Err(e), meta, _)) => failure(name, database_path, e, started, meta.database_handle_reused),
            Err(e) => failure(name, database_path, e, started, None),
        }
    }
}

fn failure(name: &str, database_path: Option<String>, e: DominoError, started: Instant, reused: Option<bool>) -> ToolOutcome {
    let mut error = json!({
        "code": e.code,
        "message": e.message,
        "native_status": e.native_status,
        "native_message": e.native_message,
        "retryable": e.retryable,
    });
    if let Some(d) = e.details {
        error["details"] = d;
    }
    ToolOutcome {
        success: false,
        envelope: json!({
            "success": false,
            "operation": name,
            "database_path": database_path,
            "error": error,
            "metadata": {
                "duration_ms": started.elapsed().as_millis() as u64,
                "database_handle_reused": reused,
            }
        }),
    }
}

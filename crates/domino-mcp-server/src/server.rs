//! The MCP server (STDIO transport only).

use std::sync::Arc;

use domino_core::Worker;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, Implementation, InitializeResult, ListToolsResult,
    PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool, ToolAnnotations,
};
use rmcp::service::RequestContext;
use rmcp::{ErrorData as McpError, RoleServer, ServerHandler, ServiceExt};
use serde_json::Value;

use crate::registry::{Effect, Registry, ToolDef};

const INSTRUCTIONS: &str = "Native HCL Notes/Domino tools running under the workstation's configured Notes identity. \
Every database-scoped tool takes `database_path`: local paths are relative to the Notes data directory (apps/crm.nsf) \
or absolute; remote paths use `server!!path` (Domino01/Company!!apps/crm.nsf). Database handles stay open for five \
minutes after the last request. All operations are subject to the Domino ACL and server security. NoteIDs are 8-digit \
hex strings; UNIDs are 32-digit hex strings. Use runtime_get_info for diagnostics and runtime_get_capabilities for \
what this runtime supports. First read the AGENTS.md file resource (design_type=file_resource) of a database to learn \
about it, and prefer saving what you learn back to it (design_create_resource, or design_update_source if it exists).";

#[derive(Clone)]
pub struct DominoServer {
    registry: Arc<Registry>,
    worker: Arc<Worker>,
}

impl DominoServer {
    pub fn new(registry: Arc<Registry>, worker: Arc<Worker>) -> Self {
        Self { registry, worker }
    }
}

pub fn to_mcp_tool(t: &ToolDef) -> Tool {
    let annotations = ToolAnnotations::new()
        .read_only(t.effect == Effect::ReadOnly)
        .destructive(t.effect == Effect::Destructive)
        .idempotent(t.idempotent)
        .open_world(t.database_scoped);
    Tool::new_with_raw(t.name, Some(t.description.clone().into()), t.input_schema.clone()).with_annotations(annotations)
}

impl ServerHandler for DominoServer {
    fn get_info(&self) -> ServerConfig {
        let mut info = Implementation::from_build_env();
        info.name = "domino-mcp".into();
        info.version = env!("CARGO_PKG_VERSION").into();
        info.title = Some("HCL Domino (native C API)".into());
        InitializeResult::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(info)
            .with_instructions(INSTRUCTIONS)
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        Ok(ListToolsResult::with_all_items(self.registry.tools().iter().map(to_mcp_tool).collect()))
    }

    fn get_tool(&self, name: &str) -> Option<Tool> {
        self.registry.get(name).map(to_mcp_tool)
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let name = request.name.to_string();
        if self.registry.get(&name).is_none() {
            return Err(McpError::invalid_params(format!("unknown tool '{name}'"), None));
        }
        let args = Value::Object(request.arguments.unwrap_or_default());
        let registry = self.registry.clone();
        let worker = self.worker.clone();
        let outcome = tokio::task::spawn_blocking(move || registry.execute(&worker, &name, args))
            .await
            .map_err(|e| McpError::internal_error(format!("tool task failed: {e}"), None))?;
        let result = if outcome.success {
            CallToolResult::structured(outcome.envelope)
        } else {
            CallToolResult::structured_error(outcome.envelope)
        };
        Ok(result.into())
    }
}

/// Runs the MCP server over STDIO until the client disconnects.
pub async fn serve_stdio(server: DominoServer, protocol_out: std::fs::File) -> Result<(), String> {
    let stdin = tokio::io::stdin();
    let stdout = tokio::fs::File::from_std(protocol_out);
    let running = server.serve((stdin, stdout)).await.map_err(|e| format!("MCP initialization failed: {e}"))?;
    let reason = running.waiting().await.map_err(|e| format!("MCP server task failed: {e}"))?;
    tracing::info!(?reason, "MCP session ended");
    Ok(())
}

//! High-level operations with typed requests. These are what the MCP tools and the CLI
//! `call` command execute (always on the worker thread, through [`crate::Session`]).

pub mod acl;
pub mod agent;
pub mod analysis;
pub mod application;
pub mod database;
pub mod design;
pub mod dirmeta;
pub mod project;
pub mod resource;
pub mod document;
pub mod runtime;
pub mod search;
pub mod source;
pub mod srcctl;
pub mod structure;
pub mod view;

use serde::Deserialize;

/// Common request for database-scoped operations.
#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DbArgs {
    /// Target database. Local: path relative to the Notes data directory (`apps/crm.nsf`) or an
    /// absolute path. Remote: `server!!path`, e.g. `Domino01/Company!!apps/crm.nsf`
    /// (path relative to the server's data directory).
    pub database_path: String,
}

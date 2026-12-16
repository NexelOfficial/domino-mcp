//! MCP server, tool registry and configuration for domino-mcp.

pub mod config;
pub mod registry;
pub mod server;
pub mod stdio;
pub mod tools;

pub use registry::{Registry, ToolOutcome};
pub use server::{DominoServer, serve_stdio};

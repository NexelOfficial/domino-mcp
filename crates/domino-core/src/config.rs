//! Core configuration shared by the CLI and the MCP server. Every field has a working default;
//! no configuration file is needed on a configured Notes workstation.

use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::error::{DominoError, ErrorCode, Result};
use crate::runtime::RuntimeOptions;

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct Features {
    pub document_writes: bool,
    pub design_writes: bool,
    pub database_creation: bool,
    pub database_deletion: bool,
    pub acl_changes: bool,
    pub signing: bool,
    /// Agents can modify data, send mail and call external systems; off by default.
    pub agent_execution: bool,
    /// Arbitrary raw item writes on design notes; off by default.
    pub raw_design_writes: bool,
}

impl Default for Features {
    fn default() -> Self {
        Self {
            document_writes: true,
            design_writes: true,
            database_creation: true,
            database_deletion: true,
            acl_changes: true,
            signing: true,
            agent_execution: false,
            raw_design_writes: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct QueryLimits {
    pub default_limit: usize,
    pub max_limit: usize,
    pub default_timeout_ms: u32,
    pub max_docs_scanned: u32,
    pub max_entries_scanned: u32,
}

impl Default for QueryLimits {
    fn default() -> Self {
        Self { default_limit: 100, max_limit: 1000, default_timeout_ms: 10_000, max_docs_scanned: 500_000, max_entries_scanned: 200_000 }
    }
}

/// Optional database path restrictions. Patterns use `*` and `?` wildcards and are matched
/// case-insensitively against the normalized path (`server!!file`, server abbreviated).
#[derive(Debug, Clone, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct AccessPolicy {
    pub allow: Vec<String>,
    pub deny: Vec<String>,
    pub read_only: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Read,
    Write,
}

impl AccessPolicy {
    pub fn check(&self, key: &str, access: Access) -> Result<()> {
        let key = key.to_lowercase();
        if self.deny.iter().any(|p| glob_match(&p.to_lowercase(), &key)) {
            return Err(DominoError::new(ErrorCode::AccessDenied, format!("'{key}' is denied by the configured policy")));
        }
        if !self.allow.is_empty() && !self.allow.iter().any(|p| glob_match(&p.to_lowercase(), &key)) {
            return Err(DominoError::new(ErrorCode::AccessDenied, format!("'{key}' is not in the configured allowlist")));
        }
        if access == Access::Write && self.read_only.iter().any(|p| glob_match(&p.to_lowercase(), &key)) {
            return Err(DominoError::new(ErrorCode::AccessDenied, format!("'{key}' is read-only by the configured policy")));
        }
        Ok(())
    }
}

/// Minimal wildcard matcher (`*` any sequence, `?` any single character).
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star, mut mark) = (None, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct SnapshotConfig {
    pub enabled: bool,
    /// Directory for design snapshots; relative paths resolve against the process directory.
    pub directory: PathBuf,
}

impl Default for SnapshotConfig {
    fn default() -> Self {
        Self { enabled: true, directory: default_state_dir().join("snapshots") }
    }
}

/// Per-user state directory (`%LOCALAPPDATA%\domino-mcp` or `$XDG_STATE_HOME/domino-mcp`).
pub fn default_state_dir() -> PathBuf {
    if cfg!(windows) {
        if let Some(d) = std::env::var_os("LOCALAPPDATA") {
            return PathBuf::from(d).join("domino-mcp");
        }
    } else {
        if let Some(d) = std::env::var_os("XDG_STATE_HOME") {
            return PathBuf::from(d).join("domino-mcp");
        }
        if let Some(h) = std::env::var_os("HOME") {
            return PathBuf::from(h).join(".local/state/domino-mcp");
        }
    }
    std::env::temp_dir().join("domino-mcp")
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default)]
pub struct FilesystemPolicy {
    /// When non-empty, local file import/export (attachments, resources, source export) is
    /// restricted to these directories.
    pub allowed_dirs: Vec<PathBuf>,
}

impl FilesystemPolicy {
    pub fn check(&self, path: &std::path::Path) -> Result<()> {
        if !path.is_absolute() {
            return Err(DominoError::invalid(format!("local file path '{}' must be absolute", path.display())));
        }
        // `..` would let a path inside an allowed directory point outside it.
        if path.components().any(|c| c == std::path::Component::ParentDir) {
            return Err(DominoError::invalid(format!("local file path '{}' must not contain '..'", path.display())));
        }
        if self.allowed_dirs.is_empty() {
            return Ok(());
        }
        let norm = |p: &std::path::Path| p.display().to_string().replace('\\', "/").to_lowercase();
        let target = norm(path);
        if self.allowed_dirs.iter().any(|d| {
            let d = norm(d);
            let d = d.trim_end_matches('/');
            target == d || target.starts_with(&format!("{d}/"))
        }) {
            Ok(())
        } else {
            Err(DominoError::new(
                ErrorCode::AccessDenied,
                format!("'{}' is outside the configured filesystem.allowed_dirs", path.display()),
            ))
        }
    }
}

#[derive(Debug, Clone)]
pub struct CoreConfig {
    pub runtime: RuntimeOptions,
    pub idle_timeout: Duration,
    pub max_open_databases: Option<usize>,
    pub features: Features,
    pub query: QueryLimits,
    pub policy: AccessPolicy,
    pub snapshots: SnapshotConfig,
    pub filesystem: FilesystemPolicy,
    /// Upper bound for resource/attachment content loaded into memory.
    pub max_content_bytes: usize,
    /// Require `confirm: true` on database deletion.
    pub confirm_destructive: bool,
}

impl Default for CoreConfig {
    fn default() -> Self {
        Self {
            runtime: RuntimeOptions::default(),
            idle_timeout: crate::handle_cache::DEFAULT_IDLE_TIMEOUT,
            max_open_databases: Some(32),
            features: Features::default(),
            query: QueryLimits::default(),
            policy: AccessPolicy::default(),
            snapshots: SnapshotConfig::default(),
            filesystem: FilesystemPolicy::default(),
            max_content_bytes: 64 * 1024 * 1024,
            confirm_destructive: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globbing() {
        assert!(glob_match("*", "anything"));
        assert!(glob_match("apps/*.nsf", "apps/crm.nsf"));
        assert!(!glob_match("apps/*.nsf", "other/crm.nsf"));
        assert!(glob_match("domino01/company!!*", "domino01/company!!apps/crm.nsf"));
        assert!(glob_match("a?c", "abc"));
        assert!(!glob_match("a?c", "abbc"));
    }

    #[test]
    fn policy() {
        let p = AccessPolicy { allow: vec![], deny: vec!["names.nsf".into()], read_only: vec!["prod!!*".into()] };
        assert!(p.check("names.nsf", Access::Read).is_err());
        assert!(p.check("apps/crm.nsf", Access::Write).is_ok());
        assert!(p.check("prod!!x.nsf", Access::Read).is_ok());
        assert!(p.check("prod!!x.nsf", Access::Write).is_err());
    }
}

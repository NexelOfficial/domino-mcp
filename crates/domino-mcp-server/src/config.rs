//! Optional TOML configuration. Without a file every default applies, which is the expected
//! setup on a configured Notes workstation.

use std::path::{Path, PathBuf};
use std::time::Duration;

use domino_core::config::{AccessPolicy, CoreConfig, Features, FilesystemPolicy, QueryLimits, SnapshotConfig};
use domino_core::runtime::RuntimeOptions;
use serde::Deserialize;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FileConfig {
    pub domino: DominoSection,
    pub cache: CacheSection,
    pub mcp: McpSection,
    pub features: Features,
    pub query: QueryLimits,
    pub snapshots: SnapshotConfig,
    pub logging: LoggingSection,
    pub policy: AccessPolicy,
    pub filesystem: FilesystemPolicy,
    pub safety: SafetySection,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DominoSection {
    /// Directory containing nnotes.dll / libnotes.so. Normally discovered automatically.
    pub install_dir: Option<PathBuf>,
    /// Alternative notes.ini (passed to NotesInitExtended as `=<path>`).
    pub notes_ini: Option<PathBuf>,
    /// Additional NotesInitExtended arguments.
    pub init_args: Vec<String>,
    /// File holding the password of the Notes ID (first line).
    pub password_file: Option<PathBuf>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CacheSection {
    pub idle_timeout_seconds: u64,
    pub max_open_databases: usize,
}

impl Default for CacheSection {
    fn default() -> Self {
        Self { idle_timeout_seconds: 300, max_open_databases: 32 }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct McpSection {
    pub max_response_bytes: usize,
}

impl Default for McpSection {
    fn default() -> Self {
        Self { max_response_bytes: 4 * 1024 * 1024 }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LoggingSection {
    pub level: String,
    /// `text` or `json`.
    pub format: String,
    /// Log file; logs go to stderr when unset.
    pub file: Option<PathBuf>,
}

impl Default for LoggingSection {
    fn default() -> Self {
        Self { level: "info".into(), format: "text".into(), file: None }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SafetySection {
    /// Require `"confirm": true` for database deletion.
    pub confirm_destructive: bool,
}

/// Server-level settings that are not part of the core library.
#[derive(Debug, Clone)]
pub struct ServerSettings {
    pub max_response_bytes: usize,
}

pub struct LoadedConfig {
    pub core: CoreConfig,
    pub server: ServerSettings,
    pub logging: LoggingSection,
    pub source: Option<PathBuf>,
}

/// Default location of the optional configuration file.
pub fn default_config_path() -> Option<PathBuf> {
    if cfg!(windows) {
        std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("domino-mcp").join("config.toml"))
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .map(|d| d.join("domino-mcp").join("config.toml"))
    }
}

/// Loads configuration from an explicit path, `DOMINO_MCP_CONFIG`, or the default location
/// (only if that file exists).
pub fn load(explicit: Option<&Path>) -> Result<LoadedConfig, String> {
    let path = match explicit {
        Some(p) => Some(p.to_path_buf()),
        None => match std::env::var_os("DOMINO_MCP_CONFIG") {
            Some(p) => Some(PathBuf::from(p)),
            None => default_config_path().filter(|p| p.is_file()),
        },
    };
    let file: FileConfig = match &path {
        Some(p) => {
            let text = std::fs::read_to_string(p).map_err(|e| format!("cannot read config {}: {e}", p.display()))?;
            toml::from_str(&text).map_err(|e| format!("invalid config {}: {e}", p.display()))?
        }
        None => FileConfig::default(),
    };
    let core = CoreConfig {
        runtime: RuntimeOptions {
            library_dir: file.domino.install_dir.clone(),
            notes_ini: file.domino.notes_ini.clone(),
            init_args: file.domino.init_args.clone(),
            password_file: file.domino.password_file.clone(),
        },
        idle_timeout: Duration::from_secs(file.cache.idle_timeout_seconds.max(1)),
        max_open_databases: (file.cache.max_open_databases > 0).then_some(file.cache.max_open_databases),
        features: file.features.clone(),
        query: file.query.clone(),
        policy: file.policy.clone(),
        snapshots: file.snapshots.clone(),
        filesystem: file.filesystem.clone(),
        max_content_bytes: CoreConfig::default().max_content_bytes,
        confirm_destructive: file.safety.confirm_destructive,
    };
    Ok(LoadedConfig {
        core,
        server: ServerSettings { max_response_bytes: file.mcp.max_response_bytes.max(64 * 1024) },
        logging: file.logging,
        source: path,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn example_config_parses() {
        let text = include_str!("../../../config.example.toml");
        let cfg: FileConfig = toml::from_str(text).expect("config.example.toml must parse");
        assert_eq!(cfg.cache.idle_timeout_seconds, 300);
        assert!(!cfg.features.agent_execution);
    }

    #[test]
    fn empty_config_is_defaults() {
        let cfg: FileConfig = toml::from_str("").unwrap();
        assert_eq!(cfg.cache.idle_timeout_seconds, 300);
        assert!(cfg.features.document_writes);
    }
}

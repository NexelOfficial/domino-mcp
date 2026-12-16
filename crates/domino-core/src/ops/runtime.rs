//! Runtime diagnostics (not database-scoped).

use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::capabilities::SymbolCapability;
use crate::handle_cache::CacheEntryStatus;
use crate::identity::{self, Identity};
use crate::runtime::{BinaryArch, RuntimeInfo, RuntimeVersion};
use crate::{Result, Session};

#[derive(Debug, Clone, Default, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NoArgs {}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct RuntimeInfoResult {
    pub application_version: &'static str,
    pub platform: &'static str,
    pub process_architecture: String,
    pub runtime: Option<RuntimeInfo>,
    pub runtime_version: Option<RuntimeVersion>,
    pub minimum_supported_version: &'static str,
    pub version_supported: Option<bool>,
    pub identity: Option<Identity>,
    pub initialized: bool,
    pub init_duration_ms: u64,
    pub optional_capabilities: Vec<String>,
    pub unavailable_capabilities: Vec<String>,
    pub cache: CacheSummary,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct CacheSummary {
    pub open_databases: usize,
    pub idle_timeout_seconds: u64,
    pub max_open_databases: Option<usize>,
    pub total_opens: u64,
    pub total_reuses: u64,
    pub total_expired: u64,
    pub total_evicted: u64,
}

pub fn cache_summary(s: &Session) -> CacheSummary {
    CacheSummary {
        open_databases: s.cache.len(),
        idle_timeout_seconds: s.cache.idle_timeout().as_secs(),
        max_open_databases: s.config.max_open_databases,
        total_opens: s.cache.total_opens,
        total_reuses: s.cache.total_reuses,
        total_expired: s.cache.total_expired,
        total_evicted: s.cache.total_evicted,
    }
}

pub fn platform() -> &'static str {
    if cfg!(windows) { "windows" } else if cfg!(target_os = "linux") { "linux" } else { "other" }
}

pub fn get_info(s: &mut Session, _: NoArgs) -> Result<RuntimeInfoResult> {
    let st = &s.startup;
    let version = st.library_version.clone();
    Ok(RuntimeInfoResult {
        application_version: env!("CARGO_PKG_VERSION"),
        platform: platform(),
        process_architecture: BinaryArch::current().name(),
        runtime: st.runtime.clone(),
        version_supported: version.as_ref().map(|v| v.at_least(12, 0, 2)),
        runtime_version: version,
        minimum_supported_version: "12.0.2",
        identity: st.identity.clone(),
        initialized: st.initialized,
        init_duration_ms: st.init_duration_ms,
        optional_capabilities: st.symbols.iter().filter(|c| !c.required && c.available).map(|c| c.used_for.to_string()).collect::<std::collections::BTreeSet<_>>().into_iter().collect(),
        unavailable_capabilities: st.symbols.iter().filter(|c| !c.available).map(|c| format!("{} ({})", c.used_for, c.name)).collect(),
        cache: cache_summary(s),
    })
}

pub fn get_identity(_s: &mut Session, _: NoArgs) -> Result<Identity> {
    identity::current()
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct CapabilitiesResult {
    pub runtime_version: Option<RuntimeVersion>,
    pub symbols: Vec<SymbolCapability>,
    pub design_capabilities: Vec<crate::design::capability::DesignCapability>,
    pub notes: Vec<&'static str>,
}

pub fn get_capabilities(s: &mut Session, _: NoArgs) -> Result<CapabilitiesResult> {
    Ok(CapabilitiesResult {
        runtime_version: s.startup.library_version.clone(),
        symbols: s.startup.symbols.clone(),
        design_capabilities: crate::design::capability::matrix(),
        notes: vec![
            "Symbol availability reflects the local runtime only; remote servers may reject operations they do not support, which is reported per call.",
            "Capability states marked implemented_unverified have not been verified against a real runtime for that combination.",
        ],
    })
}

pub fn get_cache_summary(s: &mut Session, _: NoArgs) -> Result<CacheSummaryResult> {
    Ok(CacheSummaryResult { summary: cache_summary(s), entries: s.cache.status(Instant::now()) })
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct CacheSummaryResult {
    pub summary: CacheSummary,
    pub entries: Vec<CacheEntryStatus>,
}

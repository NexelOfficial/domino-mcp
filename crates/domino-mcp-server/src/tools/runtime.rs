use domino_core::ops::runtime as ops;

use crate::registry::{Effect, Registry};

pub fn register(r: &mut Registry) {
    r.add(
        "runtime_get_info",
        Effect::ReadOnly,
        "Diagnostics for the native Notes/Domino runtime: application version, platform, process architecture, \
         runtime library location and version, effective Notes identity, initialization status, optional \
         capabilities and database handle cache statistics. Not database-scoped.",
        ops::get_info,
    );
    r.add(
        "runtime_get_identity",
        Effect::ReadOnly,
        "The Notes identity all operations run as (from the configured Notes ID via SECKFMUserInfo). Never \
         returns ID file contents or credentials.",
        ops::get_identity,
    );
    r.add(
        "runtime_get_capabilities",
        Effect::ReadOnly,
        "Which C API functions the loaded runtime exports, and the per-design-type capability matrix \
         (list/read/create/update/delete/DXL/source/compilation/signing with verification state).",
        ops::get_capabilities,
    );
    r.add(
        "runtime_get_cache_summary",
        Effect::ReadOnly,
        "Database handle cache totals and every cached handle with idle time and remaining lifetime \
         (handles close after 5 minutes without use).",
        ops::get_cache_summary,
    );
}

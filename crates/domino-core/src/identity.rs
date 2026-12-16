//! The effective Notes identity of this process.

use serde::Serialize;

use crate::database_path::abbreviate_name;
use crate::error::{Result, check};
use crate::lmbcs::from_lmbcs_z;
use crate::runtime::api;

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct Identity {
    /// Canonical distinguished name, e.g. `CN=Jane Doe/O=Acme`.
    pub canonical_name: String,
    /// Abbreviated form, e.g. `Jane Doe/Acme`.
    pub abbreviated_name: String,
    /// Common name component.
    pub common_name: String,
}

/// Reads the configured user via `SECKFMUserInfo(KFM_ui_GetUserInfo)`. The license ID
/// output is required by the call but never exposed.
pub fn current() -> Result<Identity> {
    let mut name = vec![0u8; domino_sys::MAXUSERNAME as usize + 1];
    let mut license = domino_sys::LICENSEID::default();
    // SAFETY: MAXUSERNAME+1 name buffer and a LICENSEID output struct as documented.
    check(
        unsafe { api().SECKFMUserInfo(domino_sys::KFM_ui_GetUserInfo as u16, name.as_mut_ptr() as *mut _, &mut license) },
        || "SECKFMUserInfo failed".into(),
    )?;
    let canonical = from_lmbcs_z(&name);
    let abbreviated = abbreviate_name(&canonical);
    let common = abbreviated.split('/').next().unwrap_or_default().to_string();
    Ok(Identity { canonical_name: canonical, abbreviated_name: abbreviated, common_name: common })
}

//! Native database handles and database-level metadata.

use domino_sys::{BUILDVERSION, DBREPLICAINFO, DHANDLE, TIMEDATE};
use serde::{Deserialize, Serialize};

use crate::database_path::DatabasePath;
use crate::error::{DominoError, ErrorCode, Result, check};
use crate::idtable::IdTable;
use crate::lmbcs::{from_lmbcs_z, to_lmbcs_z};
use crate::runtime::api;
use crate::time;
use crate::util::timedate_id_hex;

/// An open database (`NSFDbOpen` / `NSFDbClose`). Not `Send`: owned by the worker thread.
pub struct Database {
    handle: DHANDLE,
    path: DatabasePath,
    _not_send: std::marker::PhantomData<*const ()>,
}

/// Builds the native path for a database path: `OSPathNetConstruct` for remote paths, the
/// LMBCS file path for local ones.
pub fn native_path(path: &DatabasePath) -> Result<Vec<u8>> {
    let file = to_lmbcs_z(&path.file);
    let Some(server) = &path.server else {
        if file.len() > domino_sys::MAXPATH as usize {
            return Err(DominoError::invalid("database path is too long for the native API"));
        }
        return Ok(file);
    };
    let server = to_lmbcs_z(server);
    if server.len() + file.len() + 2 > domino_sys::MAXPATH as usize {
        return Err(DominoError::invalid("database path is too long for the native API"));
    }
    let mut out = vec![0u8; domino_sys::MAXPATH as usize + 1];
    // SAFETY: NUL-terminated inputs, output buffer of MAXPATH(+1) bytes as documented.
    check(
        unsafe { api().OSPathNetConstruct(std::ptr::null(), server.as_ptr() as *const _, file.as_ptr() as *const _, out.as_mut_ptr() as *mut _) },
        || format!("OSPathNetConstruct failed for '{}'", path.display()),
    )?;
    let end = out.iter().position(|&b| b == 0).unwrap_or(out.len());
    out.truncate(end + 1);
    Ok(out)
}

impl Database {
    pub fn open(path: &DatabasePath) -> Result<Self> {
        let native = native_path(path)?;
        let mut h: DHANDLE = 0;
        // SAFETY: NUL-terminated native path and valid output pointer.
        let status = unsafe { api().NSFDbOpen(native.as_ptr() as *const _, &mut h) };
        if status != 0 {
            let mut e = DominoError::native(status, format!("cannot open database '{}'", path.display()));
            if e.code == ErrorCode::DatabaseAlreadyExists {
                e.code = ErrorCode::NativeApiError;
            }
            return Err(e);
        }
        Ok(Self { handle: h, path: path.clone(), _not_send: std::marker::PhantomData })
    }

    /// Wraps a database handle returned by a native create/copy call.
    pub(crate) fn from_raw(handle: DHANDLE, path: &DatabasePath) -> Self {
        Self { handle, path: path.clone(), _not_send: std::marker::PhantomData }
    }

    /// One component of the database info buffer (`NSFDbInfoParse`, INFOPARSE_*).
    pub fn info_field(&self, what: u32) -> Result<String> {
        let mut buf = self.info_buffer()?;
        let mut out = vec![0u8; domino_sys::NSF_INFO_SIZE as usize];
        // SAFETY: both buffers are NSF_INFO_SIZE bytes.
        unsafe { api().NSFDbInfoParse(buf.as_mut_ptr() as *mut _, what as u16, out.as_mut_ptr() as *mut _, out.len() as u16 - 1) };
        Ok(from_lmbcs_z(&out))
    }

    /// Changes components of the database info buffer (`NSFDbInfoModify` + `NSFDbInfoSet`).
    pub fn set_info_fields(&self, fields: &[(u32, &str)]) -> Result<()> {
        let mut buf = self.info_buffer()?;
        for (what, value) in fields {
            let v = to_lmbcs_z(value);
            if v.len() > 120 {
                return Err(DominoError::invalid("database title, categories and template names are limited to 119 bytes"));
            }
            // SAFETY: NSF_INFO_SIZE buffer and NUL-terminated value.
            unsafe { api().NSFDbInfoModify(buf.as_mut_ptr() as *mut _, *what as u16, v.as_ptr() as *const _) };
        }
        // SAFETY: modified NSF_INFO_SIZE buffer.
        check(unsafe { api().NSFDbInfoSet(self.handle, buf.as_mut_ptr() as *mut _) }, || "NSFDbInfoSet".into())
    }

    pub fn set_options(&self, bits: u32, mask: u32) -> Result<()> {
        // SAFETY: valid handle.
        check(unsafe { api().NSFDbSetOptions(self.handle, bits, mask) }, || "NSFDbSetOptions".into())
    }

    pub fn handle(&self) -> DHANDLE {
        self.handle
    }

    pub fn path(&self) -> &DatabasePath {
        &self.path
    }

    pub fn is_remote(&self) -> bool {
        // SAFETY: valid handle.
        unsafe { api().NSFDbIsRemote(self.handle) != 0 }
    }

    /// Canonical and expanded native paths (`NSFDbPathGet`).
    pub fn native_paths(&self) -> Result<(String, String)> {
        let mut canonical = vec![0u8; domino_sys::MAXPATH as usize + 1];
        let mut expanded = vec![0u8; domino_sys::MAXPATH as usize + 1];
        // SAFETY: MAXPATH-sized output buffers.
        check(
            unsafe { api().NSFDbPathGet(self.handle, canonical.as_mut_ptr() as *mut _, expanded.as_mut_ptr() as *mut _) },
            || "NSFDbPathGet".into(),
        )?;
        Ok((from_lmbcs_z(&canonical), from_lmbcs_z(&expanded)))
    }

    /// Effective access level and flags of the current identity (`NSFDbAccessGet`).
    pub fn access(&self) -> (u16, u16) {
        let (mut level, mut flags) = (0u16, 0u16);
        // SAFETY: valid handle and output pointers.
        unsafe { api().NSFDbAccessGet(self.handle, &mut level, &mut flags) };
        (level, flags)
    }

    /// The raw database info buffer (`NSFDbInfoGet`, NSF_INFO_SIZE bytes).
    pub fn info_buffer(&self) -> Result<Vec<u8>> {
        let mut buf = vec![0u8; domino_sys::NSF_INFO_SIZE as usize];
        // SAFETY: NSF_INFO_SIZE buffer as documented.
        check(unsafe { api().NSFDbInfoGet(self.handle, buf.as_mut_ptr() as *mut _) }, || "NSFDbInfoGet".into())?;
        Ok(buf)
    }

    pub fn replica_info(&self) -> Result<DBREPLICAINFO> {
        let mut ri = DBREPLICAINFO::default();
        // SAFETY: valid output struct.
        check(unsafe { api().NSFDbReplicaInfoGet(self.handle, &mut ri) }, || "NSFDbReplicaInfoGet".into())?;
        Ok(ri)
    }

    /// Sets the replication state (`NSFDbReplicaInfoSet`), keeping the replica ID, cutoff
    /// settings and the other replication flags. Writes nothing when the state is already set.
    pub fn set_replication_state(&self, state: ReplicationState) -> Result<()> {
        let mut ri = self.replica_info()?;
        let flags = state.apply(ri.Flags);
        if flags == ri.Flags {
            return Ok(());
        }
        ri.Flags = flags;
        // SAFETY: valid handle and a struct filled by NSFDbReplicaInfoGet.
        check(unsafe { api().NSFDbReplicaInfoSet(self.handle, &mut ri) }, || "NSFDbReplicaInfoSet".into())
    }

    pub fn db_id(&self) -> Result<TIMEDATE> {
        let mut id = TIMEDATE::default();
        // SAFETY: valid output struct.
        check(unsafe { api().NSFDbIDGet(self.handle, &mut id) }, || "NSFDbIDGet".into())?;
        Ok(id)
    }

    pub fn options(&self) -> Result<u32> {
        let mut o = 0u32;
        // SAFETY: valid output pointer.
        check(unsafe { api().NSFDbGetOptions(self.handle, &mut o) }, || "NSFDbGetOptions".into())?;
        Ok(o)
    }

    /// Software version of the runtime/server hosting the database (`NSFDbGetMajMinVersion`).
    pub fn host_version(&self) -> Option<BUILDVERSION> {
        let f = api().NSFDbGetMajMinVersion.as_ref().ok()?;
        let mut v = BUILDVERSION::default();
        // SAFETY: valid output struct.
        let st = unsafe { f(self.handle, &mut v) };
        (st == 0).then_some(v)
    }

    /// All document note IDs (deletion stubs excluded) via `NSFDbGetModifiedNoteTable`.
    pub fn document_ids(&self) -> Result<IdTable> {
        let mut since = TIMEDATE::default();
        // SAFETY: TimeConstant fills the TIMEDATE.
        unsafe { api().TimeConstant(domino_sys::TIMEDATE_MINIMUM as u16, &mut since) };
        let mut until = TIMEDATE::default();
        let mut h: DHANDLE = 0;
        // SAFETY: valid handle and output pointers; the returned table is owned by IdTable.
        let status = unsafe { api().NSFDbGetModifiedNoteTable(self.handle, domino_sys::NOTE_CLASS_DOCUMENT as u16, since, &mut until, &mut h) };
        if domino_sys::err(status) as u32 == domino_sys::ERR_NO_MODIFIED_NOTES {
            return IdTable::new();
        }
        check(status, || "NSFDbGetModifiedNoteTable".into())?;
        let all = unsafe { IdTable::from_raw(h) }.ok_or_else(|| DominoError::internal("no ID table returned"))?;
        let mut live = IdTable::new()?;
        for id in all.ids() {
            if id & domino_sys::RRV_DELETED == 0 {
                live.insert(id)?;
            }
        }
        Ok(live)
    }

    /// Title, template names, replica ID and design modification time: the cheap subset of
    /// `info()` (no document count or space usage queries).
    pub fn identity(&self) -> Result<DatabaseIdentity> {
        let replica = self.replica_info()?;
        let mut data_mod = TIMEDATE::default();
        let mut nondata_mod = TIMEDATE::default();
        // SAFETY: valid output pointers.
        let _ = unsafe { api().NSFDbModifiedTime(self.handle, &mut data_mod, &mut nondata_mod) };
        Ok(DatabaseIdentity {
            database_path: self.path.display(),
            title: self.info_field(domino_sys::INFOPARSE_TITLE)?,
            template_name: non_empty(self.info_field(domino_sys::INFOPARSE_CLASS)?),
            inherits_template: non_empty(self.info_field(domino_sys::INFOPARSE_DESIGN_CLASS)?),
            replica_id: timedate_id_hex(&replica.ID),
            design_modified: time::to_iso(&nondata_mod),
        })
    }

    pub fn info(&self) -> Result<DatabaseInfo> {
        let buf = self.info_buffer()?;
        let parse = |what: u32| -> String {
            let mut out = vec![0u8; domino_sys::NSF_INFO_SIZE as usize];
            let mut b = buf.clone();
            // SAFETY: NSF_INFO_SIZE buffers for input and output.
            unsafe { api().NSFDbInfoParse(b.as_mut_ptr() as *mut _, what as u16, out.as_mut_ptr() as *mut _, (out.len() - 1) as u16) };
            from_lmbcs_z(&out)
        };
        let (canonical, expanded) = self.native_paths()?;
        let replica = self.replica_info()?;
        let dbid = self.db_id()?;
        let mut data_mod = TIMEDATE::default();
        let mut nondata_mod = TIMEDATE::default();
        // SAFETY: valid output pointers.
        let _ = unsafe { api().NSFDbModifiedTime(self.handle, &mut data_mod, &mut nondata_mod) };
        let (mut alloc, mut free) = (0u32, 0u32);
        // SAFETY: valid output pointers.
        let space_ok = unsafe { api().NSFDbSpaceUsage(self.handle, &mut alloc, &mut free) } == 0;
        let (mut ods_major, mut ods_minor) = (0u16, 0u16);
        let ods = api().NSFDbMajorMinorVersionGet.as_ref().ok().and_then(|f| {
            // SAFETY: valid output pointers.
            (unsafe { f(self.handle, &mut ods_major, &mut ods_minor) } == 0).then(|| format!("{ods_major}.{ods_minor}"))
        });
        let (level, flags) = self.access();
        let options = self.options().ok();
        let doc_count = self.document_ids().ok().map(|t| t.len());
        let host = self.host_version().map(|v| HostVersion {
            major: v.MajorVersion,
            minor: v.MinorVersion,
            maintenance_release: v.QMRNumber,
            maintenance_update: v.QMUNumber,
            fixpack: v.FixpackNumber,
            hotfix: v.HotfixNumber,
        });
        let categories = parse(domino_sys::INFOPARSE_CATEGORIES);
        Ok(DatabaseInfo {
            database_path: self.path.display(),
            server: self.path.server.clone(),
            file_path: self.path.file.clone(),
            canonical_path: canonical,
            expanded_path: expanded,
            is_remote: self.is_remote(),
            title: parse(domino_sys::INFOPARSE_TITLE),
            categories: if categories.is_empty() { vec![] } else { categories.split(',').map(|s| s.trim().to_string()).collect() },
            template_name: non_empty(parse(domino_sys::INFOPARSE_CLASS)),
            inherits_template: non_empty(parse(domino_sys::INFOPARSE_DESIGN_CLASS)),
            replica_id: timedate_id_hex(&replica.ID),
            replication_state: ReplicationState::from_flags(replica.Flags),
            database_id: timedate_id_hex(&dbid),
            created: time::to_iso(&dbid),
            data_modified: time::to_iso(&data_mod),
            design_modified: time::to_iso(&nondata_mod),
            allocated_bytes: space_ok.then_some(alloc as u64),
            free_bytes: space_ok.then_some(free as u64),
            ods_version: ods,
            host_version: host,
            document_count: doc_count,
            effective_access: AccessInfo::from_native(level, flags),
            options: options.map(DatabaseOptions::from_bits),
        })
    }
}

impl Drop for Database {
    fn drop(&mut self) {
        // SAFETY: owned handle, closed on the thread that opened it.
        let status = unsafe { api().NSFDbClose(self.handle) };
        if status != 0 {
            tracing::warn!(path = %self.path.display(), status, "NSFDbClose failed");
        } else {
            tracing::debug!(path = %self.path.display(), "database closed");
        }
    }
}

fn non_empty(s: String) -> Option<String> {
    if s.is_empty() { None } else { Some(s) }
}

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct DatabaseIdentity {
    pub database_path: String,
    pub title: String,
    /// Template name, when the database is itself a template.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub template_name: Option<String>,
    /// Template the design inherits from.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inherits_template: Option<String>,
    pub replica_id: String,
    pub design_modified: Option<String>,
}

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct DatabaseInfo {
    pub database_path: String,
    pub server: Option<String>,
    pub file_path: String,
    pub canonical_path: String,
    pub expanded_path: String,
    pub is_remote: bool,
    pub title: String,
    pub categories: Vec<String>,
    /// Template name, when the database is itself a template (`INFOPARSE_CLASS`).
    pub template_name: Option<String>,
    /// Template the design inherits from (`INFOPARSE_DESIGN_CLASS`).
    pub inherits_template: Option<String>,
    pub replica_id: String,
    /// Whether this database replicates with its other replicas.
    pub replication_state: ReplicationState,
    pub database_id: String,
    /// Creation time derived from the database ID (which is a creation timestamp).
    pub created: Option<String>,
    pub data_modified: Option<String>,
    pub design_modified: Option<String>,
    pub allocated_bytes: Option<u64>,
    pub free_bytes: Option<u64>,
    /// On-disk structure version (`NSFDbMajorMinorVersionGet`).
    pub ods_version: Option<String>,
    /// Version of the Notes/Domino software hosting the database (`NSFDbGetMajMinVersion`).
    pub host_version: Option<HostVersion>,
    pub document_count: Option<usize>,
    pub effective_access: AccessInfo,
    pub options: Option<DatabaseOptions>,
}

/// Whether a database replicates, from the `REPLFLG_*` bits of its replica info. The state
/// belongs to this one replica; other replicas keep their own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReplicationState {
    /// The database replicates.
    Enabled,
    /// Temporarily disabled, as "Temporarily disable replication" in the Notes client does.
    Disabled,
    /// Marked as never to be replicated. The Notes client cannot clear this mark.
    Never,
}

impl ReplicationState {
    const MASK: u16 = (domino_sys::REPLFLG_DISABLE | domino_sys::REPLFLG_NEVER_REPLICATE) as u16;

    /// `Never` wins when both bits are set.
    pub fn from_flags(flags: u16) -> Self {
        if flags & domino_sys::REPLFLG_NEVER_REPLICATE as u16 != 0 {
            Self::Never
        } else if flags & domino_sys::REPLFLG_DISABLE as u16 != 0 {
            Self::Disabled
        } else {
            Self::Enabled
        }
    }

    /// `flags` with this state; every bit that is not part of the state is kept.
    pub fn apply(self, flags: u16) -> u16 {
        let bits = match self {
            Self::Enabled => 0,
            Self::Disabled => domino_sys::REPLFLG_DISABLE as u16,
            Self::Never => domino_sys::REPLFLG_NEVER_REPLICATE as u16,
        };
        flags & !Self::MASK | bits
    }
}

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct HostVersion {
    pub major: u32,
    pub minor: u32,
    pub maintenance_release: u32,
    pub maintenance_update: u32,
    pub fixpack: u32,
    pub hotfix: u32,
}

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct AccessInfo {
    pub level: String,
    pub level_value: u16,
    pub flags: Vec<String>,
    pub flags_value: u16,
}

pub fn access_level_name(level: u16) -> &'static str {
    match level as u32 {
        domino_sys::ACL_LEVEL_NOACCESS => "no_access",
        domino_sys::ACL_LEVEL_DEPOSITOR => "depositor",
        domino_sys::ACL_LEVEL_READER => "reader",
        domino_sys::ACL_LEVEL_AUTHOR => "author",
        domino_sys::ACL_LEVEL_EDITOR => "editor",
        domino_sys::ACL_LEVEL_DESIGNER => "designer",
        domino_sys::ACL_LEVEL_MANAGER => "manager",
        _ => "unknown",
    }
}

pub fn parse_access_level(s: &str) -> Option<u16> {
    Some(match s.to_ascii_lowercase().replace([' ', '-'], "_").as_str() {
        "no_access" | "noaccess" => domino_sys::ACL_LEVEL_NOACCESS,
        "depositor" => domino_sys::ACL_LEVEL_DEPOSITOR,
        "reader" => domino_sys::ACL_LEVEL_READER,
        "author" => domino_sys::ACL_LEVEL_AUTHOR,
        "editor" => domino_sys::ACL_LEVEL_EDITOR,
        "designer" => domino_sys::ACL_LEVEL_DESIGNER,
        "manager" => domino_sys::ACL_LEVEL_MANAGER,
        _ => return None,
    } as u16)
}

/// ACL entry/access flag names, from acl.h `ACL_FLAG_*`.
pub const ACL_FLAG_NAMES: &[(u32, &str)] = &[
    (domino_sys::ACL_FLAG_AUTHOR_NOCREATE, "author_no_create"),
    (domino_sys::ACL_FLAG_SERVER, "server"),
    (domino_sys::ACL_FLAG_NODELETE, "no_delete"),
    (domino_sys::ACL_FLAG_CREATE_PRAGENT, "create_personal_agents"),
    (domino_sys::ACL_FLAG_CREATE_PRFOLDER, "create_personal_folders"),
    (domino_sys::ACL_FLAG_PERSON, "person"),
    (domino_sys::ACL_FLAG_GROUP, "group"),
    (domino_sys::ACL_FLAG_CREATE_FOLDER, "create_shared_folders"),
    (domino_sys::ACL_FLAG_CREATE_LOTUSSCRIPT, "create_lotusscript"),
    (domino_sys::ACL_FLAG_PUBLICREADER, "read_public_documents"),
    (domino_sys::ACL_FLAG_PUBLICWRITER, "write_public_documents"),
    (domino_sys::ACL_FLAG_MONITORS_DISALLOWED, "monitors_disallowed"),
    (domino_sys::ACL_FLAG_NOREPLICATE, "no_replicate"),
    (domino_sys::ACL_FLAG_ADMIN_READERAUTHOR, "admin_reader_author"),
    (domino_sys::ACL_FLAG_ADMIN_SERVER, "admin_server"),
];

pub fn acl_flag_names(flags: u32) -> Vec<String> {
    ACL_FLAG_NAMES.iter().filter(|(bit, _)| flags & bit != 0).map(|(_, n)| n.to_string()).collect()
}

impl AccessInfo {
    pub fn from_native(level: u16, flags: u16) -> Self {
        Self {
            level: access_level_name(level).to_string(),
            level_value: level,
            flags: acl_flag_names(flags as u32),
            flags_value: flags,
        }
    }
}

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct DatabaseOptions {
    pub raw: String,
    pub set: Vec<String>,
}

/// Database option bits from nsfdb.h `DBOPTION_*`.
pub const DB_OPTION_NAMES: &[(u32, &str)] = &[
    (domino_sys::DBOPTION_FT_INDEX, "full_text_index"),
    (domino_sys::DBOPTION_IS_OBJSTORE, "is_object_store"),
    (domino_sys::DBOPTION_USES_OBJSTORE, "uses_object_store"),
    (domino_sys::DBOPTION_OBJSTORE_NEVER, "object_store_never"),
    (domino_sys::DBOPTION_IS_LIBRARY, "is_library"),
    (domino_sys::DBOPTION_UNIFORM_ACCESS, "uniform_access"),
    (domino_sys::DBOPTION_OBJSTORE_ALWAYS, "object_store_always"),
    (domino_sys::DBOPTION_NO_BGAGENT, "no_background_agents"),
    (domino_sys::DBOPTION_OUT_OF_SERVICE, "out_of_service"),
    (domino_sys::DBOPTION_IS_PERSONALJOURNAL, "is_personal_journal"),
    (domino_sys::DBOPTION_MARKED_FOR_DELETE, "marked_for_delete"),
    (domino_sys::DBOPTION_HAS_CALENDAR, "has_calendar"),
    (domino_sys::DBOPTION_IS_CATALOG_INDEX, "is_catalog_index"),
    (domino_sys::DBOPTION_IS_ADDRESS_BOOK, "is_address_book"),
    (domino_sys::DBOPTION_IS_SEARCH_SCOPE, "is_search_scope"),
    (domino_sys::DBOPTION_IS_UA_CONFIDENTIAL, "user_activity_confidential"),
    (domino_sys::DBOPTION_RARELY_USED_NAMES, "rarely_used_names"),
    (domino_sys::DBOPTION_IS_SITEDB, "is_site_db"),
];

impl DatabaseOptions {
    pub fn from_bits(bits: u32) -> Self {
        Self {
            raw: format!("0x{bits:08X}"),
            set: DB_OPTION_NAMES.iter().filter(|(b, _)| bits & b != 0).map(|(_, n)| n.to_string()).collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ReplicationState::{self, *};

    #[test]
    fn replication_state_flags() {
        assert_eq!(ReplicationState::from_flags(0), Enabled);
        assert_eq!(ReplicationState::from_flags(0x0004), Disabled);
        assert_eq!(ReplicationState::from_flags(0x0100), Never);
        assert_eq!(ReplicationState::from_flags(0x0104), Never);
        for state in [Enabled, Disabled, Never] {
            // Low priority, do-not-catalog and ignore-deletes survive every change.
            let flags = state.apply(0xC050 | 0x0104);
            assert_eq!(ReplicationState::from_flags(flags), state);
            assert_eq!(flags & !0x0104, 0xC050);
            assert_eq!(state.apply(flags), flags);
        }
    }
}

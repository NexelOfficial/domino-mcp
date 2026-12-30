//! Database-level operations.

use std::time::Instant;

use serde::{Deserialize, Serialize};

use super::DbArgs;
use crate::database::{Database, DatabaseInfo, ReplicationState};
use crate::database_path::DatabasePath;
use crate::error::{DominoError, ErrorCode, Result, check};
use crate::lmbcs::to_lmbcs_z;
use crate::runtime::api;
use crate::handle_cache::CacheEntryStatus;
use crate::{Access, Session};

pub fn get_info(s: &mut Session, a: DbArgs) -> Result<DatabaseInfo> {
    s.with_db(&a.database_path, Access::Read, |_, db| db.info())
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ExistsResult {
    pub exists: bool,
    /// False when the database exists but the current identity may not open it.
    pub accessible: bool,
    pub message: Option<String>,
}

pub fn exists(s: &mut Session, a: DbArgs) -> Result<ExistsResult> {
    match s.with_db(&a.database_path, Access::Read, |_, _| Ok(())) {
        Ok(()) => Ok(ExistsResult { exists: true, accessible: true, message: None }),
        Err(e) if e.code == ErrorCode::DatabaseNotFound => Ok(ExistsResult { exists: false, accessible: false, message: None }),
        Err(e) if e.code == ErrorCode::AccessDenied && e.native_status.is_some() => {
            Ok(ExistsResult { exists: true, accessible: false, message: Some(e.message) })
        }
        Err(e) => Err(e),
    }
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct CloseResult {
    pub was_open: bool,
}

pub fn close(s: &mut Session, a: DbArgs) -> Result<CloseResult> {
    let p = DatabasePath::parse(&a.database_path)?;
    Ok(CloseResult { was_open: s.invalidate(&p)? })
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CacheStatusArgs {
    /// Optional database path; omit to list every cached handle.
    pub database_path: Option<String>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct CacheStatusResult {
    pub idle_timeout_seconds: u64,
    pub entries: Vec<CacheEntryStatus>,
}

pub fn cache_status(s: &mut Session, a: CacheStatusArgs) -> Result<CacheStatusResult> {
    let mut entries = s.cache.status(Instant::now());
    if let Some(p) = &a.database_path {
        let key = DatabasePath::parse(p)?.cache_key();
        entries.retain(|e| e.key == key);
        if entries.is_empty() {
            entries.push(CacheEntryStatus {
                key,
                requested_path: p.clone(),
                resolved_path: None,
                open: false,
                active_operations: 0,
                use_count: 0,
                opened_seconds_ago: 0.0,
                idle_seconds: 0.0,
                remaining_lifetime_seconds: None,
            });
        }
    }
    Ok(CacheStatusResult { idle_timeout_seconds: s.cache.idle_timeout().as_secs(), entries })
}

/// Opens a database without caching it (used where a database may be about to be deleted).
pub fn open_uncached(path: &str) -> Result<Database> {
    Database::open(&DatabasePath::parse(path)?)
}

// ---------------------------------------------------------------------------------------------
// Create / copy / delete / update
// ---------------------------------------------------------------------------------------------

/// System databases that are never deleted through this server.
const PROTECTED_DATABASES: &[&str] = &[
    "names.nsf", "log.nsf", "bookmark.nsf", "headline.nsf", "busytime.nsf", "admin4.nsf", "events4.nsf",
    "catalog.nsf", "domlog.nsf", "mail.box", "mail1.box", "mail2.box", "statrep.nsf", "certlog.nsf",
    "ddm.nsf", "dbdirman.nsf", "cache.ndk", "desktop8.ndk", "perweb.nsf", "homepage.nsf",
];

/// System databases are refused by file name in any directory (also for absolute paths).
pub fn is_protected_database(file: &str) -> bool {
    let file = file.replace('\\', "/").to_lowercase();
    let base = file.rsplit('/').next().unwrap_or(&file);
    PROTECTED_DATABASES.contains(&base) || (base.starts_with("desktop") && base.ends_with(".ndk"))
}

fn ensure_absent(path: &DatabasePath) -> Result<()> {
    match Database::open(path) {
        Ok(_) => Err(DominoError::new(ErrorCode::DatabaseAlreadyExists, format!("database '{}' already exists", path.display()))),
        Err(e) if e.code == ErrorCode::DatabaseNotFound => Ok(()),
        Err(e) if e.code == ErrorCode::AccessDenied && e.native_status.is_some() => {
            Err(DominoError::new(ErrorCode::DatabaseAlreadyExists, format!("database '{}' already exists", path.display())))
        }
        Err(e) => Err(e),
    }
}

fn check_new_path(s: &Session, path: &str) -> Result<DatabasePath> {
    let p = DatabasePath::parse(path)?;
    s.config.policy.check(&p.cache_key(), Access::Write)?;
    let lower = p.file.to_lowercase();
    if !(lower.ends_with(".nsf") || lower.ends_with(".ntf")) {
        return Err(DominoError::invalid("new database paths must end in .nsf or .ntf"));
    }
    Ok(p)
}

/// Default ACL for a database created without a template ACL: the current identity as Manager,
/// `-Default-` at `default_access`, and LocalDomainServers as Manager for server databases.
fn store_default_acl(s: &Session, db: &Database, default_access: &str) -> Result<()> {
    use crate::acl::{Acl, EntrySpec};
    let acl = Acl::create()?;
    let me = s.startup.identity.as_ref().map(|i| i.canonical_name.clone()).ok_or_else(|| {
        DominoError::new(ErrorCode::AuthenticationRequired, "the current Notes identity is unknown, so no ACL Manager can be set")
    })?;
    let all = |t: &str| {
        vec![
            t.to_string(),
            "create_personal_agents".into(),
            "create_personal_folders".into(),
            "create_shared_folders".into(),
            "create_lotusscript".into(),
            "read_public".into(),
            "write_public".into(),
        ]
    };
    acl.add_entry(&me, &EntrySpec { level: Some("manager".into()), flags: Some(all("person")), roles: None })?;
    if db.is_remote() {
        acl.add_entry("LocalDomainServers", &EntrySpec { level: Some("manager".into()), flags: Some(all("server_group")), roles: None })?;
    }
    acl.store(db)?;
    // The -Default- entry of a new ACL is Manager and cannot be changed with ACLUpdateEntry
    // (status 1060 "name is not in the list" in the 14.5.1 runtime, also on existing ACLs).
    // NSFDbCreateACLFromTemplate sets -Default- from its DefaultAccess argument when the
    // template has no [-Default-] entry; using the new database as its own template keeps the
    // Manager entry and gives -Default- the requested level.
    let level = crate::acl::parse_level(default_access)?;
    let mgr = to_lmbcs_z(&me);
    let mut hacl: domino_sys::DHANDLE = 0;
    // SAFETY: valid database handle (used as both template and target) and NUL-terminated name.
    check(
        unsafe { api().NSFDbCreateACLFromTemplate(db.handle(), db.handle(), mgr.as_ptr() as *const _, level, &mut hacl) },
        || "cannot set the -Default- access of the new database".into(),
    )?;
    let rebuilt = Acl::from_raw(hacl);
    if db.is_remote() && rebuilt.find("LocalDomainServers").is_none() {
        rebuilt.add_entry("LocalDomainServers", &EntrySpec { level: Some("manager".into()), flags: Some(all("server_group")), roles: None })?;
    }
    if rebuilt.find(&me).is_none() {
        rebuilt.add_entry(&me, &EntrySpec { level: Some("manager".into()), flags: Some(all("person")), roles: None })?;
    }
    rebuilt.store(db)
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateArgs {
    /// Path of the new database (`.nsf` or `.ntf`), local or `server!!path`.
    pub database_path: String,
    pub title: Option<String>,
    /// Access level of `-Default-` (default `no_access`).
    pub default_access: Option<String>,
    /// Replication state of the new database: `enabled` (default), `disabled` (temporarily) or
    /// `never`.
    pub replication_state: Option<ReplicationState>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct CreateResult {
    pub created: bool,
    pub info: DatabaseInfo,
}

pub fn create(s: &mut Session, a: CreateArgs) -> Result<CreateResult> {
    let p = check_new_path(s, &a.database_path)?;
    ensure_absent(&p)?;
    let native = crate::database::native_path(&p)?;
    // SAFETY: NUL-terminated native path; ForceCreation FALSE fails if the file exists.
    check(unsafe { api().NSFDbCreate(native.as_ptr() as *const _, domino_sys::DBCLASS_BY_EXTENSION as u16, 0) }, || {
        format!("cannot create database '{}'", p.display())
    })?;
    let db = Database::open(&p)?;
    store_default_acl(s, &db, a.default_access.as_deref().unwrap_or("no_access"))?;
    if let Some(t) = &a.title {
        db.set_info_fields(&[(domino_sys::INFOPARSE_TITLE, t)])?;
    }
    if let Some(state) = a.replication_state {
        db.set_replication_state(state)?;
    }
    Ok(CreateResult { created: true, info: db.info()? })
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateFromTemplateArgs {
    /// Path of the new database.
    pub database_path: String,
    /// Template database (`.ntf` or any database), local or `server!!path`.
    pub template_path: String,
    pub title: Option<String>,
    /// Inherit future design changes from the template (default true).
    #[serde(default = "yes")]
    pub inherit_design: bool,
    /// Copy the template's documents too (default true, as Notes does).
    #[serde(default = "yes")]
    pub include_documents: bool,
    /// `-Default-` access when the template ACL does not define one (default `no_access`).
    pub default_access: Option<String>,
    /// Replication state of the new database: `enabled`, `disabled` (temporarily) or `never`.
    /// Omit to keep what the native copy sets.
    pub replication_state: Option<ReplicationState>,
}

fn yes() -> bool {
    true
}

pub fn create_from_template(s: &mut Session, a: CreateFromTemplateArgs) -> Result<CreateResult> {
    let p = check_new_path(s, &a.database_path)?;
    let tp = DatabasePath::parse(&a.template_path)?;
    s.config.policy.check(&tp.cache_key(), Access::Read)?;
    ensure_absent(&p)?;
    let template = Database::open(&tp)?;
    let template_name = template.info_field(domino_sys::INFOPARSE_CLASS)?;
    let src = crate::database::native_path(&tp)?;
    let dst = crate::database::native_path(&p)?;
    let class = if a.include_documents { domino_sys::NOTE_CLASS_ALL } else { domino_sys::NOTE_CLASS_ALLNONDATA };
    let mut h: domino_sys::DHANDLE = 0;
    // SAFETY: NUL-terminated paths; the returned handle is owned by the Database wrapper.
    check(
        unsafe {
            api().NSFDbCreateAndCopy(
                src.as_ptr() as *const _,
                dst.as_ptr() as *const _,
                class as u16,
                0,
                domino_sys::DBCOPY_NO_ACL | domino_sys::DBCOPY_SUBCLASS_TEMPLATE,
                &mut h,
            )
        },
        || format!("cannot create '{}' from template '{}'", p.display(), tp.display()),
    )?;
    let db = Database::from_raw(h, &p);
    // The ACL comes from the template, resolving its [bracketed] entries, with the current
    // identity as Manager.
    let me = s.startup.identity.as_ref().map(|i| i.canonical_name.clone()).unwrap_or_default();
    let manager = to_lmbcs_z(&me);
    let default = crate::acl::parse_level(a.default_access.as_deref().unwrap_or("no_access"))?;
    let mut hacl: domino_sys::DHANDLE = 0;
    // SAFETY: valid database handles and NUL-terminated manager name.
    let st = unsafe {
        api().NSFDbCreateACLFromTemplate(template.handle(), db.handle(), manager.as_ptr() as *const _, default, &mut hacl)
    };
    if st == 0 && hacl != 0 {
        // SAFETY: store and free the ACL returned above.
        let stored = unsafe { api().NSFDbStoreACL(db.handle(), hacl, 0, 0) };
        unsafe { api().OSMemFree(hacl) };
        check(stored, || "cannot save the ACL created from the template".into())?;
    } else if st != 0 {
        tracing::warn!(status = st, "NSFDbCreateACLFromTemplate failed; using a default ACL");
        store_default_acl(s, &db, a.default_access.as_deref().unwrap_or("no_access"))?;
    }
    let mut fields: Vec<(u32, &str)> = vec![(domino_sys::INFOPARSE_CLASS, "")];
    let inherit = if a.inherit_design { template_name.as_str() } else { "" };
    fields.push((domino_sys::INFOPARSE_DESIGN_CLASS, inherit));
    if let Some(t) = &a.title {
        fields.push((domino_sys::INFOPARSE_TITLE, t));
    }
    db.set_info_fields(&fields)?;
    if let Some(state) = a.replication_state {
        db.set_replication_state(state)?;
    }
    Ok(CreateResult { created: true, info: db.info()? })
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CopyArgs {
    /// Source database.
    pub database_path: String,
    /// Path of the new copy.
    pub destination_path: String,
    /// Create a replica (same replica ID) instead of a new copy.
    #[serde(default)]
    pub replica: bool,
    /// Copy documents as well as design (default true).
    #[serde(default = "yes")]
    pub include_documents: bool,
    /// Copy the source ACL (default true); otherwise the current identity becomes Manager.
    #[serde(default = "yes")]
    pub copy_acl: bool,
    pub title: Option<String>,
    /// Replication state of the new copy (the source is not changed): `enabled`, `disabled`
    /// (temporarily) or `never`. Omit to keep what the native copy sets.
    pub replication_state: Option<ReplicationState>,
}

pub fn copy(s: &mut Session, a: CopyArgs) -> Result<CreateResult> {
    let src_path = DatabasePath::parse(&a.database_path)?;
    s.config.policy.check(&src_path.cache_key(), Access::Read)?;
    let p = check_new_path(s, &a.destination_path)?;
    ensure_absent(&p)?;
    let src = crate::database::native_path(&src_path)?;
    let dst = crate::database::native_path(&p)?;
    let class = if a.include_documents { domino_sys::NOTE_CLASS_ALL } else { domino_sys::NOTE_CLASS_ALLNONDATA };
    let mut flags = 0u32;
    if a.replica {
        flags |= domino_sys::DBCOPY_REPLICA;
    }
    if !a.copy_acl {
        flags |= domino_sys::DBCOPY_NO_ACL;
    }
    let mut h: domino_sys::DHANDLE = 0;
    // SAFETY: NUL-terminated paths; the returned handle is owned by the Database wrapper.
    check(
        unsafe { api().NSFDbCreateAndCopy(src.as_ptr() as *const _, dst.as_ptr() as *const _, class as u16, 0, flags, &mut h) },
        || format!("cannot copy '{}' to '{}'", src_path.display(), p.display()),
    )?;
    let db = Database::from_raw(h, &p);
    if !a.copy_acl {
        store_default_acl(s, &db, "no_access")?;
    }
    if let Some(t) = &a.title {
        db.set_info_fields(&[(domino_sys::INFOPARSE_TITLE, t)])?;
    }
    if let Some(state) = a.replication_state {
        db.set_replication_state(state)?;
    }
    Ok(CreateResult { created: true, info: db.info()? })
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeleteArgs {
    pub database_path: String,
    /// Required when `[safety].confirm_destructive` is enabled.
    #[serde(default)]
    pub confirm: bool,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct DeleteResult {
    pub deleted: bool,
    pub database_path: String,
}

pub fn delete(s: &mut Session, a: DeleteArgs) -> Result<DeleteResult> {
    let p = DatabasePath::parse(&a.database_path)?;
    s.config.policy.check(&p.cache_key(), Access::Write)?;
    if s.config.confirm_destructive && !a.confirm {
        return Err(DominoError::invalid("database deletion requires confirm: true ([safety].confirm_destructive)"));
    }
    if is_protected_database(&p.file) {
        return Err(DominoError::new(ErrorCode::AccessDenied, format!("'{}' is a system database and is never deleted by this server", p.display())));
    }
    s.invalidate(&p)?;
    let native = crate::database::native_path(&p)?;
    // SAFETY: NUL-terminated native path; no handle to the database is held by this server.
    check(unsafe { api().NSFDbDelete(native.as_ptr() as *const _) }, || format!("cannot delete database '{}'", p.display()))?;
    Ok(DeleteResult { deleted: true, database_path: p.display() })
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateArgs {
    pub database_path: String,
    pub title: Option<String>,
    /// Comma-separated categories.
    pub categories: Option<String>,
    /// Master template name of this database (makes it a template other databases inherit
    /// from); empty string clears it.
    pub template_name: Option<String>,
    /// Template this database inherits its design from; empty string stops inheritance.
    pub inherit_template: Option<String>,
    /// Disable (true) or enable (false) scheduled background agents.
    pub disable_background_agents: Option<bool>,
    /// Replication state of this replica: `enabled`, `disabled` (temporarily, as in the Notes
    /// replication settings) or `never` (the Notes client cannot undo this one). Other replicas
    /// are not changed.
    pub replication_state: Option<ReplicationState>,
}

pub fn update(s: &mut Session, a: UpdateArgs) -> Result<DatabaseInfo> {
    s.with_db(&a.database_path, Access::Write, |_, db| {
        let mut fields: Vec<(u32, &str)> = Vec::new();
        if let Some(v) = &a.title {
            fields.push((domino_sys::INFOPARSE_TITLE, v));
        }
        if let Some(v) = &a.categories {
            fields.push((domino_sys::INFOPARSE_CATEGORIES, v));
        }
        if let Some(v) = &a.template_name {
            fields.push((domino_sys::INFOPARSE_CLASS, v));
        }
        if let Some(v) = &a.inherit_template {
            fields.push((domino_sys::INFOPARSE_DESIGN_CLASS, v));
        }
        if fields.is_empty() && a.disable_background_agents.is_none() && a.replication_state.is_none() {
            return Err(DominoError::invalid("nothing to change"));
        }
        if !fields.is_empty() {
            db.set_info_fields(&fields)?;
        }
        if let Some(off) = a.disable_background_agents {
            let bit = domino_sys::DBOPTION_NO_BGAGENT;
            db.set_options(if off { bit } else { 0 }, bit)?;
        }
        if let Some(state) = a.replication_state {
            db.set_replication_state(state)?;
        }
        db.info()
    })
}

// ---------------------------------------------------------------------------------------------
// ACL
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct AclResult {
    #[serde(flatten)]
    pub acl: crate::acl::AclData,
    /// Effective access of the current identity.
    pub current_access: crate::database::AccessInfo,
}

pub fn get_acl(s: &mut Session, a: DbArgs) -> Result<AclResult> {
    s.with_db(&a.database_path, Access::Read, |_, db| {
        let acl = crate::acl::Acl::read(db)?;
        let (level, flags) = db.access();
        Ok(AclResult { acl: acl.data(), current_access: crate::database::AccessInfo::from_native(level, flags) })
    })
}

#[cfg(test)]
mod tests {
    use super::is_protected_database;

    #[test]
    fn protected_databases() {
        assert!(is_protected_database("names.nsf"));
        assert!(is_protected_database("NAMES.NSF"));
        assert!(is_protected_database("C:\\Program Files\\HCL\\Notes\\Data\\names.nsf"));
        assert!(is_protected_database("/local/notesdata/log.nsf"));
        assert!(is_protected_database("desktop8.ndk"));
        assert!(!is_protected_database("apps/crm.nsf"));
        assert!(!is_protected_database("domino-mcp-test/docs.nsf"));
        assert!(!is_protected_database("mynames.nsf"));
    }
}

//! ACL operations. Changes are made on an in-memory copy of the ACL and saved with
//! `NSFDbStoreACL`; Domino enforces who may change the ACL (Manager access).

use serde::{Deserialize, Serialize};

use crate::acl::{Acl, AclAccess, AclEntry, EntrySpec, NamesList};
use crate::database::{AccessInfo, Database};
use crate::database_path::abbreviate_name;
use crate::error::{DominoError, Result};
use crate::ops::database::AclResult;
use crate::{Access, Session};

fn is_me(s: &Session, name: &str) -> bool {
    let n = crate::database_path::abbreviate_name(name).to_lowercase();
    s.startup.identity.as_ref().is_some_and(|i| crate::database_path::abbreviate_name(&i.canonical_name).to_lowercase() == n)
}

/// Refuses to remove or lower the current identity's own Manager entry unless confirmed.
/// Access through groups or `-Default-` is not evaluated here.
fn lockout_guard(s: &Session, acl: &Acl, name: &str, new_level: Option<u16>, confirmed: bool) -> Result<()> {
    if confirmed || !is_me(s, name) {
        return Ok(());
    }
    let Some((_, level, ..)) = acl.find(name) else { return Ok(()) };
    let manager = domino_sys::ACL_LEVEL_MANAGER as u16;
    if level == manager && new_level.is_none_or(|l| l < manager) {
        return Err(DominoError::invalid(format!(
            "this change removes Manager access from your own entry '{name}' and may lock you out of the ACL; pass \
             confirm_lockout_risk: true to proceed"
        )));
    }
    Ok(())
}

fn spec_of(level: &Option<String>, flags: &Option<Vec<String>>, roles: &Option<Vec<String>>) -> EntrySpec {
    EntrySpec { level: level.clone(), flags: flags.clone(), roles: roles.clone() }
}

fn modify(s: &mut Session, path: &str, f: impl Fn(&Session, &Acl) -> Result<()>) -> Result<AclResult> {
    s.with_db(path, Access::Write, |s, db: &Database| {
        let acl = Acl::read(db)?;
        f(s, &acl)?;
        acl.store(db)?;
        let (level, flags) = db.access();
        Ok(AclResult { acl: Acl::read(db)?.data(), current_access: crate::database::AccessInfo::from_native(level, flags) })
    })
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AddEntryArgs {
    pub database_path: String,
    /// Entry name: hierarchical name, group, server or `-Default-`/`Anonymous`.
    pub name: String,
    /// Access level: no_access, depositor, reader, author, editor, designer, manager.
    pub level: Option<String>,
    /// User type (person, group, server, person_group, server_group) and permissions
    /// (no_delete, author_no_create, create_personal_agents, create_personal_folders,
    /// create_shared_folders, create_lotusscript, read_public, write_public, no_replicate).
    pub flags: Option<Vec<String>>,
    /// Roles (`Admin` or `[Admin]`); replaces the entry's roles.
    pub roles: Option<Vec<String>>,
}

pub fn add_entry(s: &mut Session, a: AddEntryArgs) -> Result<AclResult> {
    modify(s, &a.database_path, |_, acl| {
        if acl.find(&a.name).is_some() {
            return Err(DominoError::invalid(format!("ACL entry '{}' already exists; use acl_update_entry", a.name)));
        }
        acl.add_entry(&a.name, &spec_of(&a.level, &a.flags, &a.roles))
    })
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateEntryArgs {
    pub database_path: String,
    pub name: String,
    /// Rename the entry.
    pub new_name: Option<String>,
    /// Access level: no_access, depositor, reader, author, editor, designer, manager.
    pub level: Option<String>,
    /// User type (person, group, server, person_group, server_group) and permissions
    /// (no_delete, author_no_create, create_personal_agents, create_personal_folders,
    /// create_shared_folders, create_lotusscript, read_public, write_public, no_replicate).
    pub flags: Option<Vec<String>>,
    /// Roles (`Admin` or `[Admin]`); replaces the entry's roles.
    pub roles: Option<Vec<String>>,
    #[serde(default)]
    pub confirm_lockout_risk: bool,
}

pub fn update_entry(s: &mut Session, a: UpdateEntryArgs) -> Result<AclResult> {
    if a.level.is_none() && a.flags.is_none() && a.roles.is_none() && a.new_name.is_none() {
        return Err(DominoError::invalid("nothing to change: give level, flags, roles or new_name"));
    }
    let new_level = a.level.as_deref().map(crate::acl::parse_level).transpose()?;
    modify(s, &a.database_path, |s, acl| {
        let renaming_me = a.new_name.is_some();
        lockout_guard(s, acl, &a.name, if renaming_me { None } else { new_level.or(Some(domino_sys::ACL_LEVEL_MANAGER as u16)) }, a.confirm_lockout_risk)?;
        acl.update_entry(&a.name, a.new_name.as_deref(), &spec_of(&a.level, &a.flags, &a.roles))
    })
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RemoveEntryArgs {
    pub database_path: String,
    pub name: String,
    #[serde(default)]
    pub confirm_lockout_risk: bool,
}

pub fn remove_entry(s: &mut Session, a: RemoveEntryArgs) -> Result<AclResult> {
    modify(s, &a.database_path, |s, acl| {
        lockout_guard(s, acl, &a.name, None, a.confirm_lockout_risk)?;
        acl.delete_entry(&a.name)
    })
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RoleArgs {
    pub database_path: String,
    /// Role name, with or without brackets.
    pub role: String,
}

pub fn add_role(s: &mut Session, a: RoleArgs) -> Result<AclResult> {
    modify(s, &a.database_path, |_, acl| acl.add_role(&a.role))
}

pub fn remove_role(s: &mut Session, a: RoleArgs) -> Result<AclResult> {
    modify(s, &a.database_path, |_, acl| acl.remove_role(&a.role))
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UniformAccessArgs {
    pub database_path: String,
    /// Enforce a consistent ACL across all replicas.
    pub enabled: bool,
}

pub fn set_uniform_access(s: &mut Session, a: UniformAccessArgs) -> Result<AclResult> {
    modify(s, &a.database_path, |_, acl| {
        let f = acl.flags();
        let bit = domino_sys::ACL_UNIFORM_ACCESS;
        acl.set_flags(if a.enabled { f | bit } else { f & !bit })
    })
}

// ---------------------------------------------------------------------------------------------
// Reading: entries, roles, effective access
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListEntriesArgs {
    pub database_path: String,
    /// Only entries whose name contains this text (case-insensitive).
    pub name_contains: Option<String>,
    /// Only entries with this access level (no_access .. manager).
    pub level: Option<String>,
    /// Only entries holding this role.
    pub role: Option<String>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ListEntriesResult {
    pub entries: Vec<AclEntry>,
    pub count: usize,
    /// Entries in the ACL before filtering.
    pub total: usize,
}

fn role_eq(a: &str, b: &str) -> bool {
    a.trim_matches(['[', ']']).eq_ignore_ascii_case(b.trim().trim_matches(['[', ']']))
}

pub fn list_entries(s: &mut Session, a: ListEntriesArgs) -> Result<ListEntriesResult> {
    let level = a.level.as_deref().map(crate::acl::parse_level).transpose()?;
    s.with_db(&a.database_path, Access::Read, |_, db| {
        let all = Acl::read(db)?.data().entries;
        let total = all.len();
        let needle = a.name_contains.as_ref().map(|n| n.to_lowercase());
        let entries: Vec<AclEntry> = all
            .into_iter()
            .filter(|e| needle.as_ref().is_none_or(|n| e.name.to_lowercase().contains(n)))
            .filter(|e| level.is_none_or(|l| e.level_code == l))
            .filter(|e| a.role.as_ref().is_none_or(|r| e.roles.iter().any(|x| role_eq(x, r))))
            .collect();
        Ok(ListEntriesResult { count: entries.len(), entries, total })
    })
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DatabaseOnlyArgs {
    pub database_path: String,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct RoleInfo {
    pub role: String,
    /// ACL entries holding the role.
    pub entries: Vec<String>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct ListRolesResult {
    pub roles: Vec<RoleInfo>,
    pub count: usize,
}

pub fn list_roles(s: &mut Session, a: DatabaseOnlyArgs) -> Result<ListRolesResult> {
    s.with_db(&a.database_path, Access::Read, |_, db| {
        let data = Acl::read(db)?.data();
        let roles: Vec<RoleInfo> = data
            .roles
            .iter()
            .map(|r| RoleInfo { role: r.clone(), entries: data.entries.iter().filter(|e| e.roles.contains(r)).map(|e| e.name.clone()).collect() })
            .collect();
        Ok(ListRolesResult { count: roles.len(), roles })
    })
}

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EffectiveAccessArgs {
    pub database_path: String,
    /// Name to evaluate (hierarchical name as in the directory). Default: the current identity.
    pub name: Option<String>,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct EffectiveAccessResult {
    pub name: String,
    pub current_identity: bool,
    /// Access the runtime reports for this session (`NSFDbAccessGet`); current identity only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub database_access: Option<AccessInfo>,
    /// What the ACL grants the evaluated names.
    pub acl_access: AclAccess,
    /// names_list (`ACLLookupAccess` with the name's names list, including groups the directory
    /// returned) or explicit_entries (only entries naming the user or a wildcard matching it,
    /// else -Default-; group membership not evaluated).
    pub method: String,
    /// Names, wildcards and groups used for the evaluation.
    pub names_list: Vec<String>,
    /// ACL entries matching one of those names.
    pub matching_entries: Vec<AclEntry>,
    pub notes: Vec<String>,
}

/// Explicit entry, else the most specific matching wildcard entry, else -Default-.
fn explicit_access(entries: &[AclEntry], name: &str) -> (AclAccess, Vec<AclEntry>) {
    let abbr = |n: &str| abbreviate_name(n).to_lowercase();
    let me = abbr(name);
    let to_access = |e: &AclEntry| AclAccess { level: e.level, level_code: e.level_code, roles: e.roles.clone(), flags: e.flags.clone() };
    if let Some(e) = entries.iter().find(|e| abbr(&e.name) == me) {
        return (to_access(e), vec![e.clone()]);
    }
    let mut wild: Vec<&AclEntry> = entries.iter().filter(|e| abbr(&e.name).strip_prefix('*').is_some_and(|suffix| suffix.starts_with('/') && me.ends_with(suffix))).collect();
    wild.sort_by_key(|e| std::cmp::Reverse(e.name.len()));
    if let Some(e) = wild.first() {
        return (to_access(e), vec![(*e).clone()]);
    }
    match entries.iter().find(|e| e.name.eq_ignore_ascii_case("-Default-")) {
        Some(e) => (to_access(e), vec![e.clone()]),
        None => (AclAccess { level: crate::database::access_level_name(0), level_code: 0, roles: vec![], flags: vec![] }, vec![]),
    }
}

pub fn effective_access(s: &mut Session, a: EffectiveAccessArgs) -> Result<EffectiveAccessResult> {
    let identity = s.startup.identity.as_ref().map(|i| i.canonical_name.clone());
    let current = a.name.as_deref().is_none_or(|n| is_me(s, n));
    let name = match (&a.name, &identity) {
        (Some(n), _) if !current => n.trim().to_string(),
        (_, Some(i)) => i.clone(),
        (Some(n), None) => n.trim().to_string(),
        (None, None) => return Err(DominoError::invalid("the current identity is unknown; pass name")),
    };
    s.with_db(&a.database_path, Access::Read, |_, db| {
        let acl = Acl::read(db)?;
        let entries = acl.data().entries;
        let mut notes = Vec::new();
        // The database's own names list exists for server databases; local databases have none,
        // so the identity's names list is built from the directory instead.
        let names = if current { NamesList::of_database(db).or_else(|_| NamesList::build(&name)) } else { NamesList::build(&name) };
        let (acl_access, method, names_list, matching) = match names.and_then(|nl| Ok((acl.lookup(&nl)?, nl.names()))) {
            Ok((access, list)) => {
                let set: std::collections::HashSet<String> = list.iter().map(|n| abbreviate_name(n).to_lowercase()).collect();
                let matching: Vec<AclEntry> = entries.iter().filter(|e| set.contains(&abbreviate_name(&e.name).to_lowercase())).cloned().collect();
                if matching.is_empty() {
                    notes.push("no entry names the user, a matching wildcard or one of its groups, so -Default- applies".into());
                }
                (access, "names_list", list, matching)
            }
            Err(err) => {
                notes.push(format!("could not build a names list ({}); evaluated explicit and wildcard entries only, without group membership", err.message));
                let (access, matching) = explicit_access(&entries, &name);
                (access, "explicit_entries", vec![name.clone()], matching)
            }
        };
        let database_access = current.then(|| {
            let (level, flags) = db.access();
            AccessInfo::from_native(level, flags)
        });
        if current && !db.is_remote() {
            notes.push("local databases enforce the ACL only when 'enforce a consistent access control list' is set; database_access is what this runtime grants".into());
        }
        if !current {
            notes.push("this evaluates the ACL only; nothing is opened or done as that name".into());
        }
        Ok(EffectiveAccessResult { name: name.clone(), current_identity: current, database_access, acl_access, method: method.into(), names_list, matching_entries: matching, notes })
    })
}

// ---------------------------------------------------------------------------------------------
// Role assignment
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EntryRoleArgs {
    pub database_path: String,
    /// ACL entry name.
    pub name: String,
    /// Role name, with or without brackets.
    pub role: String,
}

#[derive(Debug, Serialize, schemars::JsonSchema)]
pub struct EntryRoleResult {
    /// False when the entry already had (or lacked) the role; the ACL was then not saved.
    pub changed: bool,
    pub entry: AclEntry,
    pub current_access: AccessInfo,
}

fn set_role(s: &mut Session, a: EntryRoleArgs, assigned: bool) -> Result<EntryRoleResult> {
    s.with_db(&a.database_path, Access::Write, |_, db| {
        let acl = Acl::read(db)?;
        let changed = acl.set_entry_role(&a.name, &a.role, assigned)?;
        if changed {
            acl.store(db)?;
        }
        let want = abbreviate_name(&a.name).to_lowercase();
        let entry = Acl::read(db)?
            .data()
            .entries
            .into_iter()
            .find(|e| abbreviate_name(&e.name).to_lowercase() == want)
            .ok_or_else(|| DominoError::internal("the ACL entry is missing after saving"))?;
        let (level, flags) = db.access();
        Ok(EntryRoleResult { changed, entry, current_access: AccessInfo::from_native(level, flags) })
    })
}

pub fn assign_role(s: &mut Session, a: EntryRoleArgs) -> Result<EntryRoleResult> {
    set_role(s, a, true)
}

pub fn unassign_role(s: &mut Session, a: EntryRoleArgs) -> Result<EntryRoleResult> {
    set_role(s, a, false)
}

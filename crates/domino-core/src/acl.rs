//! Access control lists (`NSFDbReadACL`, `ACL*`, `NSFDbStoreACL`).

use std::ffi::c_void;

use domino_sys::{ACL_PRIVILEGES, DHANDLE};
use serde::{Deserialize, Serialize};

use crate::database::{Database, access_level_name, acl_flag_names};
use crate::error::{DominoError, Result, check};
use crate::lmbcs::{from_lmbcs_z, to_lmbcs_z};
use crate::memory::DBlock;
use crate::runtime::api;

/// An in-memory ACL; freed with `OSMemFree`. `!Send`.
pub struct Acl {
    handle: DHANDLE,
    _not_send: std::marker::PhantomData<*const ()>,
}

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct AclEntry {
    pub name: String,
    pub level: &'static str,
    pub level_code: u16,
    /// Entry type and permission flags, e.g. person, group, server, no_delete, create_lotusscript.
    pub flags: Vec<String>,
    pub roles: Vec<String>,
}

#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct AclData {
    pub entries: Vec<AclEntry>,
    /// Roles defined in the ACL, with brackets (`[Admin]`).
    pub roles: Vec<String>,
    /// Enforce a consistent ACL across all replicas.
    pub uniform_access: bool,
}

/// Entry options accepted by add/update operations.
#[derive(Debug, Clone, Default, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EntrySpec {
    /// Access level: no_access, depositor, reader, author, editor, designer, manager.
    pub level: Option<String>,
    /// Entry flags: person, group, server, person_group, server_group (user type), and
    /// permissions such as no_delete, author_no_create, create_personal_agents,
    /// create_personal_folders, create_shared_folders, create_lotusscript, read_public,
    /// write_public, no_replicate.
    pub flags: Option<Vec<String>>,
    /// Roles to assign (`Admin` or `[Admin]`). Replaces the entry's roles when given.
    pub roles: Option<Vec<String>>,
}

pub const ENTRY_FLAGS: &[(u32, &str)] = &[
    (domino_sys::ACL_FLAG_PERSON, "person"),
    (domino_sys::ACL_FLAG_GROUP, "group"),
    (domino_sys::ACL_FLAG_SERVER, "server"),
    (domino_sys::ACL_FLAG_AUTHOR_NOCREATE, "author_no_create"),
    (domino_sys::ACL_FLAG_NODELETE, "no_delete"),
    (domino_sys::ACL_FLAG_CREATE_PRAGENT, "create_personal_agents"),
    (domino_sys::ACL_FLAG_CREATE_PRFOLDER, "create_personal_folders"),
    (domino_sys::ACL_FLAG_CREATE_FOLDER, "create_shared_folders"),
    (domino_sys::ACL_FLAG_CREATE_LOTUSSCRIPT, "create_lotusscript"),
    (domino_sys::ACL_FLAG_PUBLICREADER, "read_public"),
    (domino_sys::ACL_FLAG_PUBLICWRITER, "write_public"),
    (domino_sys::ACL_FLAG_MONITORS_DISALLOWED, "monitors_disallowed"),
    (domino_sys::ACL_FLAG_NOREPLICATE, "no_replicate"),
    (domino_sys::ACL_FLAG_ADMIN_READERAUTHOR, "admin_reader_author"),
    (domino_sys::ACL_FLAG_ADMIN_SERVER, "admin_server"),
];

pub fn entry_flag_names(flags: u16) -> Vec<String> {
    let mut v: Vec<String> =
        ENTRY_FLAGS.iter().filter(|(b, _)| flags as u32 & b != 0).map(|(_, n)| n.to_string()).collect();
    // person+group and server+group are the "person group" / "server group" user types.
    if v.iter().any(|f| f == "group") {
        if let Some(i) = v.iter().position(|f| f == "person") {
            v[i] = "person_group".into();
            v.retain(|f| f != "group");
        } else if let Some(i) = v.iter().position(|f| f == "server") {
            v[i] = "server_group".into();
            v.retain(|f| f != "group");
        }
    }
    v
}

pub fn parse_entry_flags(names: &[String]) -> Result<u16> {
    let mut f = 0u32;
    for n in names {
        let n = n.to_ascii_lowercase();
        f |= match n.as_str() {
            "person_group" => domino_sys::ACL_FLAG_PERSON | domino_sys::ACL_FLAG_GROUP,
            "server_group" => domino_sys::ACL_FLAG_SERVER | domino_sys::ACL_FLAG_GROUP,
            "unspecified" => 0,
            _ => ENTRY_FLAGS
                .iter()
                .find(|(_, name)| *name == n)
                .map(|(b, _)| *b)
                .ok_or_else(|| DominoError::invalid(format!("unknown ACL entry flag '{n}'")))?,
        };
    }
    Ok(f as u16)
}

fn normalize_role(r: &str) -> String {
    let t = r.trim().trim_start_matches('[').trim_end_matches(']');
    format!("[{t}]")
}

impl Acl {
    pub fn read(db: &Database) -> Result<Acl> {
        let mut h: DHANDLE = 0;
        // SAFETY: valid database handle and output pointer.
        check(unsafe { api().NSFDbReadACL(db.handle(), &mut h) }, || "cannot read the ACL".into())?;
        Ok(Acl { handle: h, _not_send: std::marker::PhantomData })
    }

    pub fn create() -> Result<Acl> {
        let mut h: DHANDLE = 0;
        // SAFETY: output pointer.
        check(unsafe { api().ACLCreate(&mut h) }, || "ACLCreate".into())?;
        Ok(Acl { handle: h, _not_send: std::marker::PhantomData })
    }

    pub fn handle(&self) -> DHANDLE {
        self.handle
    }

    /// Takes ownership of an ACL handle returned by a native call.
    pub fn from_raw(handle: DHANDLE) -> Acl {
        Acl { handle, _not_send: std::marker::PhantomData }
    }

    fn is_default_entry(name: &str) -> bool {
        name.trim().eq_ignore_ascii_case("-Default-")
    }

    fn default_unsupported(op: &str) -> DominoError {
        DominoError::unsupported(format!(
            "the -Default- entry cannot be {op} through the C API ACL functions in this runtime (ACLUpdateEntry and \
             ACLDeleteEntry report status 1060 for it); change -Default- with the Notes client or administrator"
        ))
    }

    /// Role names by privilege number (roles start after the five original bit privileges).
    pub fn role_slots(&self) -> Vec<(u16, String)> {
        let mut out = Vec::new();
        for n in domino_sys::ACL_BITPRIVCOUNT as u16..domino_sys::ACL_PRIVCOUNT as u16 {
            let mut buf = [0u8; domino_sys::ACL_PRIVSTRINGMAX as usize + 2];
            // SAFETY: buffer of ACL_PRIVSTRINGMAX bytes as documented.
            let st = unsafe { api().ACLGetPrivName(self.handle, n, buf.as_mut_ptr() as *mut _) };
            if st == 0 {
                let name = from_lmbcs_z(&buf);
                if !name.is_empty() {
                    out.push((n, normalize_role(&name)));
                }
            }
        }
        out
    }

    pub fn flags(&self) -> u32 {
        let mut f = 0u32;
        // SAFETY: valid handle and output pointer.
        unsafe { api().ACLGetFlags(self.handle, &mut f) };
        f
    }

    pub fn set_flags(&self, flags: u32) -> Result<()> {
        // SAFETY: valid handle.
        check(unsafe { api().ACLSetFlags(self.handle, flags) }, || "ACLSetFlags".into())
    }

    pub fn raw_entries(&self) -> Vec<(String, u16, ACL_PRIVILEGES, u16)> {
        unsafe extern "C" fn cb(ctx: *mut c_void, name: *mut i8, level: u16, privs: *mut ACL_PRIVILEGES, flags: u16) {
            // SAFETY: ctx is the Vec passed below; name is NUL-terminated; privs is valid.
            unsafe {
                let v = &mut *(ctx as *mut Vec<(String, u16, ACL_PRIVILEGES, u16)>);
                let n = std::ffi::CStr::from_ptr(name).to_bytes();
                let p = if privs.is_null() { ACL_PRIVILEGES::default() } else { *privs };
                v.push((crate::lmbcs::from_lmbcs(n), level, p, flags));
            }
        }
        let mut v: Vec<(String, u16, ACL_PRIVILEGES, u16)> = Vec::new();
        // SAFETY: callback signature matches; context outlives the call.
        unsafe { api().ACLEnumEntries(self.handle, Some(cb), &mut v as *mut _ as *mut c_void) };
        v
    }

    pub fn data(&self) -> AclData {
        let slots = self.role_slots();
        let entries = self
            .raw_entries()
            .into_iter()
            .map(|(name, level, privs, flags)| AclEntry {
                name,
                level: access_level_name(level),
                level_code: level,
                flags: entry_flag_names(flags),
                roles: slots
                    .iter()
                    .filter(|(n, _)| privs.BitMask[*n as usize / 8] & (1 << (n % 8)) != 0)
                    .map(|(_, r)| r.clone())
                    .collect(),
            })
            .collect();
        AclData {
            entries,
            roles: slots.into_iter().map(|(_, r)| r).collect(),
            uniform_access: self.flags() & domino_sys::ACL_UNIFORM_ACCESS != 0,
        }
    }

    pub fn find(&self, name: &str) -> Option<(String, u16, ACL_PRIVILEGES, u16)> {
        let want = crate::database_path::abbreviate_name(name).to_lowercase();
        self.raw_entries().into_iter().find(|(n, ..)| crate::database_path::abbreviate_name(n).to_lowercase() == want)
    }

    fn privileges_for(&self, roles: &[String]) -> Result<ACL_PRIVILEGES> {
        let slots = self.role_slots();
        let mut p = ACL_PRIVILEGES::default();
        for r in roles {
            let r = normalize_role(r);
            let (n, _) = slots
                .iter()
                .find(|(_, name)| name.eq_ignore_ascii_case(&r))
                .ok_or_else(|| DominoError::invalid(format!("role {r} is not defined in the ACL; add it first")))?;
            p.BitMask[*n as usize / 8] |= 1 << (n % 8);
        }
        Ok(p)
    }

    pub fn add_entry(&self, name: &str, spec: &EntrySpec) -> Result<()> {
        let level = parse_level(spec.level.as_deref().unwrap_or("reader"))?;
        let flags = parse_entry_flags(spec.flags.as_deref().unwrap_or(&[]))?;
        let mut privs = self.privileges_for(spec.roles.as_deref().unwrap_or(&[]))?;
        let n = to_lmbcs_z(name);
        // SAFETY: valid handle, NUL-terminated name, privileges struct.
        check(unsafe { api().ACLAddEntry(self.handle, n.as_ptr() as *const _, level, &mut privs, flags) }, || {
            format!("cannot add ACL entry '{name}'")
        })
    }

    pub fn update_entry(&self, name: &str, new_name: Option<&str>, spec: &EntrySpec) -> Result<()> {
        if Self::is_default_entry(name) {
            return Err(Self::default_unsupported("changed"));
        }
        let (current, level, privs, flags) =
            self.find(name).ok_or_else(|| DominoError::invalid(format!("ACL entry '{name}' does not exist")))?;
        let mut update = 0u16;
        let level = match &spec.level {
            Some(l) => {
                update |= domino_sys::ACL_UPDATE_LEVEL as u16;
                parse_level(l)?
            }
            None => level,
        };
        let flags = match &spec.flags {
            Some(f) => {
                update |= domino_sys::ACL_UPDATE_FLAGS as u16;
                parse_entry_flags(f)?
            }
            None => flags,
        };
        let mut privs = match &spec.roles {
            Some(r) => {
                update |= domino_sys::ACL_UPDATE_PRIVILEGES as u16;
                self.privileges_for(r)?
            }
            None => privs,
        };
        let cur = to_lmbcs_z(&current);
        let new = new_name.map(to_lmbcs_z);
        if new.is_some() {
            update |= domino_sys::ACL_UPDATE_NAME as u16;
        }
        // SAFETY: valid handle and NUL-terminated strings.
        check(
            unsafe {
                api().ACLUpdateEntry(
                    self.handle,
                    cur.as_ptr() as *const _,
                    update,
                    new.as_ref().map_or(std::ptr::null(), |n| n.as_ptr() as *const _),
                    level,
                    &mut privs,
                    flags,
                )
            },
            || format!("cannot update ACL entry '{name}'"),
        )
    }

    pub fn delete_entry(&self, name: &str) -> Result<()> {
        if Self::is_default_entry(name) {
            return Err(Self::default_unsupported("deleted"));
        }
        let (current, ..) = self.find(name).ok_or_else(|| DominoError::invalid(format!("ACL entry '{name}' does not exist")))?;
        let n = to_lmbcs_z(&current);
        // SAFETY: valid handle and NUL-terminated name.
        check(unsafe { api().ACLDeleteEntry(self.handle, n.as_ptr() as *const _) }, || format!("cannot delete ACL entry '{name}'"))
    }

    pub fn add_role(&self, role: &str) -> Result<()> {
        let role = normalize_role(role);
        let bare = role.trim_start_matches('[').trim_end_matches(']');
        if bare.is_empty() || bare.len() > domino_sys::ACL_PRIVNAMEMAX as usize - 1 {
            return Err(DominoError::invalid(format!("role names are 1 to {} characters", domino_sys::ACL_PRIVNAMEMAX - 1)));
        }
        let slots = self.role_slots();
        if slots.iter().any(|(_, r)| r.eq_ignore_ascii_case(&role)) {
            return Err(DominoError::invalid(format!("role {role} already exists")));
        }
        let free = (domino_sys::ACL_BITPRIVCOUNT as u16..domino_sys::ACL_PRIVCOUNT as u16)
            .find(|n| !slots.iter().any(|(s, _)| s == n))
            .ok_or_else(|| DominoError::invalid("the ACL has no free role slots"))?;
        let mut name = to_lmbcs_z(bare);
        // SAFETY: valid handle and NUL-terminated name.
        check(unsafe { api().ACLSetPrivName(self.handle, free, name.as_mut_ptr() as *mut _) }, || format!("cannot add role {role}"))
    }

    pub fn remove_role(&self, role: &str) -> Result<()> {
        let role = normalize_role(role);
        let (n, _) = self
            .role_slots()
            .into_iter()
            .find(|(_, r)| r.eq_ignore_ascii_case(&role))
            .ok_or_else(|| DominoError::invalid(format!("role {role} does not exist")))?;
        // Clear the role from every entry, then clear its name.
        for (name, level, mut privs, flags) in self.raw_entries() {
            if Self::is_default_entry(&name) {
                continue; // cannot be updated through the C API (see update_entry)
            }
            if privs.BitMask[n as usize / 8] & (1 << (n % 8)) != 0 {
                privs.BitMask[n as usize / 8] &= !(1 << (n % 8));
                let c = to_lmbcs_z(&name);
                // SAFETY: valid handle and NUL-terminated name.
                check(
                    unsafe {
                        api().ACLUpdateEntry(
                            self.handle,
                            c.as_ptr() as *const _,
                            domino_sys::ACL_UPDATE_PRIVILEGES as u16,
                            std::ptr::null(),
                            level,
                            &mut privs,
                            flags,
                        )
                    },
                    || format!("cannot remove role {role} from '{name}'"),
                )?;
            }
        }
        let mut empty = [0u8; 1];
        // SAFETY: an empty name clears the privilege slot.
        check(unsafe { api().ACLSetPrivName(self.handle, n, empty.as_mut_ptr() as *mut _) }, || format!("cannot remove role {role}"))
    }

    pub fn store(&self, db: &Database) -> Result<()> {
        // SAFETY: valid handles; ObjectID and Method are 0 as documented.
        check(unsafe { api().NSFDbStoreACL(db.handle(), self.handle, 0, 0) }, || "cannot save the ACL".into())
    }
}

/// A names list: a `NAMES_LIST` header followed by `NumNames` packed NUL-terminated LMBCS
/// names (the user's name, its wildcard forms and the groups it belongs to). Only used to
/// evaluate an ACL; never to open a database.
pub struct NamesList {
    block: DBlock,
}

impl NamesList {
    /// The names list the database was opened with (`NSFDbGetNamesList`).
    pub fn of_database(db: &Database) -> Result<NamesList> {
        let mut h: DHANDLE = 0;
        let f = api().NSFDbGetNamesList.as_ref().map_err(|_| DominoError::unsupported("NSFDbGetNamesList is not available in this runtime"))?;
        // SAFETY: valid database handle and output pointer.
        check(unsafe { f(db.handle(), 0, &mut h) }, || "NSFDbGetNamesList".into())?;
        // SAFETY: the returned names list is an unowned DHANDLE block freed with OSMemFree.
        unsafe { DBlock::from_raw(h) }.map(|block| NamesList { block }).ok_or_else(|| DominoError::internal("NSFDbGetNamesList returned no names list"))
    }

    /// The names list the directory gives `name` (`NSFBuildNamesList`).
    pub fn build(name: &str) -> Result<NamesList> {
        let mut n = to_lmbcs_z(name);
        let mut h: DHANDLE = 0;
        let f = api().NSFBuildNamesList.as_ref().map_err(|_| DominoError::unsupported("NSFBuildNamesList is not available in this runtime"))?;
        // SAFETY: NUL-terminated name and output pointer.
        check(unsafe { f(n.as_mut_ptr() as *mut _, 0, &mut h) }, || format!("NSFBuildNamesList for '{name}'"))?;
        // SAFETY: as above.
        unsafe { DBlock::from_raw(h) }.map(|block| NamesList { block }).ok_or_else(|| DominoError::internal("NSFBuildNamesList returned no names list"))
    }

    pub fn names(&self) -> Vec<String> {
        let size = self.block.size().unwrap_or(0);
        let header = std::mem::size_of::<domino_sys::NAMES_LIST>();
        if size < header {
            return vec![];
        }
        self.block.with_bytes(size, |bytes| {
            // SAFETY: the block starts with a NAMES_LIST header (size checked above).
            let count = unsafe { std::ptr::read_unaligned(bytes.as_ptr() as *const domino_sys::NAMES_LIST) }.NumNames as usize;
            bytes[header..].split(|b| *b == 0).take(count).map(crate::lmbcs::from_lmbcs).collect()
        })
    }
}

/// Result of evaluating an ACL for a names list (`ACLLookupAccess`).
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct AclAccess {
    pub level: &'static str,
    pub level_code: u16,
    pub roles: Vec<String>,
    /// Entry flags that apply (no_delete, create_lotusscript, ...).
    pub flags: Vec<String>,
}

impl Acl {
    /// Access the ACL grants a names list (`ACLLookupAccess`).
    pub fn lookup(&self, names: &NamesList) -> Result<AclAccess> {
        let (mut level, mut flags) = (0u16, 0u16);
        let mut privs = ACL_PRIVILEGES::default();
        let mut priv_names: DHANDLE = 0;
        let lock = names.block.lock();
        // SAFETY: valid ACL handle, locked names list and output pointers.
        let st = unsafe { api().ACLLookupAccess(self.handle, lock.ptr as *mut domino_sys::NAMES_LIST, &mut level, &mut privs, &mut flags, &mut priv_names) };
        drop(lock);
        // SAFETY: a returned privilege-name list is an owned DHANDLE block.
        drop(unsafe { DBlock::from_raw(priv_names) });
        check(st, || "ACLLookupAccess".into())?;
        let roles = self.role_slots().into_iter().filter(|(n, _)| privs.BitMask[*n as usize / 8] & (1 << (n % 8)) != 0).map(|(_, r)| r).collect();
        Ok(AclAccess { level: access_level_name(level), level_code: level, roles, flags: entry_flag_names(flags) })
    }

    /// Adds or removes one role on an entry, keeping its other roles.
    pub fn set_entry_role(&self, name: &str, role: &str, assigned: bool) -> Result<bool> {
        let (current, _, mut privs, _) = self.find(name).ok_or_else(|| DominoError::invalid(format!("ACL entry '{name}' does not exist")))?;
        let r = normalize_role(role);
        let (n, _) = self
            .role_slots()
            .into_iter()
            .find(|(_, x)| x.eq_ignore_ascii_case(&r))
            .ok_or_else(|| DominoError::invalid(format!("role {r} is not defined in the ACL; create it first with acl_create_role")))?;
        let (byte, bit) = (n as usize / 8, 1u8 << (n % 8));
        if (privs.BitMask[byte] & bit != 0) == assigned {
            return Ok(false);
        }
        if Self::is_default_entry(&current) {
            return Err(Self::default_unsupported("changed"));
        }
        if assigned {
            privs.BitMask[byte] |= bit;
        } else {
            privs.BitMask[byte] &= !bit;
        }
        let cur = to_lmbcs_z(&current);
        // SAFETY: valid handle and NUL-terminated name; only the privileges are updated.
        check(
            unsafe { api().ACLUpdateEntry(self.handle, cur.as_ptr() as *const _, domino_sys::ACL_UPDATE_PRIVILEGES as u16, std::ptr::null(), 0, &mut privs, 0) },
            || format!("cannot update the roles of ACL entry '{name}'"),
        )?;
        Ok(true)
    }
}

impl Drop for Acl {
    fn drop(&mut self) {
        // SAFETY: the ACL memory handle is owned.
        unsafe { api().OSMemFree(self.handle) };
    }
}

pub fn parse_level(s: &str) -> Result<u16> {
    crate::database::parse_access_level(s).ok_or_else(|| {
        DominoError::invalid(format!("unknown access level '{s}'; use no_access, depositor, reader, author, editor, designer or manager"))
    })
}

/// Database-level effective access flag names (re-exported for callers of this module).
pub fn effective_flag_names(flags: u32) -> Vec<String> {
    acl_flag_names(flags)
}

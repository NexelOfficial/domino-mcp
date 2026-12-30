use domino_core::ops::{acl, database as ops};

use crate::registry::{Effect, Feature, Registry};

pub fn register(r: &mut Registry) {
    r.add(
        "database_get_info",
        Effect::ReadOnly,
        "Database metadata: title, server, canonical and resolved paths, replica ID, replication state \
         (enabled, disabled or never), database ID, creation and modification times, allocated size, ODS version, host software version, document count, template and \
         inherited template names, categories, database options, and the effective access of the current identity.",
        ops::get_info,
    );
    r.add(
        "database_exists",
        Effect::ReadOnly,
        "Whether a database exists. Reports exists=true, accessible=false when the database exists but the current \
         identity is not allowed to open it. Server connectivity problems are returned as errors.",
        ops::exists,
    );
    r.add(
        "database_close",
        Effect::Write,
        "Closes the cached native handle of a database immediately instead of waiting for the 5-minute idle \
         timeout. The next request against the database reopens it. Does not modify the database.",
        ops::close,
    )
    .idempotent();
    r.add(
        "database_get_cache_status",
        Effect::ReadOnly,
        "Handle cache status for one database (or all cached databases when database_path is omitted): requested \
         and resolved path, whether the handle is open, active operations, idle time and remaining lifetime.",
        ops::cache_status,
    );
}

pub fn register_admin(r: &mut Registry) {
    r.add(
        "database_create",
        Effect::Write,
        "Creates a new empty database (.nsf or .ntf), local or on a server (server!!path, needs 'create databases' \
         rights there). The ACL gets the current identity as Manager and -Default- at default_access (default \
         no_access); server databases also get LocalDomainServers as Manager. replication_state sets whether it \
         replicates.",
        ops::create,
    )
    .feature(Feature::DatabaseCreation);
    r.add(
        "database_create_from_template",
        Effect::Write,
        "Creates a new database from a template (NSFDbCreateAndCopy): copies design and, by default, the template's \
         documents; builds the ACL from the template ACL with the current identity as Manager; sets design \
         inheritance from the template's master template name unless inherit_design=false. \
         replication_state sets whether the new database replicates.",
        ops::create_from_template,
    )
    .feature(Feature::DatabaseCreation);
    r.add(
        "database_copy",
        Effect::Write,
        "Copies a database to a new path (new copy, or a replica with replica=true), optionally without documents \
         or without the source ACL. replication_state sets whether the new copy replicates.",
        ops::copy,
    )
    .feature(Feature::DatabaseCreation);
    r.add(
        "database_delete",
        Effect::Destructive,
        "Permanently deletes a database file (NSFDbDelete). Closes the cached handle first. System databases such \
         as names.nsf and log.nsf are refused. Requires confirm=true when [safety].confirm_destructive is set.",
        ops::delete,
    )
    .feature(Feature::DatabaseDeletion);
    r.add(
        "database_update",
        Effect::Write,
        "Changes database properties: title, categories, master template name, inherited template name, whether \
         scheduled background agents are disabled, and the replication state (enabled, disabled or never). Returns \
         the database metadata after the change, as database_get_info does.",
        ops::update,
    )
    .feature(Feature::DesignWrites);
    r.add(
        "acl_get",
        Effect::ReadOnly,
        "Reads the database ACL: entries (name, access level, user type and permission flags, roles), defined roles, \
         uniform-access setting, and the current identity's effective access.",
        ops::get_acl,
    );
    r.add(
        "acl_add_entry",
        Effect::Write,
        "Adds an ACL entry with level (no_access..manager), flags (user type person/group/server/person_group/\
         server_group and permissions such as no_delete, create_lotusscript, create_shared_folders) and roles. \
         Requires Manager access.",
        acl::add_entry,
    )
    .feature(Feature::AclChanges);
    r.add(
        "acl_update_entry",
        Effect::Write,
        "Changes an ACL entry's level, flags, roles (replaces the list) or name. Lowering or renaming your own \
         Manager entry requires confirm_lockout_risk (group-based access is not evaluated).",
        acl::update_entry,
    )
    .feature(Feature::AclChanges);
    r.add(
        "acl_remove_entry",
        Effect::Destructive,
        "Removes an ACL entry. Removing your own Manager entry requires confirm_lockout_risk.",
        acl::remove_entry,
    )
    .feature(Feature::AclChanges);
    r.add(
        "acl_list_entries",
        Effect::ReadOnly,
        "Lists ACL entries (name, level, user type and permission flags, roles), optionally filtered by name_contains, \
         level or role.",
        acl::list_entries,
    );
    r.add(
        "acl_list_roles",
        Effect::ReadOnly,
        "Lists the roles defined in the ACL and the entries holding each.",
        acl::list_roles,
    );
    r.add(
        "acl_get_effective_access",
        Effect::ReadOnly,
        "Evaluates the ACL for the current identity (default) or for `name`: access level, roles and permission \
         flags from ACLLookupAccess with the name's names list (its wildcard forms and the groups the directory \
         returns), the names used and the ACL entries that matched. For the current identity it also returns the \
         access the runtime reports for the session. If no names list can be built, only entries naming the user, \
         matching wildcards and -Default- are evaluated (method explicit_entries). Read-only: nothing is opened or \
         done as another name.",
        acl::effective_access,
    );
    r.add("acl_create_role", Effect::Write, "Defines a new ACL role ([Name], at most 15 characters).", acl::add_role)
        .feature(Feature::AclChanges);
    r.add(
        "acl_delete_role",
        Effect::Destructive,
        "Deletes an ACL role from the ACL, which also unassigns it from every entry.",
        acl::remove_role,
    )
    .feature(Feature::AclChanges);
    r.add(
        "acl_assign_role",
        Effect::Write,
        "Gives an ACL entry a role, keeping its other roles. The role must exist (acl_create_role). No change and no \
         save when the entry already has it.",
        acl::assign_role,
    )
    .feature(Feature::AclChanges);
    r.add(
        "acl_remove_role",
        Effect::Write,
        "Takes a role away from one ACL entry, keeping its other roles and the role's definition (use \
         acl_delete_role to delete the role itself). No change and no save when the entry does not have it.",
        acl::unassign_role,
    )
    .feature(Feature::AclChanges);
    r.add(
        "acl_set_uniform_access",
        Effect::Write,
        "Enables or disables 'enforce a consistent access control list across all replicas'.",
        acl::set_uniform_access,
    )
    .feature(Feature::AclChanges);
}

# MCP tools

Generated from the tool registry with `domino-mcp tools --markdown`; regenerate it after changing a tool. 107 tools. Every database-scoped tool takes `database_path` (a local path relative to the Notes data directory, an absolute path, or `server!!path`). Responses use the envelope described in [architecture.md](architecture.md#responses).

**Effect** is the MCP annotation: read-only tools change nothing; write tools change the database (or, for exports, local files); destructive tools delete or run code. **Features** name the `[features]` switches in the configuration that must be on for the tool to run (see [installation.md](installation.md)).

## Index

| Tool | Effect | Features |
|---|---|---|
| [`runtime_get_info`](#runtime_get_info) | read-only |  |
| [`runtime_get_identity`](#runtime_get_identity) | read-only |  |
| [`runtime_get_capabilities`](#runtime_get_capabilities) | read-only |  |
| [`runtime_get_cache_summary`](#runtime_get_cache_summary) | read-only |  |
| [`database_get_info`](#database_get_info) | read-only |  |
| [`database_exists`](#database_exists) | read-only |  |
| [`database_close`](#database_close) | write |  |
| [`database_get_cache_status`](#database_get_cache_status) | read-only |  |
| [`database_create`](#database_create) | write | `database_creation` |
| [`database_create_from_template`](#database_create_from_template) | write | `database_creation` |
| [`database_copy`](#database_copy) | write | `database_creation` |
| [`database_delete`](#database_delete) | destructive | `database_deletion` |
| [`database_update`](#database_update) | write | `design_writes` |
| [`acl_get`](#acl_get) | read-only |  |
| [`acl_add_entry`](#acl_add_entry) | write | `acl_changes` |
| [`acl_update_entry`](#acl_update_entry) | write | `acl_changes` |
| [`acl_remove_entry`](#acl_remove_entry) | destructive | `acl_changes` |
| [`acl_list_entries`](#acl_list_entries) | read-only |  |
| [`acl_list_roles`](#acl_list_roles) | read-only |  |
| [`acl_get_effective_access`](#acl_get_effective_access) | read-only |  |
| [`acl_create_role`](#acl_create_role) | write | `acl_changes` |
| [`acl_delete_role`](#acl_delete_role) | destructive | `acl_changes` |
| [`acl_assign_role`](#acl_assign_role) | write | `acl_changes` |
| [`acl_remove_role`](#acl_remove_role) | write | `acl_changes` |
| [`acl_set_uniform_access`](#acl_set_uniform_access) | write | `acl_changes` |
| [`document_get`](#document_get) | read-only |  |
| [`document_get_many`](#document_get_many) | read-only |  |
| [`document_list_items`](#document_list_items) | read-only |  |
| [`document_get_item`](#document_get_item) | read-only |  |
| [`document_create`](#document_create) | write | `document_writes` |
| [`document_update`](#document_update) | write | `document_writes` |
| [`document_delete`](#document_delete) | destructive | `document_writes` |
| [`document_set_item`](#document_set_item) | write | `document_writes` |
| [`document_remove_item`](#document_remove_item) | write | `document_writes` |
| [`document_compute_with_form`](#document_compute_with_form) | write | `document_writes` |
| [`document_list_attachments`](#document_list_attachments) | read-only |  |
| [`document_read_attachment`](#document_read_attachment) | read-only |  |
| [`document_extract_attachment`](#document_extract_attachment) | write |  |
| [`document_add_attachment`](#document_add_attachment) | write | `document_writes` |
| [`document_remove_attachment`](#document_remove_attachment) | write | `document_writes` |
| [`design_list`](#design_list) | read-only |  |
| [`design_get`](#design_get) | read-only |  |
| [`design_export_dxl`](#design_export_dxl) | read-only |  |
| [`design_import_dxl`](#design_import_dxl) | write | `design_writes` |
| [`design_create`](#design_create) | write | `design_writes` |
| [`design_create_resource`](#design_create_resource) | write | `design_writes` |
| [`design_update`](#design_update) | write | `design_writes` |
| [`design_delete`](#design_delete) | destructive | `design_writes` |
| [`design_rename`](#design_rename) | write | `design_writes` |
| [`design_sign`](#design_sign) | write | `design_writes`, `signing` |
| [`design_copy`](#design_copy) | write | `design_writes` |
| [`design_snapshot`](#design_snapshot) | read-only |  |
| [`design_list_snapshots`](#design_list_snapshots) | read-only |  |
| [`design_restore`](#design_restore) | write | `design_writes` |
| [`design_diff`](#design_diff) | read-only |  |
| [`search_formula`](#search_formula) | read-only |  |
| [`dql_query`](#dql_query) | read-only |  |
| [`dql_explain`](#dql_explain) | read-only |  |
| [`dql_validate`](#dql_validate) | read-only |  |
| [`dql_catalog`](#dql_catalog) | write | `design_writes` |
| [`search_fulltext`](#search_fulltext) | read-only |  |
| [`database_ft_index`](#database_ft_index) | write | `design_writes` |
| [`design_get_source`](#design_get_source) | read-only |  |
| [`design_update_source`](#design_update_source) | write | `design_writes` |
| [`design_compile`](#design_compile) | write | `design_writes` |
| [`design_validate`](#design_validate) | read-only |  |
| [`design_search`](#design_search) | read-only |  |
| [`design_get_dependencies`](#design_get_dependencies) | read-only |  |
| [`design_get_references`](#design_get_references) | read-only |  |
| [`application_get_design_summary`](#application_get_design_summary) | read-only |  |
| [`application_analyze`](#application_analyze) | read-only |  |
| [`application_get_dependency_graph`](#application_get_dependency_graph) | read-only |  |
| [`application_search_source`](#application_search_source) | read-only |  |
| [`application_validate_design`](#application_validate_design) | read-only |  |
| [`application_compile`](#application_compile) | write | `design_writes` |
| [`application_get_field_usage`](#application_get_field_usage) | read-only |  |
| [`application_export_source`](#application_export_source) | write |  |
| [`application_diff`](#application_diff) | read-only |  |
| [`application_import_preview`](#application_import_preview) | read-only |  |
| [`application_import_source`](#application_import_source) | write | `design_writes` |
| [`agent_get_info`](#agent_get_info) | read-only |  |
| [`agent_compile`](#agent_compile) | write | `design_writes` |
| [`agent_enable`](#agent_enable) | write | `design_writes` |
| [`agent_disable`](#agent_disable) | write | `design_writes` |
| [`agent_run`](#agent_run) | destructive | `agent_execution` |
| [`form_list_fields`](#form_list_fields) | read-only |  |
| [`form_get_field`](#form_get_field) | read-only |  |
| [`form_get_events`](#form_get_events) | read-only |  |
| [`form_add_field`](#form_add_field) | write | `design_writes` |
| [`form_update_field`](#form_update_field) | write | `design_writes` |
| [`form_remove_field`](#form_remove_field) | destructive | `design_writes` |
| [`form_add_subform`](#form_add_subform) | write | `design_writes` |
| [`form_remove_subform`](#form_remove_subform) | write | `design_writes` |
| [`form_update_event`](#form_update_event) | write | `design_writes` |
| [`view_get_columns`](#view_get_columns) | read-only |  |
| [`view_add_column`](#view_add_column) | write | `design_writes` |
| [`view_update_column`](#view_update_column) | write | `design_writes` |
| [`view_remove_column`](#view_remove_column) | destructive | `design_writes` |
| [`view_reorder_columns`](#view_reorder_columns) | write | `design_writes` |
| [`view_update_selection_formula`](#view_update_selection_formula) | write | `design_writes` |
| [`view_list`](#view_list) | read-only |  |
| [`view_get_info`](#view_get_info) | read-only |  |
| [`view_get_entries`](#view_get_entries) | read-only |  |
| [`view_find_by_key`](#view_find_by_key) | read-only |  |
| [`view_refresh`](#view_refresh) | read-only |  |
| [`folder_add_documents`](#folder_add_documents) | write | `document_writes` |
| [`folder_remove_documents`](#folder_remove_documents) | write | `document_writes` |

## Runtime

### runtime_get_info

**Effect:** read-only · idempotent

Diagnostics for the native Notes/Domino runtime: application version, platform, process architecture, runtime library location and version, effective Notes identity, initialization status, optional capabilities and database handle cache statistics. Not database-scoped.

No parameters.

### runtime_get_identity

**Effect:** read-only · idempotent

The Notes identity all operations run as (from the configured Notes ID via SECKFMUserInfo). Never returns ID file contents or credentials.

No parameters.

### runtime_get_capabilities

**Effect:** read-only · idempotent

Which C API functions the loaded runtime exports, and the per-design-type capability matrix (list/read/create/update/delete/DXL/source/compilation/signing with verification state).

No parameters.

### runtime_get_cache_summary

**Effect:** read-only · idempotent

Database handle cache totals and every cached handle with idle time and remaining lifetime (handles close after 5 minutes without use).

No parameters.


## Databases

### database_get_info

**Effect:** read-only · idempotent

Database metadata: title, server, canonical and resolved paths, replica ID, database ID, creation and modification times, allocated size, ODS version, host software version, document count, template and inherited template names, categories, database options, and the effective access of the current identity.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes | Target database. Local: path relative to the Notes data directory (`apps/crm.nsf`) or an absolute path. Remote: `server!!path`, e.g. `Domino01/Company!!apps/crm.nsf` (path relative to the server's data directory). |

### database_exists

**Effect:** read-only · idempotent

Whether a database exists. Reports exists=true, accessible=false when the database exists but the current identity is not allowed to open it. Server connectivity problems are returned as errors.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes | Target database. Local: path relative to the Notes data directory (`apps/crm.nsf`) or an absolute path. Remote: `server!!path`, e.g. `Domino01/Company!!apps/crm.nsf` (path relative to the server's data directory). |

### database_close

**Effect:** write · idempotent

Closes the cached native handle of a database immediately instead of waiting for the 5-minute idle timeout. The next request against the database reopens it. Does not modify the database.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes | Target database. Local: path relative to the Notes data directory (`apps/crm.nsf`) or an absolute path. Remote: `server!!path`, e.g. `Domino01/Company!!apps/crm.nsf` (path relative to the server's data directory). |

### database_get_cache_status

**Effect:** read-only · idempotent

Handle cache status for one database (or all cached databases when database_path is omitted): requested and resolved path, whether the handle is open, active operations, idle time and remaining lifetime.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string |  | Optional database path; omit to list every cached handle. |

### database_create

**Effect:** write · **Features:** `database_creation`

Creates a new empty database (.nsf or .ntf), local or on a server (server!!path, needs 'create databases' rights there). The ACL gets the current identity as Manager and -Default- at default_access (default no_access); server databases also get LocalDomainServers as Manager.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes | Path of the new database (`.nsf` or `.ntf`), local or `server!!path`. |
| `default_access` | string |  | Access level of `-Default-` (default `no_access`). |
| `title` | string |  |  |

### database_create_from_template

**Effect:** write · **Features:** `database_creation`

Creates a new database from a template (NSFDbCreateAndCopy): copies design and, by default, the template's documents; builds the ACL from the template ACL with the current identity as Manager; sets design inheritance from the template's master template name unless inherit_design=false.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes | Path of the new database. |
| `default_access` | string |  | `-Default-` access when the template ACL does not define one (default `no_access`). |
| `include_documents` | boolean |  | Copy the template's documents too (default true, as Notes does). |
| `inherit_design` | boolean |  | Inherit future design changes from the template (default true). |
| `template_path` | string | yes | Template database (`.ntf` or any database), local or `server!!path`. |
| `title` | string |  |  |

### database_copy

**Effect:** write · **Features:** `database_creation`

Copies a database to a new path (new copy, or a replica with replica=true), optionally without documents or without the source ACL.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `copy_acl` | boolean |  | Copy the source ACL (default true); otherwise the current identity becomes Manager. |
| `database_path` | string | yes | Source database. |
| `destination_path` | string | yes | Path of the new copy. |
| `include_documents` | boolean |  | Copy documents as well as design (default true). |
| `replica` | boolean |  | Create a replica (same replica ID) instead of a new copy. Default: `false`. |
| `title` | string |  |  |

### database_delete

**Effect:** destructive · **Features:** `database_deletion`

Permanently deletes a database file (NSFDbDelete). Closes the cached handle first. System databases such as names.nsf and log.nsf are refused. Requires confirm=true when [safety].confirm_destructive is set.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `confirm` | boolean |  | Required when `[safety].confirm_destructive` is enabled. Default: `false`. |
| `database_path` | string | yes |  |

### database_update

**Effect:** write · **Features:** `design_writes`

Changes database properties: title, categories, master template name, inherited template name, and whether scheduled background agents are disabled.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `categories` | string |  | Comma-separated categories. |
| `database_path` | string | yes |  |
| `disable_background_agents` | boolean |  | Disable (true) or enable (false) scheduled background agents. |
| `inherit_template` | string |  | Template this database inherits its design from; empty string stops inheritance. |
| `template_name` | string |  | Master template name of this database (makes it a template other databases inherit from); empty string clears it. |
| `title` | string |  |  |

### database_ft_index

**Effect:** write · **Features:** `design_writes`

Creates or updates the database full-text index (FTIndex); rebuild=true re-indexes from scratch. Can take a long time on large databases.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `attachments` | boolean |  | Index attachments. Default: `false`. |
| `database_path` | string | yes |  |
| `rebuild` | boolean |  | Rebuild the index from scratch. Default: `false`. |


## Access control

### acl_get

**Effect:** read-only · idempotent

Reads the database ACL: entries (name, access level, user type and permission flags, roles), defined roles, uniform-access setting, and the current identity's effective access.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes | Target database. Local: path relative to the Notes data directory (`apps/crm.nsf`) or an absolute path. Remote: `server!!path`, e.g. `Domino01/Company!!apps/crm.nsf` (path relative to the server's data directory). |

### acl_add_entry

**Effect:** write · **Features:** `acl_changes`

Adds an ACL entry with level (no_access..manager), flags (user type person/group/server/person_group/server_group and permissions such as no_delete, create_lotusscript, create_shared_folders) and roles. Requires Manager access.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `flags` | array of string |  | User type (person, group, server, person_group, server_group) and permissions (no_delete, author_no_create, create_personal_agents, create_personal_folders, create_shared_folders, create_lotusscript, read_public, write_public, no_replicate). |
| `level` | string |  | Access level: no_access, depositor, reader, author, editor, designer, manager. |
| `name` | string | yes | Entry name: hierarchical name, group, server or `-Default-`/`Anonymous`. |
| `roles` | array of string |  | Roles (`Admin` or `[Admin]`); replaces the entry's roles. |

### acl_update_entry

**Effect:** write · **Features:** `acl_changes`

Changes an ACL entry's level, flags, roles (replaces the list) or name. Lowering or renaming your own Manager entry requires confirm_lockout_risk (group-based access is not evaluated).

| Parameter | Type | Required | Description |
|---|---|---|---|
| `confirm_lockout_risk` | boolean |  | Default: `false`. |
| `database_path` | string | yes |  |
| `flags` | array of string |  | User type (person, group, server, person_group, server_group) and permissions (no_delete, author_no_create, create_personal_agents, create_personal_folders, create_shared_folders, create_lotusscript, read_public, write_public, no_replicate). |
| `level` | string |  | Access level: no_access, depositor, reader, author, editor, designer, manager. |
| `name` | string | yes |  |
| `new_name` | string |  | Rename the entry. |
| `roles` | array of string |  | Roles (`Admin` or `[Admin]`); replaces the entry's roles. |

### acl_remove_entry

**Effect:** destructive · **Features:** `acl_changes`

Removes an ACL entry. Removing your own Manager entry requires confirm_lockout_risk.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `confirm_lockout_risk` | boolean |  | Default: `false`. |
| `database_path` | string | yes |  |
| `name` | string | yes |  |

### acl_list_entries

**Effect:** read-only · idempotent

Lists ACL entries (name, level, user type and permission flags, roles), optionally filtered by name_contains, level or role.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `level` | string |  | Only entries with this access level (no_access .. manager). |
| `name_contains` | string |  | Only entries whose name contains this text (case-insensitive). |
| `role` | string |  | Only entries holding this role. |

### acl_list_roles

**Effect:** read-only · idempotent

Lists the roles defined in the ACL and the entries holding each.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |

### acl_get_effective_access

**Effect:** read-only · idempotent

Evaluates the ACL for the current identity (default) or for `name`: access level, roles and permission flags from ACLLookupAccess with the name's names list (its wildcard forms and the groups the directory returns), the names used and the ACL entries that matched. For the current identity it also returns the access the runtime reports for the session. If no names list can be built, only entries naming the user, matching wildcards and -Default- are evaluated (method explicit_entries). Read-only: nothing is opened or done as another name.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `name` | string |  | Name to evaluate (hierarchical name as in the directory). Default: the current identity. |

### acl_create_role

**Effect:** write · **Features:** `acl_changes`

Defines a new ACL role ([Name], at most 15 characters).

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `role` | string | yes | Role name, with or without brackets. |

### acl_delete_role

**Effect:** destructive · **Features:** `acl_changes`

Deletes an ACL role from the ACL, which also unassigns it from every entry.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `role` | string | yes | Role name, with or without brackets. |

### acl_assign_role

**Effect:** write · **Features:** `acl_changes`

Gives an ACL entry a role, keeping its other roles. The role must exist (acl_create_role). No change and no save when the entry already has it.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `name` | string | yes | ACL entry name. |
| `role` | string | yes | Role name, with or without brackets. |

### acl_remove_role

**Effect:** write · **Features:** `acl_changes`

Takes a role away from one ACL entry, keeping its other roles and the role's definition (use acl_delete_role to delete the role itself). No change and no save when the entry does not have it.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `name` | string | yes | ACL entry name. |
| `role` | string | yes | Role name, with or without brackets. |

### acl_set_uniform_access

**Effect:** write · **Features:** `acl_changes`

Enables or disables 'enforce a consistent access control list across all replicas'.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `enabled` | boolean | yes | Enforce a consistent ACL across all replicas. |


## Documents

### document_get

**Effect:** read-only · idempotent

Reads one document by note_id (hex) or unid. Returns NoteID, UNID, revision, created/modified, form, response parent, Readers/Authors, attachment metadata and items. format=simple (default) maps item names to plain JSON values (rich text as plain text); format=typed returns every item with native type, flags, size and a typed value (include_raw_rich_text adds the exact CD records). MIME bodies are converted to rich text for reading unless raw_mime=true.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes | Target database (`apps/crm.nsf` or `Server/Org!!apps/crm.nsf`). |
| `format` | `simple`, `typed` |  | `simple` (default) or `typed`. |
| `include_raw_rich_text` | boolean |  | Typed format: include the exact rich text CD records as base64. Default: `false`. |
| `items` | array of string |  | Only return these items (case-insensitive names). Omit for all items. |
| `max_value_bytes` | integer ≥ 0 |  | Items larger than this many bytes are returned without their value. |
| `note_id` | string |  | NoteID as hex, e.g. `000012FA`. Provide `note_id` or `unid`. |
| `raw_mime` | boolean |  | Return MIME parts unconverted instead of as rich text. Default: `false`. |
| `unid` | string |  | Universal ID (32 hex digits). Provide `note_id` or `unid`. |

### document_get_many

**Effect:** read-only · idempotent

Reads several documents by note_ids and/or unids (up to query.max_limit). Each result contains the document or a per-document error (for example DOCUMENT_NOT_FOUND).

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `format` | `simple`, `typed` |  |  |
| `items` | array of string |  | Only return these items. Omit for all items. |
| `max_value_bytes` | integer ≥ 0 |  |  |
| `note_ids` | array of string |  | NoteIDs (hex). |
| `unids` | array of string |  | UNIDs. |

### document_list_items

**Effect:** read-only · idempotent

Lists the items of a document: name, native type, flags (summary, names, readers, authors, protected, sign, seal), and size; include_values adds decoded values.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `include_values` | boolean |  | Include decoded values (default false: names, types, flags and sizes only). |
| `note_id` | string |  |  |
| `unid` | string |  |  |

### document_get_item

**Effect:** read-only · idempotent

Reads every item with the given name from a document, with native type, flags, size and typed value. Rich text returns plain text, and the exact CD records as base64 with include_raw_rich_text.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `include_raw_rich_text` | boolean |  | Include the exact rich text CD records as base64 (can be written back unchanged). Default: `false`. |
| `name` | string | yes | Item name (case-insensitive). |
| `note_id` | string |  |  |
| `raw_mime` | boolean |  | Default: `false`. |
| `unid` | string |  |  |

### document_create

**Effect:** write · **Features:** `document_writes`

Creates and saves a document. items maps item names to values: plain JSON infers text, number, text list or number list; typed objects cover datetime, datetime_list, names, readers, authors, rich_text and note_ref_list. parent_unid makes it a response document. compute_with_form runs the form's field formulas first and does not save when validation fails. Native Domino security (ACL, Authors) applies.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `compute_with_form` | boolean |  | Run the form's default value, translation, validation and computed field formulas before saving. The document is not saved when validation fails. |
| `database_path` | string | yes |  |
| `form` | string |  | Value of the `Form` item. |
| `item_flags` | object |  | Optional explicit flags per item name: summary, names, readers, authors, protected, sign (part of the signature), seal (encrypted when the document is encrypted). Replaces the default flags for that item. |
| `items` | object |  | Item name -> value. Plain JSON infers the type: string -> text, number -> number, array of strings -> text list, array of numbers -> number list. Typed values use an object with `type`: `{"type":"datetime","value":"2025-01-31T09:00:00Z"}`, `{"type":"datetime_list","value":[...]}`, `{"type":"names"\|"readers"\|"authors","value":[...]}`, `{"type":"rich_text","text":"..."}`, `{"type":"rich_text","raw_base64":"..."}`. |
| `parent_unid` | string |  | Makes the new document a response to this parent document (writes `$REF`). |

### document_update

**Effect:** write · **Features:** `document_writes`

Updates and saves a document: writes items (existing flags such as Readers/Authors/Names are kept), removes remove_items, optionally runs compute_with_form. expected_revision gives optimistic concurrency (REVISION_CONFLICT when the document changed). Removing or downgrading Readers/Authors items needs confirm_security_change. Design notes are refused: use the design tools.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `compute_with_form` | boolean |  | Default: `false`. |
| `confirm_security_change` | boolean |  | Required to remove or downgrade Readers/Authors items. Default: `false`. |
| `database_path` | string | yes |  |
| `expected_revision` | string |  | Fail with REVISION_CONFLICT unless the document still has this revision. |
| `item_flags` | object |  |  |
| `items` | object |  | Items to write (same value forms as document_create). Existing item flags such as Readers/Authors/Names are kept. |
| `note_id` | string |  |  |
| `remove_items` | array of string |  | Items to delete. |
| `unid` | string |  |  |

### document_delete

**Effect:** destructive · **Features:** `document_writes`

Deletes a document (leaving a deletion stub for replication). Optional expected_revision. Design notes are refused.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `expected_revision` | string |  |  |
| `note_id` | string |  |  |
| `unid` | string |  |  |

### document_set_item

**Effect:** write · **Features:** `document_writes`

Writes one item (replacing all items of that name) and saves the document. flags replaces the item flags; omitted, the existing flags are kept. On a design note (raw design write) only with [features].raw_design_writes (off by default): the element is snapshotted first and nothing is validated, compiled or re-signed.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `confirm_security_change` | boolean |  | Default: `false`. |
| `database_path` | string | yes |  |
| `expected_revision` | string |  |  |
| `flags` | array of string |  | Explicit flags (summary, names, readers, authors, protected, sign, seal). Omit to keep the existing item's flags. |
| `name` | string | yes |  |
| `note_id` | string |  |  |
| `unid` | string |  |  |
| `value` | any | yes | Plain JSON or a typed value object (see document_create). |

### document_remove_item

**Effect:** write · **Features:** `document_writes`

Removes every item with the given name and saves the document. Readers/Authors items need confirm_security_change. $FILE, $Revisions, $UpdatedBy, $Signature and encryption items are refused. On a design note only with [features].raw_design_writes (off by default), after a snapshot.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `confirm_security_change` | boolean |  | Default: `false`. |
| `database_path` | string | yes |  |
| `expected_revision` | string |  |  |
| `name` | string | yes |  |
| `note_id` | string |  |  |
| `unid` | string |  |  |

### document_compute_with_form

**Effect:** write · **Features:** `document_writes`

Runs the document's form formulas (default value, input translation, input validation, computed fields) with NSFNoteComputeWithForm and reports validation errors and changed items. Dry run by default; save=true saves when validation succeeds. Form formulas run with the current identity and can have the side effects any form formula can have.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `expected_revision` | string |  |  |
| `note_id` | string |  |  |
| `save` | boolean |  | Save the document when validation succeeds (default false: dry run, nothing saved). |
| `unid` | string |  |  |

### document_list_attachments

**Effect:** read-only · idempotent

Lists file attachments ($FILE objects) of a document: name, size, created/modified times, compression.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `note_id` | string |  |  |
| `unid` | string |  |  |

### document_read_attachment

**Effect:** read-only · idempotent

Returns the content of one attachment as base64, up to max_content_bytes. Use document_extract_attachment for large files.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `file_name` | string | yes |  |
| `max_bytes` | integer ≥ 0 |  | Maximum bytes to return (default and upper bound: `max_content_bytes`). |
| `note_id` | string |  |  |
| `unid` | string |  |  |

### document_extract_attachment

**Effect:** write

Writes one attachment to an absolute local file path (subject to filesystem.allowed_dirs). Does not change the document. Refuses to overwrite unless overwrite=true.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `file_name` | string | yes |  |
| `note_id` | string |  |  |
| `output_path` | string | yes | Absolute local path to write the file to. |
| `overwrite` | boolean |  | Default: `false`. |
| `unid` | string |  |  |

### document_add_attachment

**Effect:** write · **Features:** `document_writes`

Attaches a local file (absolute path, subject to filesystem.allowed_dirs) to a document as a $FILE object and saves. The file is attached to the document, not placed inside a rich text item. replace=true replaces an attachment with the same name.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `attachment_name` | string |  | Attachment name shown in Notes (default: the file name). |
| `compress` | boolean |  | Compress with LZ1 (default true). |
| `database_path` | string | yes |  |
| `expected_revision` | string |  |  |
| `file_path` | string | yes | Absolute path of the local file to attach. |
| `note_id` | string |  |  |
| `replace` | boolean |  | Replace an existing attachment with the same name. Default: `false`. |
| `unid` | string |  |  |

### document_remove_attachment

**Effect:** write · **Features:** `document_writes`

Removes one attachment from a document and saves. Rich text items may still contain an icon that referred to the file.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `expected_revision` | string |  |  |
| `file_name` | string | yes |  |
| `note_id` | string |  |  |
| `unid` | string |  |  |


## Folders

### folder_add_documents

**Effect:** write · idempotent · **Features:** `document_writes`

Adds documents (note_ids and/or unids) to a folder.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `folder` | string | yes | Folder name, alias, NoteID or UNID. |
| `note_ids` | array of string |  |  |
| `unids` | array of string |  |  |

### folder_remove_documents

**Effect:** write · idempotent · **Features:** `document_writes`

Removes documents from a folder (the documents themselves are not deleted).

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `folder` | string | yes | Folder name, alias, NoteID or UNID. |
| `note_ids` | array of string |  |  |
| `unids` | array of string |  |  |


## Views: entries and structure

### view_get_columns

**Effect:** read-only · idempotent

Returns a view's selection formula, columns (title, programmatic name, formula or field, sort, categorized, hidden, responses-only, width, other attributes, events) and view events. Identify the view by name or alias in `view` (design_type folder for folders), or by unid/note_id.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `design_type` | design type |  | view (default) or folder. |
| `note_id` | string |  |  |
| `unid` | string |  |  |
| `view` | string |  | View name or alias (folder with design_type). |

### view_add_column

**Effect:** write · **Features:** `design_writes`

Adds a column at position (1-based, default last). column: title, field (show an item) or formula, item_name, sort (ascending/descending/none), categorized, hidden, responses_only, width, attributes (other DXL <column> attributes). Formulas are checked with NSFFormulaCompile. The view index is rebuilt by Domino. Only the addressed DXL element changes; the element is re-imported with the native DXL importer (UNID kept, items DXL cannot carry preserved, LotusScript compiled with rollback on errors) and re-read to verify. Supports expected_revision, dry_run (returns the DXL diff without saving) and snapshots. Identify the view by name or alias in `view` (design_type folder for folders), or by unid/note_id.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `column` | object | yes | Column properties. Give `field` (show an item) or `formula` (computed column). |
| `column.attributes` | object |  | Other DXL <column> attributes (null removes). |
| `column.categorized` | boolean |  |  |
| `column.field` | string |  | Item shown by the column (sets itemname, removes any formula). |
| `column.formula` | string |  | Column formula (syntax-checked with NSFFormulaCompile). |
| `column.hidden` | boolean |  |  |
| `column.item_name` | string |  | Programmatic column name (itemname) for formula columns; generated when omitted. |
| `column.responses_only` | boolean |  |  |
| `column.sort` | string |  | ascending, descending or none. |
| `column.title` | string |  |  |
| `column.width` | number |  | Width in characters (DXL width). |
| `database_path` | string | yes |  |
| `design_type` | design type |  |  |
| `dry_run` | boolean |  | Default: `false`. |
| `expected_revision` | string |  |  |
| `note_id` | string |  |  |
| `position` | integer ≥ 0 |  | 1-based position of the new column (default: last). |
| `snapshot` | boolean |  |  |
| `unid` | string |  |  |
| `view` | string |  |  |

### view_update_column

**Effect:** write · **Features:** `design_writes`

Changes properties of one column (column: number, title or programmatic name); properties not given are kept. Only the addressed DXL element changes; the element is re-imported with the native DXL importer (UNID kept, items DXL cannot carry preserved, LotusScript compiled with rollback on errors) and re-read to verify. Supports expected_revision, dry_run (returns the DXL diff without saving) and snapshots. Identify the view by name or alias in `view` (design_type folder for folders), or by unid/note_id.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `changes` | object | yes | Column properties. Give `field` (show an item) or `formula` (computed column). |
| `changes.attributes` | object |  | Other DXL <column> attributes (null removes). |
| `changes.categorized` | boolean |  |  |
| `changes.field` | string |  | Item shown by the column (sets itemname, removes any formula). |
| `changes.formula` | string |  | Column formula (syntax-checked with NSFFormulaCompile). |
| `changes.hidden` | boolean |  |  |
| `changes.item_name` | string |  | Programmatic column name (itemname) for formula columns; generated when omitted. |
| `changes.responses_only` | boolean |  |  |
| `changes.sort` | string |  | ascending, descending or none. |
| `changes.title` | string |  |  |
| `changes.width` | number |  | Width in characters (DXL width). |
| `column` | string | yes | Column number (1-based), title or programmatic name. |
| `database_path` | string | yes |  |
| `design_type` | design type |  |  |
| `dry_run` | boolean |  | Default: `false`. |
| `expected_revision` | string |  |  |
| `note_id` | string |  |  |
| `snapshot` | boolean |  |  |
| `unid` | string |  |  |
| `view` | string |  |  |

### view_remove_column

**Effect:** destructive · **Features:** `design_writes`

Removes one column (number, title or programmatic name). Only the addressed DXL element changes; the element is re-imported with the native DXL importer (UNID kept, items DXL cannot carry preserved, LotusScript compiled with rollback on errors) and re-read to verify. Supports expected_revision, dry_run (returns the DXL diff without saving) and snapshots. Identify the view by name or alias in `view` (design_type folder for folders), or by unid/note_id.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `column` | string | yes | Column number (1-based), title or programmatic name. |
| `database_path` | string | yes |  |
| `design_type` | design type |  |  |
| `dry_run` | boolean |  | Default: `false`. |
| `expected_revision` | string |  |  |
| `note_id` | string |  |  |
| `snapshot` | boolean |  |  |
| `unid` | string |  |  |
| `view` | string |  |  |

### view_reorder_columns

**Effect:** write · **Features:** `design_writes`

Reorders the columns: order lists every column exactly once (current numbers, titles or programmatic names). Column-number references elsewhere are not adjusted. Only the addressed DXL element changes; the element is re-imported with the native DXL importer (UNID kept, items DXL cannot carry preserved, LotusScript compiled with rollback on errors) and re-read to verify. Supports expected_revision, dry_run (returns the DXL diff without saving) and snapshots. Identify the view by name or alias in `view` (design_type folder for folders), or by unid/note_id.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `design_type` | design type |  |  |
| `dry_run` | boolean |  | Default: `false`. |
| `expected_revision` | string |  |  |
| `note_id` | string |  |  |
| `order` | array of string | yes | Every column exactly once, in the new order (column numbers as they are now, titles or programmatic names). |
| `snapshot` | boolean |  |  |
| `unid` | string |  |  |
| `view` | string |  |  |

### view_update_selection_formula

**Effect:** write · **Features:** `design_writes`

Replaces the view selection formula (e.g. SELECT Form = "Customer"), checked with NSFFormulaCompile before saving. Only the addressed DXL element changes; the element is re-imported with the native DXL importer (UNID kept, items DXL cannot carry preserved, LotusScript compiled with rollback on errors) and re-read to verify. Supports expected_revision, dry_run (returns the DXL diff without saving) and snapshots. Identify the view by name or alias in `view` (design_type folder for folders), or by unid/note_id.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `design_type` | design type |  |  |
| `dry_run` | boolean |  | Default: `false`. |
| `expected_revision` | string |  |  |
| `formula` | string | yes | Selection formula, e.g. SELECT Form = "Customer" (syntax-checked with NSFFormulaCompile). |
| `note_id` | string |  |  |
| `snapshot` | boolean |  |  |
| `unid` | string |  |  |
| `view` | string |  |  |

### view_list

**Effect:** read-only · idempotent

Lists views and folders: name, aliases, NoteID, UNID, kind (view, folder, navigator, shared_column), private flag and modified time.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `include_folders` | boolean |  | Include folders (default true). |

### view_get_info

**Effect:** read-only · idempotent

Describes a view or folder: columns (title, programmatic name, formula, sorting, categorization, hidden), selection formula and document count.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `view` | string | yes | View or folder name, alias, NoteID or UNID. |

### view_get_entries

**Effect:** read-only · idempotent

Reads view entries in view order with offset/limit paging: position, NoteID, UNID, indent, child counts and column values keyed by column title (or programmatic name when titles are empty or duplicated). Category rows are skipped unless include_categories=true.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `include_categories` | boolean |  | Include category rows (default false: documents only). |
| `limit` | integer ≥ 0 |  |  |
| `offset` | integer ≥ 0 |  | Entries to skip (in navigation order). Default: `0`. |
| `update_index` | boolean |  | Bring the view index up to date before reading (default true). |
| `view` | string | yes | View or folder name, alias, NoteID or UNID. |

### view_find_by_key

**Effect:** read-only · idempotent

Finds entries whose first sorted column(s) match the given keys (NIFFindByKey); partial=true matches text prefixes. Returns the total match count and the entries (category rows omitted).

| Parameter | Type | Required | Description |
|---|---|---|---|
| `case_sensitive` | boolean |  | Default: `false`. |
| `database_path` | string | yes |  |
| `keys` | array of any | yes | Key values for the first sorted columns, in order: strings, numbers or `{"type":"datetime","value":"..."}`. |
| `limit` | integer ≥ 0 |  |  |
| `partial` | boolean |  | Match keys as prefixes (text only). Default: `false`. |
| `view` | string | yes |  |

### view_refresh

**Effect:** read-only · idempotent

Brings a view's index up to date (NIFUpdateCollection). Does not change documents or design.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `view` | string | yes | View or folder name, alias, NoteID or UNID. |


## Search

### search_formula

**Effect:** read-only · idempotent

Finds documents with a Notes selection formula (NSFSearch), e.g. `Form = "Order" & Total > 100`. Formulas with side effects or configuration access (@SetField, FIELD x :=, @MailSend, @Command, @Environment, ...) are refused. Returns NoteIDs, UNIDs, modified times and requested item values; truncated=true when more matches exist than limit.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `formula` | string | yes | Selection formula, e.g. `Form = "Order" & Status = "Open"` (`SELECT` is optional). Formulas with side effects (@SetField, FIELD x :=, @MailSend, @Command, @Environment, ...) are refused. |
| `items` | array of string |  | Item values to return for each document. |
| `limit` | integer ≥ 0 |  |  |
| `modified_since` | string |  | Only documents modified after this ISO-8601 time. |
| `timeout_ms` | integer ≥ 0 |  | Time budget in milliseconds (default `query.default_timeout_ms`). |

### search_fulltext

**Effect:** read-only · idempotent

Full-text search (FTSearch) with Domino query syntax (words, "phrases", wildcards, AND/OR/NOT, [Field] = value). Requires a full-text index for useful performance; results carry relevance scores.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `fuzzy` | boolean |  | Default: `false`. |
| `items` | array of string |  |  |
| `limit` | integer ≥ 0 |  |  |
| `query` | string | yes | Full-text query, e.g. `invoice AND [Form] = Order`, `"exact phrase"`, `budget*`. |
| `sort` | `relevance`, `modified_descending`, `modified_ascending`, `created_descending`, `created_ascending` |  |  |
| `stem_words` | boolean |  | Default: `false`. |


## DQL

### dql_query

**Effect:** read-only · idempotent

Runs a Domino Query Language query (NSFQueryDBExt2), e.g. `Form = 'Order' and Total > ?min` with arguments {"min": 100}. Scan and time limits come from [query] configuration. Queries that use view columns ('View'.Column) or @formulas need the design catalog (see dql_catalog). explain=true adds the plan.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `arguments` | object |  | Named substitution values for `?name` placeholders (strings or numbers). |
| `database_path` | string | yes |  |
| `explain` | boolean |  | Also return the query plan with execution counts. Default: `false`. |
| `items` | array of string |  |  |
| `limit` | integer ≥ 0 |  |  |
| `max_docs_scanned` | integer ≥ 0 |  |  |
| `max_entries_scanned` | integer ≥ 0 |  |  |
| `no_views` | boolean |  | Scan documents only; do not use views. Default: `false`. |
| `query` | string | yes | DQL query, e.g. `Form = 'Order' and Total > 100`. |
| `refresh_views` | boolean |  | Refresh views used by the query before reading them (slower, current results). Default: `false`. |
| `timeout_ms` | integer ≥ 0 |  |  |

### dql_explain

**Effect:** read-only · idempotent

Returns the DQL query plan with scan counts. The query is executed within the [query] limits to produce the plan (the runtime returns no plan in plan-only mode); results are discarded.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `arguments` | object |  |  |
| `database_path` | string | yes |  |
| `query` | string | yes |  |

### dql_validate

**Effect:** read-only · idempotent

Checks DQL syntax without planning or running the query; returns valid=false with the parser message.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `arguments` | object |  |  |
| `database_path` | string | yes |  |
| `query` | string | yes |  |

### dql_catalog

**Effect:** write · **Features:** `design_writes`

Builds the database's DQL design catalog (needed for 'View'.Column terms); refresh_only=true only refreshes an existing catalog and does not create one. Writes design catalog data into the database.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `refresh_only` | boolean |  | Only refresh an existing catalog (does not create one). Default false: rebuild, which also creates a missing catalog. |


## Design elements

### design_list

**Effect:** read-only · idempotent

Lists design elements with name, aliases, design_type, NoteID, UNID, $Flags/$FlagsExt, modified time, revision token, comment, language (code elements), inherited template ($Class) and hide/prohibit-refresh flags. Filter with design_types (form, subform, page, frameset, view, folder, navigator, shared_column, shared_field, outline, agent, script_library, javascript_library, server_javascript_library, java_library, database_script, shared_action, xpage, custom_control, xsp_properties (omitted unless requested), file_resource, stylesheet, image_resource, theme, java_resource, web_service, about_document, using_document, database_icon) and name_contains.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `design_types` | array of design type |  | Restrict to these design types (default: all). |
| `name_contains` | string |  | Case-insensitive substring filter on name and aliases. |

### design_get

**Effect:** read-only · idempotent

Reads one design element: metadata, signature (signer, certifier, validity), native item list (types, flags, sizes), the capability matrix row for its type, and optionally its DXL (dxl: "dxl" or "raw"). Identify the element with exactly one of: unid, note_id (database-specific), or name (name or alias, case-insensitive; add design_type when names may collide). Ambiguous names fail with AMBIGUOUS_DESIGN_NAME and list the candidates.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `design_type` | design type |  |  |
| `dxl` | `dxl`, `raw` |  | Also return the element as DXL in this format. |
| `include_items` | boolean |  | Include the list of native items with types, flags and sizes (default true). |
| `name` | string |  | Name or alias. |
| `note_id` | string |  |  |
| `unid` | string |  |  |

### design_export_dxl

**Effect:** read-only · idempotent

Exports one design element as DXL using the native exporter. format "dxl" gives Designer-style DXL; "raw" gives <note> with every item and rich text as base64 item data (most faithful). Returns the text with its SHA-256, or writes it to output_path (absolute; restricted by filesystem.allowed_dirs). Identify the element with exactly one of: unid, note_id (database-specific), or name (name or alias, case-insensitive; add design_type when names may collide). Ambiguous names fail with AMBIGUOUS_DESIGN_NAME and list the candidates.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `design_type` | design type |  |  |
| `format` | `dxl`, `raw` |  | DXL representation. Default: `"dxl"`. |
| `name` | string |  |  |
| `note_id` | string |  |  |
| `output_path` | string |  | Write the DXL to this absolute local file instead of returning it (subject to `filesystem.allowed_dirs`). |
| `overwrite` | boolean |  | Replace an existing output file (default false). |
| `unid` | string |  |  |

### design_import_dxl

**Effect:** write · **Features:** `design_writes`

Imports design elements from DXL (dxl text or input_path) with the native importer. Only design elements are imported: documents, ACL and database properties in the DXL are always ignored. mode: replace_or_create (default; matches existing elements by UNID), replace_only, create. LotusScript is compiled by the importer unless compile_lotusscript=false. Replaced elements are snapshotted first (snapshot option). dry_run=true reports the plan without importing. Every imported note is re-read and returned; the importer log is included.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `compile_lotusscript` | boolean |  | Let the native importer compile imported LotusScript (default true). |
| `database_path` | string | yes |  |
| `dry_run` | boolean |  | Only analyze the DXL and report what would be created or replaced. Default: `false`. |
| `dxl` | string |  | DXL text containing design elements (a single element or a `<database>` root). |
| `input_path` | string |  | Absolute path of a local DXL file (alternative to `dxl`). |
| `mode` | `replace_or_create`, `replace_only`, `create` |  | Default: `"replace_or_create"`. |
| `preserve_missing_items` | boolean |  | After replacing an element with Designer-format DXL, copy back items the DXL could not carry (field placeholders, $ACTIONS, $Fonts, ...). Default: true for Designer-format elements, false for raw `<note>` DXL (which lists every item). Source code, compiled code, formulas, bodies, attachments and signatures are never copied back. |
| `snapshot` | boolean |  | Snapshot elements that will be replaced (default: `snapshots.enabled`). |

### design_create

**Effect:** write · **Features:** `design_writes`

Creates one design element from DXL (exactly one design element; dxl or input_path). The element gets a new UNID unless keep_unid=true. The result is verified against design_type and re-read. Signature status is reported; elements are never signed automatically.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `compile_lotusscript` | boolean |  | Default: `true`. |
| `database_path` | string | yes |  |
| `design_type` | design type | yes | Expected design type of the new element; the import is verified against it. |
| `dxl` | string |  | DXL of exactly one design element. |
| `input_path` | string |  |  |
| `keep_unid` | boolean |  | Keep the UNID from the DXL (default false: the element gets a new identity). |

### design_create_resource

**Effect:** write · **Features:** `design_writes`

Creates a style sheet, file resource, image resource (.png/.gif/.jpg), JavaScript library, server JavaScript library, XPage, custom control or theme from content (text, or content_base64 for binary files) without writing DXL. Fails if an element of that type and name exists (change it with design_update_source). Style sheets, file and image resources go through the native DXL importer; XPages, custom controls, themes and JavaScript libraries are created as notes with the items Domino Designer writes for them. XPages and custom controls get no generated Java classes (the C API has no XPages compiler), so they do not run until built in Domino Designer. The element is not signed. dry_run=true only validates.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `aliases` | array of string |  | Additional names (aliases). |
| `config` | string |  | Custom controls: the `.xsp-config` XML (default: a minimal configuration naming the control). |
| `content` | string |  | Text content (UTF-8). |
| `content_base64` | string |  | Binary content as base64 (file and image resources). |
| `database_path` | string | yes |  |
| `design_type` | design type | yes | stylesheet, file_resource, image_resource, javascript_library, server_javascript_library, xpage, custom_control or theme. |
| `dry_run` | boolean |  | Report what would be created without writing. Default: `false`. |
| `mime_type` | string |  | MIME type of a file resource (default: from the extension). |
| `name` | string | yes | Element name. For files this is the file name with its extension (`app.css`, `home.xsp`, `logo.png`, `oneui.theme`); `.xsp` is added to XPages and custom controls when missing. |

### design_update

**Effect:** write · **Features:** `design_writes`

Replaces one design element with new DXL (full replacement: items absent from the DXL are not kept; start from design_export_dxl format=raw for lossless edits). The DXL's UNID is forced to the target's so nothing else can be replaced. Supports expected_revision, a pre-change snapshot, and re-reads the element; the previous and new revision tokens are returned. Identify the element with exactly one of: unid, note_id (database-specific), or name (name or alias, case-insensitive; add design_type when names may collide). Ambiguous names fail with AMBIGUOUS_DESIGN_NAME and list the candidates.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `compile_lotusscript` | boolean |  | Default: `true`. |
| `database_path` | string | yes |  |
| `design_type` | design type |  |  |
| `dxl` | string |  | Complete replacement DXL for the element (one design element). Its UNID is set to the target's, so only the selected element can be replaced. Items not present in the DXL are not kept: export with format `raw` for a lossless starting point. |
| `expected_revision` | string |  | Fail with REVISION_CONFLICT unless the element still has this revision. |
| `input_path` | string |  |  |
| `name` | string |  |  |
| `note_id` | string |  |  |
| `preserve_missing_items` | boolean |  | See design_import_dxl (default true for Designer-format DXL, false for raw). |
| `snapshot` | boolean |  |  |
| `unid` | string |  |  |

### design_delete

**Effect:** destructive · **Features:** `design_writes`

Deletes one design element (NSFNoteDelete) after snapshotting it (unless snapshot=false or snapshots are disabled); the snapshot_id can be passed to design_restore. Supports expected_revision. Identify the element with exactly one of: unid, note_id (database-specific), or name (name or alias, case-insensitive; add design_type when names may collide). Ambiguous names fail with AMBIGUOUS_DESIGN_NAME and list the candidates.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `design_type` | design type |  |  |
| `expected_revision` | string |  |  |
| `name` | string |  |  |
| `note_id` | string |  |  |
| `snapshot` | boolean |  | Snapshot the element first so it can be restored (default: `snapshots.enabled`). |
| `unid` | string |  |  |

### design_rename

**Effect:** write · **Features:** `design_writes`

Renames a design element and optionally replaces its aliases ($TITLE; $FileNames too for file-based elements). Refuses names already used by another element of the same type. Reports signature invalidation; XPages/custom controls need a rebuild after renaming. Identify the element with exactly one of: unid, note_id (database-specific), or name (name or alias, case-insensitive; add design_type when names may collide). Ambiguous names fail with AMBIGUOUS_DESIGN_NAME and list the candidates.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `aliases` | array of string |  | New aliases; omit to keep the current ones, `[]` to remove them. |
| `database_path` | string | yes |  |
| `design_type` | design type |  |  |
| `expected_revision` | string |  |  |
| `name` | string |  |  |
| `new_name` | string | yes |  |
| `note_id` | string |  |  |
| `snapshot` | boolean |  |  |
| `unid` | string |  |  |

### design_sign

**Effect:** write · **Features:** `design_writes`, `signing`

Signs design elements with the Notes ID this server runs as (NSFNoteSign; rich-text elements also get their hotspots signed) and verifies each saved signature. Select one element (Identify the element with exactly one of: unid, note_id (database-specific), or name (name or alias, case-insensitive; add design_type when names may collide). Ambiguous names fail with AMBIGUOUS_DESIGN_NAME and list the candidates.), a list in `elements`, or every element of `design_types`. dry_run lists the current signatures and the signer without signing. Signing happens only when this tool is called; no other tool signs.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `design_type` | design type |  |  |
| `design_types` | array of design type |  | Every element of these types (for example ["agent", "script_library"]). |
| `dry_run` | boolean |  | List what would be signed, and by whom, without signing. Default: `false`. |
| `elements` | array of object |  | Several elements instead of the single selector. |
| `elements[].design_type` | design type |  | Design type, e.g. `form`, `view`, `agent`, `script_library`, `xpage`, `stylesheet`. Required when identifying by name if names may collide across types. |
| `elements[].name` | string |  | Design element name or alias (case-insensitive). For resources and XPages this is the file name, e.g. `app.css` or `home.xsp`. |
| `elements[].note_id` | string |  | NoteID in hex (database-specific). |
| `elements[].unid` | string |  | Universal ID (32 hex digits). |
| `expected_revision` | string |  | Single selector only: fail with REVISION_CONFLICT unless the element has this revision. |
| `name` | string |  |  |
| `note_id` | string |  |  |
| `sign_hotspots` | boolean |  | Also sign active content (hotspots, buttons) in rich-text elements. Default true. |
| `snapshot` | boolean |  |  |
| `unid` | string |  |  |

### design_copy

**Effect:** write · **Features:** `design_writes`

Copies a design element within the database or into target_database_path (raw DXL export and native import, so attachments and binary items are kept). The copy gets a new UNID and new_name (default "Copy of <name>" in the same database). Identify the element with exactly one of: unid, note_id (database-specific), or name (name or alias, case-insensitive; add design_type when names may collide). Ambiguous names fail with AMBIGUOUS_DESIGN_NAME and list the candidates.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `aliases` | array of string |  | Aliases of the copy (default: none when copying within a database, the originals otherwise). |
| `database_path` | string | yes |  |
| `design_type` | design type |  |  |
| `name` | string |  |  |
| `new_name` | string |  | Name of the copy (default: same name in another database, `Copy of <name>` in the same). |
| `note_id` | string |  |  |
| `target_database_path` | string |  | Target database (default: the source database). |
| `unid` | string |  |  |

### design_snapshot

**Effect:** read-only · idempotent

Creates a recovery snapshot of design elements (elements and/or design_types; neither = the whole design) in the local snapshot directory: one raw DXL file per element plus a manifest with hashes. Does not modify the database. Returns the manifest with the snapshot id.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `design_types` | array of design type |  | Capture all elements of these types. |
| `elements` | array of object |  | Elements to capture, each identified like in design_get. Omit (with `design_types` empty) to capture the entire design. |
| `elements[].design_type` | design type |  | Design type, e.g. `form`, `view`, `agent`, `script_library`, `xpage`, `stylesheet`. Required when identifying by name if names may collide across types. |
| `elements[].name` | string |  | Design element name or alias (case-insensitive). For resources and XPages this is the file name, e.g. `app.css` or `home.xsp`. |
| `elements[].note_id` | string |  | NoteID in hex (database-specific). |
| `elements[].unid` | string |  | Universal ID (32 hex digits). |
| `label` | string |  |  |

### design_list_snapshots

**Effect:** read-only · idempotent

Lists local design snapshots (newest first), optionally only those of database_path.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string |  | Only snapshots of this database. |
| `limit` | integer ≥ 0 |  |  |

### design_restore

**Effect:** write · **Features:** `design_writes`

Restores design elements from a snapshot with the native DXL importer: existing elements (same UNID) are replaced, deleted ones are re-created. Refuses a database with another replica ID unless allow_different_database=true. Snapshots the current state first (snapshot_current). dry_run=true shows what would happen. This restores design notes individually; it is not a multi-note transaction.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `allow_different_database` | boolean |  | Allow restoring into a database with a different replica ID. Default: `false`. |
| `database_path` | string |  | Target database (default: the database the snapshot was taken from). |
| `dry_run` | boolean |  | Default: `false`. |
| `snapshot_current` | boolean |  | Snapshot the current state of the affected elements first (default true). |
| `snapshot_id` | string | yes |  |
| `unids` | array of string |  | Restore only these UNIDs (default: every element in the snapshot). |

### design_diff

**Effect:** read-only · idempotent

Compares a design element with the same element in other_database_path, with its copy in a snapshot (snapshot_id), or with given dxl. Both sides are exported and normalized (per-save metadata such as noteinfo, $Revisions, $UpdatedBy and signatures removed) and a unified diff is returned (- other side, + this element). Identify the element with exactly one of: unid, note_id (database-specific), or name (name or alias, case-insensitive; add design_type when names may collide). Ambiguous names fail with AMBIGUOUS_DESIGN_NAME and list the candidates.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `context_lines` | integer ≥ 0 |  | Lines of context in the unified diff (default 3). |
| `database_path` | string | yes |  |
| `design_type` | design type |  |  |
| `dxl` | string |  | Compare with this DXL text. |
| `format` | `dxl`, `raw` |  | Representation to compare (default dxl; snapshots always compare raw). |
| `ignore_compiled_code` | boolean |  | Leave out generated code items (LotusScript object code, XPages classes) that change whenever source is recompiled (default true). |
| `name` | string |  |  |
| `note_id` | string |  |  |
| `other_database_path` | string |  | Compare with the same element (matched by `design_type` + name, or the selector above) in this other database. |
| `snapshot_id` | string |  | Compare with this snapshot's copy of the element (matched by UNID). |
| `unid` | string |  |  |

### design_get_source

**Effect:** read-only · idempotent

Returns the editable source of a design element as units: LotusScript libraries, LotusScript and formula agents, JavaScript / server JavaScript libraries, XPages and custom controls (.xsp and .xsp-config), style sheets and file resources come from their native items; code embedded in forms, subforms, pages, views, folders, shared actions and similar elements comes from Designer DXL (one unit per <code> element, e.g. field[Subject]/code[defaultvalue], code[queryopen], column[2]/code[value], code[selection]). Each unit has an id, language, storage, line ending, line count and SHA-256. Use include_text=false to list units, unit + start_line/end_line for a numbered excerpt. Identify the element with unid, note_id, or name (+ design_type).

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `design_type` | design type |  |  |
| `end_line` | integer ≥ 0 |  |  |
| `include_binary` | boolean |  | Return binary units as base64 (default false). |
| `include_text` | boolean |  | Return unit text (default true). False lists the units only. |
| `language` | string |  | Only units in this language (lotusscript, formula, javascript, server_javascript, xsp, css, xml, ...). |
| `name` | string |  |  |
| `note_id` | string |  |  |
| `start_line` | integer ≥ 0 |  | Numbered excerpt from this line (1-based; requires a single unit). |
| `unid` | string |  |  |
| `unit` | string |  | Return only this unit (ids are listed when omitted). |

### design_update_source

**Effect:** write · **Features:** `design_writes`

Edits one source unit. operation: replace_all (content, or content_base64 for file content), replace_text (old_text/new_text, fails unless found exactly expected_matches times, default 1), replacements (list, applied in order), replace_lines (start_line..end_line replaced by new_text), patch (unified diff; hunks with line numbers or bare '@@' hunks located by their exact, unique context). Line endings and encoding of the stored source are preserved. LotusScript is compiled before saving with NSFNoteLSCompileExt and nothing is saved on compile errors (diagnostics returned) unless save_on_compile_error=true; formulas are compiled with NSFFormulaCompile; XSP must be well-formed XML. Code inside forms/views is written through the native DXL importer and the previous version is restored if its LotusScript does not compile. XPages: the source is saved but cannot be compiled through the C API (compilation.status=unsupported, stale_artifacts lists the old generated classes). Supports expected_revision, expected_sha256, dry_run (diff and in-memory compile without saving) and snapshots.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `compile` | boolean |  | Compile LotusScript / validate formulas before saving (default true). |
| `content` | string |  |  |
| `content_base64` | string |  |  |
| `database_path` | string | yes |  |
| `design_type` | design type |  |  |
| `dry_run` | boolean |  | Compute the change (and compile in memory where possible) without saving. Default: `false`. |
| `end_line` | integer ≥ 0 |  |  |
| `expected_matches` | integer ≥ 0 |  | Default: `1`. |
| `expected_revision` | string |  | Fail with REVISION_CONFLICT unless the element still has this revision. |
| `expected_sha256` | string |  | Fail unless the unit text still has this SHA-256 (from design_get_source). |
| `language` | string |  | Optional assertion of the unit's language. |
| `name` | string |  |  |
| `new_text` | string |  |  |
| `note_id` | string |  |  |
| `old_text` | string |  |  |
| `operation` | `replace_all`, `replace_text`, `replacements`, `replace_lines`, `patch` | yes |  |
| `patch` | string |  |  |
| `replacements` | array of object |  |  |
| `replacements[].expected_matches` | integer ≥ 0 |  | Default: `1`. |
| `replacements[].new_text` | string | yes |  |
| `replacements[].old_text` | string | yes |  |
| `save_on_compile_error` | boolean |  | Save even when LotusScript compilation fails (default false: nothing is saved). |
| `snapshot` | boolean |  |  |
| `start_line` | integer ≥ 0 |  |  |
| `unid` | string |  |  |
| `unit` | string |  | Unit id from design_get_source (default: the element's main `source` unit). |

### design_compile

**Effect:** write · **Features:** `design_writes`

Compiles a design element with the native compilers: LotusScript via NSFNoteLSCompileExt (diagnostics with line numbers; the compiler reports the first error per module) and every formula via NSFFormulaCompile. With save=true (default) the regenerated LotusScript object code is saved when compilation succeeds, which changes the revision and invalidates an existing signature. XPages, Java and JavaScript report unsupported or not_applicable. Agents are never run.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `design_type` | design type |  |  |
| `name` | string |  |  |
| `note_id` | string |  |  |
| `save` | boolean |  | Save the regenerated LotusScript object code when compilation succeeds (default true). |
| `unid` | string |  |  |

### design_validate

**Effect:** read-only · idempotent

Validates a design element without saving: LotusScript compiled in memory, formula syntax, LotusScript `Use` dependencies present in the database, XSP/xsp-config well-formedness, and signature validity. Returns valid plus a list of problems with locations.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `design_type` | design type |  |  |
| `name` | string |  |  |
| `note_id` | string |  |  |
| `unid` | string |  |  |

### design_search

**Effect:** read-only · idempotent

Searches the source of design elements (every unit design_get_source exposes: LotusScript, formulas, JavaScript, server JavaScript, XSP, CSS, XML) and optionally names, aliases and comments. Plain text by default; regex=true for a regular expression (linear-time engine). Filter with design_types and languages. Returns element, unit, line, column and the matching line for each hit (max_results, default 200).

| Parameter | Type | Required | Description |
|---|---|---|---|
| `case_sensitive` | boolean |  | Default: `false`. |
| `context_lines` | integer ≥ 0 |  | Lines of surrounding context to return with each match (0-10, default 0). |
| `database_path` | string | yes |  |
| `design_types` | array of design type |  | Limit to these design types (default: all except xsp_properties). |
| `languages` | array of string |  | Limit to source units in these languages (lotusscript, formula, javascript, server_javascript, xsp, css, xml, ...). |
| `max_results` | integer ≥ 0 |  | Maximum source matches to return (default 200, at most 2000). |
| `query` | string | yes | Text to find (a regular expression when `regex` is true). |
| `regex` | boolean |  | Default: `false`. |
| `search_names` | boolean |  | Also match element names, aliases and comments. Default true. |

### design_get_dependencies

**Effect:** read-only · idempotent

Lists what a design element refers to: declared references (subforms, shared fields, shared actions, embedded views/outlines, image resources, LotusScript Use libraries, XPages custom controls, script and style sheet resources, dominoView/dominoDocument names, theme inheritance) and, unless include_heuristic=false, names found as string literals in code (@DbLookup/@DbColumn views, @Command([Compose]/[OpenView]/...), GetView/GetAgent, Form = "..." in selection formulas). Each reference is resolved against this database's design; missing_declared lists declared targets that do not exist. Identify the element with unid, note_id, or name (+ design_type; names and aliases match case-insensitively, ambiguous names fail with AMBIGUOUS_DESIGN_NAME).

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `design_type` | design type |  |  |
| `include_heuristic` | boolean |  | Include names found as string literals in code (default true). |
| `name` | string |  |  |
| `note_id` | string |  |  |
| `unid` | string |  |  |

### design_get_references

**Effect:** read-only · idempotent

Finds the design elements that refer to the given element (the reverse of design_get_dependencies), scanning every element or only search_types. Each hit gives the referring element, reference kind, location and whether it is declared or heuristic. Identify the element with unid, note_id, or name (+ design_type; names and aliases match case-insensitively, ambiguous names fail with AMBIGUOUS_DESIGN_NAME).

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `design_type` | design type |  |  |
| `include_heuristic` | boolean |  | Include names found as string literals in code (default true). |
| `name` | string |  |  |
| `note_id` | string |  |  |
| `search_types` | array of design type |  | Only look for references in these design types (default: all). |
| `unid` | string |  |  |


## Form structure

### form_list_fields

**Effect:** read-only · idempotent

Lists the fields and shared-field references of a form, subform or page in document order (type, kind, multi-value, which formulas/events exist) plus inserted subforms. Identify the form by name or alias in `form` (design_type subform or page for those), or by unid/note_id.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `design_type` | design type |  | form (default), subform or page. |
| `form` | string |  | Form name or alias (subform/page with design_type). |
| `note_id` | string |  |  |
| `unid` | string |  |  |

### form_get_field

**Effect:** read-only · idempotent

Returns one field with its DXL properties: type, kind (editable/computed/computedwhencomposed/computedfordisplay), multi-value, description, default_value or computed_formula (both are the DXL defaultvalue event), input_translation, input_validation, html_attributes, other events, keyword choices, remaining attributes, and the field's DXL. Identify the form by name or alias in `form` (design_type subform or page for those), or by unid/note_id.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `design_type` | design type |  |  |
| `field` | string | yes | Field name (case-insensitive). |
| `form` | string |  |  |
| `note_id` | string |  |  |
| `unid` | string |  |  |

### form_get_events

**Effect:** read-only · idempotent

Returns the element-level code of a form/subform/page: LotusScript (Options)/(Declarations), queryopen, postopen, querysave, ..., and formula events (windowtitle, webqueryopen, ...), each with the unit id design_update_source accepts. Identify the form by name or alias in `form` (design_type subform or page for those), or by unid/note_id.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `design_type` | design type |  | form (default), subform or page. |
| `form` | string |  | Form name or alias (subform/page with design_type). |
| `note_id` | string |  |  |
| `unid` | string |  |  |

### form_add_field

**Effect:** write · **Features:** `design_writes`

Adds a field in a new paragraph (after_field, before_field, or at the end of the body; optional label text). field: name, type (text, number, datetime, richtext, keyword, names, authors, readers, password, formula, timezone, richtextlite, color), kind, allow_multi_values, description, default_value or computed_formula, input_translation, input_validation, html_attributes, keyword_choices, attributes (other DXL <field> attributes). Formulas are checked with NSFFormulaCompile first. Notes has no 'required' flag: use input_validation. Only the addressed DXL element changes; the element is re-imported with the native DXL importer (UNID kept, items DXL cannot carry preserved, LotusScript compiled with rollback on errors) and re-read to verify. Supports expected_revision, dry_run (returns the DXL diff without saving) and snapshots. Identify the form by name or alias in `form` (design_type subform or page for those), or by unid/note_id.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `after_field` | string |  | Insert in a new paragraph after the paragraph holding this field (default: end of the body). |
| `before_field` | string |  | Insert in a new paragraph before the paragraph holding this field. |
| `database_path` | string | yes |  |
| `design_type` | design type |  |  |
| `dry_run` | boolean |  | Default: `false`. |
| `expected_revision` | string |  |  |
| `field` | object | yes | The new field; name and type are required. |
| `field.allow_multi_values` | boolean |  |  |
| `field.attributes` | object |  | Other DXL <field> attributes (string values; null removes the attribute). |
| `field.computed_formula` | string |  | Value formula (computed fields); stored in the same DXL event as default_value. |
| `field.default_value` | string |  | Default value formula (editable fields). |
| `field.description` | string |  |  |
| `field.html_attributes` | string |  |  |
| `field.input_translation` | string |  |  |
| `field.input_validation` | string |  |  |
| `field.keyword_choices` | array of string |  | Literal choices for keyword fields (replaces existing choices). |
| `field.kind` | string |  | editable, computed, computedwhencomposed, computedfordisplay. |
| `field.name` | string |  | New field name (form_update_field renames). |
| `field.required` | boolean |  | Not a native construct: Notes fields have no "required" flag. Rejected with guidance. |
| `field.type` | string |  | text, number, datetime, richtext, keyword, names, authors, readers, password, formula, timezone, richtextlite, color. |
| `form` | string |  |  |
| `label` | string |  | Text placed before the field in its paragraph (e.g. "Customer: "). |
| `note_id` | string |  |  |
| `snapshot` | boolean |  |  |
| `unid` | string |  |  |

### form_update_field

**Effect:** write · **Features:** `design_writes`

Changes properties of one field; properties not given are kept (an empty formula string removes that formula; attributes with null remove a DXL attribute). Renaming does not rename document items or references elsewhere. Shared fields are edited in their shared_field element. Only the addressed DXL element changes; the element is re-imported with the native DXL importer (UNID kept, items DXL cannot carry preserved, LotusScript compiled with rollback on errors) and re-read to verify. Supports expected_revision, dry_run (returns the DXL diff without saving) and snapshots. Identify the form by name or alias in `form` (design_type subform or page for those), or by unid/note_id.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `changes` | object | yes | Only the properties given change; everything else on the field is kept. |
| `changes.allow_multi_values` | boolean |  |  |
| `changes.attributes` | object |  | Other DXL <field> attributes (string values; null removes the attribute). |
| `changes.computed_formula` | string |  | Value formula (computed fields); stored in the same DXL event as default_value. |
| `changes.default_value` | string |  | Default value formula (editable fields). |
| `changes.description` | string |  |  |
| `changes.html_attributes` | string |  |  |
| `changes.input_translation` | string |  |  |
| `changes.input_validation` | string |  |  |
| `changes.keyword_choices` | array of string |  | Literal choices for keyword fields (replaces existing choices). |
| `changes.kind` | string |  | editable, computed, computedwhencomposed, computedfordisplay. |
| `changes.name` | string |  | New field name (form_update_field renames). |
| `changes.required` | boolean |  | Not a native construct: Notes fields have no "required" flag. Rejected with guidance. |
| `changes.type` | string |  | text, number, datetime, richtext, keyword, names, authors, readers, password, formula, timezone, richtextlite, color. |
| `database_path` | string | yes |  |
| `design_type` | design type |  |  |
| `dry_run` | boolean |  | Default: `false`. |
| `expected_revision` | string |  |  |
| `field` | string | yes |  |
| `form` | string |  |  |
| `note_id` | string |  |  |
| `snapshot` | boolean |  |  |
| `unid` | string |  |  |

### form_remove_field

**Effect:** destructive · **Features:** `design_writes`

Removes one field (or shared-field reference) from a form; remove_paragraph=true also removes its paragraph and label. Document items are not touched. Only the addressed DXL element changes; the element is re-imported with the native DXL importer (UNID kept, items DXL cannot carry preserved, LotusScript compiled with rollback on errors) and re-read to verify. Supports expected_revision, dry_run (returns the DXL diff without saving) and snapshots. Identify the form by name or alias in `form` (design_type subform or page for those), or by unid/note_id.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `design_type` | design type |  |  |
| `dry_run` | boolean |  | Default: `false`. |
| `expected_revision` | string |  |  |
| `field` | string | yes |  |
| `form` | string |  |  |
| `note_id` | string |  |  |
| `remove_paragraph` | boolean |  | Also remove the field's paragraph when it holds nothing but the field and a label. Default: `false`. |
| `snapshot` | boolean |  |  |
| `unid` | string |  |  |

### form_add_subform

**Effect:** write · **Features:** `design_writes`

Inserts an existing subform in a new paragraph (after_field/before_field or at the end of the body). Only the addressed DXL element changes; the element is re-imported with the native DXL importer (UNID kept, items DXL cannot carry preserved, LotusScript compiled with rollback on errors) and re-read to verify. Supports expected_revision, dry_run (returns the DXL diff without saving) and snapshots. Identify the form by name or alias in `form` (design_type subform or page for those), or by unid/note_id.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `after_field` | string |  | form_add_subform: insert after the paragraph holding this field (default: end of body). |
| `before_field` | string |  |  |
| `database_path` | string | yes |  |
| `design_type` | design type |  |  |
| `dry_run` | boolean |  | Default: `false`. |
| `expected_revision` | string |  |  |
| `form` | string |  |  |
| `note_id` | string |  |  |
| `snapshot` | boolean |  |  |
| `subform` | string | yes | Subform name. |
| `unid` | string |  |  |

### form_remove_subform

**Effect:** write · **Features:** `design_writes`

Removes an inserted (non-computed) subform from a form. Only the addressed DXL element changes; the element is re-imported with the native DXL importer (UNID kept, items DXL cannot carry preserved, LotusScript compiled with rollback on errors) and re-read to verify. Supports expected_revision, dry_run (returns the DXL diff without saving) and snapshots. Identify the form by name or alias in `form` (design_type subform or page for those), or by unid/note_id.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `after_field` | string |  | form_add_subform: insert after the paragraph holding this field (default: end of body). |
| `before_field` | string |  |  |
| `database_path` | string | yes |  |
| `design_type` | design type |  |  |
| `dry_run` | boolean |  | Default: `false`. |
| `expected_revision` | string |  |  |
| `form` | string |  |  |
| `note_id` | string |  |  |
| `snapshot` | boolean |  |  |
| `subform` | string | yes | Subform name. |
| `unid` | string |  |  |

### form_update_event

**Effect:** write · **Features:** `design_writes`

Sets, replaces or (with empty code) removes element-level code: LotusScript events (queryopen, postopen, querysave, postsave, queryclose, querymodechange, postmodechange, queryrecalc, postrecalc, initialize, terminate, onload, onunload, onsubmit) with the complete Sub, the options/declarations sections, and formula events (windowtitle, webqueryopen, webquerysave, htmlhead, htmlbody, targetframe, helprequest, alternatehtml, htmlattributes). LotusScript is compiled after the import and the previous version is restored on errors. Only the addressed DXL element changes; the element is re-imported with the native DXL importer (UNID kept, items DXL cannot carry preserved, LotusScript compiled with rollback on errors) and re-read to verify. Supports expected_revision, dry_run (returns the DXL diff without saving) and snapshots. Identify the form by name or alias in `form` (design_type subform or page for those), or by unid/note_id.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `code` | string | yes | Complete code for the event (for LotusScript events the whole Sub ... End Sub). Empty removes the event code. |
| `compile_lotusscript` | boolean |  | Default: `true`. |
| `database_path` | string | yes |  |
| `design_type` | design type |  |  |
| `dry_run` | boolean |  | Default: `false`. |
| `event` | string | yes | DXL event: queryopen, postopen, querysave, postsave, queryclose, querymodechange, postmodechange, queryrecalc, postrecalc, initialize, terminate, onload, onunload, onsubmit, windowtitle, webqueryopen, webquerysave, htmlhead, htmlbody, targetframe, ..., or the LotusScript sections options / declarations, or jsheader. |
| `expected_revision` | string |  |  |
| `form` | string |  |  |
| `language` | string | yes | lotusscript, formula or javascript. |
| `note_id` | string |  |  |
| `snapshot` | boolean |  |  |
| `unid` | string |  |  |


## Applications and source control

### application_get_design_summary

**Effect:** read-only · idempotent

Quick overview of a database's design without opening any element: title, template names, replica ID, design modification time, element counts and names per design type, code languages, inherited templates ($Class) and counts of elements that prohibit design refresh or are hidden from Notes or the web. Use application_analyze for fields, columns, agents, dependencies and compilation problems.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `include_names` | boolean |  | List element names per type (default true). |
| `max_names_per_type` | integer ≥ 0 |  | At most this many names per type (default 200). |

### application_analyze

**Effect:** read-only · idempotent

Full inventory of an application: forms, subforms and pages with their fields, subforms and events; views and folders with selection formulas and columns; agents with trigger, schedule and target; script libraries with Use statements and subs/functions/classes; XPages and custom controls with their declared references; file, image, style sheet and theme resources (MIME type, size); a dependency overview (resolved, external and missing references, most referenced elements); and, unless check_compilation=false, compilation problems from formula syntax checks and in-memory LotusScript compilation (nothing is saved). References are found syntactically: names computed at run time are not resolved, and heuristic references are marked as such. Reads every element, so it takes a few seconds on large designs; narrow with design_types.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `check_compilation` | boolean |  | Check formula syntax and compile LotusScript in memory to report compilation problems (nothing is saved; default true). |
| `database_path` | string | yes |  |
| `design_types` | array of design type |  | Limit to these design types (default: all except xsp_properties). |
| `include_columns` | boolean |  | List the columns of views and folders (default true). |
| `include_fields` | boolean |  | List the fields of forms, subforms and pages (default true). |
| `include_heuristic` | boolean |  | Count heuristic references (string literals that look like design names) in the dependency overview (default true). |

### application_get_dependency_graph

**Effect:** read-only · idempotent

Dependency graph of the design: nodes are design elements (plus missing targets and other databases unless include_unresolved=false) and edges are references with kind, certainty (declared or heuristic) and count. format=mermaid or dot adds a text rendering (heuristic edges dashed). Elements without any reference are counted in isolated_elements rather than listed. Same reference rules as design_get_dependencies.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `design_types` | array of design type |  | Only follow references from these design types (default: all except xsp_properties). |
| `format` | `json`, `mermaid`, `dot` |  | json (nodes and edges only, default), mermaid or dot (adds a `text` rendering). |
| `include_heuristic` | boolean |  | Include heuristic references (default true; drawn dashed in text formats). |
| `include_unresolved` | boolean |  | Include nodes for missing targets and other databases (default true). |

### application_search_source

**Effect:** read-only · idempotent

Searches all design source of the application (LotusScript, formulas, JavaScript, server JavaScript, XSP, CSS, XML, Java source) for `search`: literal and case-insensitive by default, regex=true for a regular expression (linear-time engine), case_sensitive=true to match case. Filter with design_types and languages. Each match has element, unit, 1-based line and column and the line text; include_context=true adds context_lines (default 2) before and after. max_results defaults to 200 (at most 2000); truncated reports more matches.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `case_sensitive` | boolean |  | Default: `false`. |
| `context_lines` | integer ≥ 0 |  | Lines of context before and after each match when include_context is set (default 2, at most 10). |
| `database_path` | string | yes |  |
| `design_types` | array of design type |  | Limit to these design types (default: all except xsp_properties). |
| `include_context` | boolean |  | Return surrounding lines with each match (default false). |
| `languages` | array of string |  | Limit to source units in these languages (lotusscript, formula, javascript, server_javascript, xsp, css, xml, java, ...). |
| `max_results` | integer ≥ 0 |  | Maximum source matches (default 200, at most 2000). |
| `regex` | boolean |  | Default: `false`. |
| `search` | string | yes | Text to find (a regular expression when `regex` is true). |
| `search_names` | boolean |  | Also match element names, aliases and comments (default false). |

### application_validate_design

**Effect:** read-only · idempotent

Validates every design element without saving anything: formula syntax, LotusScript compiled in memory, LotusScript Use libraries present, XSP and custom-control configuration well-formed, signatures that verify, and (unless check_references=false) declared references such as subforms, shared fields and columns, custom controls and resources that exist in this database. Returns counts plus only the elements with problems. XPages and Java cannot be compiled through the C API and are reported as warnings.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `check_references` | boolean |  | Check that declared references (subforms, shared fields and columns, custom controls, resources, ...) exist in this database (default true). |
| `database_path` | string | yes |  |
| `design_types` | array of design type |  | Limit to these design types (default: all except xsp_properties). |
| `include_warnings` | boolean |  | Report warnings as well as errors (default true). |

### application_compile

**Effect:** write · **Features:** `design_writes`

Compiles the application's code with the native compilers: LotusScript via NSFNoteLSCompileExt (script libraries first, in Use order) and every formula via NSFFormulaCompile. `save` is required: true saves the regenerated LotusScript object code of each element that compiles (changing its revision and invalidating its signature); false compiles in memory only. Elements that fail are never saved. XPages and Java report unsupported. Stops before the next element if a save's outcome is unknown. Agents are never run.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `design_types` | array of design type |  | Limit to these design types (default: every type that can hold LotusScript, formulas, XPages or Java). |
| `save` | boolean | yes | Save regenerated LotusScript object code of elements that compile (required: false compiles in memory only). |

### application_get_field_usage

**Effect:** read-only · idempotent

Finds where a field (item) is defined and used across the design: field definitions on forms, subforms and pages and shared fields of that name; view and folder columns that show it directly; and uses in formulas (identifiers, FIELD/DEFAULT assignments, @GetField/@SetField/@GetDocField/@SetDocField), LotusScript (GetItemValue, ReplaceItemValue, FieldGetText, ... and extended syntax doc.Field), Java and server JavaScript (getItemValue..., replaceItemValue, getValue/setValue) and XSP value bindings. Each use has element, unit, line, column, access (read, write, default, binding) and certainty (declared, or heuristic when the syntax may mean something else). Documents are not scanned.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `design_types` | array of design type |  | Limit to these design types (default: all except xsp_properties). |
| `field` | string | yes | Field (item) name; matched case-insensitively like Domino item names. |
| `include_heuristic` | boolean |  | Include uses that may refer to something else (LotusScript extended syntax, identifiers shadowed by a formula variable). Default true. |
| `max_results` | integer ≥ 0 |  | Maximum code uses to return (default 500, at most 5000). |

### application_export_source

**Effect:** write

Exports the database design to an absolute local directory (subject to filesystem.allowed_dirs) as ordinary files for version control: manifest.json plus design/<Forms|Views|Code/ScriptLibraries|...>/. Forms, views, agents and other elements whose code lives in their design are one normalized Designer DXL file; script libraries, XPages, custom controls, style sheets, file resources and themes are their source file (.lss, .js, .jss, .xsp, .xsp-config, .css, ...) plus a lossless .metadata.dxl; images, icons and other elements are lossless raw DXL. Output is deterministic: note info, update history, signatures, compiled object code and agent run data are left out, files are written only when their bytes change, and a full export removes only files the previous manifest listed. design_types or elements export a subset and merge the manifest. Does not change the database and never runs Git. The layout is modeled on, but not compatible with, Domino Designer on-disk projects.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `design_types` | array of design type |  | Export only these design types. |
| `elements` | array of object |  | Export only these elements. |
| `elements[].design_type` | design type |  | Design type, e.g. `form`, `view`, `agent`, `script_library`, `xpage`, `stylesheet`. Required when identifying by name if names may collide across types. |
| `elements[].name` | string |  | Design element name or alias (case-insensitive). For resources and XPages this is the file name, e.g. `app.css` or `home.xsp`. |
| `elements[].note_id` | string |  | NoteID in hex (database-specific). |
| `elements[].unid` | string |  | Universal ID (32 hex digits). |
| `output_dir` | string | yes | Absolute directory to export into (created when missing); manifest.json and design/ are written inside it. |
| `prune` | boolean |  | After a full export, delete files that the previous manifest in this directory listed and that are no longer part of the export (default true). Other files are never touched. |

### application_diff

**Effect:** read-only · idempotent

Compares a directory from application_export_source with the database. Each element gets a status from the files, the database and the content hash recorded at export: unchanged, modified_in_files, modified_in_database, conflict (both changed), only_in_files or only_in_database. Changed text files come with a unified diff from the database (old) to the files (new); binary files report sizes. Read-only.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `design_types` | array of design type |  |  |
| `elements` | array of object |  |  |
| `elements[].design_type` | design type |  | Design type, e.g. `form`, `view`, `agent`, `script_library`, `xpage`, `stylesheet`. Required when identifying by name if names may collide across types. |
| `elements[].name` | string |  | Design element name or alias (case-insensitive). For resources and XPages this is the file name, e.g. `app.css` or `home.xsp`. |
| `elements[].note_id` | string |  | NoteID in hex (database-specific). |
| `elements[].unid` | string |  | Universal ID (32 hex digits). |
| `include_diffs` | boolean |  | Include unified diffs of changed text files (default true). |
| `include_unchanged` | boolean |  | Report unchanged elements too (default false). |
| `input_dir` | string | yes | Absolute directory holding manifest.json (from application_export_source). |
| `max_diff_bytes` | integer ≥ 0 |  | Maximum diff size per file in bytes (default 65536). |
| `max_results` | integer ≥ 0 |  | Maximum elements listed (default 200, at most 5000); the summary counts all. |

### application_import_preview

**Effect:** read-only · idempotent

Dry run of application_import_source: what would be created, updated or skipped and why, plus validation of the files (manifest format version, well-formed DXL, UTF-8 source, files present) and a warning when the files come from another replica. include_diffs=true adds the unified diffs of each change. Writes nothing.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `design_types` | array of design type |  |  |
| `elements` | array of object |  |  |
| `elements[].design_type` | design type |  | Design type, e.g. `form`, `view`, `agent`, `script_library`, `xpage`, `stylesheet`. Required when identifying by name if names may collide across types. |
| `elements[].name` | string |  | Design element name or alias (case-insensitive). For resources and XPages this is the file name, e.g. `app.css` or `home.xsp`. |
| `elements[].note_id` | string |  | NoteID in hex (database-specific). |
| `elements[].unid` | string |  | Universal ID (32 hex digits). |
| `force` | boolean |  | Report what force=true would import as well. Default: `false`. |
| `include_diffs` | boolean |  | Include unified diffs of the changes an import would make (default false). |
| `input_dir` | string | yes |  |

### application_import_source

**Effect:** write · **Features:** `design_writes`

Imports a directory from application_export_source into the database. Creates elements that are only in the files and updates elements changed in the files; elements changed in the database since the export (modified_in_database, conflict) are skipped unless force=true; nothing is ever deleted. DXL files go through the native DXL importer with documents, ACL and database properties ignored; source files are written into their native items and LotusScript is compiled (compile_lotusscript). Replaced elements are snapshotted first (snapshot, default snapshots.enabled). Each element is re-exported afterwards and `verified` says whether it matches the files. Imported elements are unsigned: sign them with design_sign where needed. dry_run=true only reports. Stops before the next element if a write's outcome is unknown.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `compile_lotusscript` | boolean |  | Compile imported LotusScript (default true). |
| `database_path` | string | yes |  |
| `design_types` | array of design type |  | Import only these design types. |
| `dry_run` | boolean |  | Report what would happen without writing (default false). |
| `elements` | array of object |  | Import only these elements (matched against the manifest by unid, or name/alias and design_type). |
| `elements[].design_type` | design type |  | Design type, e.g. `form`, `view`, `agent`, `script_library`, `xpage`, `stylesheet`. Required when identifying by name if names may collide across types. |
| `elements[].name` | string |  | Design element name or alias (case-insensitive). For resources and XPages this is the file name, e.g. `app.css` or `home.xsp`. |
| `elements[].note_id` | string |  | NoteID in hex (database-specific). |
| `elements[].unid` | string |  | Universal ID (32 hex digits). |
| `force` | boolean |  | Also import elements that changed in the database since the export (modified_in_database and conflict), overwriting those database changes (default false). |
| `input_dir` | string | yes | Absolute directory holding manifest.json (from application_export_source). |
| `snapshot` | boolean |  | Snapshot elements before replacing them (default: snapshots.enabled). |


## Agents

### agent_get_info

**Effect:** read-only · idempotent

Describes an agent: design metadata, language, enabled state ($AssistFlags and the runtime's own AgentIsEnabled), trigger (scheduled, new mail, before/after mail arrives, document created or pasted, actions menu, agent list), schedule (type, interval, times, days, run location/server), target documents and search, last run time and document count in this replica, run-as-web-user and on-behalf-of settings, and signature (scheduled agents run with the signer's rights). Never runs the agent. Identify the agent with name (or alias, case-insensitive), unid or note_id.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `name` | string |  | Agent name or alias (case-insensitive). |
| `note_id` | string |  |  |
| `unid` | string |  |  |

### agent_compile

**Effect:** write · **Features:** `design_writes`

Compiles an agent with the native compilers (LotusScript via NSFNoteLSCompileExt, formulas via NSFFormulaCompile) and, with save=true (default), saves the regenerated object code when compilation succeeds, which changes the revision and invalidates an existing signature. Java agents report unsupported. Never runs the agent. Identify the agent with name (or alias, case-insensitive), unid or note_id.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `name` | string |  |  |
| `note_id` | string |  |  |
| `save` | boolean |  | Save the regenerated object code when compilation succeeds (default true). |
| `unid` | string |  |  |

### agent_enable

**Effect:** write · **Features:** `design_writes`

Enables a scheduled or event-triggered agent (adds E to $AssistFlags). The change invalidates an existing signature, and servers run scheduled agents only with a valid signature and with the signer's rights: pass sign=true to sign with the current Notes ID (never done otherwise; needs the signing feature), or sign later with design_sign. Never runs the agent. Identify the agent with name (or alias, case-insensitive), unid or note_id.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `expected_revision` | string |  |  |
| `name` | string |  |  |
| `note_id` | string |  |  |
| `sign` | boolean |  | Sign the agent with the current Notes ID after the change (default false). Scheduled agents run with the signer's rights and only while the signature verifies. |
| `unid` | string |  |  |

### agent_disable

**Effect:** write · **Features:** `design_writes`

Disables a scheduled or event-triggered agent (removes E from $AssistFlags). sign=true re-signs it (needs the signing feature). Identify the agent with name (or alias, case-insensitive), unid or note_id.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `database_path` | string | yes |  |
| `expected_revision` | string |  |  |
| `name` | string |  |  |
| `note_id` | string |  |  |
| `sign` | boolean |  | Sign the agent with the current Notes ID after the change (default false). Scheduled agents run with the signer's rights and only while the signature verifies. |
| `unid` | string |  |  |

### agent_run

**Effect:** destructive · **Features:** `agent_execution`

Runs an agent once, now, in this process (AgentRun) and returns what it printed. Agents can change or delete data, send mail and call external systems: only run agents whose code you have read. Runs with the signer's restrictions (AGENT_SECURITY_ON) and the current identity's database access; never with raised privileges. Optional context document (context_note_id/context_unid) and selected documents (selection_note_ids); time_limit_seconds defaults to 60. Blocks other tool calls while it runs. Never retried. Requires the agent_execution feature (off by default). Identify the agent with name (or alias, case-insensitive), unid or note_id.

| Parameter | Type | Required | Description |
|---|---|---|---|
| `context_note_id` | string |  | Document passed as the agent's document context (NotesSession.DocumentContext), by NoteID (hex) or UNID. |
| `context_unid` | string |  |  |
| `database_path` | string | yes |  |
| `name` | string |  |  |
| `note_id` | string |  |  |
| `selection_note_ids` | array of string |  | Documents for agents that act on selected documents (NoteIDs in hex). |
| `time_limit_seconds` | integer ≥ 0 |  | Native execution time limit in seconds (default 60, at most 3600). |
| `unid` | string |  |  |


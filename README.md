# domino-mcp

A [Model Context Protocol](https://modelcontextprotocol.io) server for HCL Notes and Domino, written
in Rust on the HCL Domino C API. An MCP client (Claude Code, Claude Desktop, VS Code, ...) can use
it to work with local and remote Notes databases: documents, views, search, access control and
the application design, including source code.

- **Native only.** It runs inside the Notes client or Domino server already installed on the
  machine and calls the C API directly. Nothing else is required: no REST or HTTP service, DIIOP,
  COM, Java or LotusScript bridge, Domino Designer, or add-in on the server.
- **Your identity.** It uses the installation's notes.ini, user ID and connection documents. The
  native security model decides what you may do.
- **STDIO.** stdout carries only MCP messages. Logs go to stderr or a file.
- **Git for Notes applications.** A project ties a source tree to a database and syncs the two,
  once or continuously, so the design can live in Git.

Documentation: <https://nexelofficial.github.io/domino-mcp/>

## Status

Version 0.2, Windows x64 and Linux x64. Verified on Windows against Notes 14.5.1 and on Linux against Domino 12.0.2. The minimum supported runtime is 12.0.2,
and optional C API functions are detected at load time.

| Area | State |
|---|---|
| Local databases | Verified against a live runtime, on scratch databases. |
| Remote databases (`server!!path`) | Reading is verified against servers; changes are not yet. |
| Linux x64 | Verified against a Domino 12.0.2 server installation, on scratch databases. |
| XPages compilation, Java compilation | Not available through the C API. XSP and Java source can be read and written, and responses say the generated classes were not rebuilt. |

The [capability matrix](docs/design-elements.md#capability-matrix) shows, for each design type
and operation, whether it was verified against a live runtime, is implemented but unverified, or
is not available. [compatibility.md](docs/compatibility.md) lists what has and has not been tested.

## Quick start

Install the latest release (Windows x64, with a 64-bit Notes client or Domino server installed):

```powershell
irm https://nexelofficial.github.io/domino-mcp/install.ps1 | iex
```

On Linux x64 with a Domino server installed:

```sh
curl -fsSL https://nexelofficial.github.io/domino-mcp/install.sh | sh
```

Or build from source:

```sh
cargo build --release
target/release/domino-mcp doctor
claude mcp add domino -- "C:\path\to\domino-mcp.exe" serve
```

`doctor` checks the runtime, its architecture and version, notes.ini, the identity and the C API
functions, and changes nothing. To try a tool without an MCP client, use
`domino-mcp call <tool> -a '<json args>'`. [installation.md](docs/installation.md) covers other
MCP clients, authentication, remote servers and configuration.

## Tools

110 tools: 52 read-only, 50 that write and 8 destructive. MCP annotations say which is which.
Every database-scoped tool takes `database_path`: a path relative to the data directory, an
absolute local path, or `server!!path`.

| Group | Examples |
|---|---|
| Runtime | `runtime_get_info`, `runtime_get_identity`, `runtime_get_capabilities` |
| Databases | `database_get_info`, `database_create`, `database_create_from_template`, `database_copy`, `database_update`, `database_delete` |
| Access control | `acl_get`, `acl_get_effective_access`, `acl_add_entry`, `acl_update_entry`, `acl_create_role`, `acl_assign_role` |
| Documents | `document_get`, `document_create`, `document_update`, `document_set_item`, `document_compute_with_form`, attachments |
| Views and folders | `view_list`, `view_get_entries`, `view_find_by_key`, `folder_add_documents` |
| Search | `search_formula`, `dql_query`, `dql_explain`, `search_fulltext`, `database_ft_index` |
| Design | `design_list`, `design_get`, `design_export_dxl`, `design_import_dxl`, `design_create`, `design_create_resource`, `design_update`, `design_rename`, `design_copy`, `design_delete`, `design_sign`, snapshots and restore |
| Source code | `design_get_source`, `design_update_source`, `design_compile`, `design_search`, `design_get_references` |
| Forms and views | `form_list_fields`, `form_add_field`, `form_update_event`, `view_get_columns`, `view_add_column`, `view_update_selection_formula` |
| Applications | `application_analyze`, `application_get_dependency_graph`, `application_validate_design`, `application_get_field_usage`, `application_compile` |
| Source control | `application_export_source`, `application_diff`, `application_import_preview`, `application_import_source` |
| Projects | `project_init`, `project_status`, `project_sync` |
| Agents | `agent_get_info`, `agent_compile`, `agent_enable`, `agent_disable`, `agent_run` (opt-in) |

The full reference, with every parameter, is in [docs/mcp-tools.md](docs/mcp-tools.md). It is
generated with `domino-mcp docs` (`scripts/gen-docs.ps1`).

## Safety model

The server can write by default. There is no read-only mode and no approval step per change:
native security, the configuration and the following safeguards apply instead.

- **Native security decides.** Database ACLs, reader fields, server access and the execution
  control list are enforced by the C API.
- **No privilege tricks.** There is no separate login, no impersonation, no ID switching, no
  custom names lists for elevation, and no ACL bypass. Private keys, ID files and passwords are
  never read or returned.
- **Preview before writing.** Design writes, source imports and other risky changes offer
  `dry_run`, which returns the plan and diffs without saving.
- **Optimistic concurrency.** Writes accept an `expected_revision` and fail with
  `REVISION_CONFLICT` when the target has changed. Source edits can also require exact matches or
  a SHA-256 of the current text. This is a check before the write, not an atomic compare-and-swap,
  and multi-element changes are not transactional.
- **Snapshots.** Design elements are snapshotted before they are replaced or deleted, and
  `design_restore` brings them back.
- **Verification after writing.** Changed elements are re-read, and results report whether the
  stored content matches (`design_verified`), whether compilation ran and succeeded, and whether a
  signature was lost.
- **No retry after uncertainty.** When a server connection drops during a write, the result is
  `OUTCOME_UNKNOWN` and the write is not repeated.
- **Never run implicitly.** Agents only run through `agent_run`, which is off by default.
  Creating, compiling or signing an agent never runs it.
- **Never signed implicitly.** Elements are signed only through `design_sign` or an explicit
  `sign: true`.
- **Limits.** Optional path allow, deny and read-only lists, directory limits for local files,
  feature switches per tool group, and a confirmation flag for database deletion.

[architecture.md](docs/architecture.md) explains how these are implemented.

## Source control

`application_export_source` writes an application's design as ordinary files:

- one directory per design type;
- code as plain source files (`.lss`, `.js`, `.xsp`, `.css`, ...);
- everything else as normalized DXL;
- a `manifest.json` recording identity and content hashes.

Output is deterministic, so a re-export of an unchanged database rewrites nothing, and the files
can go into any version control system.

`application_diff` compares files and database three ways (changed in files, in the database, or
both). `application_import_preview` and `application_import_source` bring edited files back,
element by element, with revision checks, compilation and verification.

domino-mcp never runs Git, never commits, and does not claim compatibility with Domino Designer's
on-disk project format. See [source-control.md](docs/source-control.md).

## Projects and sync

A project (`domino-project.toml`) ties a source tree, typically a Git working copy, to a
database. It chooses which directory holds which design types (`"Forms" = "form"`,
`"Resources/Files" = "file_resource"`, ...) and syncs files and database in either direction:

```sh
domino-mcp project init --database apps/crm.nsf   # write domino-project.toml, export into src/
domino-mcp project status                         # what differs, and what a sync would do
domino-mcp project sync --watch                   # push changes to the database as you save
```

New files dropped into a layout directory (`.lss`, `.js`, `.css`, `.xsp`, `.dxl`, resources)
become new elements. Per-database sync state lets the same committed files be synced with each
developer's own copy of the application (`DOMINO_PROJECT_DATABASE`). Conflicts, deletions and
watch mode are described in [projects.md](docs/projects.md).

## Documentation

| Document | Contents |
|---|---|
| [installation.md](docs/installation.md) | Requirements, build, `doctor`, MCP client setup, authentication, configuration reference |
| [mcp-tools.md](docs/mcp-tools.md) | Every tool and parameter (generated) |
| [reference/cli.md](docs/reference/cli.md), [reference/project-file.md](docs/reference/project-file.md) | Every command and project setting (generated) |
| [design-elements.md](docs/design-elements.md) | Design types, identification, representations, source units, compilation, signing, capability matrix |
| [projects.md](docs/projects.md) | Projects: layout, sync directions, conflicts, watch mode, Git workflow |
| [source-control.md](docs/source-control.md) | Export layout, manifest, normalization, diff statuses, import rules |
| [architecture.md](docs/architecture.md) | Crates, runtime loading, worker thread, handle cache, response envelope, error codes, write safety |
| [api-mapping.md](docs/api-mapping.md) | Which C API functions each tool uses |
| [compatibility.md](docs/compatibility.md) | Platforms, versions, verified runtime behaviour, what is untested |

## Building and HCL components

The Rust bindings in `crates/domino-sys/src/bindings/` are generated from the HCL C API Toolkit
headers by `tools/gen-bindings`. The Toolkit is HCL's licensed software. It is not part of this
repository (see [third_party/README.md](third_party/README.md)), and building needs only the
committed bindings. At run time domino-mcp loads the runtime library of the local Notes or Domino
installation and distributes no HCL binaries. Before publishing the generated bindings, check the
Toolkit license terms.

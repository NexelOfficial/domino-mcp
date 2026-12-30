# Compatibility

## Platforms

| Platform | Status |
|---|---|
| Windows x64 (MSVC) with a 64-bit Notes client | Supported. Verified with Notes 14.5.1 on Windows 10. |
| Windows x64 with a 64-bit Domino server installation | Expected to work (same C API, same discovery rules); not yet verified. |
| Linux x64 with a Domino server installation | Builds and passes the unit tests on Ubuntu 24.04. It loads the 14.5.1 `libnotes.so` and finds every function it needs. Initialization and everything after it are not yet verified, because that needs a complete installation. Releases need glibc 2.35 (Ubuntu 22.04) or later. |
| 32-bit Notes, ARM, macOS | Not supported. A 32-bit runtime is detected from its file header and reported as `INCOMPATIBLE_RUNTIME_ARCHITECTURE`. |

## Notes/Domino versions

- **Minimum: 12.0.2.** `doctor` and `runtime_get_info` report the runtime version and warn below
  12.0.2.
- **Verified: 14.5.1.** "Verified" in the capability matrix means verified against this version.
- **Capability detection.** The server does not decide what is available from the version number.
  Every C API function is resolved when the library loads, and optional functions that a runtime
  does not export are reported by `runtime_get_capabilities` and `doctor`. The tools that need them
  fail with `UNSUPPORTED_CAPABILITY`. All functions the server uses today are part of the 12.0.2
  C API.
- **DQL** needs a runtime with `NSFQueryDBExt2`, which every runtime from 10.0 on exports.
  `'View'.Column` terms need the design catalog (`dql_catalog`).

## Local and remote databases

| Case | Status |
|---|---|
| Local databases (relative to the data directory, or absolute paths) | Verified. |
| Remote databases (`server!!path`) over NRPC | Implemented: paths go through `OSPathNetConstruct`, and handles to remote databases are cached and checked like local ones. Not yet verified against a server: it needs a remote test database that someone designates. |
| Agents on remote databases | `agent_run` runs the agent in this process against the remote database. It is not a server-side run, and the capability matrix says so. |
| Database creation and deletion on servers | Implemented, subject to the server's "Create databases" and ACL rights. Not yet verified. |

Remote operations use the Notes client's own connection documents, location settings and port
configuration. domino-mcp has no network code of its own.

## Authentication

The server runs as the identity the local Notes installation is configured for. It never switches
to another ID, and handles a password only when `[domino] password_file` is set.

- If the Notes client shares its password with other Notes programs, no prompt appears.
- If it does not, an operation that needs the private key (signing, server sessions) may make the
  runtime prompt for the password. An MCP client cannot answer that prompt. Run `domino-mcp call`
  with a signing or server operation in a terminal once to see how your installation behaves.
- A refused or aborted password (`ERR_BSAFE_PASSWORD_REQUIRED`, user abort) is reported as
  `AUTHENTICATION_REQUIRED`.

## Not available through the C API

| Feature | Behaviour |
|---|---|
| XPages and custom-control compilation | XSP source can be read, edited and created. The generated Java classes are not rebuilt. Responses report compilation as `unsupported_by_runtime`, and changed XPages run their old classes (or none, for new ones) until the application is built in Domino Designer. |
| Java agents and Java libraries | Readable and writable as DXL or raw notes. They are not compiled. |
| Server-side agent runs | Not offered. `agent_run` runs locally. |

## Verified runtime behaviour

These Notes 14.5.1 behaviours are not obvious from the headers. They were verified with probes on
scratch databases, and the code compensates for them:

- **ACL `-Default-`.** `ACLUpdateEntry` and `ACLDeleteEntry` cannot find `-Default-` (status 1060),
  although `ACLEnumEntries` lists it. Default access of new databases is therefore set with
  `NSFDbCreateACLFromTemplate`. Changing `-Default-` on an existing database with `acl_update_entry`
  fails with the native error (`NATIVE_API_ERROR`, status 1060).
- **`ConvertItemToText` hang.** With `CharsPerLine = 0` it never returns; the server passes the
  maximum.
- **MIME conversion.** `NSFNoteOpenExt` converts MIME to CD unless `OPEN_RAW_MIME` is passed. Every
  write opens notes with `OPEN_RAW_MIME`.
- **DXL import of design elements:**
  - The element with the DXL's UNID is replaced when it exists. When it does not, the importer
    replaces an element of the same name, or creates the element under a new UNID, even in a
    database where the UNID never existed.
  - Create mode imports nothing for the database icon when one exists.
  - Designer-format DXL drops field placeholder items, `$ACTIONS` and `$Fonts` on replace.
  - The importer adds a second, unsigned `$DesignerBuild`/`$DesignerVersion` on each round trip,
    and `NSFNoteSign` then fails with "inconsistent field signatures".
  - Formula agents get an empty item named `$AssistAction_Ex\0` (NUL in the name), whose
    signature never verifies.
  - Signatures are removed.
  - Rich text comes back normalized: paragraph definitions renumbered, some default attributes
    added or dropped, item-name case changed, alias whitespace trimmed.
- **DXL export.** The exporter wraps long lines inside tags and has no option to stop it. Raw DXL
  shows `$Revisions` as a `<revisions>` element.
- **Deleted elements.** Importing an element whose UNID has a deletion stub creates it under a new
  UNID. The original UNID is restored with `NSFNoteCopy`, an OID whose sequence follows the stub,
  and `NSFNoteUpdate`.
- **Formula compiler positions.** `NSFFormulaCompile` reports 0-based lines and columns.
- **LotusScript compiler positions.** `NSFNoteLSCompileExt` reports only the first error per
  module, with 1-based lines relative to the whole module (for forms, all events in
  `$$FormScript` together).
- **Agents:**
  - `AgentOpen` refuses unsigned agents ("Document is not signed"), so `agent_run` needs a signed
    agent.
  - The enabled state is the `E` flag in `$AssistFlags`. Designer leaves no `D` on disabled
    agents.
  - DXL-imported agents without an `enabled` attribute come in enabled.
- **Names lists.** `NSFDbGetNamesList` returns no names list for local databases.
  `NSFBuildNamesList` works on the client and returns the name and its `*/O=...` wildcards (groups
  only when a directory provides them).

## Tested and untested

| Tested live (Notes 14.5.1, Windows, scratch databases) | Not yet tested |
|---|---|
| Runtime discovery, initialization, identity, doctor; database create, copy, delete, info, options; ACL read and changes, roles, effective access; documents, items, attachments, rich text as text; formula, DQL and full-text search; views and folders; design list, get, DXL export and import, create, update, rename, copy, delete, snapshots and restore; source read and edit for LotusScript, formulas, JavaScript, XSP, CSS and file resources; form and view structure editing; LotusScript and formula compilation; signing; agents (info, enable, disable, compile, run); application analysis, validation, field usage, dependency graph; source export, diff, preview and import; resource creation; idle closing of database handles (with a 2-second timeout; the same code path serves the 300-second default); the MCP STDIO protocol end to end (`crates/domino-cli/tests/live.rs`) | Remote (`server!!path`) databases; a Domino server installation as the runtime; Linux; runtimes older than 14.5 (12.0.2 to 14.0); password-protected IDs that do not share their password |

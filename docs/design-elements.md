# Design elements

Design elements are the notes that make up an application's design: forms, views, agents,
libraries, XPages, resources and the database's icon and About and Using documents. This page
covers how they are identified and represented, what each type supports, and the native behaviour
behind the design tools. The tools themselves are listed in [mcp-tools.md](mcp-tools.md); export
to files is covered in [source-control.md](source-control.md).

## Design types

Every element is classified from its note class and `$Flags`, as Designer does:

`form`, `subform`, `page`, `frameset`, `view`, `folder`, `navigator`, `shared_column`,
`shared_field`, `outline`, `agent`, `script_library`, `javascript_library`,
`server_javascript_library`, `java_library`, `database_script`, `shared_action`, `xpage`,
`custom_control`, `xsp_properties`, `file_resource`, `stylesheet`, `image_resource`, `theme`,
`java_resource`, `web_service`, `about_document`, `using_document`, `database_icon`.

A design note the classifier does not recognize is reported as `other`. It stays readable and
exportable as raw DXL. `xsp_properties` (localization bundles that Designer generates) is listed
only when asked for by type.

## Identifying an element

Every tool that works on one element takes exactly one of:

| Selector | Meaning |
|---|---|
| `unid` | Universal ID, 32 hex digits. Stable across replicas. |
| `note_id` | NoteID in hex, for example `000012FA`. Specific to this replica. |
| `name` | Name or alias, case-insensitive. For XPages, custom controls and resources this is the file name with its extension (`home.xsp`, `app.css`). |

`design_type` is optional with every selector. With `name` it narrows the search. With `unid` or
`note_id` it is checked: an element of another type gives `DESIGN_NOT_FOUND`, with the actual type
in the message.

A name or alias that matches more than one element gives `AMBIGUOUS_DESIGN_NAME`. The error's
`details.candidates` lists each match with its name, aliases, type, NoteID and UNID. The server
never picks one: repeat the call with a `design_type`, `unid` or `note_id`. A UNID or NoteID that
belongs to a document rather than a design note also gives `DESIGN_NOT_FOUND`.

## Metadata

`design_list`, `design_get` and every write return the element's summary:

- name, aliases, `design_type`, `note_id`, `unid`, note class, `$Flags` and `$FlagsExt`;
- last modified time;
- `revision`;
- comment;
- source language (`lotusscript`, `formula`, `java`, `javascript`, `server_javascript`, `xsp`,
  `css`, `simple_action`);
- the template it inherits from (`$Class`);
- whether design refresh is prohibited;
- whether it is hidden from Notes or the web;
- whether it is private.

The **revision** comes from the note's originator ID: the sequence number and sequence time,
formatted as `<sequence>-<16 hex digits>`. The database advances it on every saved change. Writes
accept `expected_revision` and fail with `REVISION_CONFLICT`, before anything is changed, when the
element has moved on. The details carry the expected and current revisions. A successful write
returns the new revision and the previous one.

This is a check-then-write, not an atomic compare-and-swap. Another client can still save between
the check and the write. Snapshots are the way back if that happens.

`design_get` also returns:

- the signature: signer, whether it verifies against the current content, and the native message
  when it does not;
- the item list (name, type, flags, size);
- the type's row of the capability matrix;
- optionally, the element as DXL.

`design_compile` and the write tools report the compilation status separately (see
[Compilation](#compilation)).

## Representations

| Representation | Tools | Use |
|---|---|---|
| Structured JSON | `form_list_fields`, `form_get_field`, `form_get_events`, `view_get_columns`, `agent_get_info`, `application_get_design_summary` | Fields with their types, formulas and options; form events; view columns with formulas, sorting and categorization; agent trigger, schedule, target and signer. Structural edits go through `form_*` and `view_*`, which change only the named field, column or event. |
| Source units | `design_get_source`, `design_update_source`, `design_search`, `application_search_source` | Every piece of code or file content as text with a stable unit id, so code can be read and edited without handling DXL. |
| Designer DXL | `design_export_dxl` / `design_get` with format `dxl`; `design_import_dxl`, `design_create`, `design_update` | Readable XML in Designer's vocabulary (`<form>`, `<view>`, `<agent>`, ...), with rich text as markup. |
| Raw note DXL | format `raw` | `<note>` with every item, rich text and object code as base64 item data. The most faithful representation; it round-trips items Designer DXL cannot express. |

### Source units

`design_get_source` lists an element's units. Each unit has:

- an id;
- a location;
- a language;
- the native storage it comes from;
- its line endings;
- its size;
- a SHA-256 of the returned text;
- the text itself, or base64 for binary file content.

| Types | Storage | Unit ids |
|---|---|---|
| `script_library`, `database_script` | `$ScriptLib` text items | `source` |
| `javascript_library`, `server_javascript_library` | CDEVENT and CDBLOBPART records in `$JavaScriptLibrary` / `$ServerJavaScriptLibrary` | `source` |
| `agent` | LotusScript or formula action in `$AssistAction`. A formula is shown decompiled. | `source`, plus DXL units for other code. |
| `xpage`, `custom_control`, `xsp_properties`, `file_resource`, `stylesheet`, `theme`, `java_resource` | CDFILEHEADER and CDFILESEGMENT records in `$FileData` (and `$ConfigData` for custom controls) | `source`, `config` |
| `form`, `subform`, `page`, `frameset`, `view`, `folder`, `navigator`, `shared_column`, `shared_field`, `outline`, `shared_action`, `database_script`, `agent` | `<code>` elements of the element's Designer DXL | DXL paths such as `field[Subject]/code[defaultvalue]` or `code[postopen]` |

Text is returned with LF line endings when the stored text consistently uses CRLF. The original
convention is restored on update.

`design_update_source` changes one unit with one of these operations:

- `replace_all`: the whole unit, as text or base64;
- `replace_text`: an exact replacement that must match `expected_matches` times (default 1);
- `replacements`: several exact replacements, applied in order;
- `replace_lines`: a range of lines;
- `patch`: a unified diff whose hunks must match exactly.

The update can also carry:

- `expected_revision`, to check the element has not changed;
- `expected_sha256`, to check the unit text has not changed;
- `dry_run`, to compute the change, compile in memory where possible and return the diff without
  saving.

After a save the element is re-read and `design_verified` says whether the unit holds exactly the
new text. `runtime_verified` is always false, because the server never executes design to test it.

## Writes

The general rules (snapshots, dry runs, revision checks, no retries after an uncertain write) are
in [architecture.md](architecture.md#write-safety). For design elements:

- **The target is fixed by UNID.** `design_update` rewrites the DXL's UNID to the selected
  element's. Imports into a database replace by UNID.
- **Name fallback is reported.** Before an import, the plan (`dry_run: true`) lists each element as
  `create`, `replace`, `replace_by_name`, `skip` or `ignore`. `replace_by_name` covers the native
  importer's fallback: when a DXL's UNID is not in the database, the importer replaces an element
  with the same name. Such elements are snapshotted first, and the result warns about every
  replacement it did not plan.
- **Only design elements are imported.** Documents, ACLs and database properties in a DXL file
  are skipped (`skip` in the plan), and the importer is configured not to touch them.
- **Lost items are restored.** Designer DXL cannot carry field placeholders, `$ACTIONS` or
  `$Fonts`, and the importer drops them on replace. With `preserve_missing_items` (the default
  for Designer DXL) they are copied back from the previous version. Code, compiled code, formulas,
  bodies, attachments and signatures are never copied back.
- **Import artifacts are repaired.** Each import adds a duplicate `$DesignerBuild` and
  `$DesignerVersion`, and formula agents get an item whose name contains a NUL character. Both
  break signing, and both are removed after every import.
- **Identity can be kept.** `design_create` gives the new element a fresh UNID unless
  `keep_unid` is set. The importer creates elements under new UNIDs even when told to keep them,
  so the UNID is restored afterwards: by moving the items onto the original UNID, or with
  `NSFNoteCopy` past a deletion stub.
- **Signatures are reported.** A write that removes or breaks an element's signature says so in
  `warnings`. Nothing is re-signed unless asked.

### Creating resources from content

`design_create_resource` creates an element from its content rather than from DXL:

| Type | Method | Content |
|---|---|---|
| `stylesheet`, `file_resource` | DXL importer (`<stylesheetresource>`, `<fileresource>`) | Text or base64. The MIME type is taken from the extension unless given. |
| `image_resource` | DXL importer (`<imageresource>`) | PNG, GIF or JPEG, as base64. |
| `xpage`, `custom_control` | Native note with Designer's class, `$Flags` and items | XSP text. `.xsp` is appended to the name. Custom controls get a default `.xsp-config` unless `config` is given. |
| `theme` | Native note | Theme XML. |
| `javascript_library`, `server_javascript_library` | Native note (CDEVENT/CDBLOBPART), because the DXL importer converts LF line endings to CR | Script text. |

The new element is unsigned. Creating an element whose name already exists gives
`AMBIGUOUS_DESIGN_NAME` rather than a second element with the same name.

## Compilation

| Language | What happens |
|---|---|
| LotusScript | Compiled with `NSFNoteLSCompileExt`. Errors come back with the unit, line and message. A failed compilation saves nothing unless `save_on_compile_error` is set. The native importer compiles LotusScript on DXL import (`compile_lotusscript`). |
| Formulas | Checked with `NSFFormulaCompile` before saving. Errors report the line and column. |
| JavaScript, server JavaScript | No native compiler exists. Reported as `unsupported_by_runtime`. |
| XPages, custom controls | The C API has no XPages compiler. XSP source changes are saved, but the generated Java classes are not rebuilt. Responses report compilation as `unsupported_by_runtime`, and `stale_artifacts` lists the generated classes that still reflect the old source. A new XPage has no classes until the application is built in Domino Designer. |
| Java agents and libraries | Not compiled. Reported as `unsupported_by_runtime`. |

## Signing

`design_sign` signs with the current Notes ID (`NSFNoteSign`). For forms, subforms, pages and
other rich-text elements it also signs active content with `NSFNoteSignHotspots`. It can sign one
element, a list or whole types, and `dry_run` shows what would be signed and by whom.

Signing is never a side effect of another tool. The only other way to sign is `agent_enable` or
`agent_disable` with `sign: true`. Both paths need `[features].signing = true`, which is the
default. Servers run scheduled agents only with a valid signature, and with the signer's rights.

## Agents

- **Inspecting and switching.** `agent_get_info` describes the agent without running it.
  `agent_enable` and `agent_disable` switch the `E` flag in `$AssistFlags`. `agent_compile`
  recompiles it.
- **Never run implicitly.** Creating, changing, compiling or signing an agent never runs it.
- **Running.** `agent_run` needs `[features].agent_execution = true`, which is off by default. It
  runs the agent once, in this process, with the signer's restrictions (`AGENT_SECURITY_ON`) and
  the current identity's database access, and returns what the agent printed. Unsigned agents are
  refused.
- **Remote databases.** The agent runs here against the remote database, not on the server.

## Capability matrix

`runtime_get_capabilities`, `domino-mcp capabilities` and `design_get` return the matrix at run
time. This copy reflects the current build.

| Mark | Meaning |
|---|---|
| **V** | Verified: exercised against a live Notes 14.5.1 runtime on Windows, on scratch databases. |
| I | Implemented, not yet verified against a live runtime. |
| U | Unsupported by the runtime: the C API offers no way to do it. |
| no | Not implemented. |
| (blank) | Not applicable to this type. |

| Type | list | read | create | update | delete | JSON | DXL out | DXL in | raw | src read | src write | compile | sign | run local | run remote |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| `form` | **V** | **V** | **V** | **V** | **V** | **V** | **V** | **V** | **V** | **V** | **V** | **V** | **V** |  |  |
| `subform` | **V** | **V** | **V** | I | I | I | **V** | **V** | I | I | I | I | I |  |  |
| `page` | **V** | **V** | **V** | I | I | no | **V** | **V** | I |  |  |  | I |  |  |
| `frameset` | **V** | **V** | **V** | I | I | no | **V** | **V** | I |  |  |  | I |  |  |
| `view` | **V** | **V** | **V** | **V** | I | **V** | **V** | **V** | **V** | **V** | **V** | **V** | **V** |  |  |
| `folder` | **V** | **V** | **V** | I | I | I | **V** | **V** | I | I | I | I | I |  |  |
| `navigator` | I | I | I | I | I | no | I | I | I |  |  |  | I |  |  |
| `shared_column` | I | I | I | I | I | no | I | I | I |  |  |  | I |  |  |
| `shared_field` | **V** | **V** | **V** | I | I | no | **V** | **V** | I |  |  |  | I |  |  |
| `outline` | **V** | **V** | **V** | I | I | no | **V** | **V** | I |  |  |  | I |  |  |
| `agent` | **V** | **V** | **V** | **V** | I | **V** | **V** | **V** | **V** | **V** | **V** | **V** | **V** | **V** | I |
| `script_library` | **V** | **V** | **V** | **V** | I | no | **V** | **V** | **V** | **V** | **V** | **V** | **V** |  |  |
| `javascript_library` | **V** | **V** | **V** | I | I | no | **V** | **V** | I | **V** | **V** | U | **V** |  |  |
| `server_javascript_library` | **V** | **V** | **V** | I | I | no | **V** | **V** | I | **V** | I | U | I |  |  |
| `java_library` | I | I | I | I | I | no | I | I | I | no | no | U | I |  |  |
| `database_script` | I | I | I | I | I | no | I | I | I | I | I | I | I |  |  |
| `shared_action` | **V** | **V** | **V** | I | I | no | **V** | **V** | I |  |  |  | I |  |  |
| `xpage` | **V** | **V** | **V** | I | I | no | **V** | **V** | I | **V** | **V** | U | I |  |  |
| `custom_control` | **V** | **V** | **V** | **V** | I | no | **V** | **V** | I | **V** | **V** | U | I |  |  |
| `xsp_properties` | **V** | **V** | **V** | I | I | no | **V** | **V** | I | I | I |  | I |  |  |
| `file_resource` | **V** | **V** | **V** | **V** | I | no | **V** | **V** | I | **V** | **V** |  | I |  |  |
| `stylesheet` | **V** | **V** | **V** | **V** | I | no | **V** | **V** | I | **V** | **V** |  | I |  |  |
| `image_resource` | **V** | **V** | **V** | I | I | no | **V** | **V** | I | no | no |  | I |  |  |
| `theme` | **V** | **V** | **V** | I | I | no | **V** | **V** | I | **V** | I |  | I |  |  |
| `java_resource` | I | I | no | I | I | no | I | I | I |  |  |  | I |  |  |
| `web_service` | I | I | no | I | I | no | I | I | I |  |  |  | I |  |  |
| `about_document` | **V** | **V** |  | I |  | no | **V** | **V** | I |  |  |  | I |  |  |
| `using_document` | **V** | **V** |  | **V** |  | no | **V** | **V** | I |  |  |  | I |  |  |
| `database_icon` | **V** | **V** |  | **V** |  | no | **V** | **V** | I |  |  |  | I |  |  |

Notes per type:

- `form`, `subform`: Structured field/event editing via DXL round-trip; formulas validated with NSFFormulaCompile; LotusScript events compiled by the native DXL importer.
- `page`, `frameset`, `navigator`, `shared_column`, `shared_field`, `outline`, `shared_action`: Generic design CRUD via DXL; structured view limited to common attributes.
- `view`, `folder`: Columns and selection formula editing via DXL round-trip; formulas validated with NSFFormulaCompile.
- `agent`: LotusScript and formula agents. LotusScript compiled with NSFNoteLSCompileExt. Execution (agent_run, AgentRun) is opt-in (features.agent_execution), needs a signed agent (AgentOpen refuses unsigned ones) and runs in this process; for a database on a server the agent runs here against the remote database, not on the server.
- `script_library`: LotusScript source in $ScriptLib items; compiled with NSFNoteLSCompileExt.
- `javascript_library`, `server_javascript_library`: Source stored as CDEVENT/CDBLOBPART text; created from content with design_create_resource; no native compilation exists for JavaScript.
- `java_library`: Java libraries are readable/writable as DXL/raw notes only; Java compilation is not available through the C API.
- `database_script`: The database's LotusScript events (Postopen, Queryclose, ...) in $ScriptLib items, edited like a script library; compiled with NSFNoteLSCompileExt.
- `xpage`, `custom_control`: XSP source stored in $FileData (CDFILEHEADER/CDFILESEGMENT); created from content with design_create_resource. The C API provides no XPages compiler: new or changed XSP source has no (or stale) generated Java classes until the application is built in Designer; responses report compilation as unsupported.
- `xsp_properties`: Localization bundles generated for XPages/custom controls; normally maintained by Designer. Listed only when requested.
- `file_resource`, `stylesheet`, `theme`: Content stored in $FileData as CDFILEHEADER/CDFILESEGMENT records; text and base64 binary content supported; created from content with design_create_resource.
- `image_resource`: Image data is stored in $ImageData as rich-text image records, which design_get_source does not decode: read and replace images as DXL (`<imageresource>` with `<png>`, `<gif>` or `<jpeg>` base64 data). Created from PNG, GIF or JPEG content with design_create_resource.
- `java_resource`, `web_service`: DXL/raw access only.
- `about_document`, `using_document`, `database_icon`: Single-instance design notes (the default note of their class): identified by type, not UNID, when importing source; read/update via DXL.

Remote execution is marked I for agents because no remote database has been tested yet. Agents
always run locally, as described in [Agents](#agents).

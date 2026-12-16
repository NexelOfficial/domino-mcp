# Source export and import

`application_export_source` writes a database design to a directory of ordinary files that can be
kept in Git or any other version control system. `application_diff`,
`application_import_preview` and `application_import_source` compare such a directory with a
database and bring changes back. domino-mcp never runs Git and does not need it installed. It
never commits, pushes or modifies a repository: version control works on the exported files.
[Projects](projects.md) build on this format with a configurable directory layout, new-file
discovery and two-way sync.

The layout is modeled on Domino Designer's on-disk projects, but it is **not** a Designer project
and Designer cannot open it as one.

## Directory layout

```text
<output_dir>/
  manifest.json
  design/
    Forms/                        Main Topic.dxl, metadata.dxl
    Views/                        All Documents.dxl, metadata.dxl
    Folders/
    Pages/
    Framesets/
    XPages/                       home.xsp, metadata.dxl
    CustomControls/               banner.xsp, banner.xsp-config, metadata.dxl
    SharedElements/Subforms/
    SharedElements/Fields/
    SharedElements/Columns/
    SharedElements/Outlines/
    SharedElements/Navigators/
    Code/Agents/                  Nightly.dxl, metadata.dxl
    Code/ScriptLibraries/         Utils.lss, client.js, server.jss, metadata.dxl
    Code/Actions/
    Code/DatabaseScript/
    Code/WebServices/
    Resources/Files/
    Resources/Images/
    Resources/StyleSheets/        site.css, metadata.dxl
    Resources/Themes/
    Resources/Applets/
    AppProperties/                Icon.dxl, About Database.dxl, Using Database.dxl, metadata.dxl
    Other/
```

## Element files and metadata.dxl

Element files hold only content. Everything else about an element goes into the `metadata.dxl`
of its directory: one file per directory, with one `<element file='...'>` entry per element. An
entry holds
- the root element of the element's DXL with its attributes (name, alias, comment, flags, ...),
- its note info (UNID and creation time),
- the items that are not content (for example `$$ScriptName` or `OriginalModTime` on a form, or
  every item of a script library apart from its source), and
- for LotusScript libraries, the hints that restore Designer's section markers (see below).

A form file therefore starts with `<form>` and holds the form's events, actions and body. Its
name, alias and UNID are in `Forms/metadata.dxl`:

```xml
<element file='Contact.dxl'>
<form name='Contact' alias='contact' publicaccess='false'>
<noteinfo unid='BD845795947455B4C1258ECF00534709'>...</noteinfo><item name='$$ScriptName' ...>...</item></form>
</element>
```

Attributes written on the root element of an element file (`<form name='Other'>`) override
those in its entry.

**LotusScript as Designer shows it.** Designer stores a LotusScript library with a
`'++LotusScript Development Environment:...` marker line before each section, a generated
`(Forward)` section of `Declare` statements, and a NUL terminator. The `.lss` file has none of
these: it is the code as Designer's editor shows it. Markers and forward declarations are
regenerated on import. The few marker details that cannot be derived from the code (the
section flags Designer chose, and where `(Options)` ends when it holds more than `Option` and
`Use` statements) are kept in the library's metadata entry as a `<markers>` element. A library
that was never saved by Designer has no markers and is stored as it is.

Splitting is exact: an element's file and its entry join back into the very text the export
produced, and the content hash covers that text. An element that cannot be split exactly is
reported as unreadable rather than stored differently.

## Representations

Each element is stored in one of three ways. The manifest records which.

| Representation | Used for | Files |
|---|---|---|
| `designer_dxl` | forms, subforms, pages, framesets, views, folders, navigators, outlines, shared fields, columns and actions, agents | One normalized Designer-format DXL file with the element's content: field definitions, formulas, LotusScript and JavaScript events as readable markup. |
| `source_with_metadata` | LotusScript, JavaScript and server JavaScript libraries, the database script, XPages, custom controls, XSP properties, style sheets, file resources, themes, Java resources | The source in its natural form (`.lss`, `.js`, `.jss`, `.xsp`, `.xsp-config`, `.css`, `.properties`, ...; binary files keep their own extension). |
| `raw_dxl` | everything else: image resources, the icon, About and Using documents, Java libraries, web services, ... | One raw-note DXL file with the element's items. |

File names are the element names with characters that Windows or POSIX reject (`<>:"/\|?*`,
control characters, trailing dots and spaces) and `%` written as `%XX`. Reserved device names
(`CON`, `NUL`, `COM1`, ...) get their first character encoded. When two elements of a type would
get the same file name (names are compared case-insensitively), the later one gets `~` and the
first 8 characters of its UNID before the extension. Names are assigned over the whole design,
in a fixed order, so they do not depend on which elements are exported. No element file is
called `metadata.dxl`: an element of that name gets the `~` suffix.

## Manifest

```json
{
  "format": "domino-mcp-source",
  "format_version": 1,
  "generator": "domino-mcp 0.1.0",
  "database": {
    "database_path": "apps/crm.nsf",
    "title": "CRM",
    "replica_id": "C1258ECF:0036BB2F",
    "inherits_template": "StdCRM"
  },
  "elements": [
    {
      "design_type": "script_library",
      "name": "Utils",
      "unid": "1FCAE4E38E5AE917852564D00067BA26",
      "representation": "source_with_metadata",
      "source_filename": "design/Code/ScriptLibraries/Utils.lss",
      "units": [
        { "unit": "source", "file": "design/Code/ScriptLibraries/Utils.lss", "language": "lotusscript", "encoding": "text", "line_ending": "lf" }
      ],
      "content_hash": "8909a398..."
    }
  ]
}
```

Notes on the fields:

- **`content_hash`** is the SHA-256 of the element's contents at export time (its files joined
  with its metadata entry), keyed by role (`dxl`, `metadata`, `source:<unit>`) rather than by
  file name.
- **`line_ending`** records the line endings the source had in the database, so that import
  restores them even if a Git client converted them.
- **`partial`** is set when only selective exports (`design_types` or `elements`) were made into
  the directory. It then does not list the whole design, and database elements it does not list
  are not reported as `only_in_database`.
- **`scope`** lists the design types the directory holds when a [project](projects.md) layout
  maps only some of them. Database elements of other types are not reported as
  `only_in_database`. It is omitted when every type is mapped.
- **No timestamps.** The manifest contains no export times.

## Deterministic output

An unchanged design exports to identical bytes, and files are written only when their bytes
change. Re-exporting an unchanged design therefore writes nothing. Normalization removes what
changes without a design change:

- root attributes `version`, `maintenanceversion` and `replicaid`;
- note info other than the UNID and creation time;
- `<updatedby>`, `<wassignedby>`, `<designchange>`, `<rundata>` and `<revisions>`;
- the items `$Revisions`, `$UpdatedBy`, `$Signature`, `$DesignerBuild`, `$AssistLastRun`,
  `$AssistDocCount` and `$AssistRunInfo`;
- compiled code (`$` items ending in `_O`, such as `$ScriptLib_O` and `$$FormScript_O`, and `$AssistAction_Ex`). The importer and
  the compiler regenerate it.

Two formatting quirks are normalized as well:

- **Whitespace inside tags.** The DXL exporter wraps long lines inside tags, and the wrap points
  move whenever the text before them changes length. Whitespace inside tags is collapsed to
  single spaces.
- **LotusScript trailing newlines.** The importer moves the trailing newline of a LotusScript
  event to the next event, so trailing newlines of events are dropped.

The icon, About and Using documents are the database's default notes of their class. Their
identity is their type, not their UNID (which differs between databases), so their note info is
left out entirely.

A full export also removes files that the previous manifest listed and that are no longer part
of the design (`prune`, default true). Files the manifest never listed are left alone.

## Status of an element

`application_diff` and the import tools compare three hashes: the files now, the database now
(exported and normalized the same way), and the `content_hash` recorded at export.

| Status | Meaning |
|---|---|
| `unchanged` | Files and database match. |
| `modified_in_files` | The files changed since the export; the database did not. |
| `modified_in_database` | The database changed since the export; the files did not. |
| `conflict` | Both changed, differently (or a file could not be read). |
| `only_in_files` | The element is not in the database. |
| `only_in_database` | The element is not in the manifest (not reported for partial exports). |
| `deleted_in_files` | The manifest lists the element, its files were removed, and the database did not change. |
| `deleted_in_database` | Project sync only: the element was in sync with this database before and is gone from it, and the files did not change. |

Elements are matched by UNID. The icon, About and Using documents are matched by type.

## Import rules

`application_import_source`:

- **Creates and updates.** It creates `only_in_files` elements and updates `modified_in_files`
  elements.
- **Skips database changes.** It skips `modified_in_database` and `conflict` elements unless
  `force=true`, which overwrites the database's changes.
- **Never deletes.** `only_in_database` and `deleted_in_files` elements are only counted.
  (Project sync can propagate deletions; see [projects.md](projects.md).)
- **DXL files** go through the native DXL importer, with documents, ACL and database properties
  ignored. Each element lands on exactly its UNID, whether it is updated or created, including in
  a new database. For Designer DXL, items the format cannot carry (field placeholders, `$ACTIONS`,
  `$Fonts`) are kept from the previous version when an element is updated.
- **Source files** (`source_with_metadata`) are written into their native items. Text gets its
  recorded line endings. The metadata entry is imported first only when it changed or the element
  is new. LotusScript is compiled (`compile_lotusscript`, default true). A library that does not
  compile is saved anyway, so the database holds the files' source, and the compile errors are
  reported.
- **Snapshots** are taken of elements before they are replaced (`snapshot`, default
  `snapshots.enabled`).
- **Verification.** Every imported element is exported again and compared with the files.
  `verified: false` means the importer normalized part of it. Typical examples are rich-text
  paragraph definitions renumbered, default attributes added or dropped, and item-name case. The
  database now holds the importer's form of the element: re-export to record it in the files,
  after which the element is `unchanged`.
- **Signatures.** Imported elements are unsigned, because DXL import does not keep signatures.
  Sign them with `design_sign` where they must run with signer rights. Nothing is signed
  automatically.
- **Outcome unknown.** If a write's outcome is unknown, the import stops, and the remaining
  elements are reported as `not_attempted`.

`application_import_preview` is the same comparison without writing. It adds validation of the
files (manifest format version, well-formed DXL, UTF-8 text) and, with `include_diffs`, the unified
diffs of each change. Both tools warn when the files come from another replica.

## What round-trips

Verified on Notes 14.5.1 with the discussion template (915 design elements) imported into a new,
empty database:

- 888 elements export byte-identically after the import. This covers every script library,
  resource, XPage, custom control, theme and XSP property bundle, and most forms, views and agents.
- 27 forms, subforms, pages and views come back with rich-text details normalized by the native
  importer (see above).
- Elements that share a name (for example three `WEB-INF/classes/.../Activator.class` file
  resources) are all kept, each on its own UNID.

## Typical workflow

1. `application_export_source` into a working copy, then commit.
2. Edit `.lss`, `.css`, `.xsp` or `.dxl` files, or pull other people's changes.
3. `application_import_preview` (with `include_diffs`) to see what would change and what would be
   skipped.
4. `application_import_source`, then `design_sign` the elements that need signer rights.
5. `application_export_source` again and commit, so the files record exactly what the database
   holds.

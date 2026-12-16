# Projects and sync

A project lets you keep a Notes/Domino application's design in Git (or any version control
system) and sync it with a database. Edit forms, views, LotusScript, JavaScript and resources as
files, commit and review them like other code, and push them to a database, or pull changes made
in Domino Designer back into the files.

A project is a directory with a `domino-project.toml`. That file names the database, says which
directory holds which design types, and sets how syncing works. The files use the
[source-control format](source-control.md): normalized DXL for forms, views and agents, and plain
source files (`.lss`, `.js`, `.css`, `.xsp`, ...) for code and resources. Element files hold only
content; names, aliases, UNIDs and other metadata are in one `metadata.dxl` per directory, and
LotusScript reads as it does in Designer.

domino-mcp never runs Git. It reads and writes files; you commit them.

## Quick start

```sh
cd my-app                                   # a Git working copy, or an empty directory
domino-mcp project init --database apps/crm.nsf
git add . && git commit -m "Design of crm.nsf"
```

`project init` writes `domino-project.toml`, exports the database's design into `src/`, and adds
a `.gitattributes`. You get:

```text
my-app/
  domino-project.toml       the project file: commit it
  domino-manifest.json      element identities and content hashes: commit it
  .gitattributes            stops Git from converting line endings: commit it
  .domino/                  local sync state: ignores itself, never commit it
  src/
    Forms/Contact.dxl                         the form's content: <form> events, actions, body </form>
    Forms/metadata.dxl                        names, aliases, UNIDs, ... of the forms
    Views/Contacts.dxl
    Views/metadata.dxl
    Code/ScriptLibraries/ContactUtils.lss     the library as Designer shows it
    Code/ScriptLibraries/metadata.dxl
    Resources/StyleSheets/site.css
    ...
```

Then work as usual:

```sh
domino-mcp project status        # what differs, and what a sync would do
domino-mcp project sync          # push file changes to the database
domino-mcp project sync --watch  # keep pushing as you save
```

The same is available to MCP clients as the `project_init`, `project_status` and `project_sync`
tools, so an AI assistant can edit the files and sync them.

## The layout: directories and design types

`[layout.directories]` maps directories (below `source.root`) to design types. `project init`
writes the full default layout so you can see and change it:

```toml
[layout]
preset = "none"        # only the directories below are synced
exclude = []

[layout.directories]
"Forms" = "form"
"Views" = "view"
"Code/ScriptLibraries" = ["script_library", "javascript_library", "server_javascript_library", "java_library"]
"Resources/Files" = "file_resource"
"Resources/StyleSheets" = "stylesheet"
# ...
```

- A directory can hold several design types. A design type can be in one directory only.
- Design types that are not mapped, or are listed in `exclude`, are not synced. They are not
  reported as missing from the files.
- With `preset = "designer"`, every type starts in its default directory, and
  `[layout.directories]` only lists the ones you want somewhere else.
- **Changing the layout moves files.** Edit a directory name and run `project sync`: the
  elements' files are moved and the manifest is updated. For example, to keep all user interface
  elements together:

  ```toml
  "UI/Forms" = "form"
  "UI/Views" = ["view", "folder"]
  ```

The [project file reference](reference/project-file.md) lists every directory of the default
layout and every setting.

## Adding new elements as files

Drop a file into a layout directory and the next push creates the element:

| File | Becomes |
|---|---|
| `.dxl` holding the content of one element (`<form>...</form>`, `<view>...</view>`, ...) | that element, named after the file (or the root element's `name` attribute) |
| `.dxl` that is a whole DXL document (from Designer or another export) | that element. If it names a UNID the database does not use, the element keeps that UNID. |
| `.lss` in a directory holding `script_library` | a LotusScript library named after the file, compiled |
| `.js` / `.jss` in a directory holding JavaScript libraries | a client / server JavaScript library |
| `.css` | a style sheet (or a file resource where there are no style sheets) |
| `.xsp` (+ optional `.xsp-config`) | an XPage or custom control |
| `.png`, `.gif`, `.jpg` | an image resource (or a file resource) |
| any other file in a `file_resource` directory | a file resource |

Element names come from the file name (`%XX` sequences are decoded, so `Main%2FTopic.dxl`
becomes `Main/Topic`), or from the `name` attribute of a DXL file. After creating the element,
sync exports it again; when the layout names its file differently (a DXL file named
`invoice.dxl` for form `Invoice`), the original file is replaced by the exported one. Files the
sync cannot use (for example a `.txt` in `Forms`) are listed as `ignored_files`. Only files
directly inside a layout directory are considered, not files in subdirectories.

If the database already has an element with the same name that the manifest does not list, the
new file is skipped: pull first, or rename the file.

## Renaming and deleting

**Renaming a file renames the element.** Rename `Forms/Contact.dxl` to `Forms/Person.dxl` (in
your editor, or with `git mv`) and sync: form `Contact` becomes `Person`. It keeps its UNID, so
links, replication and other databases' copies keep working, and its metadata entry moves with
it. The new name follows the old one's convention: a library `util.js` whose file was `util.js`
becomes `helpers.js`, a library `util` stored as `util.js` becomes `helpers`.

When the renamed file's content is unchanged, sync renames without asking. When the file was
also edited, a new file and a removed one could be a rename or a deletion plus a new element, so
sync asks, with the candidates most similar first:

```text
? Views/People.dxl is new. Was an element renamed?
❯ ~ rename   'Contacts' → Views/People.dxl  (Views/Contacts.dxl, 83% similar)
  + create   a new element from Views/People.dxl
    skip     decide later
```

Choose with the arrow keys and Enter. Choosing create leaves the old element without files, so
you are then asked whether to delete or restore it.

**Deleting a file asks too.** Without `delete = true`, a removed file is not deleted from the
database silently:

```text
? The file of script_library 'Fresh' was removed (Code/ScriptLibraries/Fresh.lss).
❯ × delete   remove script_library 'Fresh' from the database
  ↺ restore  write Code/ScriptLibraries/Fresh.lss again from the database
    skip     decide later
```

An element deleted in the database (pull) is asked about the same way: remove its files, or
re-create it from them.

The command line asks in a terminal. Elsewhere (`--no-input`, scripts, CI, MCP clients) the
elements are skipped and the result lists them as `questions`. Answer them in the next sync:

| Command line | `project_sync` decision |
|---|---|
| `--rename "Views/Contacts.dxl=Views/People.dxl"` | `{"decision": "rename", "from": "Views/Contacts.dxl", "to": "Views/People.dxl"}` |
| `--new "Views/People.dxl"` | `{"decision": "create", "file": "Views/People.dxl"}` |
| `--delete-file "Code/ScriptLibraries/Fresh.lss"` | `{"decision": "delete", "file": "Code/ScriptLibraries/Fresh.lss"}` |
| `--restore "Code/ScriptLibraries/Fresh.lss"` | `{"decision": "restore", "file": "Code/ScriptLibraries/Fresh.lss"}` |

Files are relative to the source root. `delete = true` (or `--delete`) still deletes removed
elements without asking.

## How sync decides

Each element is compared three ways: the files now, the database now, and the hash the element
had when it was last in sync with **this** database. That last hash is the per-database sync
state in `.domino/sync-state.json`. It is local, because the same files can be synced with
several databases (your own copy, a test server, production), each with its own history. When a
database has no state yet, the hashes in the committed manifest are used.

| Status | Meaning | push | pull | both |
|---|---|---|---|---|
| `modified_in_files` | changed in the files only | import | skip ¹ | import |
| `only_in_files` | in the manifest, not in the database | create | skip | create |
| `new_file` | a file the manifest does not list | create | skip | create |
| `deleted_in_files` | files removed, database unchanged | delete ² | skip ¹ | delete ² |
| `renamed` | files removed, and a new file is the same element | rename | skip | rename |
| `modified_in_database` | changed in the database only | skip ³ | export | export |
| `only_in_database` | in the database, not in the files | skip | export | export |
| `deleted_in_database` | synced before, now gone from the database | skip ³ | remove files ² | remove files ² |
| `conflict` | changed on both sides | by `conflicts` | by `conflicts` | by `conflicts` |

1. With `conflicts = "database"` the database's version is written over the files.
2. Only with `delete = true`, or when you answer `delete` (see
   [Renaming and deleting](#renaming-and-deleting)). Otherwise the element is skipped and asked
   about.
3. With `conflicts = "files"` the files are imported over the database's version.

`conflicts` is `skip` (report it, the default), `files` (the files win) or `database` (the
database wins). Push never deletes elements that were never in the files (`only_in_database`).

After importing, sync exports the imported elements again, so the files and the manifest record
exactly what the database holds. Usually nothing changes. For some forms and views the native
DXL importer normalizes rich text (`verified: false`), and the files are rewritten in that form,
which is stable from then on.

Other details:

- **Order.** Script libraries are imported first, each after the libraries it `Use`s, then
  shared fields, subforms and actions, then the rest, so that code that `Use`s a library
  compiles.
- **Snapshots.** Elements are snapshotted before they are replaced or deleted
  (`sync.snapshot`, default `snapshots.enabled`), and `design_restore` brings them back.
- **Signing.** DXL import does not keep signatures. Set `sync.sign = true` to sign imported
  elements with your Notes ID (needs the `signing` feature), or use `design_sign`.
- **Feature switch.** `project_sync` needs `features.design_writes`. `project_status` is
  read-only.
- **Unknown outcome.** If a write's outcome is unknown (a dropped server connection), the sync
  stops and reports the rest as `not_attempted`.

## Large and remote databases

- **The first export fetches every element once.** Over a network that costs a round trip or
  two per element: about 0.2 s each to a typical server, so a design with thousands of agents
  takes minutes. The command line logs progress every few seconds with an estimate of the time
  left. To keep some types out of Git, list them in `layout.exclude` (or leave them out of
  `[layout.directories]`) before the first sync: run `project init --no-export`, edit the
  layout, then `project sync --direction pull`.
- **Later comparisons are fast.** The design is listed in one request, and the sync state
  records each element's revision. An element whose revision and files are both unchanged since
  the last sync is not exported again; only elements that changed on either side are. A status
  check of a 7,800-element remote design takes seconds.
- Revisions recorded by another domino-mcp version are not trusted (its export may differ), so
  the first sync after an upgrade compares every element in full once.

## Watch mode

```sh
domino-mcp project sync --watch
```

Syncs once, then scans the layout directories every `watch.interval_ms` (default 1000 ms). When
files change and have been quiet for `watch.debounce_ms` (default 500 ms), it syncs just the
changed files and new files. A change to `domino-project.toml` reloads it; a change to the
manifest (for example after `git pull` or switching branches) triggers a full sync.

With direction `pull` or `both`, it also checks the database's design modification time every
`watch.database_poll_seconds` (default 10) and syncs when the design changed, so edits made in
Domino Designer land in the files. Stop with Ctrl-C.

## Working with Git

- **Commit** `domino-project.toml`, `domino-manifest.json`, `.gitattributes` and the source root.
  `.domino/` holds a `.gitignore` of its own.
- **Line endings.** Files are compared byte for byte. The `.gitattributes` that `project init`
  writes (`-text` for the source root and the manifest) stops Git from converting line endings.
  Keep it, or the first checkout on another machine shows every file as changed. The manifest
  records each source's original line endings, and import restores them.
- **Your own database.** Each developer can sync the same files with their own copy of the
  application: set `DOMINO_PROJECT_DATABASE` to override `database.path`. A sync into a new,
  empty database creates every element with the same UNID as in the files, so all copies share
  element identities. The manifest keeps the database it was first written for, so syncing with
  your own copy does not change it.
- **After `git pull` or a branch switch,** run `project sync` (or keep `--watch` running) to
  bring the database up to date. Files that others renamed rename your elements. Files that
  others deleted are deleted from your database when you answer `delete` (or with `--delete`).
- **Reviewing changes.** Forms and views are normalized DXL, so diffs are readable and stable:
  volatile data (modification times, signatures, compiled code) is left out, and metadata
  changes (a new alias, a changed flag) show up in `metadata.dxl`, apart from content changes.
- **Hooks.** To sync after every checkout or merge, add a Git hook, for example
  `.git/hooks/post-merge`:

  ```sh
  #!/bin/sh
  domino-mcp project sync
  ```

## Command reference

```text
domino-mcp project init [DIR] --database <PATH> [--name N] [--source-root src] [--overwrite] [--no-export] [--json]
domino-mcp project status [--project P] [--direction D] [--conflicts C] [--diffs] [--json]
domino-mcp project sync   [--project P] [--direction D] [--conflicts C] [--delete|--no-delete] [--dry-run] [--watch]
                          [--rename OLD=NEW] [--new FILE] [--delete-file FILE] [--restore FILE] [--no-input] [--json]
```

`--project` takes the project file or its directory (default: the current directory). The
[command line reference](reference/cli.md) has the full help, and the
[tool reference](mcp-tools.md#projects-and-sync) the MCP tools' parameters.

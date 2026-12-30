# Installation

## Requirements

- **A 64-bit HCL Notes client or Domino server, 12.0.2 or later**, installed and set up on the
  same machine: a notes.ini, a data directory and a Notes ID that opens without a dialog (see
  [Authentication](#authentication)). domino-mcp uses this installation's runtime library,
  identity and connection settings. It does not include or install any HCL component.
- **Windows x64 or Linux x64.** Linux has not been verified against a complete Domino
  installation yet; see [compatibility.md](compatibility.md).
- **To build from source:** Rust 1.85 or later (on Windows with the MSVC toolchain,
  `x86_64-pc-windows-msvc`). The bindings to the C API are committed, so a build needs neither
  the C API Toolkit nor LLVM. Both are needed only to regenerate the bindings (see
  [third_party/README.md](https://github.com/NexelOfficial/domino-mcp/blob/master/third_party/README.md)).

## Install a release

In PowerShell (Windows PowerShell 5.1 or PowerShell 7):

```powershell
irm https://nexelofficial.github.io/domino-mcp/install.ps1 | iex
```

The script downloads the latest release from GitHub, checks its SHA-256 checksum, installs
`domino-mcp.exe` to `%LOCALAPPDATA%\Programs\domino-mcp`, adds that directory to the user
`PATH` and runs `doctor`. Options (`-Version`, `-InstallDir`, `-NoPath`, `-AddToClaude`,
`-SkipDoctor`, and `-ArchivePath` to install a downloaded zip offline) are described on the
[home page](index.md#install). Read the script first if you like: it is
[docs/install.ps1](https://github.com/NexelOfficial/domino-mcp/blob/master/docs/install.ps1).

On Linux, with the same steps (see [Linux](#linux) for the setup it needs):

```sh
curl -fsSL https://nexelofficial.github.io/domino-mcp/install.sh | sh
```

## Linux

HCL has no Notes client for Linux, so domino-mcp uses the libraries of a Domino server
installation. The server itself does not have to be configured or running. You need:

1. **The Domino server program files**, installed with HCL's installer. The default directory is
   `/opt/hcl/domino/notes/latest/linux`; set `[domino] install_dir` for another one.
2. **A data directory and a notes.ini** that belong to the user who runs domino-mcp, and not to a
   running Domino server. For example `/var/lib/domino-mcp/notes.ini`:

    ```ini
    [Notes]
    Directory=/var/lib/domino-mcp
    KeyFilename=user.id
    KitType=1
    TCPIP=TCP, 0, 15, 0
    Ports=TCPIP
    ```

3. **A Notes ID** in that data directory. When it has a password, put the password in a file that
   only this user can read, and point `password_file` at it.
4. **Server names that resolve.** Without connection documents the runtime finds `Apps01/Acme` by
   the host name `Apps01`; add it to `/etc/hosts` when DNS does not know it. Port 1352 must be
   reachable.

```toml
# ~/.config/domino-mcp/config.toml
[domino]
notes_ini = "/var/lib/domino-mcp/notes.ini"
password_file = "/var/lib/domino-mcp/id-password"
```

domino-mcp sets `LD_LIBRARY_PATH`, `PATH` and `Notes_ExecDirectory` for the runtime by itself.

## Build

```sh
cargo build --release
```

The binary is `target/release/domino-mcp` (`.exe` on Windows). Copy it wherever you like. It finds the Notes
installation by itself and does not need to sit in the Notes program directory.

Run the unit tests with `cargo test`. They need no Notes runtime.

## Check the setup

```sh
domino-mcp doctor
```

`doctor` changes nothing. It reports:

1. which runtime library was found, and why it was chosen;
2. the library's architecture and version (minimum 12.0.2);
3. the notes.ini and data directory in use;
4. whether the runtime initializes;
5. the identity it runs as;
6. which required and optional C API functions the runtime exports.

Every line is `ok`, `info`, `warn` or `fail`, and the exit code is non-zero when any check fails.
`--json` prints the same report as JSON.

Further checks without an MCP client:

```sh
domino-mcp version
domino-mcp tools                 # tool names, effects and feature switches
domino-mcp capabilities          # runtime capabilities and the design capability matrix
domino-mcp call database_get_info -a '{"database_path": "names.nsf"}'
```

`call` runs one tool exactly as an MCP client would and prints the response envelope. It is the
easiest way to try a tool, and to find out whether an operation makes the runtime ask for a
password.

## Connect an MCP client

The server speaks MCP over STDIO. Start it as `domino-mcp` or `domino-mcp serve`, with `--config`
when you use a configuration file outside the default location. Ready-made snippets are in
[examples/](https://github.com/NexelOfficial/domino-mcp/tree/master/examples/).

**Claude Code**

```sh
claude mcp add domino -- "C:\Tools\domino-mcp\domino-mcp.exe" serve
```

**Claude Desktop** (`claude_desktop_config.json`)

```json
{
  "mcpServers": {
    "domino": {
      "command": "C:\\Tools\\domino-mcp\\domino-mcp.exe",
      "args": ["serve"]
    }
  }
}
```

**VS Code** (`.vscode/mcp.json`)

```json
{
  "servers": {
    "domino": {
      "type": "stdio",
      "command": "C:\\Tools\\domino-mcp\\domino-mcp.exe",
      "args": ["serve"]
    }
  }
}
```

The client starts one server process per session. That process loads the Notes runtime once and
closes every open database on exit.

## Authentication

domino-mcp has no login of its own. It runs as the identity the Notes installation is set up for,
and the C API enforces that identity's rights: ACLs, reader fields, the execution control list,
server access. domino-mcp uses only the ID named in notes.ini and never builds names lists to
raise privileges.

Opening local databases normally needs no password. Signing and server sessions need the ID's
private key:

- If the Notes client shares its password with other Notes programs (a Notes security setting),
  no prompt appears.
- Otherwise the runtime may ask for the password. An MCP client cannot show or answer that
  prompt.
- On a machine where nobody can answer a prompt, `[domino] password_file` names a file with the
  password on its first line. domino-mcp then opens the ID with it at startup. The password is
  not logged or returned by any tool. On Linux the file must be closed to other users.

Check once from a terminal with an operation on a server, or by signing an element in a scratch
database of your own:

```sh
domino-mcp call database_get_info -a '{"database_path": "YourServer/YourOrg!!names.nsf"}'
domino-mcp call design_sign -a '{"database_path": "C:/scratch/test.nsf", "design_types": ["agent"]}'
```

If a password prompt appears in the terminal, an MCP client would stall at the same point. In that case,
turn on the Notes security setting that shares the password with Notes-based programs.

A refused or aborted password is reported as `AUTHENTICATION_REQUIRED`.

## Remote databases

Address a database on a server as `server!!path`, for example
`Apps01/Acme!!sales\orders.nsf`. The path is relative to the server's data directory. The
connection goes through the runtime's own NRPC stack, with the installation's location, connection
documents and ports. Server ACLs, the server's "Access server" lists and database ACLs apply as
they would in the Notes client.

## Configuration

No configuration file is needed on a working Notes installation. To change defaults, copy
[config.example.toml](https://github.com/NexelOfficial/domino-mcp/blob/master/config.example.toml) to one of these locations, checked in this order:

1. the file given with `--config <file>`;
2. the file named by `DOMINO_MCP_CONFIG`;
3. `%APPDATA%\domino-mcp\config.toml` (Windows) or `~/.config/domino-mcp/config.toml` (Linux).

Unknown keys are errors, so typos do not go unnoticed. Settings by section:

### `[domino]`

| Key | Default | Meaning |
|---|---|---|
| `install_dir` | discovered | Directory containing `nnotes.dll` / `libnotes.so`. Without it the runtime is searched for in absolute `PATH` entries, the installation registry keys and the default directories, never in the working directory. |
| `notes_ini` | the installation's | Use another existing, fully set-up notes.ini. It is passed to `NotesInitExtended` and is not modified. |
| `init_args` | `[]` | Extra `NotesInitExtended` arguments. |
| `password_file` | none | File whose first line is the password of the Notes ID, for machines where nobody can answer a prompt. |

### `[cache]`

| Key | Default | Meaning |
|---|---|---|
| `idle_timeout_seconds` | `300` | Close a database handle after this many seconds without use. A handle in use is never closed. |
| `max_open_databases` | `32` | Upper bound on open handles. When it is reached, the least recently used idle handle is closed. |

### `[mcp]`

| Key | Default | Meaning |
|---|---|---|
| `max_response_bytes` | `4194304` | Larger responses fail with `RESPONSE_TOO_LARGE`. Use the tools' limits, paging or `output_path` options for large data. |

### `[features]`

Each switch enables a group of tools. A disabled tool still appears in the tool list and answers
`FEATURE_DISABLED`, naming the switch.

| Key | Default | Tools |
|---|---|---|
| `document_writes` | `true` | Document create, update, delete, items, attachments, folder changes |
| `design_writes` | `true` | Design import, create, update, delete, rename, copy, restore, source and structure edits, agent compile/enable/disable, source import |
| `database_creation` | `true` | `database_create`, `database_create_from_template`, `database_copy` |
| `database_deletion` | `true` | `database_delete` |
| `acl_changes` | `true` | ACL entries, roles, uniform access |
| `signing` | `true` | `design_sign`, and `sign: true` on `agent_enable` / `agent_disable`. Nothing is signed unless one of these is called. |
| `agent_execution` | `false` | `agent_run`. Agents can change data, send mail and call external systems. |
| `raw_design_writes` | `false` | `document_set_item` and `document_remove_item` on a design note's NoteID or UNID. Also needs `design_writes`. The element is snapshotted first, and nothing is validated, compiled or re-signed. Other document tools never change design notes. |

Native security applies whatever the switches say: a switch can take a permission away, never
grant one.

### `[query]`

| Key | Default | Meaning |
|---|---|---|
| `default_limit` / `max_limit` | `100` / `1000` | Result count when a search does not set `limit`, and the largest `limit` accepted |
| `default_timeout_ms` | `10000` | Time limit for formula searches and DQL queries that do not set `timeout_ms` |
| `max_docs_scanned` / `max_entries_scanned` | `500000` / `200000` | DQL scan limits |

### `[snapshots]`

| Key | Default | Meaning |
|---|---|---|
| `enabled` | `true` | Snapshot design elements before they are replaced or deleted. A write's `snapshot` argument overrides this per call. |
| `directory` | `%LOCALAPPDATA%\domino-mcp\snapshots` (Windows), `$XDG_STATE_HOME/domino-mcp/snapshots` (Linux) | Where snapshots are kept. `design_list_snapshots` and `design_restore` use them. |

### `[logging]`

| Key | Default | Meaning |
|---|---|---|
| `level` | `info` | `error`, `warn`, `info`, `debug` or `trace`. `--log-level` overrides it. |
| `format` | `text` | `text` or `json`. |
| `file` | stderr | Log file. stdout is never used for logs: it carries only MCP messages. |

Logs never contain document contents, passwords or ID material.

### `[policy]`

Optional allow, deny and read-only lists of database paths. Patterns use `*` and `?`, are
case-insensitive and are matched against `server!!path` (server name abbreviated, lower case) or
the local path, with `/` as separator.

```toml
[policy]
allow = ["apps01/acme!!sales/*", "c:/scratch/*"]
deny = ["*names.nsf", "*admin4.nsf", "*log.nsf"]
read_only = ["apps01/acme!!sales/archive/*"]
```

The rules are checked in this order:

1. `deny` wins over everything.
2. A non-empty `allow` refuses every database it does not match.
3. `read_only` refuses writes.

Each refusal gives `ACCESS_DENIED`.

### `[filesystem]`

| Key | Default | Meaning |
|---|---|---|
| `allowed_dirs` | `[]` (no limit) | When set, every local file the server reads or writes must be inside one of these directories. That covers attachment extraction and upload, DXL files, resource content and source export and import. Paths must be absolute. |

### `[safety]`

| Key | Default | Meaning |
|---|---|---|
| `confirm_destructive` | `false` | Require `"confirm": true` on `database_delete`. |

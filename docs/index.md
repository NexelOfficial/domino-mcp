# domino-mcp

A [Model Context Protocol](https://modelcontextprotocol.io) server and command-line tool for HCL
Notes and Domino, written in Rust on the HCL Domino C API. MCP clients (Claude Code, Claude
Desktop, VS Code, ...) use it to work with local and remote Notes databases: documents, views,
search, access control and the application design, including source code. On the command line it
keeps a Notes application's design in Git.

## Install

On Windows x64 with a 64-bit Notes client or Domino server installed, run in PowerShell:

```powershell
irm https://nexelofficial.github.io/domino-mcp/install.ps1 | iex
```

This downloads the latest release, checks its SHA-256, installs `domino-mcp.exe` to
`%LOCALAPPDATA%\Programs\domino-mcp`, adds it to your user `PATH` and runs `domino-mcp doctor`.
To pass options, run the script as a script block:

```powershell
& ([scriptblock]::Create((irm https://nexelofficial.github.io/domino-mcp/install.ps1))) -Version v0.1.0 -AddToClaude
```

| Option | Effect |
|---|---|
| `-Version <tag>` | Install this release instead of the latest. |
| `-InstallDir <dir>` | Install somewhere else. |
| `-NoPath` | Do not change the user `PATH`. |
| `-AddToClaude` | Register the server with Claude Code (`claude mcp add domino`). |
| `-SkipDoctor` | Do not run `domino-mcp doctor` afterwards. |
| `-ArchivePath <zip>` | Install from a release zip already on this machine (offline). |

On Linux x64 with a Domino server installed:

```sh
curl -fsSL https://nexelofficial.github.io/domino-mcp/install.sh | sh
```

This does the same, and installs to `/usr/local/bin` as root or `~/.local/bin` otherwise. Pass
options after `sh -s --`, for example `| sh -s -- --version v0.2.1 --add-to-claude`. They are
`--version`, `--install-dir`, `--no-path`, `--add-to-claude`, `--skip-doctor` and
`--archive <tar.gz>`. A Linux machine needs [some setup](installation.md#linux) first.

[Installation](installation.md) covers building from source, MCP client setup, authentication
and configuration.

## What it does

- **Native only.** It runs inside the Notes client or Domino server already installed on the
  machine and calls the C API directly: no REST service, DIIOP, Java bridge or Domino Designer.
- **Your identity.** It uses the installation's notes.ini, user ID and connection documents. The
  native security model decides what you may do.
- **Design as files.** [Projects](projects.md) keep forms, views, agents, LotusScript, JavaScript
  and resources as readable files and sync them with a database, one way or both ways, once or
  continuously.

```sh
domino-mcp project init --database apps/crm.nsf   # export the design into ./src
domino-mcp project sync --watch                   # push changes to the database as you save
```

## Documentation

| Page | Contents |
|---|---|
| [Installation](installation.md) | Requirements, build, `doctor`, MCP client setup, configuration |
| [Projects and sync](projects.md) | Keeping a design in Git: layout, sync directions, conflicts, watch mode |
| [Source export and import](source-control.md) | File format, manifest, normalization, import rules |
| [Design elements](design-elements.md) | Design types, representations, compilation, signing, capability matrix |
| [MCP tools](mcp-tools.md) | Every tool and parameter (generated) |
| [Command line](reference/cli.md) | Every command (generated) |
| [Project file](reference/project-file.md) | Every `domino-project.toml` setting and the default layout (generated) |
| [Architecture](architecture.md) | Crates, runtime loading, worker thread, responses, error codes |
| [C API mapping](api-mapping.md) | Which C API functions each tool uses |
| [Compatibility](compatibility.md) | Platforms, versions, what has been verified |

# Examples

## MCP clients

- [clients/claude-desktop.json](clients/claude-desktop.json): entry for Claude Desktop's
  `claude_desktop_config.json`.
- [clients/vscode-mcp.json](clients/vscode-mcp.json): `.vscode/mcp.json` for VS Code, with an
  explicit configuration file.
- Claude Code:

  ```sh
  claude mcp add domino -- "C:\Tools\domino-mcp\domino-mcp.exe" serve
  ```

Adjust the paths to where you put `domino-mcp.exe`.

## Tool calls without an MCP client

The files in [calls/](calls/) are argument files for `domino-mcp call`, which runs one tool and
prints the same JSON envelope an MCP client receives:

```sh
domino-mcp call database_get_info -i examples/calls/database-info.json
domino-mcp call dql_query -i examples/calls/dql-query.json
domino-mcp call design_import_dxl -i examples/calls/import-fixtures-dry-run.json
domino-mcp call design_update_source -i examples/calls/update-source-dry-run.json
domino-mcp call application_export_source -i examples/calls/export-source.json
domino-mcp call application_import_preview -i examples/calls/import-preview.json
```

Replace the database paths with your own. The write examples use `dry_run` or are previews, so
they change nothing. Remove `dry_run` only on a database you mean to change. The DXL in
[fixtures/dxl](../fixtures/dxl) makes a small contact application to try things on in a scratch
database.

Export and import directories must be absolute paths, and must be inside
`[filesystem].allowed_dirs` when that is set.

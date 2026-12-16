# Regenerates docs/mcp-tools.md from the tool registry. Needs no Notes runtime.
$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..')
cargo build -q -p domino-cli
$doc = & target/debug/domino-mcp tools --markdown
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
[System.IO.File]::WriteAllText((Join-Path (Get-Location) 'docs/mcp-tools.md'), (($doc -join "`n") + "`n"))

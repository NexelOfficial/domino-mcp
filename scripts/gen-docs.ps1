# Regenerates the generated documentation pages (docs/mcp-tools.md, docs/reference/) from the
# code. Needs no Notes runtime.
$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..')
cargo run --quiet -p domino-cli -- docs --out docs
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

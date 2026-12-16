# Runs the end-to-end test against the local Notes/Domino runtime.
# It creates its own scratch database in a new temp directory and deletes it afterwards.
$ErrorActionPreference = 'Stop'
Set-Location (Join-Path $PSScriptRoot '..')
$env:DOMINO_MCP_LIVE_TESTS = '1'
try {
    cargo test -p domino-cli --test live -- --nocapture
    exit $LASTEXITCODE
} finally {
    Remove-Item Env:DOMINO_MCP_LIVE_TESTS
}

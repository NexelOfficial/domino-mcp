#!/bin/sh
# Regenerates docs/mcp-tools.md from the tool registry. Needs no Notes runtime.
set -e
cd "$(dirname "$0")/.."
cargo build -q -p domino-cli
target/debug/domino-mcp tools --markdown > docs/mcp-tools.md

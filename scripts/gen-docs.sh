#!/bin/sh
# Regenerates the generated documentation pages (docs/mcp-tools.md, docs/reference/) from the
# code. Needs no Notes runtime.
set -e
cd "$(dirname "$0")/.."
cargo run --quiet -p domino-cli -- docs --out docs

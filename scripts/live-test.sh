#!/bin/sh
# Runs the end-to-end test against the local Notes/Domino runtime.
# It creates its own scratch database in a new temp directory and deletes it afterwards.
set -e
cd "$(dirname "$0")/.."
DOMINO_MCP_LIVE_TESTS=1 exec cargo test -p domino-cli --test live -- --nocapture

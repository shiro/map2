#!/usr/bin/env bash
# Regenerates docs/src/data/keys.json (the "valid keys" table in the docs) from the Rust key
# definitions. Run it whenever key names or aliases change.
set -euo pipefail
cd "$(dirname "$0")/.."
MAP2_KEY_TABLE_JSON="$PWD/docs/src/data/keys.json" \
    cargo test --no-default-features --lib key_table_json_dump -- --ignored --quiet
echo "wrote docs/src/data/keys.json"

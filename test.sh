#!/usr/bin/env bash
# Official test entry point (run inside `nix-shell`, or with a Rust toolchain + python3 >= 3.10 on PATH):
#   1. Rust unit tests (no Python extension-module linking: --no-default-features)
#   2. builds the extension and runs the pytest suite (tests/python) against it, using map2.testing's memory
#      backends: no devices are opened, no uinput devices are created.
#
# Extra arguments are passed to pytest, e.g. `./test.sh -k chord -x`.
#
# Environment:
#   CARGO_TARGET_DIR   cargo target dir (default: target)
#   MAP2_TEST_VENV     virtualenv with pytest (default: $CARGO_TARGET_DIR/test-venv; created on first run)
#   PYTHON             interpreter used to create the venv (default: python3; must be the one pyo3 builds for)
#   MAP2_SKIP_RUST=1   skip step 1
#
# Real-device smoke tests (`-m uinput`, tests/python/smoke) are not run here; CI runs them as root in a VM.
set -euo pipefail
cd "$(dirname "$0")"

TARGET=${CARGO_TARGET_DIR:-target}
VENV=${MAP2_TEST_VENV:-$TARGET/test-venv}
PY=${PYTHON:-python3}

if [ "${MAP2_SKIP_RUST:-0}" != 1 ]; then
    cargo test --no-default-features --lib
fi

cargo build --lib
# same layout as the wheel: python/map2/* + the extension as map2/map2.so
rm -rf "$TARGET/pytest-module"
mkdir -p "$TARGET/pytest-module"
cp -r python/map2 "$TARGET/pytest-module/map2"
cp "$TARGET/debug/libmap2.so" "$TARGET/pytest-module/map2/map2.so"

if [ ! -x "$VENV/bin/python" ]; then
    "$PY" -m venv "$VENV"
    "$VENV/bin/pip" install -q pytest pytest-timeout
fi

PYTHONPATH="$TARGET/pytest-module" "$VENV/bin/python" -m pytest -q -m "not uinput" --timeout 300 tests/python "$@"

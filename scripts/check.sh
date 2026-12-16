#!/usr/bin/env bash
# One command for everything that must be green before a commit (AGENTS.md, /wrap-up):
# tests, clippy, config validation and the documentation checks.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

if [ -f "$HOME/.cargo/env" ]; then . "$HOME/.cargo/env"; fi

echo "== cargo test"
cargo test
echo "== cargo clippy --all-targets"
cargo clippy --all-targets -- -D warnings
echo "== config check"
cargo run -q -- config check
echo "== docs"
python3 scripts/check_docs.py
echo "== script tests"
scripts/tests/kb_backup_rotation.sh
echo "All checks passed."

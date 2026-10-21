#!/usr/bin/env bash
# Everything that must pass before a commit (AGENTS.md → Workflow step 6). Stops at the first
# failure, so `scripts/check.sh && git commit ...` never commits a broken tree.
set -euo pipefail
cd "$(dirname "$0")/.."
echo "== fmt";    cargo fmt --all --check
echo "== clippy"; cargo clippy --all-targets --all-features -q -- -D warnings
echo "== test";   cargo test --all-features -q 2>&1 | grep -E "^test result|FAILED|panicked" || true
cargo test --all-features -q >/dev/null 2>&1 || { echo "tests failed (run cargo test)"; exit 1; }
echo "== deny";   cargo deny check 2>&1 | tail -1
cargo deny check >/dev/null 2>&1
echo "== crate ages"; scripts/crate-age.sh --lock >/dev/null || { scripts/crate-age.sh --lock | grep fresh; exit 1; }
echo "all checks passed"

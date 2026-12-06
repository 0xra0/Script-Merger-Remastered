#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

python3 scripts/verify-csharp-reference.py
python3 scripts/verify-port-mappings.py
python3 scripts/verify-parser-port.py
python3 scripts/verify-semantic-port.py
python3 scripts/verify-batch-005.py
python3 scripts/verify-batch-006.py
python3 scripts/verify-batch-007.py
python3 scripts/verify-batch-008.py
python3 scripts/verify-batch-009.py
python3 scripts/verify-batch-010.py
python3 scripts/verify-batch-011.py
python3 scripts/verify-batch-012.py
python3 scripts/verify-batch-013.py
python3 scripts/verify-batch-014.py
python3 scripts/verify-batch-015.py
python3 scripts/verify-batch-016.py
python3 scripts/verify-batch-017.py
python3 scripts/verify-batch-018.py
python3 scripts/verify-batch-019.py
python3 scripts/verify-batch-020.py
python3 scripts/verify-batch-021.py

if ! command -v cargo >/dev/null 2>&1; then
    echo "Rust validation unavailable: cargo is not installed. Static source checks passed; cargo fmt/check/test were not run." >&2
    exit 2
fi

if [[ ! -f Cargo.lock ]]; then
    cargo generate-lockfile
fi
cargo fmt --all -- --check
cargo check --locked --workspace --all-targets
cargo test --locked --workspace --no-fail-fast

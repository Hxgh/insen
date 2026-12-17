#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
desk=apps/desk/src-tauri/Cargo.toml
pnpm -C apps/desk install --frozen-lockfile
pnpm -C apps/desk build
for manifest in Cargo.toml "$desk"; do
  cargo fmt --manifest-path "$manifest" --all --check
  cargo test --manifest-path "$manifest" --workspace --locked
  cargo clippy --manifest-path "$manifest" --workspace --locked --all-targets -- -D warnings
done
sh apps/driver/test-host.sh

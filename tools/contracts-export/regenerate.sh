#!/usr/bin/env bash
# Regenerates the contract schema and the Rust generated from it.
#
#   tools/contracts-export/regenerate.sh           rewrite crates/talia-contracts/{schema,src/generated}
#                                                  and crates/talia-contracts-rpc/src/generated
#   tools/contracts-export/regenerate.sh --check   fail if those committed files are out of date
#
# It reads the pinned upstream checkout (scripts/upstream-env.sh) and writes
# nothing into it. The second step, generate.mjs, needs only the schema, so the
# Rust can be regenerated without upstream:
#
#   node tools/contracts-export/generate.mjs crates/talia-contracts/schema \
#     crates/talia-contracts/src/generated crates/talia-contracts-rpc/src/generated \
#     crates/talia-contracts-rpc/tests/it/registry.rs
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
core="$repo/crates/talia-contracts"
rpc="$repo/crates/talia-contracts-rpc"
. "$repo/scripts/upstream-env.sh"

if [ "${1:-}" = "--check" ]; then
  scratch="$(mktemp -d)"
  trap 'rm -rf "$scratch"' EXIT
  node "$here/export.mjs" "$TALIA_UPSTREAM" "$scratch/schema"
  node "$here/generate.mjs" "$scratch/schema" "$scratch/core" "$scratch/rpc" "$scratch/registry.rs"
  diff -r "$core/schema" "$scratch/schema"
  diff -r "$core/src/generated" "$scratch/core"
  diff -r "$rpc/src/generated" "$scratch/rpc"
  diff "$rpc/tests/it/registry.rs" "$scratch/registry.rs"
  echo "contracts: the committed schema and generated code are up to date"
else
  # Files for upstream modules that no longer exist must not be left behind.
  rm -rf "$core/schema"
  node "$here/export.mjs" "$TALIA_UPSTREAM" "$core/schema"
  node "$here/generate.mjs" "$core/schema" "$core/src/generated" "$rpc/src/generated" "$rpc/tests/it/registry.rs"
  # What upstream makes of the sample values and of the answer key.
  node "$here/expect.mjs" "$TALIA_UPSTREAM"
fi

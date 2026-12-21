#!/usr/bin/env bash
# Writes docs/upstream/schema-head-<N>.sql for the pinned upstream: a new
# database made by upstream's own migrations, in a temporary HOME.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$here/../.."
. "$root/scripts/upstream-env.sh"

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

(
  cd "$TALIA_UPSTREAM/apps/server"
  env -u XDG_RUNTIME_DIR -u T3CODE_HOME HOME="$tmp/home" \
    node - "$tmp/base" "$(git -C "$TALIA_UPSTREAM" rev-parse --short=10 HEAD)" < "$here/schema-dump.mjs"
) > "$tmp/out"

sed '1,/^@@SCHEMA$/d' "$tmp/out" > "$tmp/schema.sql"
head_id="$(sed -n '1s/.*migration head \([0-9]*\).*/\1/p' "$tmp/schema.sql")"
[ -n "$head_id" ] || { echo "schema-dump.sh: no schema printed" >&2; cat "$tmp/out" >&2; exit 1; }
cp "$tmp/schema.sql" "$root/docs/upstream/schema-head-$head_id.sql"
echo "docs/upstream/schema-head-$head_id.sql"

#!/usr/bin/env bash
# Records into expected/ what upstream's purge, attachment reads and
# maintenance answer. The
# script goes to Node on stdin with upstream's server package as the working
# directory, so nothing is written into the checkout.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../../scripts/upstream-env.sh"
home=$(mktemp -d)
trap 'rm -rf "$home"' EXIT
cd "$TALIA_UPSTREAM/apps/server"
for name in purge prune; do
  env -u XDG_RUNTIME_DIR -u DBUS_SESSION_BUS_ADDRESS HOME="$home" TZ=UTC \
    node --no-warnings --input-type=module - "$here/expected/$name.json" < "$here/$name.mjs"
done

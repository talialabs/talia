#!/usr/bin/env bash
# Records what upstream's server answers on its speech routes where no model is
# installed, into expected.json, and takes its list of local speech models out of
# that into src/local_synthesis.json; and records the prompts of the clean-up of a
# dictation into cleanup.json and src/cleanup_prompt.txt. Needs scripts/setup-upstream.sh; writes nothing
# to the checkout and reaches no network (blocked-network.mjs sends every
# outside `fetch` to a fake provider inside record.mjs).
#
# XDG_RUNTIME_DIR is unset: with it, upstream's server sets limits on systemd
# slices that every server of the same user shares.
#
#   scripts/heavy crates/talia-speech/tests/upstream/record.sh
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source=/dev/null
. "$here/../../../../scripts/upstream-env.sh"

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/home" "$work/cwd"
export HOME="$work/home" T3CODE_TELEMETRY_ENABLED=false
unset XDG_RUNTIME_DIR DBUS_SESSION_BUS_ADDRESS
node "$here/record.mjs" "$TALIA_UPSTREAM/apps/server/src/bin.ts" "$work" "$here/expected.json"
node "$here/local-catalog.mjs" "$here/expected.json" "$TALIA_UPSTREAM/packages/audio-cpp/src/runtime.ts" "$here/../../src/local_synthesis.json"
node "$here/record-local-models.mjs" "$TALIA_UPSTREAM" "$here/../../src/local_files.json"
node "$here/record-cleanup.mjs" "$TALIA_UPSTREAM" "$here/cleanup.json" "$here/../../src/cleanup_prompt.txt"

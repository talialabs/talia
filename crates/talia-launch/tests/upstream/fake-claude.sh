#!/bin/sh
# Stands in for `claude -p`. Writes what it was started with to $FAKE_LOG/<n>,
# where n counts the starts, and answers with $FAKE_PLAN/<n>.stdout, .stderr
# and .code. The recording of upstream and the tests both run it.
n=0
while [ -e "$FAKE_LOG/$n" ]; do n=$((n + 1)); done
mkdir "$FAKE_LOG/$n" || exit 90
for argument in "$@"; do printf '%s\0' "$argument"; done >"$FAKE_LOG/$n/argv"
pwd -P >"$FAKE_LOG/$n/cwd"
printf '%s' "${CLAUDE_CONFIG_DIR-}" >"$FAKE_LOG/$n/config-dir"
cat >"$FAKE_LOG/$n/stdin"
[ -e "$FAKE_PLAN/$n.stderr" ] && cat "$FAKE_PLAN/$n.stderr" >&2
[ -e "$FAKE_PLAN/$n.stdout" ] && cat "$FAKE_PLAN/$n.stdout"
[ -e "$FAKE_PLAN/$n.code" ] && exit "$(cat "$FAKE_PLAN/$n.code")"
exit 0

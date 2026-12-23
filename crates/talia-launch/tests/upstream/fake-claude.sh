#!/bin/sh
# Stands in for `claude -p`. Writes what it was started with to $FAKE_LOG/<n>,
# where n counts the starts, and answers with $FAKE_PLAN/<n>.stdout, .stderr
# and .code. The recording of upstream and the tests both run it.
n=0
while [ -e "$FAKE_LOG/$n" ]; do n=$((n + 1)); done
mkdir "$FAKE_LOG/$n" || exit 90
for argument in "$@"; do printf '%s\0' "$argument"; done >"$FAKE_LOG/$n/argv"
# A settings file is gone when the run is over: what it held is kept.
previous=
for argument in "$@"; do
  if [ "$previous" = --settings ] && [ -f "$argument" ]; then
    cat "$argument" >"$FAKE_LOG/$n/settings"
    # A Mac's `stat` takes `-f`.
    { stat -c %a "$argument" 2>/dev/null || stat -f %Lp "$argument"; } >"$FAKE_LOG/$n/settings-mode"
  fi
  previous=$argument
done
pwd -P >"$FAKE_LOG/$n/cwd"
printf '%s' "${CLAUDE_CONFIG_DIR-}" >"$FAKE_LOG/$n/config-dir"
cat >"$FAKE_LOG/$n/stdin"
# A pipe there: the test hears that the run has started, which then stays.
[ -e "$FAKE_PLAN/$n.hang" ] && { echo started >"$FAKE_PLAN/$n.hang"; exec sleep 60; }
[ -e "$FAKE_PLAN/$n.stderr" ] && cat "$FAKE_PLAN/$n.stderr" >&2
[ -e "$FAKE_PLAN/$n.stdout" ] && cat "$FAKE_PLAN/$n.stdout"
[ -e "$FAKE_PLAN/$n.code" ] && exit "$(cat "$FAKE_PLAN/$n.code")"
exit 0

#!/bin/sh
# Stands in for `opencode` in the tests of the restart after an update:
# `--version`, and `serve --service`, which registers itself as OpenCode does
# and then only stays alive. $PARITY is the test's own folder.
if [ "$1" = --version ]; then
  cat "$PARITY/version"
  exit 0
fi
echo "$$ $*" >>"$PARITY/started"
env >"$PARITY/env"
if [ -f "$PARITY/fails" ]; then
  echo boom >&2
  exit 1
fi
file="$XDG_STATE_HOME/opencode/service.json"
printf '{"url":"%s","pid":%s,"version":"%s","password":"made-up"}' \
  "$SERVICE_URL" "$$" "$(cat "$PARITY/version")" >"$file.tmp"
mv "$file.tmp" "$file"
exec sleep 60

#!/bin/sh
# Stands in for `agy` where its usage is asked: writes down what it was given
# and answers from the folder $AGY_FAKE. Used by the recording and the test.
if [ "$1" = "--version" ]; then cat "$AGY_FAKE/version"; exit 0; fi
echo >> "$AGY_FAKE/runs"
printf '%s\n' "$@" > "$AGY_FAKE/seen-args"
env > "$AGY_FAKE/seen-env"
pwd > "$AGY_FAKE/seen-cwd"
(cd "$HOME" && find . -mindepth 1 | LC_ALL=C sort | while read -r file; do stat -c '%a %n' "$file" 2>/dev/null || stat -f '%Lp %N' "$file"; done) > "$AGY_FAKE/seen-files"
cat "$HOME"/.gemini/antigravity-cli/antigravity-oauth-token* > "$AGY_FAKE/seen-login" 2>/dev/null
if [ -f "$AGY_FAKE/log" ]; then cat "$AGY_FAKE/log" > "$2"; fi
if [ -f "$AGY_FAKE/during" ]; then . "$AGY_FAKE/during"; fi
cat "$AGY_FAKE/stdout"
cat "$AGY_FAKE/stderr" >&2
exit "$(cat "$AGY_FAKE/code")"

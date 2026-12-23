#!/usr/bin/env bash
# Writes expected/ again from the pinned upstream checkout; history.json from
# the merged tree with the redesign's additions, at $TALIA_REDESIGN.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
. "$here/../../../../scripts/upstream-env.sh"
redesign=${TALIA_REDESIGN:-$HOME/code/t3code-base}
for name in history output; do
    tree=$TALIA_UPSTREAM
    [ "$name" = history ] && tree=$redesign
    cd "$tree/apps/server"
    node --input-type=module - <"$here/$name.mjs" >"$here/expected/$name.json.new"
    mv "$here/expected/$name.json.new" "$here/expected/$name.json"
done
# The redesign only reads the marks: the pinned server, which the older app
# knows, keeps the same history of the same output.
(cd "$TALIA_UPSTREAM/apps/server" && node --input-type=module - <"$here/history.mjs") |
    node -e '
const fs = require("node:fs");
const told = (text) => JSON.stringify(JSON.parse(text), (key, value) => (key === "commandExitCode" ? undefined : value));
if (told(fs.readFileSync(0, "utf8")) !== told(fs.readFileSync(process.argv[1], "utf8"))) {
  console.error("the pin keeps another history than history.json");
  process.exit(1);
}' "$here/expected/history.json"

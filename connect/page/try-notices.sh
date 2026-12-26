#!/usr/bin/env bash
# Runs try-notices.mjs against a talia of its own: a new home, a made-up project, one made-up thread.
#
#   connect/page/try-notices.sh <program talia> [folder for pictures]
#
# The page has to be built (build.sh). Nothing of the talia is left afterwards.
set -euo pipefail

page="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
program="$(realpath "${1:?the program talia}")"
pictures="$(realpath -m "${2:-$page/pictures/notices}")"
. "$page/../../scripts/upstream-env.sh"

home="$(mktemp -d)"
server=
trap '[ -z "$server" ] || { kill "$server" && wait "$server"; } 2>/dev/null || true; rm -rf "$home"' EXIT
project="$home/work/made-up-project"
mkdir -p "$home/base" "$project"
# Nothing of the shell this was started in: no other home, no settings, no agent on the path.
# And no scope of the machine's own systemd for what it starts.
bare=(env -i HOME="$home" PATH=/usr/bin:/bin TALIA_AGENT_SCOPES=)
clean() { "${bare[@]}" "$@"; }
talia() { clean "$program" "$@"; }
clean git -C "$project" init -q
clean git -C "$project" -c user.name=robin -c user.email=robin@example.org commit -q --allow-empty -m "Begin"

port="$(node -e 'const s = require("net").createServer().listen(0, "127.0.0.1", () => { console.log(s.address().port); s.close(); })')"
address="http://127.0.0.1:$port"
"${bare[@]}" "$program" serve --port "$port" --no-browser --base-dir "$home/base" "$project" >"$home/serve.txt" 2>&1 &
server=$!
curl -sf --retry 60 --retry-delay 1 --retry-all-errors -o "$home/environment.json" "$address/.well-known/t3/environment" ||
  { echo "try-notices.sh: talia does not answer" >&2; exit 1; }

talia environment name --base-dir "$home/base" "Studio Mac" >/dev/null
talia project add --base-dir "$home/base" "$project" >/dev/null 2>&1 || true # `serve` may have added it
thread="$(talia thread start --base-dir "$home/base" --provider codex --model gpt-5 --title "Fix the date picker" \
  "$project" "Look at the made-up test" | grep -oE 'mcp:[0-9a-f-]+' | head -1)" ||
  { echo "try-notices.sh: no thread was made" >&2; exit 1; }
codes=
for _ in 1 2 3; do
  code="$(talia auth pairing create --base-dir "$home/base" --json 2>/dev/null |
    node -p 'JSON.parse(require("fs").readFileSync(0, "utf8")).credential')"
  codes="$codes${codes:+,}$code"
done
environment="$(node -p 'JSON.parse(require("fs").readFileSync(process.argv[1], "utf8")).environmentId' "$home/environment.json")"
node "$page/try-notices.mjs" "$address" "$pictures" "$codes" "/$environment/${thread/:/%3A}"

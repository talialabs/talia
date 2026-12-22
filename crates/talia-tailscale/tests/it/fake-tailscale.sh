#!/bin/sh
# The `tailscale` of the tests. It is run through a link in the folder of one
# test, which holds what it answers, and writes down every call there.
dir=$(dirname "$0")
echo "$*" >>"$dir/calls"
case "$1 $2" in
  "status --json")
    cat "$dir/status.json"
    ;;
  "serve status")
    [ -f "$dir/serve.fails" ] && exit 1
    cat "$dir/serve.json"
    ;;
  "serve --bg")
    if [ -f "$dir/bg.stderr" ]; then
      cat "$dir/bg.stderr" >&2
      exit 1
    fi
    [ -f "$dir/after.json" ] && cp "$dir/after.json" "$dir/serve.json"
    ;;
  *)
    echo '{}' >"$dir/serve.json"
    ;;
esac

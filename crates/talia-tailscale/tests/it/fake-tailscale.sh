#!/bin/sh
# The `tailscale` of the tests. It is run through a link in the folder of one
# test, which holds what it answers, and writes down every call there.
dir=$(dirname "$0")
echo "$*" >>"$dir/calls"
case "$1 $2" in
  "status --json")
    # From before the option, as Go's flags say it.
    if [ -f "$dir/old" ] && [ -n "$3" ]; then
      echo "flag provided but not defined: -peers" >&2
      exit 1
    fi
    cat "$dir/status.json"
    ;;
  "serve status")
    [ -f "$dir/serve.fails" ] && exit 1
    cat "$dir/serve.json"
    ;;
  "serve --bg")
    # A wrapper that starts the real program without `exec`, and that one hangs.
    if [ -f "$dir/bg.wrapper" ]; then
      sh -c 'echo $$ >"$1/real.pid"; exec sleep 120' sh "$dir"
    fi
    # Holds the call until the test takes the gate away.
    while [ -f "$dir/bg.gate" ]; do sleep 0.01; done
    if [ -f "$dir/bg.stderr" ]; then
      cat "$dir/bg.stderr" >&2
      exit 1
    fi
    [ -f "$dir/after.json" ] && cp "$dir/after.json" "$dir/serve.json"
    ;;
  "serve --https="*)
    # `off`, the only one that is called so.
    echo '{}' >"$dir/serve.json"
    ;;
  *)
    # The server asks other things too, as `debug prefs`.
    exit 1
    ;;
esac

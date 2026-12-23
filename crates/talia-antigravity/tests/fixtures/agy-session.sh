#!/bin/sh
# Stands in for `agy` where a session is opened: $AGY_FAKE/session holds what
# `session/new` answers, its result or its error.
if [ "$1" = "--version" ]; then cat "$AGY_FAKE/version"; exit 0; fi
while IFS= read -r line; do
  id=${line#*'"id":'}
  id=${id%%[,\}]*}
  case $line in
    *'"method":"initialize"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":1,"agentCapabilities":{}}}\n' "$id" ;;
    *'"method":"session/new"'*)
      printf '{"jsonrpc":"2.0","id":%s,%s}\n' "$id" "$(cat "$AGY_FAKE/session")" ;;
    *'"id":'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{}}\n' "$id" ;;
  esac
done

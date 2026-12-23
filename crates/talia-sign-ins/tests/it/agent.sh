#!/bin/sh
# A made-up agent that a person could add over ACP. `agent acp` speaks ACP on
# its input; `agent acp login` is its login command, one for each word in ASK.
# Signing in leaves the file `word` in HOME, and only then does it open a
# session. Also run by hand as an instance's command, with `acp` as argument.

if [ "$2" = login ]; then
  printf '%s\n' "$*" >"$HOME/args"
  printf '%s %s %s\n' "$ASK" "$TERM" "$FROM_INSTANCE" >"$HOME/env"
  case "$ASK" in
    word)
      stty -echo
      printf 'Word: '
      IFS= read -r word
      stty echo
      printf '\nsize: %s\n' "$(stty size)"
      if [ "$word" = swordfish ]; then
        : >"$HOME/word"
        echo 'Signed in.'
        exit 0
      fi
      echo 'That is not the word.'
      exit 3
      ;;
    bytes)
      stty raw -echo
      printf 'Bytes: '
      got=$(head -c 3 | od -An -tx1 | tr -d ' \n')
      stty sane
      printf '\n%s\n' "$got"
      : >"$HOME/word"
      exit 0
      ;;
    deaf)
      # Goes on printing and never reads what is typed.
      stty raw -echo
      echo "$$" >"$HOME/pids"
      while :; do
        echo 'tick'
        sleep 0.01
      done
      ;;
    wait)
      # Neither it nor what it starts goes when asked to, and one of those
      # leaves the session.
      trap '' HUP TERM
      sh -c 'trap "" HUP TERM; exec sleep 300' &
      child=$!
      setsid sh -c 'echo $$ >"$HOME/apart"; trap "" HUP TERM; exec sleep 300' &
      while [ ! -s "$HOME/apart" ]; do sleep 0.01; done
      echo "$$ $child $(cat "$HOME/apart")" >"$HOME/pids"
      echo 'Waiting'
      wait
      ;;
  esac
  exit 1
fi

reply() {
  printf '{"jsonrpc":"2.0","id":%s,%s}\n' "$id" "$1"
}

way() {
  printf '{"id":"%s","name":"%s","type":"terminal","args":["login"],"env":{"ASK":"%s"}}' \
    "$1" "$2" "$1"
}

while IFS= read -r line; do
  # A string or a number. A Mac's `sed` has no `\|`.
  id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\("\{0,1\}[^",}]*"\{0,1\}\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*)
      ways="$(way word 'Log in'),$(way bytes 'Press keys'),$(way wait 'Wait'),$(way deaf 'Never read')"
      reply "\"result\":{\"protocolVersion\":1,\"agentCapabilities\":{},\"authMethods\":[$ways]}"
      ;;
    *'"method":"session/new"'*)
      if [ -f "$HOME/word" ]; then
        reply '"result":{"sessionId":"made-up"}'
      else
        reply '"error":{"code":-32000,"message":"Authentication required"}'
      fi
      ;;
    *'"method":'*)
      [ -n "$id" ] && reply '"result":{}'
      ;;
  esac
done

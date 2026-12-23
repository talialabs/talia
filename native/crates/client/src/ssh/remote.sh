# Run on the other machine by the sign-in there, with what to do as its arguments. What it
# answers are the lines that begin with "talia-"; nothing else of it is used.
set -u
umask 077
launcher=$1
mode=$2
base=$HOME/.talia
own=$base/ssh-launch/$launcher
record=$base/userdata/server-runtime.json
program=$(command -v talia 2>/dev/null) || program=
[ -n "$program" ] || program=$HOME/.local/share/talia-app/talia

field() { sed -n "s/.*\"$1\":\([0-9][0-9]*\).*/\1/p" "$record" 2>/dev/null | head -n 1; }
alive() {
  pid=$(field pid)
  [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null
}

# Only a server that this app started is stopped.
if [ "$mode" = stop ]; then
  if alive && [ -f "$own/server.pid" ] && [ "$(cat "$own/server.pid")" = "$(field pid)" ]; then
    kill "$(field pid)"
  fi
  rm -f "$own/server.pid"
  echo talia-stopped
  exit 0
fi

if [ ! -x "$program" ]; then
  echo talia-missing
  exit 0
fi

if [ "$mode" = pair ]; then
  token=$("$program" pair --base-dir "$base" --label "talia over SSH" 2>/dev/null </dev/null |
    sed -n 's/^Token: //p')
  if [ -n "$token" ]; then
    echo "talia-code $token"
  else
    echo talia-failed
  fi
  exit 0
fi

# "fresh" starts one although the record names a process that runs: it is no server.
if [ "$mode" = fresh ] || ! alive; then
  mkdir -p "$own"
  nohup "$program" serve --base-dir "$base" --no-browser >>"$own/server.log" 2>&1 </dev/null &
  started=$!
  waited=0
  while [ "$waited" -lt 60 ]; do
    if alive && [ "$(field pid)" = "$started" ]; then
      echo "$started" >"$own/server.pid"
      break
    fi
    # Ended: another server has the data, or it cannot start.
    kill -0 "$started" 2>/dev/null || break
    sleep 1
    waited=$((waited + 1))
  done
fi

if alive && [ -n "$(field port)" ]; then
  echo "talia-port $(field port)"
else
  echo talia-failed
  tail -n 20 "$own/server.log" 2>/dev/null | sed 's/^/talia-log /'
fi

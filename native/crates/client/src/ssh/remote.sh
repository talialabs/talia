# Run on the other machine by the sign-in there, with what to do as its arguments. What it
# answers are the lines that begin with "talia-"; nothing else of it is used.
set -u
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

# The log of a server that runs for weeks is kept short: it appends, so it goes on at the end.
log=$own/server.log
if [ -f "$log" ] && [ "$(wc -c <"$log")" -gt 1048576 ]; then
  tail -c 65536 "$log" >"$log.tail" 2>/dev/null && cat "$log.tail" >"$log"
  rm -f "$log.tail"
fi

# The number of a server that ended may be another program's by now.
serving() {
  case $(ps -ww -p "$1" -o command= 2>/dev/null) in
  *"serve --base-dir $base"*) return 0 ;;
  esac
  return 1
}

# Only a server that this app started is stopped.
if [ "$mode" = stop ]; then
  if alive && [ -f "$own/server.pid" ] && [ "$(cat "$own/server.pid")" = "$(field pid)" ]; then
    # Not to be told (a `ps` without -p): nothing is killed, and the record stays.
    if ! serving "$(field pid)"; then
      echo talia-left
      exit 0
    fi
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
  # Private folder and log; the server and its agents keep the person's own umask.
  (
    umask 077
    mkdir -p "$own" && : >>"$log"
  )
  nohup "$program" serve --base-dir "$base" --host 127.0.0.1 --no-browser >>"$log" 2>&1 </dev/null &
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
  tail -n 20 "$log" 2>/dev/null | sed 's/^/talia-log /'
fi

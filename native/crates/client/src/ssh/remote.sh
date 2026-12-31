# Run on the other machine by the sign-in there, with what to do as its arguments. What it
# answers are the lines that begin with "talia-"; nothing else of it is used. An update has its id
# and the release to go to as well.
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

# The number of a server that ended may be another program's by now, also that of a talia with other
# data. The folder is the same with one slash as with two, which a `HOME` that ends in one makes;
# another option follows it, or nothing.
serving() {
  data=$(printf %s "$base" | tr -s /)
  case $(ps -ww -p "$1" -o command= 2>/dev/null | tr -s /) in
  *"serve --base-dir $data --"* | *"serve --base-dir $data") return 0 ;;
  esac
  return 1
}

# Whether the server that runs is one that this app started.
own_one() { alive && [ -f "$own/server.pid" ] && [ "$(cat "$own/server.pid")" = "$(field pid)" ]; }

# A start that may take longer than it is waited for: its process is named here until it is ready or
# has ended.
starting=$own/starting.pid
begun() {
  with=$(cat "$starting" 2>/dev/null)
  [ -n "$with" ] && kill -0 "$with" 2>/dev/null && serving "$with"
}
if [ -f "$starting" ]; then
  with=$(cat "$starting")
  if [ -n "$with" ] && [ "$with" = "$(field pid)" ]; then
    echo "$with" >"$own/server.pid"
    rm -f "$starting"
  elif ! kill -0 "$with" 2>/dev/null; then
    rm -f "$starting"
  fi
fi

# Whether the last server in the log ended in order: somebody stopped it. Who asks it twice to stop, or
# kills it while it stops, wants it stopped, too. One that ended before it was ready says "stopping" and
# "stopped" in any case, and after that the error, when it was no stop but a start that failed. Only the
# server's own lines count: one that is well says of an agent that "it is stopped".
ended_in_order() {
  awk 'BEGIN{r=1} / talia_server::run: listening on /{r=0;s=0} / talia_server::run: ready on /{r=1}
    / talia_server::run: stopping$/{s=r} / talia_server::run: stopped$/{s=1} / ERROR /{if(!r)s=0}
    /asked to stop twice/{s=1} END{exit !s}' "$log" 2>/dev/null
}

# How the program with the number $1 was called. Nothing where that cannot be told.
words_of() {
  # Small machines have no `ps`, or one without these options.
  words=$(ps -ww -p "$1" -o command= 2>/dev/null)
  [ -n "$words" ] || words=$({ tr '\0' ' ' <"/proc/$1/cmdline"; } 2>/dev/null)
  printf %s "$words"
}

# Whether the program that the file $1 names is there and is called with $2. One of which nothing
# can be told counts.
at_work() {
  with=$(cat "$1" 2>/dev/null)
  [ -n "$with" ] && kill -0 "$with" 2>/dev/null || return 1
  case $(words_of "$with") in
  "" | *" $2"*) return 0 ;;
  esac
  return 1
}

# A program of talia puts another version in the server's place (`by_hand.rs` in talia-service).
# It starts that itself: a server that is started now would be a second one.
replacing() { at_work "$base/userdata/self-update.pid" "service "; }

# Only a server that this app started is stopped.
if [ "$mode" = stop ]; then
  if begun; then
    kill "$(cat "$starting")"
    rm -f "$starting"
  fi
  if own_one; then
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

# How the update with the id $3 is.
if [ "$mode" = look ]; then
  works=
  if at_work "$own/update.pid" "update $3 $4" || replacing; then works=yes; fi
  case $(head -n 1 "$own/update" 2>/dev/null) in
  "$3 done") echo "talia-update done" ;;
  "$3 failed")
    echo "talia-update failed"
    tail -n +2 "$own/update" | head -n 20 | sed 's/^/talia-log /'
    ;;
  *) [ -n "$works" ] && echo talia-updating || echo "talia-update lost" ;;
  esac
  exit 0
fi

# Brings the server that this app started to the release $4 or a newer one, for one that is too old
# to do that when it is asked. The installed `talia update` fetches, checks and installs it as ever.
# Then the new version checks again whether it may, stops the server, starts itself in its place,
# and goes back when that does not work. None of it needs this connection after the answer.
if [ "$mode" = update ]; then
  id=$3
  goal=$4
  app=$HOME/.local/share/talia-app
  # Asked again after the answer was lost.
  known=$(head -n 1 "$own/update" 2>/dev/null)
  if [ "${known%% *}" = "$id" ] || at_work "$own/update.pid" "update $id $goal"; then
    echo talia-updating
    exit 0
  fi
  cannot() {
    echo "talia-cannot $1"
    exit 0
  }
  if at_work "$own/update.pid" "update " || replacing; then
    cannot "Another update of this server is at work. Try again when it is done."
  fi
  if ! own_one || ! serving "$(field pid)"; then
    cannot "The talia that runs there was not started by this app."
  fi
  # `talia update` would restart that one.
  if [ -e "${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/talia.service" ] ||
    [ -e "$HOME/Library/LaunchAgents/dev.talialabs.talia.service.plist" ]; then
    cannot "talia was started by hand there, although its background service is installed. Stop \
it and run \`talia update\` on that machine, which starts the service."
  fi
  # What it says is read by the new version only, which would have been fetched by then.
  for policy in /etc/t3code/policy.json "/Library/Application Support/T3Code/policy.json" \
    "/Library/Managed Preferences/com.t3tools.t3code.plist"; do
    if [ -e "$policy" ] || { [ -d "${policy%/*}" ] && [ ! -x "${policy%/*}" ]; }; then
      cannot "An organization manages that machine, and this older talia cannot tell whether it \
allows updates from here. Run \`talia update\` on that machine, and start talia again."
    fi
  done
  # The program of the server, not where the link leads now.
  runs=$(readlink "/proc/$(field pid)/exe" 2>/dev/null) ||
    runs=$(/usr/sbin/lsof -a -p "$(field pid)" -d txt -Fn 2>/dev/null | sed -n 's/^n//p' | head -n 1)
  runs=${runs%/*}
  apps=$(cd "$HOME/.local/share/talia-apps" 2>/dev/null && pwd -P)
  # The same one, or a newer one that somebody has installed there since.
  installed=$(cd "$app" 2>/dev/null && pwd -P)
  if [ -z "$apps" ] || [ "${runs%/*}" != "$apps" ] || [ "${installed%/*}" != "$apps" ]; then
    cannot "The talia that runs there is not the installed one. Run \`talia update\` on that \
machine, and start talia again."
  fi
  rm -f "$own/update"
  (
    trap '' HUP
    failed() {
      printf '%s failed\n%s\n' "$id" "$1" >"$own/update.part" &&
        mv "$own/update.part" "$own/update"
    }
    if ! "$app/talia" update --yes --base-dir "$base" >"$own/update.log" 2>&1; then
      failed "$(tail -n 5 "$own/update.log")"
    elif [ "$(cd "$app" && pwd -P)" = "$runs" ]; then
      failed "talia $goal is not among the releases for that machine yet. Try again in a while."
    else
      # The server that it starts writes there, too.
      "$app/talia" service take-over "$launcher" "$goal" "$id" "${installed##*/}" >>"$log" 2>&1
      known=$(head -n 1 "$own/update" 2>/dev/null)
      [ "${known%% *}" = "$id" ] ||
        failed "The new version there did not take over. The one before may still run."
    fi
    rm -f "$own/update.pid"
  ) </dev/null >/dev/null 2>&1 &
  echo "$!" >"$own/update.pid"
  echo talia-updating
  exit 0
fi

# The server is away and the connection is not. It is started again only when it surely crashed: it
# takes its record away when it is stopped, and one that crashed or was killed cannot. "seen" starts
# none from here on.
revives=
if [ "$mode" = revive ]; then
  revives=yes
  if replacing || at_work "$own/update.pid" "update "; then
    echo talia-updating
    exit 0
  fi
  pid=$(field pid)
  mode=seen
  crashed=
  if begun; then
    # That one is waited for.
    mode=fresh
  elif [ ! -e "$record" ]; then
    echo talia-was-stopped
    exit 0
  elif [ -z "$pid" ]; then
    echo talia-unsure
    exit 0
  elif ! alive; then
    crashed=yes
  elif [ "$(cat "$own/server.pid" 2>/dev/null)" = "$pid" ]; then
    # Its number may be another program's by now.
    case $(words_of "$pid") in
    *" serve "*) ;;
    "")
      # Not to be told, or it ended just now: the next look says.
      echo talia-unsure
      exit 0
      ;;
    *) crashed=yes ;;
    esac
  fi
  if [ -n "$crashed" ]; then
    if [ "$(cat "$own/server.pid" 2>/dev/null)" != "$pid" ]; then
      echo talia-not-own
      exit 0
    fi
    # The record is still there then: of one that was killed while it stopped, or of the one that
    # crashed, where the next was stopped before it was ready and had written none.
    if ended_in_order; then
      echo talia-was-stopped
      exit 0
    fi
    # The last it said, for the person. What a new one says comes after it.
    tail -n 20 "$log" 2>/dev/null | sed 's/^/talia-before /'
    mode=fresh
  fi
fi

# The program that was putting another version in the server's place was killed on the way: the rest
# is done first, so that a version that does not start still makes room for the one before. It does
# nothing where a server was ready since. An older talia does not know how.
if { [ "$mode" = fresh ] || { [ "$mode" != seen ] && ! alive; }; } && ! replacing && ! begun && grep -Eq \
  '"status":"(pending|begun|installed|going-back)"' "$base/userdata/self-update.json" 2>/dev/null; then
  nohup "$program" service finish-left "$base" >>"$log" 2>&1 </dev/null &
  rest=$!
  waited=0
  while [ "$waited" -lt 30 ] && kill -0 "$rest" 2>/dev/null && ! replacing; do
    sleep 1
    waited=$((waited + 1))
  done
  own_one && serving "$(field pid)" && mode=keep
fi

# The new server is waited for. One that runs already is good, also when another did not answer.
waited=0
while replacing; do
  [ "$mode" != fresh ] && alive && [ -n "$(field port)" ] && break
  if [ "$waited" -ge 100 ]; then
    echo talia-updating
    exit 0
  fi
  sleep 1
  waited=$((waited + 1))
done
[ "$waited" -gt 0 ] && serving "$(field pid)" && mode=keep

# "fresh" starts one although the record names a process that runs: it is no server.
if [ "$mode" = fresh ] || { [ "$mode" != seen ] && ! alive; }; then
  if replacing; then
    echo talia-updating
    exit 0
  fi
  # Private folder and log; the server and its agents keep the person's own umask.
  (
    umask 077
    mkdir -p "$own" && : >>"$log"
  )
  if begun; then
    started=$(cat "$starting")
  else
    nohup "$program" serve --base-dir "$base" --host 127.0.0.1 --no-browser >>"$log" 2>&1 </dev/null &
    started=$!
    echo "$started" >"$starting"
  fi
  waited=0
  while [ "$waited" -lt 60 ]; do
    if alive && [ "$(field pid)" = "$started" ]; then
      echo "$started" >"$own/server.pid"
      rm -f "$starting"
      echo talia-started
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
  if own_one && serving "$(field pid)"; then echo talia-own; fi
elif [ -n "$revives" ] && ! begun && ended_in_order; then
  # Somebody stopped the new one before it was ready.
  echo talia-was-stopped
else
  echo talia-failed
  tail -n 20 "$log" 2>/dev/null | sed 's/^/talia-log /'
fi

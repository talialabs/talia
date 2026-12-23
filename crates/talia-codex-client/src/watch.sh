# Ends an app-server and all it started, once talia is gone without having done so.
# Reads a line from talia when there is nothing left to do; the end of the pipe without
# one means that talia died. $1 is the process group of the app-server, $2 its mark, as
# it stands in the environment of all it started.
#
# This shell is in that group itself, so the kernel gives its number to nobody else
# while the shell runs. A process outside of the group is only ended for the mark.
trap '' HUP INT TERM
read -r _ && exit 0
PATH=/usr/bin:/bin${PATH:+:$PATH}
group=$1 mark=$2
[ "$group" -gt 1 ] && [ -n "$mark" ] || exit 1

# Sets `state` and `in_group` of a process; fails if it is gone or a zombie.
look() {
  stat=
  # The name can hold anything, a line break too: only the last line counts, and in it
  # what follows the name: state, parent, group.
  { while read -r line; do stat=$line; done <"/proc/$1/stat"; } 2>/dev/null
  set -- ${stat##*) }
  state=${1:-Z} in_group=${3:-0}
  [ "$state" != Z ] && [ "$state" != X ]
}

# Sends the signal to all there are, and sets `found` if there were any. Signal 0 only
# asks, so the first one is enough.
all() {
  found=
  for file in $(grep -lE "\) [A-Za-z] [0-9]+ $group [-0-9 ]+\$" /proc/[0-9]*/stat 2>/dev/null); do
    pid=${file#/proc/} pid=${pid%/stat}
    # The grep before was in the group too, and is gone.
    if [ "$pid" != $$ ] && look "$pid" && [ "$in_group" = "$group" ]; then
      found=1
      [ "$1" != 0 ] || return 0
      kill "-$1" "$pid" 2>/dev/null
    fi
  done
  for file in $(grep -lF -- "$mark" /proc/[0-9]*/environ 2>/dev/null); do
    pid=${file#/proc/} pid=${pid%/environ}
    if tr '\0' '\n' 2>/dev/null <"$file" | grep -qxF -- "$mark" && look "$pid"; then
      found=1
      [ "$1" != 0 ] || return 0
      kill "-$1" "$pid" 2>/dev/null
    fi
  done
}

# A Mac has no /proc: `ps` lists the group, and shows the environment behind the
# command. It shows none of its own programs' while System Integrity Protection
# is on, which are then left alone.
if [ "$(uname)" = Darwin ]; then
  look() {
    set -- $(ps -o stat=,pgid= -p "$1" 2>/dev/null)
    state=${1:-Z} in_group=${2:-0}
    case $state in Z*) return 1 ;; esac
  }

  # The processes with the mark in their environment, not only in their arguments.
  marked() {
    ps -A -E -ww -o pid=,command= 2>/dev/null | while read -r pid shown; do
      case " $shown " in *" $mark "*) ;; *) continue ;; esac
      plain=$(ps -ww -o command= -p "$pid" 2>/dev/null) || continue
      behind=${shown#"$plain"}
      [ -n "$plain" ] && [ "$behind" != "$shown" ] || continue
      case "$behind " in *" $mark "*) echo "$pid" ;; esac
    done
  }

  all() {
    found=
    for pid in $(ps -A -o pid=,pgid= 2>/dev/null | while read -r pid its; do
      [ "$its" != "$group" ] || echo "$pid"
    done) $(marked); do
      if [ "$pid" != $$ ] && look "$pid"; then
        found=1
        [ "$1" != 0 ] || return 0
        kill "-$1" "$pid" 2>/dev/null
      fi
    done
  }
fi

look $$ && [ "$in_group" = "$group" ] || exit 1
# A git that is only killed leaves its lock, and the agent that goes on cannot commit.
# At most two seconds; the passes are counted for a clock that is set back.
end=$(($(date +%s) + 2))
all TERM
pass=0
while [ -n "$found" ] && [ $pass -lt 40 ] && [ "$(date +%s)" -lt $end ]; do
  pass=$((pass + 1))
  sleep 0.05
  all 0
done
pass=0
while [ -n "$found" ] && [ $pass -lt 200 ]; do
  pass=$((pass + 1))
  all KILL
  sleep 0.05
done
# The group once more, by the kernel, and with it this shell.
kill -KILL 0

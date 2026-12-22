# Ends an app-server and all it started, once talia is gone without having done so.
# Reads a line from talia when there is nothing left to do; the end of the pipe without
# one means that talia died. $1 is the process group of the app-server, $2 its mark, as
# it stands in the environment of all it started.
#
# This shell is in that group itself, so the kernel gives its number to nobody else
# while the shell runs. A process outside of the group is only killed for the mark.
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

look $$ && [ "$in_group" = "$group" ] || exit 1
pass=0
while [ $pass -lt 200 ]; do
  pass=$((pass + 1)) found=
  for file in $(grep -lE "\) [A-Za-z] [0-9]+ $group [-0-9 ]+\$" /proc/[0-9]*/stat 2>/dev/null); do
    pid=${file#/proc/} pid=${pid%/stat}
    # The grep before was in the group too, and is gone.
    if [ "$pid" != $$ ] && look "$pid" && [ "$in_group" = "$group" ]; then
      found=1
      kill -KILL "$pid" 2>/dev/null
    fi
  done
  for file in $(grep -lF -- "$mark" /proc/[0-9]*/environ 2>/dev/null); do
    pid=${file#/proc/} pid=${pid%/environ}
    if tr '\0' '\n' 2>/dev/null <"$file" | grep -qxF -- "$mark" && look "$pid"; then
      found=1
      kill -KILL "$pid" 2>/dev/null
    fi
  done
  [ -n "$found" ] || exit 0
  sleep 0.05
done

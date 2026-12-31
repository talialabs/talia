#!/bin/sh
# Stands in for systemctl and systemd-run in the tests; SELF and DIR are filled
# in. Uses nothing but the shell itself: PATH leads nowhere.
dir='DIR'
line='SELF'
for word; do line="$line	$word"; done
# A test goes on as soon as it reads of a call. So `show` and `reset-failed` are told once they have looked or
# done their work: what the test changes then is for the next call, and what it asks finds the work done.
tell() { printf '%s\n' "$line" >>"$dir/calls"; }
for what in SELF "$2"; do
  [ -e "$dir/fail/hang-$what" ] && { tell; kill -STOP $$; }
done
if [ 'SELF' = systemd-run ]; then
  tell
  [ -e "$dir/fail/run" ] && exit 1
  if [ -e "$dir/fail/oom-policy" ]; then
    for word; do case $word in --property=OOMPolicy=*) exit 1 ;; esac; done
  fi
  while [ "$1" != -- ]; do shift; done
  shift
  [ "$1" = true ] && exit 0
  exec "$@"
fi
[ -e "$dir/fail/$2" ] && { tell; echo 'scripted failure' >&2; exit 1; }
case $2 in
  show)
    said='LoadState=not-found
ActiveState=inactive
Result=success
'
    if [ -s "$dir/units/$3" ]; then
      said=
      while read -r property; do said="$said$property
"; done <"$dir/units/$3"
    fi
    tell
    printf '%s' "$said" ;;
  kill) tell; [ -e "$dir/on-kill" ] && . "$dir/on-kill" ;;
  reset-failed) : >"$dir/units/$3"; tell ;;
  *) tell ;;
esac
exit 0

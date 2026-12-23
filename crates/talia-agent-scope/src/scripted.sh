#!/bin/sh
# Stands in for systemctl and systemd-run in the tests; SELF and DIR are filled
# in. Uses nothing but the shell itself: PATH leads nowhere.
dir='DIR'
line='SELF'
for word; do line="$line	$word"; done
printf '%s\n' "$line" >>"$dir/calls"
for what in SELF "$2"; do
  [ -e "$dir/fail/hang-$what" ] && kill -STOP $$
done
if [ 'SELF' = systemd-run ]; then
  [ -e "$dir/fail/run" ] && exit 1
  if [ -e "$dir/fail/oom-policy" ]; then
    for word; do case $word in --property=OOMPolicy=*) exit 1 ;; esac; done
  fi
  while [ "$1" != -- ]; do shift; done
  shift
  [ "$1" = true ] && exit 0
  exec "$@"
fi
[ -e "$dir/fail/$2" ] && { echo 'scripted failure' >&2; exit 1; }
case $2 in
  show)
    if [ -s "$dir/units/$3" ]; then
      while read -r property; do printf '%s\n' "$property"; done <"$dir/units/$3"
    else
      printf 'LoadState=not-found\nActiveState=inactive\nResult=success\n'
    fi ;;
  kill) [ -e "$dir/on-kill" ] && . "$dir/on-kill" ;;
  reset-failed) : >"$dir/units/$3" ;;
esac
exit 0

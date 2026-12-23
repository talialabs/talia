#!/bin/sh
# Stands for `ffmpeg`: it says what it was asked, and what the file holds after
# its header says what comes of it. The upstream recording uses it too
# (tests/upstream/record-m4a.mjs).
printf '%s\n' "$@" > "$0.args"
while [ "$#" -gt 1 ] && [ "$1" != "-i" ]; do shift; done
case "$(tail -c +13 "$2")" in
  fails*) printf '\000\000'; exit 1 ;;
  odd*) printf 'abc' ;;
  empty*) ;;
  *) printf '\000\100\000\100' ;;
esac

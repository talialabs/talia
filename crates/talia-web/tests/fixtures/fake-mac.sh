#!/bin/sh
# Stands in for `mdfind`, `mdls`, `plutil` and `sips`, linked under their names
# into one folder, which also holds what each is to answer (src/app_icons_tests.rs).
dir=${0%/*}
printf '%s\n' "${0##*/}" "$@" "--end--" >>"$dir/asked"
case ${0##*/} in
plutil) cat "$dir/plist/$2" 2>/dev/null; echo ;;
mdfind) cat "$dir/found" 2>/dev/null ;;
mdls) cat "$dir/used/${4##*/}" 2>/dev/null || printf '(null)' ;;
sips)
  for last; do :; done
  [ -e "$dir/makes-nothing" ] || printf png >"$last"
  ;;
esac

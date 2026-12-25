#!/usr/bin/env bash
# The Linux app as a stranger downloads it, on a machine that never had talia:
#   trial.sh <folder with the public archive>
set -uo pipefail
out=$PWD/out; mkdir -p "$out"; bad=0
say() { echo "$*" | tee -a "$out/result.txt"; }
fail() { say "FAIL  $*"; bad=1; }
. /etc/os-release; say "$PRETTY_NAME $(uname -m), $(ldd --version | head -1)"
export HOME=/tmp/home XDG_RUNTIME_DIR=/tmp/run TALIA_AGENT_SCOPES=; mkdir -p "$HOME" "$XDG_RUNTIME_DIR"; chmod 700 "$XDG_RUNTIME_DIR"
mkdir /tmp/un; for f in "$1"/*.tar.gz; do tar -xzf "$f" -C /tmp/un; done
app=/tmp/un/talia-desktop-linux-x64
say "$(tr '\n' ' ' < "$app/VERSION" 2>/dev/null)"; ls -l "$app" | tee -a "$out/result.txt"
for p in talia-desktop talia; do ldd "$app/$p" | grep 'not found' && fail "$p lacks a library"; done
Xvfb :9 -screen 0 1400x900x24 > /dev/null 2>&1 & x=$!
export DISPLAY=:9; sleep 2
"$app/talia-desktop" > "$out/app.log" 2>&1 & pid=$!
for _ in $(seq 60); do sleep 1; kill -0 $pid 2>/dev/null || break; xwininfo -root -tree | grep -iqE '"talia' && break; done
xwininfo -root -tree | grep -iqE '"talia' && say "ok    a window" || fail "no window"
sleep 25; import -window root "$out/window.png"
kill -0 $pid 2>/dev/null && say "ok    the app runs" || fail "the app ended"
server=$(pgrep -f "$app/talia serve" | head -1)
[ -n "$server" ] && say "ok    it started the server beside it" || fail "no server"
port=$(ss -ltnpH 2>/dev/null | grep "pid=$server," | awk '{print $4}' | sed 's/.*://' | head -1)
[ -n "$port" ] && curl -fsS "http://127.0.0.1:$port/.well-known/t3/environment" > /dev/null && say "ok    the server answers" || fail "the server does not answer"
kill $pid; sleep 5; [ -n "$server" ] && kill -0 $server 2>/dev/null && { say "note  the server outlived an app that was killed"; kill $server; }
kill $x; [ $bad = 0 ] && say PASS || { say "NOT GOOD"; tail -40 "$out/app.log"; }
exit $bad

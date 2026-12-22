# Source this to work with the pinned upstream checkout:
#
#   . scripts/upstream-env.sh
#
# It exports TALIA_UPSTREAM (the checkout) and puts upstream's Node and pnpm
# first on PATH for this shell only. Run scripts/setup-upstream.sh once per
# machine before using it.
_talia_scripts="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
. "$_talia_scripts/upstream-pin.sh"

if [ ! -d "$TALIA_UPSTREAM/node_modules" ] || [ ! -x "$TALIA_NODE_DIR/bin/node" ]; then
  echo "upstream-env.sh: upstream is not set up on this machine; run scripts/setup-upstream.sh" >&2
  return 1 2>/dev/null || exit 1
fi

export TALIA_UPSTREAM TALIA_NODE_DIR
export PATH="$TALIA_NODE_DIR/bin:$PATH"

# Node keeps the code it compiled for each module (V8's code cache) and reuses
# it in the next process that loads the same file. The oracles load hundreds
# of upstream modules per process and the tests start hundreds of processes:
# this cut the CPU of talia-server's and talia-mcp's tests by a quarter
# (docs/design/speed.md, section 5). Entries are checked against the file's
# contents and Node's version, and a damaged entry is compiled again, so one
# directory serves every worktree. It sits beside the Node install, not under
# $HOME, because tests run Node with a temporary HOME.
export NODE_COMPILE_CACHE="${NODE_COMPILE_CACHE:-$TALIA_NODE_DIR.compile-cache}"

# The upstream commit talia is checked against, and the tool versions upstream
# needs at that commit. Sourced by the other scripts here. Change these three
# lines together when re-pinning, then regenerate verifier/ (see its README).
UPSTREAM_REPO="https://github.com/pingdotgg/t3code.git"
UPSTREAM_COMMIT="e6cb4d2b65827c6501f672e31905e6acb7667c6a"
UPSTREAM_NODE_VERSION="26.14.0"
UPSTREAM_PNPM_VERSION="12.26.0"

case "$(uname -s)-$(uname -m)" in
  Linux-x86_64) _talia_node_platform="linux-x64" ;;
  Linux-aarch64) _talia_node_platform="linux-arm64" ;;
  Darwin-arm64) _talia_node_platform="darwin-arm64" ;;
  Darwin-x86_64) _talia_node_platform="darwin-x64" ;;
  *) echo "upstream-pin.sh: unsupported platform $(uname -s)-$(uname -m)" >&2; return 1 2>/dev/null || exit 1 ;;
esac

# Where the pinned checkout and its private Node live. Both can be overridden.
TALIA_UPSTREAM="${TALIA_UPSTREAM:-$HOME/code/t3code-${UPSTREAM_COMMIT:0:7}}"
TALIA_NODE_DIR="${TALIA_NODE_DIR:-$HOME/.local/share/talia/node-v${UPSTREAM_NODE_VERSION}-${_talia_node_platform}}"

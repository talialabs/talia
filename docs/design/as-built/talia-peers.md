# talia-peers

Links to other environments (T3 Code or talia), in both directions. A link
belongs to the side that made it: it holds a token of the other one. Two
machines that hand work both ways have two links.

## What exists

- **Making links** (`links/`): `peerLinks.list`, `names`, `link`, `unlink`,
  `pairClient`, `pairLink`. The table is upstream's `peer_environment_links`; the
  token is `secrets/peer-link-<32 hex>.bin`, mode 600.
- **Letting one in** (`accept/`): `POST /oauth/mcp/register`, `decision`, `token`,
  `revoke` and `POST /api/peer-link/client-pairing`. The key of client ids is
  `secrets/mcp-oauth-signing-key.bin`, as upstream's.
- `transport.rs` never follows a redirect and names a failed connection as Node does.
- The sessions and codes themselves are `talia-auth`'s (`LinkSessions`).

A code or token leaves only for an address that has just answered as the
expected environment. Neither is ever logged, nor is an answer that could not be read.

## Proof

`tests/upstream/record.sh` plays two scenarios and writes `expected/`:
`links.mjs` between two servers through a recording proxy, and
`accepting.mjs`, the 99 requests of `requests.json` to one. With `--against <linking> <linked>`
(`talia` or `upstream`) it plays the same and compares. All pairings give
the same answers and the same bytes on the wire. The tests in `it/` play both
scenarios without Node; `strangers.rs` has what must not leak.

## Missing or different

- Agents from outside (Codex, Claude on another machine) cannot sign in:
  registration refuses any software id but a link's. `/oauth/mcp/authorize`,
  `/approval` and `/.well-known/oauth-*` are not there.
- `/mcp` refuses a link's token still, so a linked agent can do nothing here.
- `PeerLinkError` has no `cause`. Field errors in a registration are not spelled out.
- No HTTP proxy, and names are looked up without upstream's own worker.
- Upstream's `fetch` refuses some ports (1, 22, 25, ...) before connecting; talia tries them.

## Surprises

- Registration answers 201, everything else 200, and both sides insist on it.
- Upstream links only to a server that says `mcpModeLimitHeader` and `linkFence`.
- "This is this machine" is only checked when an environment was picked, so
  typing a loopback address works. The scenarios depend on it.

# talia-auth

**Partial.** The crate has the interface and the recorded answers of upstream.
Nothing in it authenticates anyone yet.

## What exists

- `SessionCheck`, `Connection`, `TicketUse` (`src/check.rs`): what
  `talia-server` codes against. No type implements the trait.
- `tests/upstream/record.sh`: runs upstream's real auth layers (in-memory
  SQLite) behind a Node HTTP server with a fixed signing key, clock and random
  source, and sends the requests of `cases.mjs`. A second run gives the same
  files. An argument records only the cases whose name contains it.
- `tests/upstream/expected/<case>.json`: 18 cases. Steps are `http` (request as
  sent; status, body and the headers that matter), `startup`, `advance` (clock),
  `rows` (rows upstream wrote that talia cannot), `connected`, `disconnected`,
  `subscribe` and `events`. Each has the uuids and random bytes it used, so a
  replay with the same ones must give the same tokens. `rows` at the end is the
  final state of the three tables.
- `expected/scopes.json`: the scope of all 281 methods, the payload rules by
  example, the errors. `expected/functions.json`: cookie names, client metadata,
  client address, printed origin, verification codes.

No Rust test reads the recordings yet. In a replay, replace the case's
`cookieName` by talia's own: a loopback name hashes the state directory and is
recorded as zeros. `/probe/rpc` and `/probe/media` are the recorder's own routes;
they show what `authenticate_upgrade` returns.

## What is missing

Everything else of T12: signing key and tokens, session and pairing rows, the
HTTP routes, `authorize`, the access stream, the startup pairing address, the
feature registration, the replay test. Tests still to write that no recording covers: key
file permissions, no secret in logs, revoke-others racing with a new pairing,
a socket that ends when its session is revoked or expires.

## Intended differences from upstream

- A socket ticket for `/ws` is to work once. Upstream's works until it expires
  (5 minutes); `tickets.json` records upstream, so the replay must except it.
- DPoP is left out: any `dpop` header, also an empty one, is refused as
  `invalid_proof`. Never fall back to the bearer token.
- Agent approval codes (`access` in a pairing-token request) are refused with
  `pairing_credential_issuance_failed`: nothing in talia can spend them.

## What surprised me

- Authentication is checked before the body, and the body before the scope
  (`missing-scope.json`). A malformed body is a 400 with an empty body, a wrong
  content type a 415 in plain text, no content type counts as JSON.
- `Secure` is set only if `x-forwarded-proto` is exactly `https`.
- An empty host setting counts as reachable from outside, and so does
  `::ffff:127.0.0.1`; `[::1` counts as loopback (`functions.json`).
- Of `x-forwarded-for` the last address counts, and only from a loopback peer.
- Scopes come from the session's row, method and subject from the token.
- `x-forwarded-host`: only the first value counts. A default port written in
  `Origin` is ignored, one written in `Host` is not and fails (`origins.json`).
- `sec-fetch-site: same-origin` is enough for a cookie, whatever `Origin` says;
  its other values do not refuse anything (`origins.json`).
- A settings patch can need `providers:manage` or `access:write` instead of
  `settings:write`, not only in addition to it.
- For a payload upstream cannot decode there is no rule (`null` in
  `scopes.json`): it fails. talia must refuse, not use the method's table scope.

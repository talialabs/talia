# talia-auth

Pairing, sessions, cookies, bearer tokens, socket tickets, scopes, and the list
of who has access. The way the web app takes works: printed address, browser
session, "who am I", ticket, socket, coming back with the cookie.

## How to use it

- Add `AuthFeature::default()` to the features. It needs `Store`, `Env` and
  `ServerOptions`, and reads the signing key and the environment id in
  `Phase::Configure`. Until then every request is answered with a 500.
- `SessionCheck` (`src/check.rs`): `authenticate` for HTTP routes,
  `authenticate_upgrade` for `/ws` and media, `authorize` before every call,
  `connected` for the time a socket is open. Close the socket when
  `Connection::ended` is cancelled.
- `StartupPairing::pairing_url(&local_origin(host, port))` gives the address to
  print. It holds the code: never log it, never pass it to a browser's command
  line.
- `environment_id(state_dir, ..)` reads or makes the file; whoever is first
  creates it.
- The listener must provide `ConnectInfo<SocketAddr>`.

## How it is built

- `core.rs` holds the rules, on an open database. Every change is one write
  transaction, with its events sent after the commit. That replaces upstream's
  lock around issuing and revoking.
- `service.rs` is the async side, `http.rs` the routes, `access.rs`
  `subscribeAuthAccess`, `scopes/` the table of methods and the rules by payload.
- An open socket has a task that waits for its session to be revoked or to
  expire and reads the row again before it decides. `LinkSessions::ended` waits the
  same way for the streams of `/mcp`.

## Proof

- `tests/upstream/record.sh` runs upstream's real auth layers with a fixed key,
  clock and random source, and sends the requests of `cases.mjs`. A second run
  gives the same files.
- `tests/it/replay.rs` sends all 24 cases to talia and compares status, body,
  the headers that matter, every event and the rows at the end. The only thing
  replaced is the cookie name of a loopback server, which hashes the state
  directory (the hash itself is compared through `functions.json`), and trace
  ids.
- `scopes.json` (281 methods, 91 payloads, the errors) and `functions.json` are
  compared in unit tests.
- The six `dpop-*` cases (`cases-dpop.mjs`) sign with upstream's own curve
  library, from keys made from names, so a new recording gives the same files.
- `ways_in.rs`, `sockets.rs`, `proofs.rs` and the unit tests of `files.rs`,
  `token.rs` and `dpop.rs` cover what no recording shows: key permissions,
  tampered tokens, one code or proof used by many at once, secrets in logs and
  refusals, sockets that end, old proof markers.

## Tokens bound to a key (DPoP)

A client that sends a proof with its pairing code gets a token that is only good
with a fresh proof by the same key (`dpop.rs`). From a plain pairing link the
session renews: the token lasts an hour, the client trades it, expired or not,
for the next one, and the session lasts thirty days from each renewal. Other
bound sessions (the startup address) last an hour. Sessions that are not bound
are as before: thirty days, no renewal. A browser that opens the server's own
`/pair` page gets such a cookie, as upstream.

- A proof counts once: a marker file in `secrets/` under upstream's name, so a
  restart forgets none. Markers older than a day are removed when a proof is
  taken, at most hourly (upstream has a task for it).
- A gate that asks for a session before a route that asks again (the tunnel's)
  must call `checked_twice` on the request, or the second look is a replay.
- The address a proof names is the request's `Host` with `https` only when
  `x-forwarded-proto` says so, as upstream reads it.
- `accessTokenRenewal` and `sessionKeyPairing` are announced by this feature.
  Upstream's web app then pairs with a key when a server is added by the code of
  a pairing link.
- Walked with that app, on talia and on upstream's server (`another server added
  by its pairing link stays signed in`): add, restart the other server, renew,
  revoke. The walk does not wait an hour: it tells the app its token has run out.
  The server's side of the hour and of the thirty days is in the recordings, on a
  set clock. No phone or desktop app was tried.

## Left out

Each of these is refused, never half accepted:

- A socket follows its own session's row. Upstream also keeps it open while a
  later session of the same key and subject lasts (a device that pairs again);
  here it closes with its own row and the client comes back with the later one.
- `/api/auth/connect-devices/approve` always fails with
  `connect_device_approve_failed`: no device can wait without cloud accounts.
  Known devices are listed and can be revoked.
- Cloud accounts, development token, desktop mode, managed policy.

`queued-run.edit` with the text `/logout` and no `attachments` signs the
provider out if the queued message has none. `authorize` cannot see that;
the `CommandIntake` of `talia-web` asks for `providers:manage` there.

A payload `authorize` cannot read is answered with `RpcError::Die`. Upstream
fails earlier, when it decodes the request.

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

## Sessions of links

`links.rs` provides `dyn LinkSessions` for `talia-peers`, which has the sign-in
itself (`talia-peers.md`). Another environment that links here gets a session with
the subject `mcp-client`: 30 days, extended in steps of a day while it is used,
device type `bot`, listed and revocable like any client. Every other way in
refuses its token (`talia-peers/tests/it/accepting.rs`): it is no session of the
API, of `/ws` or of a cookie. A code made for a link signs in no browser, is
not shown among the pairing links, and only links with the access it was made for.
"Revoke all others" also ends a sign-in that is under way.

`authenticate_mcp` is for `/mcp` alone and also takes an `mcp-client` session
that is no link (no `plk` claim), such as the one `t3 thread` writes into the
database. It ends when it was made to; use does not extend it. `authenticate`,
and with it `/api/links/`, still takes links only, and every other way in refuses
both. Upstream's `authenticateMcpClient` answered the same requests
(`tests/upstream/expected/mcp-clients.json`).

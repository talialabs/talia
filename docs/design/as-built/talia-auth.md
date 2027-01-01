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
  A device of Talia Connect has sessions of an hour. Its socket goes on with the
  newest session of its key and ends when any it went by is revoked.

## Proof

- `tests/upstream/record.sh` runs upstream's real auth layers with a fixed key,
  clock and random source, and sends the requests of `cases.mjs`. A second run
  gives the same files.
- `tests/it/replay.rs` sends all 26 cases to talia and compares status, body,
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
bound sessions (the startup address, the desktop app) last an hour. The link
printed for a tunnel carries an ordinary pairing code with every right instead
of the startup code, so a phone paired by it renews. Sessions that are not bound
are as before: thirty days, no renewal. A browser that opens the server's own
`/pair` page gets such a cookie, as upstream.

- A proof counts once: a marker file in `secrets/` under upstream's name, so a
  restart forgets none. Markers older than a day are removed after a proof was
  taken, at most hourly and without the request waiting (upstream has a task for
  it). A marker does not repeat the proof's `jti`, as upstream's does: the
  device chooses it, and only its hash, in the file's name, is read.
- Whatever asks for a session before the route does (the tunnel's gate, and
  talia's look at a request while strangers hold all their connections) must call
  `checked_twice` on the request, or the second look is a replay. A connection is
  vouched for only after the proof was taken.
- The address a proof names is the request's `Host` with `https` only when
  `x-forwarded-proto` says so, as upstream reads it. So a copy of a device's
  token is not quite worth nothing: a server that same device has paired with,
  which also holds the copy, can get the device's proofs and bring them here with
  its own name as `Host`. Upstream is the same. A tunnel request could be held to
  the tunnel's name later.
- `accessTokenRenewal` and `sessionKeyPairing` are announced by this feature.
  Upstream's web app then pairs with a key when a server is added by the code of
  a pairing link.
- Walked with that app, on talia and on upstream's server (`another server added
  by its pairing link stays signed in`): add, restart the other server, renew,
  revoke. The walk does not wait an hour: it tells the app its token has run out.
  The server's side of the hour and of the thirty days is in the recordings, on a
  set clock. No phone or desktop app was tried.

## Devices of Talia Connect (`connect.rs`)

`ConnectCodes::connect_code` makes the code that the account service hands to
one device: bound to its key, standard scopes, two minutes, a session of an hour
that does not renew. Whoever calls it must have checked the service's signature;
`talia-connect` does.

- A key that got in is remembered in `auth_connect_devices`, also while nobody
  has to approve anything: when approval is turned on later, the devices in use
  stay in.
- With `ask`, a key that is not remembered gets a code that lasts ten minutes
  and answers 403 `connect_approval_pending` until somebody approves the device.
  What the device says of itself is noted in a write of its own, since the
  refused exchange writes nothing. A refused device keeps its dead code until
  that expires, so asking again asks nobody.
- The label of the code becomes the session's in the list of clients, so the
  caller gives it: upstream's is its product's name.

### At the port for them at home

A request marked `ViaHome` (`talia-server`, `home.rs`) is taken only with a session that the service vouched for and that
is bound to a key (`Verified::is_of_account`): 403 `TaliaAccountOnlyError` for a pairing code (which is used up by it: it
went over plain HTTP, and whoever read it could take it to another way in), a cookie, a bearer token, an agent's or a linked server's, and a renewal. The session itself stays good everywhere else. What
goes on without the service gets in there too, under the rules below.
A code is made there only for the key of the session that asks (`bindToSessionKey`); any other, also one for a link or an
agent, is 403 `TaliaUnencryptedError`: nothing encrypts the way, so whoever reads it first could use it.
Every ticket made there is bound to that key, not only the one for `/ws` as upstream's; one that is not bound does not
count there (401). The session of a socket knows where it came from (`ClientSession::is_via_home`): `authorize` then refuses
all of `scopes::lets_in`, as in an outage, and `talia-schedules` leaves the addresses of webhooks out of its tasks. What is
left is what the server signed itself: the address of a file or an upload is good for whoever reads it, until it ends.

### While the account service is out (`outage.rs`)

Not upstream's. A device that the service vouched for asks `POST /oauth/token` with its last
session, over or not, and `connect_outage=1`; the same session row then goes on for ten minutes.
All of it has to hold each time: the proof is new and by the session's key, neither session nor
device was revoked, the link with Talia Connect is the one the service vouched by, less than 24 hours
passed since the service asked for the code, and `ConnectOutage::is_out` finds the service out (`talia-connect` asks it). What the app says of the
service does not count. The answer has `connect_outage_ends_in` in seconds.

- `talia_connect_yes` has the time of the yes for each session. Only another code of the service
  makes another one: no renewal, restart or short return of the service moves it.
- A no that reaches this server (unlinked, taken out of the account, linked anew) ends all that goes
  on so, at once (`ConnectCodes::linked_by`). Revoking here is as it always was.
- The service answers: 409 `TaliaConnectIsThereError`, nothing gets longer, and the session ends at
  its own time.
- **It gives nobody access.** Such a session makes no code (for another device, for its own key, for a
  link or an agent), approves no device or agent, gets no `relay:configure`, and does not have that
  scope towards `talia-connect` (`Core::may_let_in`, `ClientSession`): 403 `TaliaConnectOutageError`.
  Over the socket every method that needs `access:write` is refused but `peerLinks.unlink`
  (`scopes::lets_in`); `GoingOn` has the sessions for that, also those a socket was opened with before.
  It can take access away. Nor does it make, change or turn on a webhook, whose address starts agents from
  the internet: `scheduledTasks.rotateWebhookToken`, an `upsert` with a webhook, and `setEnabled` with
  `true`, for any task, since the call does not say whether it is a webhook's.
- **The public tunnel is a way like the others**, by the owner's decision, as in T3 Code. A session is the
  same by either way: the same end, the same rights, and the same refusals. Each rule above is tested both ways.
  - Anybody can send requests there. The token's signature and its key are looked at first
    (`Core::of_device`): without a session of this server and the key of it nothing is read, nothing
    written and the service not asked, and nothing changes for the device whose token it was. A copied
    request is worth nothing after the first.
  - Whoever has the key can ask often. An answer about the service counts for five seconds
    (`talia-connect`), so that is one question to it in that time at most, whoever asks.
  - The day is the end of the session. The signed addresses of files (about an hour) and of uploads (ten
    minutes) ask for no session: one that was made just before the end works over the tunnel too until its
    own time is over, as ever.
  - The tunnel needs the account service only to be made or repaired: the link and the tunnel's token lie on the
    disk, and `cloudflared` goes by these alone, also after a restart. A tunnel that is deleted, or an edge
    or name of Cloudflare's that is out, is not helped by any of this.
- A socket of a session that the service vouched for looks at the time every half minute, also before that
  goes on without the service: a machine that sleeps stops the wait and not the time.
- The day is counted on a clock that does not go back (`Steady`, written down at every use). Steps
  back of up to two minutes are added to the age. After a larger one every yes is forgotten and what
  went on by it ends: nobody can say how long the machine slept.

**Weaker than T3 Code.** Its machine (`cloud/ConnectRenewal.ts`, from after our pin) asks the device for a
token of Clerk that shows that the same sign-in is still live. So there a device that was signed out in the account
is refused, also in an outage. Here **a signed-out or stolen computer that has its key and its last session gets in
from anywhere on the internet until 24 hours after the service's last yes.** The owner knows this and decided so. It cannot be asked for
here: our app signs in with OAuth, Clerk does not know when that was ended (only the account service does,
`connect/service`, patch 13), and the token that the app has there opens all machines of the account, so it must not go to
one where agents read files. "Revoke" at the machine ends it at once, as does `talia auth connect-device revoke
<code>`; an app of the account that is connected and may do so tells the machine of signed-out keys by itself.
T3 Code's limit is the same day: 23 hours, and an hour for the last session.

**Three limits.** (1) This server does not hear that one device was signed out; only the app does. An
app that was changed to ignore that no is refused while this server hears the service, but gets in again if
the service goes out once more within the 24 hours. It can also make it look so, from the internet too: with
its last session it can load so much that this machine's line is full, and the service's answers come late.
Silence therefore counts only when a second question, over a new connection, was not answered either, seven
seconds in all (`talia-connect.md`). A refused or reset connection, a name that does not exist and a machine without
a network are no silence: each counts as an outage at once, without a second question. That makes it harder and does not close it: a line that is full for so
long cannot be told from an outage. It gains ten minutes each time, never beyond the 24 hours, and
"Revoke" here ends it. (2) A clock that is set back while talia is off,
or the machine asleep, to a time after the last one that was written down cannot be noticed. Whoever
can do that controls the machine already. (3) Through such a session, as through any, a person can leave
behind something that lasts longer: with a terminal (`talia pair`), an agent, or a scheduled task that runs
at a time; and the list of the tasks shows the addresses of the webhooks that are there. The refusals close the
direct ways, not these.

Such a session can take access away, also that of the owner's other devices ("Revoke", "Revoke others"), and
those cannot come back before the service does. That is on purpose: the owner has to be able to end a
lost computer from afar. The commands on the machine ask for no session and always work.

## Left out

Each of these is refused, never half accepted:

- Development token, managed policy.

For `--mode desktop` and `--dev-url` (given by `talia-server` as the services
`Desktop` and `DevWeb`): the policy, the cookie's name, the pages whose cookie
counts, the day-long startup code and the desktop app's credential
(`desktop.rs`), compared with upstream's recorded values.

`queued-run.edit` with the text `/logout` and no `attachments` signs the
provider out if the queued message has none. `authorize` cannot see that;
the `CommandIntake` of `talia-web` asks for `providers:manage` there.

A payload `authorize` cannot read is answered with `RpcError::Die`. Upstream
fails earlier, when it decodes the request.

## Deliberate differences

A server on a public address is asked by anybody. What a stranger can take from
it is less than upstream allows; no client of upstream's comes near these limits.

- The body of `/api/auth/browser-session` and `/oauth/token`, and of the routes a
  linking server signs in at (`/oauth/mcp/*`, `/api/peer-link/client-pairing`), is
  at most 16 KiB, then 413. Upstream takes 1 MiB, as talia still does from whoever
  is signed in. The app sends a few hundred bytes.
- Such a body has 15 s to arrive, then 408, instead of 300, and only so many may
  be on their way at once, then 503 with `Retry-After` (`talia-server.md`). A
  credential that is good lifts both: `BodyDeadline::vouch_for`, which every check
  of a session, ticket or link's token here calls.
- Bad credentials and bad pairing codes are logged once a minute for each reason,
  with their count and the address of the last. Upstream logs each bad
  credential. `CF-Connecting-IP` is in the line when the peer is this machine, as
  behind a Cloudflare tunnel; nothing is decided by it.
- Whoever approves a device is checked again in the write that trusts it. Upstream
  checks only when the request comes, so a client revoked before its body arrives
  can still approve.

**The right to link a machine, given on a press** (`connect_right.rs`, `POST
/api/talia/connect-right`; upstream has nothing like it). Pairing gives the
standard scopes and not `relay:configure`, so that upstream's switch of T3 Connect
works at the desktop app's own server and nowhere else. talia's app may ask for
that one scope when the person presses the switch. It is added to the row of the
session that asks and to no other; the standard scopes stay what they are, and
nothing gives it by itself.

- The rule goes by the row: a session that is alive, by a pairing code (subject
  `one-time-token`) and with a token (not a cookie), of a client on a desktop whose
  user agent starts with `talia-desktop (`, with every standard scope. So not `cli`,
  `cli-issued-session`, `cloud-connect`, a browser, a phone or a bot. Agents and
  linked servers do not get as far as the route. A bound token shows its key.
- Not by the label "talia desktop": the name of a pairing link takes its place, and
  `talia pair`, the app's own way in over SSH and a link with a name all have one.
  The app has sent that user agent in the exchange since it can pair, and no link
  changes it, so machines that are paired already are known by it too.
- A client that a linked server had a code made for ("… · via …") is refused. Its
  label is the only thing that says so, in rows of upstream too. It cannot get lost:
  `client_code` writes it itself if the caller did not, the code's name goes before
  what the client says, and no session can be renamed. A person who names a link so
  is refused as well, and has the command.
- It is in the log and in Authorized clients, and ends with the session. A renewal
  of a bound token keeps it, being of the same row.
- **It cannot be handed on.** A code with `relay:configure` is refused to a session
  that has it from a press (`Verified::may_give`), as if it did not have it; one that
  has it from its link or from a command hands it on as with upstream. Which it is
  nobody writes down: the token says for good, signed, what its session was made
  with, a renewed one too, and only the press adds to a row. So the right in the row
  and not in the token is one of a press. That survives a restart and ends with the
  session. `POST /api/auth/pairing-token` is the only route that hands on what the
  caller has: codes for links, agents, a linked server's clients and devices of the
  account carry at most the standard scopes, and the exchange, the renewal and the
  tickets are of one code or one session. Upstream's server on the same database
  would not know the difference.
- What it is worth: whoever has the terminal can run `talia connect` there, so the
  right lets the client do nothing it could not do before. But the server does not
  know who holds the app: agent and kind are what the client said of itself. And a
  session of another kind, with `access:write`, can make a code, pair as the app
  and then ask, or run `talia pair --administrative` in a terminal. Take it as a
  rule about which sign-in gets the right, not as a wall between two clients that
  both have terminal and access.
- A link with the machine's Talia Connect address may not carry `relay:configure`
  (`talia pair --connect`, and the app), as it lets in whoever has it, from anywhere;
  an app that was paired with such a link can still be given it by a press. That is
  no wider than what the link gave: its session has the terminal, where
  `talia connect` does the same.
- `ConnectRights` tells `talia-connect` how a session stands: `has`, `press` (it is
  given when asked for), `never`.

The same as upstream's, though one may expect otherwise:

- A socket ticket is good for its five minutes, not for one use: upstream
  (`SessionStore.verifyWebSocketToken`) checks its signature, its end and its
  session, and keeps no list of used ones.
- A client cannot revoke its own session (403, `revokeClientSession`), so a
  browser cannot sign itself out; another client has to.

## Sessions that end with another one (`given.rs`)

talia's own. An app that is in over SSH has a plain session, which must not go to another address. With it the app
asks `/api/auth/pairing-token` for a code with `ownKeyThumbprint`, the key of its own device; the environment says
`ownKeyPairing`. The answer has `endsWith`, the asking session, and `/oauth/token` says `session_id`, so that the app can end
it by its name.

- It may do what the first may, without `relay:configure`, which is refused also when it is asked for by name. Its end is
  never later than that of the first, also after a renewal, and it ends with it. Another key is refused at the code and at
  each request.
- It mostly has `access:write` and `terminal:operate`, as the first one has. So within its days who holds it with the key can
  make an ordinary pairing code, and what comes of that lasts by itself, or put an SSH key back.
- The table `talia_given_sessions` says which ends with which. Of one device each may end each other alone, also one of a
  sign-in before, which its key shows (`given::has_key`). Whoever else ends one ends all of them, as the device would have
  another in a moment. One that is over is only over: to name it does not mean the device. "Revoke all others" keeps all
  that end with the one that asks.
- At the port for the devices of the account at home none of it counts, as the service vouched for nobody: the code is refused
  and used up, the session and its renewal are refused, and stay good elsewhere. No such code is made there either.
- An older talia on the same data does not read that table: there such a session goes on by the rules of any session that
  is bound to a key, and is listed and can be ended like it. Back on this version, its next renewal is refused when the first
  one is over.
- Upstream's web app sends none of this and sees no difference, but for one more entry among the clients.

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

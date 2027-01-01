# talia-connect

Talia Connect works as T3 Connect does: one sign-in, a tunnel of Cloudflare for
each machine that nobody has to set up, and a page (`connect/page`) where all
machines of an account appear. The account service is upstream's own, under our
name (`connect/service`). This crate is the machine's side. Upstream:
`apps/server/src/cloud/`, `cli/connect.ts`.

**Which service.** `place.rs` has the four values of talia's own: the service,
the page, Clerk's public key and the id of Clerk's OAuth client. For another
service, `TALIA_CONNECT_URL`, `TALIA_CONNECT_PAGE_URL`, `TALIA_CONNECT_CLERK_KEY`
and `TALIA_CONNECT_CLI_CLIENT_ID` take their place, all four or none: a sign-in
at one service must not go to another. A link keeps the values that it was made
with, so a server needs the variables only for links that an app brings (below).
The server that the app starts gets the app's; a service has them from its
`service.env`. The app itself signs in without `TALIA_CONNECT_CLI_CLIENT_ID`, the
server also needs that one: without it no app can link the machine.

**The commands** (`command.rs`): `talia connect`, `login`, `status [--json]`,
`unlink`, `logout`, and for a machine that nobody signs in on (below) `--for
<email>`, `request status` and `request cancel`. They write what the user wants;
the server does it, at once if it runs, or else when it starts.

| File in the state folder | What | Written by |
| --- | --- | --- |
| `connect/wanted.json` | that a link is wanted, since when, with which service; without a service when an app brought the link | command, server |
| `secrets/connect-sign-in.bin` | the tokens of the sign-in | command, and whoever renews them, under `connect/sign-in.lock` |
| `secrets/connect-link.bin` | the link, its tunnel, and what the service knows the machine by | server |
| `secrets/connect-request.bin` | what this machine asked an account for, and how that stands | command, server |
| `secrets/connect-tunnel-token.bin` | the tunnel's run token | server |
| `secrets/connect-key.bin` | the key this machine signs with | server |
| `connect/preferences.json` | whether the agents' work is published and webhooks are held; goes with the link | server |
| `connect/status.json` | how it is, for `status` | server |
| `connect/uptime.json` | in which five minutes of the last three days this machine was on; also without a link | server |
| `connect/request.lock` | held by `connect --for`: two take turns | command |
| `connect/ends` | how often a link was ended; locked while the wish and what goes with it change | command, server |

**The sign-in** (`sign_in.rs`) is OAuth with PKCE at Clerk: a browser on this
machine comes back to `127.0.0.1:34338`, or a code is typed in on any device
(`--headless`, and by itself where nobody is likely to sit at this machine:
`Browser::at_hand`). On purpose that is more often than upstream's
`headlessSessionConfig`, which knows only SSH and a missing terminal: also without
a screen on Linux, and in the terminal of a talia or T3 Code server
(`TERM_PROGRAM=t3code`, `T3CODE_THREAD_ID`), which may be looked at from
another computer. There the address would end on a page that cannot be reached,
after the approval. It is kept after linking, as upstream
does, so that `unlink` and a new link need no other sign-in.

**The keeper** (`keeper.rs`) looks at the files every two seconds and does one
thing at a time from what lies there, so nothing depends on the order of
events. It makes the link, lends the tunnel to `talia-tunnel` (`Lent`), and has
a tunnel repaired that no longer leads here. It registers the tunnel with the
service at each start, a minute after a new one, and then every hour. Upstream
does so only at a start; but a machine that is taken out of the account while
its connector runs keeps its tunnel, since Cloudflare does not delete one in use,
and only this question tells it. A link that the service no longer knows closes
the way in at once; half-hourly it asks again whether that was a mistake.

A tunnel whose settings at Cloudflare lead elsewhere is closed, and then
registered again (`Linker::mend`): only then does the service compare the
settings with what they should be and put them right. Its other answer, a tunnel
on request, hands out the one in its records without a look, so asking for that
would never end. The service minds only the rule for this machine's name; with
another rule beside it the tunnel stays closed until somebody removes the rule,
or the machine is unlinked and linked again.

What it takes care of, each once an error:

- A wish that goes while the service is still at it (linking and repairing can
  take minutes): the way in closes at once, the answer is waited for, and a
  machine that was linked meanwhile is taken out of the account again, with some
  tries if the service is away. `unlink` had asked for that before the account
  had the machine. Not if the same account linked it again meanwhile: at the
  service that is one link. What is asked in the short time between the
  service's yes to an app and the app's request here can still hit the new one;
  the app is then told so, and links again.
- A `cloudflared` that does not end. Nobody says "closed" before it is gone: not
  the answer to `unlink`, not the change to a link without a tunnel, not
  `talia connect unlink`, which waits until there is neither link nor status. The
  link and its token go all the same after 20 seconds, and `status` says that the
  tunnel may still be open. `talia-tunnel` goes on trying to end a lent one and
  holds it as open until then.
- A link that cannot be written: each one makes a tunnel at Cloudflare, so the
  next waits two minutes and then longer. That the link is gone counts from
  memory, also when the file cannot say so.
- Another account: the link with the one before ends at once, not when the new
  one is there. With the same account it holds until then, and is asked about,
  repaired and ended like any other (`Course.former`), however often the service
  says no to the new one. After `talia connect login` alone it stays, and `login`
  and `status` say so.
- A 401 while this machine's clock is wrong (by the `Date` of the answer) may
  mean the clock or the link, and the service does not say which. So it is asked
  once more with a note that has the service's own time: a second 401 is about
  the link. While the clock is wrong, `status` says so.

**A link from an app** (`client.rs`, `desk.rs`, `keeper/brought.rs`). An app that
is signed in to this server switches Talia Connect on and off with the seven
routes under `/api/connect/`: it asks the service for a challenge with its own
sign-in, this server signs that it may be linked, the service makes the link, and
the app brings it here. So nobody is signed in on this machine.

- The routes change nothing themselves. They lay the link on the keeper's desk
  and wait; the keeper takes one at a time, between its own work. A client that
  hangs up changes nothing, and two at once take turns.
- `wanted.json` stays the one place that says whether this machine is to be
  linked, whoever linked it. The last explicit act wins: an app's link takes the
  place of the command's wish and the other way round. After an app's link the
  server can repair it, but not make another; that needs an app or `talia connect`.
- Another account than the linked one is refused (409), unless that link was
  taken back by the service.
- An unlink wins over every link that was brought before it, also one that still
  waits: they end with 409. `talia connect unlink` and `logout` are another
  process, and there may be no wish to remove while a link waits. So every end
  raises the number in `connect/ends`, also when nothing is linked. The desk
  remembers the number and the wish it saw last; whoever looks (the keeper, a
  route that brings something) and finds another number, or no wish where there
  was one (an older `talia` only removes it), counts that as an end. What is
  brought after that is wanted again. A wish of `talia connect` overtakes what
  waits in the same way. What an older `talia` cannot do: beside a newer server
  its `unlink` leaves no trace when there is no wish, so a link that only waits
  is made all the same.
- The wish is changed under a lock on `connect/ends`, by commands and server, so
  no end falls between a look and what is written then. An end waits for it 5
  seconds and then goes on without; a link looks at the number again when it is
  written. The number is not in `wanted.json`: a server of an older version that
  still runs would not understand a wish that says "ended", and stay open.
- A link is written in the order wish away, link and token away, link, wish. What
  breaks off in between is a link that nobody wants, and goes at the next look.
- An app gives up after 60 seconds. It has an answer after 50, of which its link
  waits at most 20 for its turn. What was not begun by then is dropped, also when
  the app hung up, and the answer says to link again: the service has already
  taken back what the link before it was known by. If only the service is late, the link is
  there and the answer says that the server goes on; the ordinary repair does.
- The service's address may only be `https://` without a path, as upstream. The
  exception for a service on 127.0.0.1 is `ConnectFeature::on_this_machine`,
  which only tests call.
- **Only with one service** (`Clients::is_ours`), which upstream does not ask: talia's own, or the one that the
  `TALIA_CONNECT_` variables of the server name. T3's phone app, paired with full rights and signed in to T3 Connect,
  links the machine to T3's service when Live Activities are switched on, and that would take the place of Talia
  Connect. It is refused at the proof already, before that service takes the machine in, and again at the link itself.
  There the link's issuer has to be the service's address too, as who may come in is asked of the issuer. Upstream's
  service has no other: both are made of the one name it is deployed under (`infra/relay/src/zone.ts`).
  A machine that is linked with another service since before keeps that link and may renew it.
  That phone shows the message of the 400 (`EnvironmentHttpBadRequestError`), leaves its switch off, does not ask again
  and keeps its connection. For it any other status ends the same, but for the words, so the 400 is upstream's own.
  While such a machine is paired with full rights, Live Activities cannot be switched on for the phone's other machines
  either: one refusal keeps its setting from being saved. A phone paired by `talia pair` has no `relay:configure`, does
  not ask for a link and is not concerned; the code that the server prints at its start gives full rights.
- `talia connect unlink` has no sign-in to tell the service with. It ends the
  link here, says that the account still lists the machine, and names the page,
  or `talia connect login` and `unlink` again.

**A machine that asks** (`request.rs`, `command/requests.rs`,
`keeper/asking.rs`; upstream's `HostEnrollment.ts` and `connectRequest.ts`).
`talia connect --for <email>` asks the account with that address to add this
machine. It proves itself with its key only. Somebody signed in to the account
sees the request, compares the code, and approves it; the server here, which asks
every 10 seconds for half an hour and then once a minute, makes the link with the
challenge that comes with the yes. The code is 40 bits of a hash of the
request's id and this machine's key, computed as upstream does.

- A request becomes a link in one place, `Desk::link`, under the lock on
  `connect/ends`, and only if it is still the open one by its id. The record has
  the number of ends that it was made under. So it is over after any `unlink` or
  `logout`, also when nobody could remove the file, or when it came back. A record
  that knew a wish is over when there is none any more: an older `talia` does not
  count its ends in every case. When the number cannot be read, nothing is linked.
- `--for` reads that number before it asks the service, and looks again before it
  writes the record. What was ended between is withdrawn at the service and never
  asked after. Upstream holds its lock across the question instead; here an end
  need not wait for the service.
- `cancel` counts when the service has said so. If the service is away it fails,
  and the request stays, as upstream. `unlink` and `logout` end it here first and
  then tell the service, for 5 seconds at most.
- The service uses up an approval before it links. When the link then fails, the
  request ends as `failed` and a new one is needed, as upstream.
- An approval that is used up at the moment of an `unlink` leaves the machine in
  the account's list, without a way in. This machine cannot take itself out: the
  service has no such request for a machine without a sign-in. The service
  answers a `cancel` that comes too late as any other, with 200 and `linked`, and
  then `unlink` says so; after an app's unlink the log does.
- The server writes its process id into the record when it takes it up. `--for`
  waits for that up to 5 seconds, since a server of an older version that still
  runs knows no requests.
- The link is as one that an app brought (`wanted.json` without a service), with
  the request's id, so `status` can say where it is from.
- The address goes to the service and nowhere else: the record, the texts and
  the log have `t***@example.com`, and `Address` prints nothing in `Debug`.

**Reachability** (`reach.rs`) asks for `/.well-known/t3/environment` the way a
phone goes, and tells why when that does not end here. When an app asks, some
seconds after the tunnel changed, and every five minutes. What was found is told
with the link's state as long as it is about the program that runs now.
`internet.rs` is what asks for real; its tests run it against an HTTPS server on
127.0.0.1, as a stand-in once hid that it never sent anything.
Each request connects anew: after the network changed a kept connection can be
dead, and that would look like an address that does not answer.

It looks once more after 15 seconds when Cloudflare had no live connection (530
with 1033) or there was no network. A program that reports connections while
Cloudflare knows none for two minutes is started again (`dead.rs`,
`Lent::restart`); each time that did not help doubles the wait, up to an hour,
and a good look ends that. After a machine was switched off and on again some of
Cloudflare's servers answer 530 for a minute or two. The app then shows the red
line with "Restart talia", as upstream's does, until the look at two minutes at
the latest finds it well.

**What only the service can put right** (`overdue.rs`): a check asks the keeper to fetch the tunnel again. The tunnel
stays open unless the answer has another tunnel or token.

- A name that public DNS has not had for five minutes, with a connected program. The proof then says `dnsMissing`
  (upstream's word, from after the pin), and only a service with patch 0014 of `connect/service` makes the name again;
  one without it answers from its records, and nothing changes.
- A tunnel without a connection for three minutes while the edge answers, counted from the last connection, one that
  came and went between two checks too. The app then says that it is stuck, as
  upstream's does after the pin; asking for it is ours. A service without the patch replaces a deleted tunnel too.

Each has waits of its own, and only an ask that is sent counts: the next one comes after 30 minutes, then an hour,
doubling up to six hours, also when the service or Cloudflare is what fails. A check that reaches this server starts
at 30 minutes again.

Where the terminal or the log says that it does not work, "More info" names the heading of
`docs/connect-troubleshooting.md` that helps (`guide.rs`; the app has its own list, and a test compares
each with the headings).

`talia connect` and `talia connect status` ask the server that runs for a look (`command/looks.rs`), with a
session of two minutes. `connect` asks for a minute and then fails, as upstream's does. Upstream also fails for
an address that is only not known yet; here that is no failure (exit code 0, as before) while the address is new:
the causes `dns_failed`, `no_connector` and `connector_not_ready`, unless this machine had the same address for ten
minutes before the command. `status` always ends with 0, as upstream's. It waits up to
40 seconds for the look, as upstream's, and says so on a terminal.

**What the service may ask** (`asked.rs`): `/api/t3-connect/health`, and
`/api/t3-connect/mint-credential` for a code for one device's key. Both take
only questions signed with the key that the service gave when the link was made,
for this machine and this user, once. Whether a new device needs the owner's yes
is `talia-auth`'s matter.

**Webhooks** (`hooks.rs`; upstream's `RelayDeliveryProof.ts` and
`relayHookBaseUrl`). The service has a lasting address for the webhooks of each
machine, `<service>/v1/hooks/<16 digits>/<hook>/<token>`, and passes on what comes
there. `RelayHooks` (in `talia-kernel`) gives `talia-schedules` that address, and
says of a request whether the service passed it on. Anybody can call the machine's
own name with the service's headers, so they count only with a note signed with the
service's key for this machine, this hook, this delivery and its time, at most 25
hours old. Otherwise the request is one that came here itself.

The digits are read from the machine's name. Upstream reads them from the tunnel's,
which talia does not keep; the service ends both with the same ones.

There is no lasting address while its tunnel is closed: with a tunnel of the user's
own, which goes first, or when the account took the machine back. Upstream has no
tunnel of the user's own, and shows the address of a link that was taken back. The
keeper marks the change for who shows the address. A note that does not count is one
line in the log at `debug`, with the reason and never the note.

If the owner wants that, the service keeps for a day what comes while this machine
is away. `waker.rs` (upstream's `HeldHooksWaker.ts`) asks for it three seconds
after the tunnel connected, with three more tries. It asks only while the tunnel is
known to lead here. Upstream does not look. Without rules `cloudflared` answers with
503, and the service keeps the webhook. But when the rules in force are only the one
for every name, `http_status:404`, and none for this machine, it answers with 404, and
the service takes that for delivered.

## Notices on the phone (Web Push)

A phone's browser gets a notice from its maker's push service, also while the page is closed. The page asks
the browser for a **push address** (an address at that service and two keys for the text), gives it to the machines, and
a machine sends to it. Three parts: the service (`connect/service`, patch 0011), the machine (`crates/talia-notices`) and the page
(`connect/page`, patch 07; its README has the files). T3 has no Web Push; its rules for when to call are taken over.

**The contract.** `N` is `/api/connect/notices` on the machine; it is announced as the capability `phoneNotices`, which T3's page and an
older page of ours do not look at.

| Who asks whom | Route | Who may | What goes over |
| --- | --- | --- | --- |
| machine, service | `POST /v1/environments/<id>/web-push-signature` | a linked machine, with its own credential (`t3env_…`), for itself; 10 a minute, counted by its public key | there: `{audience?}`, the origin of a push service. Back: `{publicKey, signature?}`, without an audience the key alone. 400 another address, 401, 429 with `retry-after`, 503 with a sentence: no key, or closed |
| page, machine | `GET N` | a session with `orchestration:read` that is not an agent's or a linked server's (`mcp-client`) | back: `{publicKey, on, onlyWhenNeeded}` for this device alone; never an address. The machine asks the service for the key, at most once a minute. Without one: `{publicKey: null, reason, on, onlyWhenNeeded}`, below |
| page, machine | `POST N` | the same | there: `{publicKey, address, keys: {p256dh, auth}, onlyWhenNeeded}`. Kept with the public key it is good for. The same address under another device is dropped there. The refusals are below |
| page, machine | `POST N/off` | the same | there: `{}`. This device's address is forgotten |
| page, machine | `POST N/test` | the same | there: `{}`. One made-up notice to this device alone, tried once, every ten seconds at most; the answer says how it went |
| page, machine | `POST N/looking` | the same | `{threadId or null}`: what is open and visible on this device. Holds for a minute, the page repeats it |
| machine, push service | `POST <address>` | | the encrypted text (RFC 8291), `Authorization: vapid …`, `TTL`, `Urgency`, `Topic` (a hash of the thread) |

There is no `PUT` and no `DELETE`: the page asks from another origin, and a talia server allows such a page `GET` and `POST` only, as upstream's
does (`talia-web`, `reply.rs`). Each `POST` has to be JSON, so a form of another site cannot send one. A `POST` that worked answers `{"ok": true}`.

Every refusal has a `reason` and a sentence. The page goes by the `reason`:

| `reason` | Status | When |
| --- | --- | --- |
| `notLinked` | 409 | this machine is in no account, or the service answers 401 |
| `noKey` | 503 | the service answers `RelayWebPushNotConfiguredError`, or 404: it is older than this |
| `closed` | 503 | the service is closed (its `RelayEnvironmentLinkUnavailableError`) |
| `serviceAway` | 503 | it does not answer, or something else |
| `otherKey` | 409 | the phone's address is good for another key than the service has now: subscribe anew |
| `addressRefused` | 400 | an address outside the list, or keys that are none |
| `tooMany` | 409 | the machine has its 20 |
| `unkept` | 500 | the machine's disk did not take it. A new address is dropped then; one that was to go gets nothing any more, but may be back after a restart |
| `off` | 409 | `test` and `looking`: this device has no notices here |
| `tooSoon` | 429 | `test`: the last one was less than ten seconds ago |
| `gone` | 409 | `test`: the push service does not know the address any more; it is forgotten |
| `pushServiceRefused`, `pushServiceAway` | 503 | `test`: it said no, or could not be reached |
| `notAllowed` | 403 | the session is an agent's or a linked server's |
| `malformed` | 400, 415 | not a request of this route |

The first four are also those of `GET N`, with 200. No session is 401, one without the scope is 403, as everywhere.

**The message** that a machine encrypts, for the page's service worker:

    {"v": 1, "environmentId": "…", "threadId": "…", "kind": "approval", "title": "…", "line": "…"}

- `kind` is `approval`, `input`, `finished`, `failed` or `test` (then `threadId` is `null`). `title` and `line` are plain text, cut to 120 characters each, so it always fits
  in the 4 KB of a notice.
- `v` goes up when an older worker would read it wrongly. A new field or `kind` alone does not raise it: a worker shows `title` and `line` of a
  `kind` it does not know.
- What a worker cannot read (another `v`, no JSON, a field that is missing) is a notice all the same: "Talia", "Something happened in one of your
  threads." A tap opens the page's start.
- A tap builds the thread's address on the page's own origin from the two ids, each encoded. There is no address in the message, and one
  that stood there would not be opened. So Apple's declarative form, which needs one, is not used.
- `tag` is made of the two ids, so a newer notice of a thread takes the older one's place.

A guest has no session of `talia-auth` at all, so every one of `N` answers 401.

| What | Where | Forgotten |
| --- | --- | --- |
| the signing key | the service, a secret of the Worker; its maker is `connect/service/push-key` | when it is replaced: phones subscribe anew by themselves at the next opening |
| a signature | the machine, in memory, until an hour before its end | with the link, at a restart, when a push service says 401 or 403 |
| a push address | the machine, a file in `secrets/` that only the user can read, by device: the thumbprint of its key, or the session of a client without one. Never in a log, an error, `Debug`, an answer | the phone turns it off or signs out; its device or session is revoked or removed; **the last session of its key ends, unless the key is in `auth_connect_devices`** (only what came over Connect is, and only that can be revoked by name later); a client without a key: its session ends; the link ends, also when the service no longer knows it; the push service says 404 or 410; the device was not here for 14 days |
| what was announced last, for each thread | the machine, beside it | with the thread |
| that notices are on, "Only when a thread needs you", whose they are, and the ids of the machines that have the address | the phone's browser; the option also the machine with the address | when it is turned off, or signed out |
| the browser's own subscription, and the notices still shown | the phone's browser | at the same moment. Did that fail (no network), it is tried again at every opening of the page while the notices are off. **If the page is never opened again after that**, notices arrive until the machine forgets the device: at most 14 days after the last visit |

- **Which addresses.** `https`, port 443, no user, no redirect followed, and the host one of: below `push.apple.com`,
  `fcm.googleapis.com`, `updates.push.services.mozilla.com`, below `notify.windows.com`. The sources are in
  `pushServices.ts` of patch 0011. Checked on the parsed address when it is stored **and** when something is sent. The tests' own
  stand-in comes in as a list given to the constructor, like `ConnectFeature::on_this_machine`: no setting, no variable.
- **How many.** One address for a device (a new one replaces it), 20 for a machine; the next is refused in words.
- **What stands in it.** The thread's title, and below it T3's line `<what happened>: <project>`. Nothing else: no text
  of the agent, no command, no file, no code. One about an approval only opens the thread.
- **When.** T3's `projectThreadAwarenessV2` and `agentActivityAlerts.ts`: a thread begins to wait for an approval or an answer, or
  finishes or fails, at most two minutes ago. The first look after a start only learns how things stand; what changed while
  the server was off is compared with what was announced last, so nothing comes twice. "Only when a thread needs you" leaves out what
  finished, as T3's words say. A newer notice of a thread takes the place of the older one, on the phone (`tag`) and on its way (`Topic`).
- **A phone with several machines** has one address, good for one public key. The page gives it only to machines that name the same key. If all that
  answer name another one than the phone has, it subscribes anew; if they differ it leaves things as they are. A machine keeps the key beside each
  address and does not send when the service has another one by now; the address waits for the phone's next visit.
- **Only machines of the account.** The page gives the address to a machine only when the account's list names it. One that is just paired is told
  nothing, and the page says why. While the list is not there yet, nothing new goes out and nothing is taken back.
- **Turning it off**, and signing out, is for the whole phone: the page tells each machine it reaches (`N/off`) and calls `unsubscribe()` in
  the browser. So the address is dead also for a machine that is off just then, which learns it by the 410 of its next notice.
  Clerk loads the page anew when somebody signs out, and the account's machines are never connected in that new page. So there the page tells
  them with the address and token that it still has stored for each, before it lets go of them. That token lasts an hour and is renewed while the
  page is used; with one that has ended the machine is not told, as if it were off.
- **Another account on this phone** never gets the first one's address. "Use another account" on `/connect` signs out without loading anew, and
  the same clean-up runs there. The page keeps whose notices they are: when somebody else is signed in at an opening and it never saw the sign-out,
  they end before that account becomes active. An address that could not be ended is marked, and whoever turns the notices on next gets a new one.
  Two tabs share the address and may be signed in differently (the app on the home screen beside a browser tab, or one that hears of a sign-in
  late). A tab whose account is not the one that the notices belong to changes nothing of them and asks no machine; only "off" counts also
  while a tab does not know yet who is signed in.
- **A machine that leaves the account** may have been taken over. It keeps the addresses if it likes, and any linked machine's signature
  fits, as all share one key. So the page subscribes anew when a machine it gave the address to is no longer in the account, at once or at its next
  opening, and gives the new address to the others. One that it is still paired with is told `N/off` first, and does not get the new one.

**The rules, one by one.**

| Rule | Held by |
| --- | --- |
| The machine encrypts, the service sees neither titles nor push addresses | The route takes an origin and refuses anything longer. It does learn which push service a machine sends to, and when it asks: about twice a day, and when the page is opened. For Microsoft the origin names a region too |
| The key is never shown | Made and stored in one go; tests make their own; `inspect.ts` names the public key only |
| A signature: closed list, at most 24 h, linked machines, a limit | 11 to 12 hours; the list and the credential above. An unlinked machine is refused at once, or after 30 seconds by a part of the service that still remembers it, as at all its routes. What it had before is good until it ends, but it has no addresses any more |
| Addresses only to machines the phone is connected to, over the signed-in connection | The page sends `POST N` only over an open connection, and an address only to a machine that the account lists. The service has no route for them |
| Forgotten | The table above. A machine that is off when the phone signs out keeps a dead address ("Turning it off"). **Not covered**: a sign-in that ends elsewhere, below. One that is taken out of the account while it is off learns it at its next question to the service, before it can send; one that is on, within the hour |
| Only to push services | Above, twice |
| Who may subscribe | `GET N` above |
| What stands in a notice | Above |
| T3's push route stays off | `APNS_ENABLED=false`, no key of Google's; the rehearsal looks |
| Visible on that phone: no notice | `N/looking`. The machine then sends nothing, since a notice that arrives has to be shown: Apple takes the permission away otherwise |

Decided on the way, and not in the task:

- A Connect device's session lasts an hour, and the notices are for when the page is closed. So the address goes with the
  **device** and not with that session, as long as the device can be revoked by name.
- **A sign-in to the account that ends elsewhere reaches no machine**: a lost phone whose session was ended at Clerk, a person who was locked there.
  Clerk tells the service only of a deleted account (its links then end, and with them the notices), and the service
  does not know the phones. The titles go on to that phone. What ends it: "Revoke" for the device on each machine. By itself it ends 14 days after the
  phone was last connected.
- With approval of new devices off, a revoked phone that is still signed in to the account may come back, and is announced
  (`talia-auth.md`). Its page then turns the notices on again there. To end that: end its session at Clerk before revoking it, or turn approval on.

## Other than upstream

- While the account service is out, devices that it let in before go on for up to a day, at the direct
  addresses and through the tunnel (`outage.rs`, the rules are in `talia-auth.md`). It announces the first as
  `connectOutageRenewal` and the second as `connectOutageTunnel`: a server from before the second says no
  at its tunnel. Both names have to stand in `ADDED_CAPABILITIES` of `talia-contracts` too, or no client hears of them: the
  servers up to 2026-12-31 had all of this and told nobody. A test in `run.rs` of `talia-server` now looks at every
  name that a feature announces. This server asks `GET /health` of the service itself, on a new connection, when a device
  wants to go on; those who ask meanwhile, or within five seconds of the answer, share it. Out is no answer or a 5xx, and also when this machine has no network.
  Silence (nothing in time, or no answer of the DNS) counts only the second time: after three seconds it is asked
  again over a new connection, and for four more seconds the first clear answer to either question decides. A
  refused connection or a 5xx is one: it counts as out at once, to the second question too, though the first might still
  be answered. The seven seconds have to stay well under the ten that the app gives a request, installed apps too. The five seconds are counted on both clocks, since one of them stands
  still while the machine sleeps. A proxy that refuses the
  way (`CONNECT`) is not out, whatever its reason: which status it said is not known here, so also one
  that says it cannot reach the service. A SOCKS proxy that refuses cannot be told from silence, and
  counts as out. What this machine lacks itself (no file or memory left) is not out. "No such address here" is: it is
  also what a machine without IPv6 says last of a service that refused it over IPv4, and the two cannot be told apart. A 4xx, a redirect, another kind of page, and one with a
  foreign certificate (a hotel's sign-in) are not. A service that was closed for good answers there,
  so it is not out. A service whose `/health` answers while its sign-in is broken is not out either:
  then all of it stops within the hour, as it did before.
  `talia connect status` names the devices and the time (`letInWithoutConnect` in JSON).
- **Devices of the account at home without the tunnel** (`home.rs`): `accountDevicesAtHome` of the preferences, off at first, in
  `devices-at-home.json` with the account's user. It ends with the link (also `talia connect unlink`), when the machine is
  taken out of the account (there the keeper takes the file away before it writes the link, so a full disk does not keep it
  open), and with another account, and does not come back by itself. It stays in an outage.
  Turning it on needs `relay:write` and `access:write`, and not a session that goes on without the service; turning it off only
  `relay:write`. Turning it off comes before all else: it waits for no other change, reads no preferences, and ends an
  opening that is under way. Where the file cannot be removed the port is shut all the same (`Files::held_shut`, in memory):
  the answer is an error that says that it opens again at the next start, and the removal is tried again until it works.
  Taken out of the account, the machine learns of it when it next asks the service, an hour to 75 minutes later at most.
  `accountDevicesAtHome` may be asked for alone, and then nothing of upstream's is touched. The
  state has `accountDevicesAtHome` and `homeAddresses` only where the server can open it, also when the preferences cannot be
  read. The commands have no switch for it; `talia connect status` says that it is on. The port is `talia-server`'s, who gets in is `talia-auth`'s.
- Upstream gives a tunnel that the command line made back at each shutdown,
  because Cloudflare bills by the tunnel. Here it stays, and the name of the
  machine with it. The service removes tunnels of machines that are long away;
  the next start asks for another one.
- The tunnel leads to the ordinary listener and goes through the same checks as
  `talia tunnel` (`talia-tunnel.md`): where it may lead, what is closed without
  a session, and nothing at all for a server with a test session. The user's own
  tunnel goes first; `talia connect` does not begin while there is one.
- `unlink` closes the way in before it asks the service, and asks it also when
  this machine has no link: the last time it may not have answered.
  Where no server runs it removes the link itself, under the lock and before it
  asks: one that an app brings meanwhile, with a server that has just started,
  stays, and `unlink` says so.
- Without a server every command first ends the `cloudflared` that a killed one
  left, as `talia tunnel` does; what takes its port next would be public.
- A tunnel without an id is refused. Upstream takes one and has it repaired at
  each start; its service has always named one.

- An app does not say what name its tunnel has, and `talia-tunnel` has to know it
  before the tunnel opens: a request that comes through it must not pass for one
  of this machine. So after a link from an app the service is asked for the tunnel
  (one request more than upstream), and the run token that the app brings is not
  kept. A tunnel without an id is no problem on this way.
- What the app shows of a check says "Talia Connect" and names commands of
  `talia`. The cause, which the app goes by, is upstream's, and so are all other
  messages of the routes, also where they say "T3 Connect". What the account
  service says no with is told in talia's words.
- Whether the machine is usually on (`uptime.rs`; the descriptor's `alwaysOn`) is
  worked out as upstream does, in the file `connect/uptime.json` instead of among
  the secrets, and told to those who ask this server. The account service does not
  get it: its health answer and the link's proof carry the descriptor without it
  (`Asked::descriptor`). Upstream sends it there, where nothing uses it.
- Not in a check: whether a Tailscale exit node is the reason (only a hint in the
  words). The tunnel's address is not written for the command line either
  (`tunnelChanges`): `talia connect status` has a file of its own.
- Upstream says "no network" only when no address of the name had a way there;
  here the last one tried is enough.
- A preference is not kept when the link was ended meanwhile.
- The state of a link (`GET /api/connect/link-state`) says two things more, which
  upstream's schema passes over (`expected/state.json`): `connectRight`, how the one
  who asks could come to `relay:configure` (`talia-auth.md`), and `connectCommand`,
  how `talia connect` is called on this machine: named as every command
  (`called.rs` of `talia-service.md`), for an app to show with a button to copy it.
- `connect` and `connect --for` have a server run in the background when none has
  the folder, as upstream's do (`Host::background`, which is `ensure.rs` of
  `talia-service`). `--for` starts it after the account was asked, and fetches
  `cloudflared` at the same time; upstream fetches it before it asks. A server
  that runs is never restarted: it sees the wish by itself, upstream's only when
  it starts. Both refuse `sudo` before anything else (`Host::may_run`). While the
  user has a tunnel of their own `--for` refuses, and an approval that comes then
  waits until that is gone.
- `talia serve` is only advised where no service for this data is there
  (`Background::Failed`). One that is there and does not start (`Stuck`) may
  still come up by itself: then `connect` ends with 1 and takes back the wish it
  made, as upstream's `restoreServiceEnv`; a link from before stays. A request
  stays too, because it waits for a yes anyway.
- That the service is away for a moment is logged and not shown in `request
  status`, as upstream; talia then also keeps to the time in `retry-after`.

## How it is proven

`tests/upstream/record.sh` runs upstream's own code: 186 steps of its handling
of the service's questions, and the requests, proofs and meaning of 18 refusals
of `CloudLink`, 20 answers about a machine's request, 125 requests of an app with what the service hears of each, and
what 86 findings of a check mean, when it looks and has the connector started again in nine courses of events, which of 40 requests on a webhook count as the service's, when it asks for held ones, and which of 14 courses of days make a machine
one that stays on. The tests hold ours against the answers. The rest runs against a
stand-in for the service on 127.0.0.1.

## Missing

- Publishing what the agents do (upstream's notifications and Live Activities).
  The switches for it are kept and told, and the service hears of them.
- Notices on the phone: nobody has seen one arrive on a real iPhone or Android phone yet.
- The code for another device needs the device grant of Clerk's OAuth client,
  which talia's own has. At a service without it, a machine without a browser is
  signed in with `talia connect --browser` and `ssh -L 34338:127.0.0.1:34338`.

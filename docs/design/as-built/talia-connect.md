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
with, so a server never needs the variables.

**The commands** (`command.rs`): `talia connect`, `login`, `status [--json]`,
`unlink`, `logout`. They write what the user wants; the server does it, at once
if it runs, or else when it starts.

| File in the state folder | What | Written by |
| --- | --- | --- |
| `connect/wanted.json` | that a link is wanted, since when, with which service | command |
| `secrets/connect-sign-in.bin` | the tokens of the sign-in | command, and whoever renews them, under `connect/sign-in.lock` |
| `secrets/connect-link.bin` | the link, its tunnel, and what the service knows the machine by | server |
| `secrets/connect-tunnel-token.bin` | the tunnel's run token | server |
| `secrets/connect-key.bin` | the key this machine signs with | server |
| `connect/status.json` | how it is, for `status` | server |

**The sign-in** (`sign_in.rs`) is OAuth with PKCE at Clerk: a browser on this
machine comes back to `127.0.0.1:34338`, or a code is typed in on any device
(`--headless`, and by itself over SSH). It is kept after linking, as upstream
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
  had the machine.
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

**What the service may ask** (`asked.rs`): `/api/t3-connect/health`, and
`/api/t3-connect/mint-credential` for a code for one device's key. Both take
only questions signed with the key that the service gave when the link was made,
for this machine and this user, once. Whether a new device needs the owner's yes
is `talia-auth`'s matter.

## Other than upstream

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
- Without a server every command first ends the `cloudflared` that a killed one
  left, as `talia tunnel` does; what takes its port next would be public.
- A tunnel without an id is refused. Upstream takes one and has it repaired at
  each start; its service has always named one.

## How it is proven

`tests/upstream/record.sh` runs upstream's own code: 186 steps of its handling
of the service's questions, and the requests, proofs and meaning of 18 refusals
of `CloudLink`. The tests hold ours against the answers. The rest runs against a
stand-in for the service on 127.0.0.1.

## Missing

- Publishing what the agents do (upstream's notifications and Live Activities),
  webhooks that are held while the machine is off, and the app's own
  `/api/connect/*` routes: the native app links nothing yet.
- The code for another device needs the device grant of Clerk's OAuth client,
  which talia's own has. At a service without it, a machine without a browser is
  signed in with `talia connect --browser` and `ssh -L 34338:127.0.0.1:34338`.

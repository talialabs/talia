# talia-tunnel

A Cloudflare tunnel of the user's own, which leads one public address to this
talia. The user makes it at Cloudflare and talia gets its run token, or talia
makes it with an API token.

- `talia tunnel setup --token-file <file> --address https://<host>` copies the
  token to `<state>/secrets/tunnel-run-token.bin` (mode 600, in the folder that
  no file view of a client opens) and writes `<state>/tunnel/setting.json`. A
  running server sees the setting within two seconds; any other one takes it up
  when it starts, so also under `talia service` after a restart of the machine.
  A token file of another user is refused, and one that others can read is told.
- `talia tunnel status` shows what the server writes to `tunnel/status.json`:
  also that Cloudflare refuses the token (after the fourth time), or that there
  is no connection.
- `talia tunnel remove` forgets both files and waits until the program is gone.
  A tunnel the user made stays at Cloudflare.
- `talia tunnel setup --domain example.org [--name talia]` makes one (`made.rs`,
  `cloudflare.rs`). The API token comes from `--api-token-file` or standard input
  and is written nowhere. In this order: is the domain an active zone the token
  can see, has the name no DNS record of any type, the tunnel (its rules are
  talia's, `config_src: local`), its run token, the DNS record. What was made is
  in `tunnel/made.json` before the next step, so a setup that breaks off takes it
  back, or says what is left. No call changes a record.
- `talia tunnel remove --api-token-file <file>` deletes what `made.json` names:
  the record only if it still is a CNAME of that name to that tunnel, and the
  tunnel once no connector holds it. Without the token it only closes the tunnel
  and says what is still there.

## The connector (`connector.rs`, after `ManagedEndpointRuntime.ts`)

`cloudflared tunnel --config <ours> … run --token-file <file>` as a child in a
process group of its own. The token is in no argument, no variable and no log
line. The environment is cleared but for a list of names, `HOME` is
`<state>/tunnel`, and the configuration is talia's file, so `~/.cloudflared` and
`TUNNEL_*` of the user's other tunnels have no part in it. Post-quantum key
exchange is on, as upstream has it. A program that ends is started again at once
and then after 1, 2, 4 … 60 seconds; half a minute of service starts the count
anew. After three failed starts over QUIC, or thirty stalls in five minutes, it
goes on over HTTP/2. What ends is the group, so also what a wrapper script
started, and the entry in the ledger goes only when the group is empty.

**One left by a killed talia** still leads to talia's port. It is ended by every
start of talia before the first request is answered, whatever is set up then, and
by each `talia tunnel` command while no talia runs. This goes through the ledger
of `talia-opencode`: only a process this state folder recorded, with the same
pid, start time, group and command line. Until one of these happens it stays
open; under `talia service` systemd ends it with the service.

**When it is open.** A connection is not enough: the state is `connected` once
Cloudflare's settings have come and lead here, or five seconds have passed
without any. Then talia's own rules hold, which always lead here: a mistyped
address is not noticed, and `setup` says so.

**Where it may lead.** A tunnel configured at Cloudflare (`config_src:
cloudflare`) sends its rules after it connects, and they replace ours. So talia
reads the rules the program reports (`/config`) when it connects, when they
change and every half minute. Every rule must be `<host>` to
`http://127.0.0.1:<talia's port>` or `http_status:…`, without a Host header of
its own, SOCKS or bastion mode. Anything else ends the program for good, and
`status` names the rule.

What this does not cover:

- Between new rules and the look at them they are in force for a moment. Whoever
  can change them has the user's Cloudflare account.
- Private network routes (WARP) are not in `/config`. An account that routes one
  through this tunnel reaches this machine's network. Do not add any to it.
- talia takes another port when 4773 is taken. The tunnel then leads to the
  other program until the first look, and is ended. Start talia with `--port
  4773` (the service does) to have it fail instead.

**A lent tunnel** (`lent.rs`). Talia Connect gets a tunnel from its account
service and lends it here: `TunnelFeature` provides `Lent`. The same connector
holds it open, with the same check of where it leads. One is open at a time, and
the user's own goes first. `status.json` is only about the user's own.
`Lent::restart` has its program end and another start, for when the lender knows
that Cloudflare lost it.

**The program** (`relay_client.rs`, after `relayClient.ts`): the one
`T3CODE_CLOUDFLARED_PATH` names, else talia's own copy of the pinned 2026.12.2 in
`<base>/tools/cloudflared` (HTTPS from GitHub, SHA-256 checked), an older copy of
it, or one on `PATH` from 2026.10.3 on. If there is none, it is installed without
a question: setting up a tunnel asks for it.

The app's `cloud.getRelayClientStatus` and `cloud.installRelayClient`
(`calls.rs`) answer about the same program, as upstream's.

## Who gets in (`talia-server/src/tunnel.rs`)

Requests from the tunnel arrive at the ordinary listener from 127.0.0.1. While a
tunnel is set up, one with the tunnel's `Host` or with any of `CF-Ray`,
`CF-Connecting-IP`, `CF-Visitor`, `CF-IPCountry` and `CDN-Loop` is marked
`ViaTunnel`; its forwarding headers are dropped and set anew, so its address is
never this machine's. Plain HTTP is sent to HTTPS. A server with a test session
never opens a tunnel.

Without a session, and why:

| What | Why it may be open |
| --- | --- |
| the web app's files | the program, no data |
| `/.well-known/t3/environment` | name, version and features; a client reads it before pairing |
| `/api/auth/session` | says whether there is a session |
| `/api/auth/browser-session`, `/oauth/token` | take a pairing code: 60 random bits, once, five minutes |
| `/oauth/mcp/register`, `decision`, `token`, `revoke`, `/api/peer-link/client-pairing`, `/api/links/thread/*` | linked servers, with a pairing code or the link's token |
| `/.well-known/oauth-*`, `/oauth/mcp/authorize`, `approval` | what an outside MCP client reads before its sign-in, and what the approval page shows: names, no data, and no redirect to a client's own address (`talia-peers.md`); access comes from `decision` only |
| `/mcp`, `/mcp/up/*` | bearer token of an agent or a link |
| `/api/t3-connect/health`, `mint-credential` | questions signed by the account service of Talia Connect, once each (`talia-connect.md`) |
| `/ws`, `/ws/voice`, `/api/preview-stream/ws`, `download` and `upload`, `/api/device-hub/*` | take a session or a ticket of it: five minutes, as often as wanted, not after the session ends |
| `/api/voice/synthesis/audio` | random token of a text that is being read |
| `/api/voice/cloud/openrouter/callback` | secret state of a sign-in that was begun with a session |
| `/api/hooks/{id}/{token}` | webhooks of workflows, token in the address |
| `/api/assets/*`, `/api/attachments/upload/*` | signed addresses that expire |

Every other route is closed before its handler is asked, also one that is added
later: `every_route_is_closed_to_the_internet_unless_it_is_listed`.

## Missing

- Upstream keeps the change to HTTP/2 over restarts, writes the program's output
  to a file of its own and hands over between two programs on an update.
- The connector was never run with a run token of Cloudflare: the tests have a
  script in the program's place. A quick tunnel in front of a talia of its own
  was tried once (Dec 22): sign-in and `/ws` work through the real edge, every
  closed route answers 401, forged forwarding headers change nothing.
- `setup --domain` was never tried with Cloudflare: the tests have a stand-in
  for its API, written after the API's reference.

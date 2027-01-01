# talia-peers

Links to other environments (T3 Code or talia), in both directions. A link
belongs to the side that made it: it holds a token of the other one. Two
machines that hand work both ways have two links.

## What exists

- **Making links** (`links/`): `peerLinks.list`, `names`, `link`, `unlink`,
  `pairClient`, `pairLink`. The table is upstream's `peer_environment_links`; the
  token is `secrets/peer-link-<32 hex>.bin`, mode 600.
  `PeerLinks::outside_a_server` is the same for `talia environment link|list|unlink`.
- **Letting one in** (`accept/`), a link or an agent from outside: the two
  `/.well-known/oauth-*` documents, `GET /oauth/mcp/authorize` (on to the app's
  `/connect-agent`), `POST /oauth/mcp/register`, `approval`, `decision`, `token`,
  `revoke` and `POST /api/peer-link/client-pairing`. A person approves with a code from the
  settings or, signed in in that browser, with one click. An agent's token gets into `/mcp`
  alone and ends after thirty days; a link's is renewed by use. Over the public tunnel
  two things are stricter than upstream (`Accept::asked`, `asked_on_a_page`): a request
  that is not in order gets a page or an error, never a redirect to the client's own
  address, which nobody vouched for; and another environment's link cannot be approved
  on the page, only with a code, as `links/sign_in.rs` does. The key of client ids is
  `secrets/mcp-oauth-signing-key.bin`, as upstream's.
- **Reading a thread there**: the link asks `GET /api/links/thread/stream`, `history`
  and `item` of the other side; `peerLinks.subscribeThread`, `threadHistoryPage` and
  `threadItem` give it to the web app. This side answers the same three routes.
  `acceptCompactItemBodies` of `threadHistoryPage` is talia's own (upstream has it for the stream alone): it becomes
  `compactItemBodies=1` of the route, and a side from before leaves it and sends the page whole.
- **Tools there** (`calls/`): `LinkedEnvironments` of `talia-kernel`. `talia-mcp` checks the
  caller here and gives the call over; the other side sees a link, never the user, and
  checks again: the link's access is the most it may do, and work a link started
  stays within that link (`linkOrigin`).
- **Asking for a link** (`requests/`): `t3_environment_link` shows the user a card,
  `peerLinks.answerRequest` answers it. The code goes from the card to the other
  machine; the agent never sees it.
- **Tasks there** (`tasks/`): `RemoteTasks` follows each task whose thread is in a linked
  environment until its result is here: brings the result and open questions to the
  parent, passes on Stop, makes a follow-up of a message to that thread. It starts again
  with the server, retries a link that does not answer after 2 s up to 5 min, and gives up
  a task after three panics in a row.
- A call there may last for minutes, but ends when nothing comes for 300 s, as Node's
  `fetch` does; the follower of a task then tries again.
- `transport.rs` never follows a redirect and names a failed connection as Node does.
- With `NODE_USE_ENV_PROXY=1`, `HTTP_PROXY`, `HTTPS_PROXY` and `NO_PROXY` are followed
  (`talia-net`): a plain `http` request is given to the proxy to send on, a secured one
  goes through `CONNECT`. Over a plain `http` link the proxy can read what passes, as
  upstream's can.
- A launch there joins the launcher's group, and one made here for a link follows the
  project's `t3.json`, takes the fallback model when the default's account is used up and
  keeps `workflowRun` (`talia-mcp`, `talia-launch`).
- The sessions and codes themselves are `talia-auth`'s (`LinkSessions`).

A code or token leaves only for an address that has just answered as the
expected environment. Neither is ever logged, nor is an answer that could not be read.

## Proof

`tests/upstream/record.sh` plays five scenarios and writes `expected/`:

- `links.mjs`: two servers link, list and unlink, through a recording proxy;
- `accepting.mjs`: the requests of `requests.json` to one server;
- `threads.mjs`: a thread of the other side is read, compared with what its owner sees;
- `delegating.mjs`: the scripted agent calls the tools: links, projects, a task and its
  result, a follow-up, a question, a cancel, a result after the linking side was down, a launch;
- `asking.mjs`: the agent asks for a link, and the user answers the card in every way.

With `--against <linking> <linked>` (`talia` or `upstream`) it plays the same and compares.
All pairings give the same answers. The tests in `it/` play the first two without Node.
`record-tasks.sh` runs upstream's own services for tasks over a link on some 70 cases
(`expected/tasks.json`), which `it/tasks.rs` compares, commands and calls. `it/strangers.rs`
has what must not leak. The browser walk ("another machine linked") links, lists and
forgets a machine on the environments page.

## Missing or different

- No approval on the hosted web app (`/approve-agent` through a T3 Connect tunnel):
  `authorize` always leads to this server's own page. No managed policy, so no
  `runtimeModeCeiling`, and links cannot be turned off.
- There is no refresh token, as upstream: after thirty days an agent signs in again.
- Known gap, as upstream: a client that says it is a link (`software_id`) can be approved with one
  click, like an agent; another T3 Code server is linked that way. It then holds a link's session:
  renewed by use, so it never ends by itself, and with full access it may make pairing codes for
  browsers, which stay signed in after it is revoked. The approval page does not say which it is.
- Handing a thread over to another machine and adopting one (`threadHandoff.*`).
- An answer of the other side is checked for its rough shape only.
- When several follow-ups share one answer and its wake is interrupted, no other one takes it over.
- `PeerLinkError` has no `cause`. Field errors in a registration are not spelled out.
- A proxy reached over TLS or SOCKS is refused, a port in a `NO_PROXY` entry is not
  understood, and names are looked up without upstream's own worker.
- Upstream's `fetch` refuses some ports (1, 22, 25, ...) before connecting; talia tries them.

## Surprises

- Registration answers 201, everything else 200, and both sides insist on it.
- Upstream links only to a server that says `mcpModeLimitHeader` and `linkFence`.
- "This is this machine" is only checked when an environment was picked, so
  typing a loopback address works. The scenarios depend on it.
- `peerLinks.answerRequest` succeeds when the link fails: only the card and the agent say so.

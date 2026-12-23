# talia-milestones

Upstream's `milestones/`: what a program outside can follow without reading transcripts.

## Who may see which event

Upstream's rule (lines of `apps/server/src` at the pin), and talia's:

1. Only an outside client sees event types at all (`mcp/McpHttpServer.ts:2026`, `mcp/McpInvocationContext.ts:245-249`).
2. An agent of a thread lists none, and following one by name is "Event 'x' not found".
3. The `workflow.*` types also need the Labs setting for workflows (`McpHttpServer.ts:2033-2040`, `McpInvocationContext.ts:283-287`).
4. Nothing narrows by access level, linked client, project or thread: a signed-in client sees all of the server's.
5. Only the client's own arguments filter (`milestones/MilestoneEvents.ts:138`, `packages/contracts/src/milestones.ts:175-185`).
6. Subagent threads and invoked runs come only with `includeSubagentChildren`.
7. Only MCP `2026-07-28` has events; older revisions have no such method.
8. An open stream of a revoked client gets `terminated` "Access revoked" and ends (`MilestoneEvents.ts:78-94`, `McpHttpServer.ts:354-364`).
9. An event carries ids, names, a workflow's question and failure text; never a transcript.
10. All of it is in memory, the newest 1,000; nothing survives a restart.

## What exists

- `Hub` (`MilestoneHub.ts`): publish once per id, `read` after a cursor, `follow`; a follower more
  than 256 behind is told of the gap.
- `ThreadMilestones` (`OrchestrationMilestones.ts`: turns, requests, a guest's request and a
  watched pull request's news): a reactor over the committed events. A run that failed before it
  started is not told of, as upstream. A guest's waiting requests are remembered in memory, so
  after a restart an old one's answer is not told, as upstream.
- Workflow runs are told by `talia-workflows` (`runs::announce`), as `WorkflowStore.ts` tells them.
- `talia-mcp/src/events.rs`: `events/list`, `events/poll`, `events/stream`,
  `events/subscribe`, `events/unsubscribe`, with upstream's refusals, heartbeats and
  `terminated`.
- `talia-mcp/src/webhooks`: deliveries, as `effect`'s `McpServer` and `mcp/McpWebhookTransport.ts`
  make them.

## Webhooks

Set only by a signed-in outside client, with `events/subscribe`: an URL, its own `whsec_` secret
(24 to 64 bytes), an event type and its arguments. There is no setting, file or screen for them.

- **Signing**: Standard Webhooks, `v1,` base64 HMAC-SHA256 of `{id}.{seconds}.{body}`; after a
  refresh with another secret, both sign for 5 minutes.
- **Secret**: in memory only, never written, logged, answered or put in an error. So there is no
  file and no file mode, and it goes with the process.
- **Addresses** (`address.rs`): `https` only, to addresses of the open internet; loopback,
  private, link-local (the metadata addresses too), carrier NAT, multicast, reserved and
  documentation ranges are refused, IPv6 outside `2000::/3` too. Judged at subscribe, before
  every request, and again on the addresses the connection is made to. A redirect is never
  followed. `T3CODE_MCP_WEBHOOK_ALLOWED_HOSTS` (the operator's, in the environment) lifts this
  for the hosts it names, `http` included. No proxy is used.
- **Verification**: before the first delivery the endpoint echoes a challenge. A yes holds for
  60 minutes and a no for 5, per session and URL; 10 a minute per host.
- **Limits**: 8,192 bytes of a challenge's answer (a delivery's answer is not read), 5 s to
  resolve, 10 s a request, one request at a time per subscription, 100 subscriptions a session
  and no cap over all, 60 minutes of life unless refreshed (15 by default).
- **Retries**: 5 attempts, 30 s apart and doubling; none after 410 or 413.
- **Who may change one**: it is named by session, URL, type and arguments, so another session can
  neither refresh nor end it.
- **Revoked session**: the request under way is still tried to the end, what had already been
  taken from the hub (one event) is still sent, then `terminated`. As upstream.
- **Restart**: every subscription and waiting delivery is lost. The client subscribes again with
  its last cursor.

## Missing

- `hub.recent` and `hub.subscribe`, which upstream uses in tests only.

## Proof

`tests/upstream/record.sh` (the hub and the thread feeder), `talia-mcp/tests/upstream`
(`TaliaMcpEvents.test.ts`: the endpoint's answers and streams; `TaliaMcpWebhooks.test.ts`: what
upstream answered and sent to a receiver on this machine) and `talia-workflows/tests/upstream`
(`TaliaWorkflowMilestones.test.ts`: what the workflow store tells). `cargo test` needs no Node.
The webhook tests use a receiver on this machine and a resolver of their own for names; no
request left the machine, and no real certificate or public receiver was tried.

## What surprised

- Upstream closes a run's unanswered questions in the order they were opened, though it says no
  order (`DELETE … RETURNING`).
- A turn whose agent cannot be started is retried for as long as its run is starting, so nothing
  is told of it.
- A webhook subscription of upstream's keeps one event more than the hub's backlog: its stream
  takes the next while a request is under way.
- Upstream names a transport failure `tls_error` by Node's error code containing CERT, TLS or
  SSL. talia does so for a rejected certificate or a broken-off handshake; an untrusted leaf,
  whose Node code contains none of these, is `connection_refused` there and `tls_error` here.

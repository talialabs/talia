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
- `talia-mcp/src/events.rs`: `events/list`, `events/poll`, `events/stream`, with upstream's
  refusals, heartbeats and `terminated`.

## Missing

- Webhooks: `events/subscribe` and `events/unsubscribe` answer "Delivery mode 'webhook' is not
  supported", and no type lists that delivery. Upstream sends them.
- `hub.recent` and `hub.subscribe`, which upstream uses in tests only.

## Proof

`tests/upstream/record.sh` (the hub and the thread feeder), `talia-mcp/tests/upstream`
(`TaliaMcpEvents.test.ts`: the endpoint's answers and streams) and `talia-workflows/tests/upstream`
(`TaliaWorkflowMilestones.test.ts`: what the workflow store tells). `cargo test` needs no Node.

## What surprised

- Upstream closes a run's unanswered questions in the order they were opened, though it says no
  order (`DELETE … RETURNING`).
- A turn whose agent cannot be started is retried for as long as its run is starting, so nothing
  is told of it.

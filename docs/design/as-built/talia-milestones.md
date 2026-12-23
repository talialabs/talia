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

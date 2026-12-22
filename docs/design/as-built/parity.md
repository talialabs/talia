# parity

`parity/` measures how much of upstream talia reproduces. How to use it is in
[`parity/README.md`](../../../parity/README.md).

## What exists

- `list.tsv`, generated from the pinned upstream with TypeScript's language
  service: RPC methods, command types, stored event types, HTTP routes, MCP
  tools and the settings keys the server acts on.
- A runner that plays a scenario against upstream and a target side by side,
  each in its own sandbox, and compares the wire and what is left behind.
- Eleven priority 1 scenarios and a fake `claude`.
- `parity/smoke <binary>`: the first path a talia server has to carry.

## What is missing

- A full green run of the priority 1 set three times in a row. Each of three
  earlier rounds had one scenario fail on a race, each a different one; those
  were fixed, and the full set has not been repeated since.
- A run against a talia server: there is no `talia-server` yet. `parity/smoke`
  assumes it will take upstream's arguments.
- Scenarios for priority 2 and 3.
- Priority 1 rows no scenario exercises: `command:project.meta.update` (the
  server sends it to itself), `event:provider-session.detached` and
  `event:thread.visited` (neither is stored for anything the scenarios do) and
  `http:GET *` (upstream run from source has no web build to serve).
- MCP tools: no scenario calls `/mcp` yet. That needs the fake `claude` to act as
  an MCP client.
- What a server sends to `claude` is compared as arguments, prompts and control
  subtypes. Control payloads and the environment are not.
- Only the shapes of `claude`'s protocol that the first attempt captured; the
  fake was not checked against a newer real CLI.

## What surprised us

- Upstream is not deterministic by itself. Permission cards, repository
  detection, provider probes and event ingestion finish in either order. The
  fake pauses between the phases of a turn and the scenarios wait for what a
  user would see; a scenario written without that care fails now and then
  against upstream itself.
- Some events have two independent writers, and upstream itself stores them in
  either order. A scenario names such an event type with its reason in `racing`,
  and it is left out of the comparison (`12-slow-start`, `14-force-stop`:
  `provider-session.updated` against what the queue writes).
- When an approval is answered as soon as its runtime request is pending,
  upstream sometimes records no closing `turn-item.updated` for the card. The
  likely reason is that the answer is handled before the card is stored; we did
  not confirm that. The approval scenario answers the card, as a user does.
- The HTTP snapshot routes answer 400 with an empty body without
  `x-t3-orchestration-protocol: 2`.
- Upstream names its session cookie after its port and a hash of its state
  directory.
- `thread.visited` is in the event union but is derived from
  `thread.visit-recorded` when projecting.

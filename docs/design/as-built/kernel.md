# talia-app, talia-model, talia-provider, talia-kernel

The four interface crates. [plan.md](../plan.md) explains how they are used.

**Exists.** The feature registry with services, slots, methods, routes and startup phases; the event envelope for all 50 event types; every derived id with its type (formats from `talia-prims`, checked again with `tests/upstream/derive.mjs`); all client commands and 13 internal ones; adapter and session traits; the orchestration traits; fakes for reads, sink, session, clock and ids (feature `testing`).

**Missing.** Internal commands for guest shares, pull request watches and the request cards. MCP, sign-in and workflow calls of a session. `RecordFilter.subagentRemoteResult`. `RpcTable` is not yet connected to a socket (task T11).

**Not compared with upstream.** `EffectRequest`'s JSON is checked only against samples written from the schema (`EffectOutbox.ts:36-147`); T02 compares real rows. The error sentences in `DispatchError` and `AdapterError` were copied by reading. `UpsertOverlay` and `FakeReads` are simpler than the real thing: no merge rules, no filter.

**Surprises.**

- Upstream does not export the schema of its internal commands, so the contract generator cannot see them; they are written by hand in `talia-model`.
- `ReadError::NotFound` words an unknown thread as upstream's store does (`ProjectionStoreThreadNotFoundError`); the text reaches clients and receipts.
- Event ids are `event:<uuidv7>` now. The first attempt's notes describe `event:thread:…`.
- Run attempts and root nodes use a 22-character digest of the run id, subagent threads 16 hex digits.
- `talia_contracts::OrchestrationV2DomainEvent` has unnamed variants for the thread events; `EventBody` names all of them, and both have the same JSON.
- `talia-contracts`' `DateTimeUtc` is a wrapper around the one of `talia-prims`, with `From` in both directions. Records use the wrapper (`talia_model::Timestamp`), and `Env::now` returns it.

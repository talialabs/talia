# talia-provider-logs

Upstream's provider logs (`provider/EventNdjsonLogger.ts`, `server.ts` `layerProviderEventLoggers`): under
`<state dir>/logs/provider/`, one `events.<thread>.log` per thread (`events._global.log` for what is of none), 10 MB
and ten older files each, 512 MB and 14 days in all.

## What exists

- `Store`: upstream's records kept (`should_persist`), bounded and summarized, its file names, its rotation and
  recovery, its retention. Recorded from upstream's own code (`tests/oracle/logs.mjs`).
- The seam is in `talia-provider` (`native.rs`): the session manager opens a session inside `NativeLog::during`, and
  each adapter takes `NativeLog::current()` there. Claude, Codex, Muse, Pi and everything that speaks ACP record the
  lines of the agent's standard streams; OpenCode its requests, answers and events. A process that is started again
  later must be started inside the log its session kept.
- `NTIVE` records are `{provider, protocol, kind, providerSessionId, event: {direction, stage, payload}}`. Codex's go
  to the thread upstream's router says (`CodexThreads`).
- `ORCH` records are the server's committed events of the thread, without `message.updated` and `node.updated`.
- Secrets, before anything is written: Codex's rules of upstream for every agent; the patterns of talia's own log; and
  every value that a name has marked as secret (the server's environment, an instance's settings, any record's keys,
  headers and variables) wherever it turns up again. A record that cannot be redacted is dropped, said once.
- Files 0600, the folder 0700. A record is made where it is recorded and waits in a batch of 2 MB at most for the one
  task that writes; what does not fit is dropped and counted. A start and a stop wait 5 s at most for a disk.

## Differences from upstream

- Upstream records Claude, Codex and Antigravity; talia every agent. Upstream writes no `ORCH` or `CANON` record.
- Claude's records are the lines of the CLI, not the SDK calls upstream names (`query.open`, `prompt.offer`, …).
- More is redacted than upstream does.

## Missing

- A secret that no name ever marked and that has no shape of one is written, as any other text.
- One that an agent splits, encodes or cuts short is not recognised.
- History imports and the probes of the provider list are not recorded.
- Storage cleanup does not remove the logs of deleted threads before their 14 days (`storageCleanup.ts`
  `deletedThreadProviderLogs`).
- An OpenCode server that the user runs for several sessions sends each of them the events of all, and each thread's
  file holds them.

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
- Secrets, before anything is written: known values first, then Codex's rules of upstream for every agent and the
  patterns of talia's own log (both take `args` after a flag such as `--token`), then known values again. A record that
  cannot be redacted is dropped, said once. OpenCode's list of providers loses each provider's `key`, and Codex's
  answers to a question marked `isSecret` are taken out, in the frame and in the server's event.
- Which values are known (`known.rs`), so that they are taken out wherever they turn up:
  - From the environment (the server's and each agent's process) and the settings, and keys and answers that are secret
    for certain: at least 6 characters and not all digits. They are never forgotten.
  - From a record, because a name in it says secret: only one without white space that is 16 characters or longer, or 8
    or longer with something other than letters. So `{"password":"string"}` does not take "string" from every thread.
    One record adds 64 at most, 2000 are kept, the oldest go.
  - A value is replaced in strings, as it is and as JSON escapes it once or twice. Keys are never replaced.
- Files 0600, older ones too, the folder 0700. A record is made where it is recorded and waits in a batch of 2 MB at
  most for the one task that writes; what does not fit is dropped and counted. A start and a stop wait 5 s at most for a
  disk. Until the store is open records are not kept, but what they and the settings name is; the server's events are
  followed from the start, also after the follower fell behind.

## Differences from upstream

- Upstream records Claude, Codex and Antigravity; talia every agent. Upstream writes no `ORCH` or `CANON` record.
- Claude's records are the lines of the CLI, not the SDK calls upstream names (`query.open`, `prompt.offer`, …).
- More is redacted than upstream does.

## Missing

- A secret that no name ever marked and that has no shape of one is written, as any other text.
- One that an agent splits, encodes (`\u0026` for `&` in text that is not all JSON) or cuts short is not recognised.
- One that no record or setting made known, in the middle of a text, is cut at `&`, `;`, `,`, a quote or a `\`: of
  `DB_PASSWORD=p&word` the `&word` is written. What a text names (a printed `.env`) is taken out there and not learnt.
- After `password: ` a plain word stays, so that reasons and code can be read: a password of letters alone, shorter than
  20 and without quotes, is written there.
- The flag of a program takes a secret only when that does not begin with `-`.
- Known values live in memory. After a restart those of old records and answers are not known until they are named again.
- History imports, the probes of the provider list and Pi's runs that write a title or another text are not recorded.
- A secret from a record that the rule above does not take (a short word, a passphrase with spaces) is taken out where
  it is named, and not where it is only repeated.
- Storage cleanup does not remove the logs of deleted threads before their 14 days (`storageCleanup.ts`
  `deletedThreadProviderLogs`).
- An OpenCode server that the user runs for several sessions sends each of them the events of all, and each thread's
  file holds them.

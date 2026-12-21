# talia-sessions

The live agent processes: open, share between threads, follow, release. Upstream's
`ProviderSessionManager.ts` without the parts listed under "Missing". The effects that act on a
session (interrupt, steer, respond, detach) and `PolicyResolver` are in `talia-session-effects`.

## What exists

- `SessionsFeature` provides `Sessions`. Register it before the feature that runs turns: stop hooks
  run in reverse, and the runs must stop before their sessions close.
- `manager.rs`: opens (one at a time per id), attach, detach, release, shutdown. Opens and releases run
  in tasks of their own, so a caller that goes away cannot leave one half done. An open nobody waits
  for undoes itself; a release always finishes.
- `exposed.rs`: the session its users get. It attaches the thread, skips loading a native thread that is
  already loaded with the same settings, counts running turns, and limits a Stop to 15 s.
- `pump.rs`: reads the adapter's events. Events of a turn go to every `turn_events` stream; the run picks
  its own. Events that belong to the session and to no turn go to `SessionEventStore` (`talia-run`).
  Without one, such an event ends the session with an error, as a failed write does upstream.
- `released.rs`: what a release writes: the session's end, unanswered questions, and the tool calls,
  subagents and background tasks the process took with it, plus the note and effect that wake the run.
- `retry.rs`: stops a turn whose agent announced a retry and then said nothing for 15 minutes.

How a `turn_events` stream ends:

| What happened | The stream |
| --- | --- |
| the process died, or the session was released | the queued events, then an error, then the end |
| the agent said it stopped | the queued events, then the end |
| the server shuts down | goes silent and stays open; the run is left for the next start's recovery |

On SIGTERM or SIGINT the manager stops listening at once, before any stop hook: the agents get the same
signal, and what they report then is not the end of their turns.

## Proof

`tests/upstream/record.sh` runs `cases.mjs` against upstream's manager with the fake adapter of
upstream's own test file, and `expected.json` holds every event and effect it stored. `it::upstream`
replays the same cases here. `it::sessions` tests what no log shows: process death with a waiting
reader, events after a release, shutdown, an open that is given up, a process that does not close, a
failing store.

## Missing

- Idle release (T26). A session lives until something releases it. `hold_for_turn` and the busy turns are
  counted already.
- Unloading one thread of a shared session, which upstream does when the thread is detached or idle.
- MCP credentials, agent scopes, the port check for agent servers.
- Live command output and suggested prompts: these events are dropped.
- Closing the sessions of an instance that was changed, retired or updated.
- `failure_message` knows the general error categories, not the texts single adapters mark as safe to
  show. `talia-provider` is getting that list; then this function should go.

## Tests

- `upstream.rs`: 21 cases run on upstream's own manager (`tests/upstream/record.sh`); what is written is
  compared one by one, in memory and on the real log and read tables.
- `server.rs`: the real crates from `message.dispatch` to the database, only the agent is played: a turn,
  an interrupt, a process that dies, a restart.

## Different from upstream

- Detaching the last thread of a shared session ends its process at once. Upstream unloads the thread and
  leaves the process to its idle timer. What is stored is the same.

## What surprised me

- An adapter's event channel is bounded, and an agent that cannot deliver its events may never close. So
  the events are read, and thrown away, until `close` has returned.
- The same session id can be opened again while the old process is still closing. Entries are told
  apart by a number, and an old process may not store its end over a newer one.
- Upstream notices when a run has read its stream to the end because the run closes it. A Rust channel
  does not tell that and still end, so the second look for cut-off tool calls comes one second after the
  reader took the last event.

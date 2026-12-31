# talia-sessions

The live agent processes: open, share between threads, follow, release. Upstream's
`ProviderSessionManager.ts` without the parts listed under "Missing". The effects that act on a
session (interrupt, steer, respond, detach) and `PolicyResolver` are in `talia-session-effects`.

## What exists

- `SessionsFeature` provides `Sessions`. At a stop the runs end before their
  sessions close (`talia-server`'s `stopping.rs`).
- `manager.rs`: opens (one at a time per id), attach, detach, release, shutdown. Opens and releases run
  in tasks of their own, so a caller that goes away cannot leave one half done. An open nobody waits
  for undoes itself; a release always finishes. Before it opens one it asks `SignInGate`
  (`talia-sign-ins`), and gives up what is opening when the account begins to change. A thread that
  leaves a shared process (detach, or an idle
  unload) keeps its MCP credential while the process lives; the routes that credential holds through the
  gateway end (`McpLease::end_routes`), unless another lease holds it too.
- `holds.rs`: while a provider's update holds an instance (`Sessions::hold_instances`) no session of it
  opens; one that was already opening counts as work, and so does a title or a commit message that is
  being written (`Sessions::enter_instance`, which waits for the hold too). `release_idle` ends only
  Codex's idle processes (upstream's `requiresInstallationWhileRunning`), and none with work in the
  background, a server its agent started or a task's result still to be delivered: those count as
  work, so the update waits and then gives up. Delivered tasks are archived before their process ends.
  Sessions of the other drivers are left alone, and an update does not wait for their turns
  (`at_work`). A session of theirs that is there is used while the hold lasts, so its next turn need not
  wait. Claude's adapter calls `enter_instance` around the start of a turn's CLI, which can be long after
  the session was opened. As upstream, the CLI that compacts a copy, and the new process of an ACP or Pi
  agent that ended in the middle of a turn, start without asking.
- `exposed.rs`: the session its users get. It attaches the thread, skips loading a native thread that is
  already loaded with the same settings, counts running turns, and limits a Stop to 15 s. Every other
  method of `SessionRuntime` is passed on (a test reads the trait's list): one left out answers with
  the trait's default, as `is_usage_login_current` did.
- `pump.rs` also says when everything an agent has reported so far is stored (`Live::caught_up`). To load a
  thread waits for that: what the agent found running there is stored before the run that starts next.
- `pump.rs`: reads the adapter's events. Events of a turn go to every `turn_events` stream; the run picks
  its own. Events that belong to the session and to no turn go to `SessionEventStore` (`talia-run`).
  Without one, such an event ends the session with an error, as a failed write does upstream.
- `released.rs`: what a release writes: the session's end, unanswered questions, and the tool calls,
  subagents and background tasks the process took with it, plus the note and effect that wake the run.
- `idle.rs`: ends a process 2 minutes after its last turn (30 when the agent cannot resume a thread in a
  new process, or the time the adapter names). Any use begins the time again. Work in the background
  keeps the process: without a limit when it would end with the process, else for 4 hours after the agent
  last said something. In a shared process it also unloads each native thread after the same time, and
  the thread leaves the session. The thread of a finished delegated task is archived instead, once the
  parent has the result. A server that the agent started and that listens on a port (`AgentServers`,
  talia-telemetry) keeps the process and its thread without a limit, because closing would kill it.
- `retired.rs`: a change of a provider instance's settings (`AdapterCatalog::instance_settings`, secrets
  filled in; `talia-providers` asks for the comparison when a secret was read, which no save says). A
  change of the program, variables, home, switch or the like ends the instance's processes at once, also with a turn that runs: its run fails with "Provider instance … was reconfigured.", and
  its turn stays `running` until the next one stops it. New custom models alone let the turn finish; the
  process ends when idle and takes no new turn. A name or a colour changes nothing. Proof:
  `parity/scenarios/60-instance-changes.mjs`.
- `suggestions.rs`: `orchestration.subscribePromptSuggestion`. The last suggested message of each
  thread is kept in memory, past the session that said it, for the 256 threads updated last; it is
  sent to a new subscriber and again when it changes. An empty one from the adapter takes it back.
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

- Upstream's test cases are in `talia-sessions-cases.md`.
- A thread somebody looks at stays loaded for 8 minutes in a Codex process (`viewedIdlePolicy`, the count is
  `talia-thread-stream`'s). Upstream also gives that up when Codex's `auth.json` changes; nothing watches
  that file here.
- MCP credentials are prepared by `talia-session-effects`; here they are kept valid while a
  turn runs, and end with the session.
- Live command output: these events are dropped.
- The thread's banner after a process died is `talia_provider::failure::provider_failure` of the
  stream's error, as a failed turn is: it names the exit or the adapter's text, never the output.

## Tests

- `upstream.rs`: 74 cases run on upstream's own manager (`tests/upstream/record.sh`); what is written is
  compared one by one, in memory and on the real log and read tables.
- `server.rs`: the real crates from `message.dispatch` to the database, only the agent is played: a turn,
  an interrupt, a process that dies, a restart.

## Different from upstream

- A turn that is held and running counts twice, so the end of the hold does not make the process idle.
  Upstream has one entry for both.
- A thread whose instance id now belongs to another agent is refused with upstream's words. Upstream
  compares the driver of the provider thread, talia the one in the record of its session
  (`OpenSession::resume_from`), so a conversation that never had a session is not caught.

## What surprised me

- The events of a session that ends are read, and thrown away, until `close` has returned.
- Two write what a thread shows as its session opens: the session what the agent reports, and the start of
  the run the session as it was opened. Upstream orders them only by how its fibers happen to run. Here a
  thread counts as loaded once all that was reported is stored (`Live::caught_up`), which sees only what
  has reached the session. So an adapter gives its own queue (`ReportedEvents`): with a task in between
  that carried events on, "resuming" was now and then stored after the run was running. Only what the
  adapter has reported is covered: what the agent has written may still wait in the adapter (Muse and Pi
  have an inbox for it), as upstream.
- The same session id can be opened again while the old process is still closing. Entries are told
  apart by a number, and an old process may not store its end over a newer one.
- Upstream notices when a run has read its stream to the end because the run closes it. A Rust channel
  does not tell that and still end, so the second look for cut-off tool calls comes one second after the
  reader took the last event.
- When the only thread of a shared process becomes idle, its own timer and that of the process are due at
  the same time. Upstream usually ends the process first, but both orders happen and both are fine. The
  test over the database leaves that case out.
- A thread that got a turn without being loaded first counts as loaded: it leaves the session when it
  becomes idle.
- An idle timer that takes itself out of the entry stops itself. `unload_idle` keeps it until it is done;
  only the test over the real database noticed, because in memory nothing ever waits.
- A forced release has to be quick. The queued message opens a new session as soon as the turn ends, and
  an end that arrives after that is not stored any more.

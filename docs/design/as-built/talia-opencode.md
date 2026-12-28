# talia-opencode

OpenCode as a provider, 1.x and part of 2.x: `provider-opencode/src`
(`driver.ts`, `adapter.ts`, `OpenCodeServerOwner.ts`,
`OpenCodeServerLedger.ts`, `status.ts`) on top of `opencode serve`, over HTTP and server-sent events. `OpenCodeFeature` registers
it. The scripted agent is `parity/fake-opencode`; scenarios 50 to 58.

## What exists

- The provider list: installed or not, version and compatibility, signed in or
  not, models and their options, skills, commands, a server somebody else runs,
  and upstream's words for what is wrong.
- A thread: streamed text and reasoning, commands, file changes, reads,
  searches, web search, MCP and other tool calls, the list of steps, retries,
  failures, token usage, Stop, the same session after a restart of talia.
- Permission requests and questions, the runtime modes, plan mode, variant and
  agent of a model, image, text and PDF attachments, slash commands, the user's
  MCP servers, steering.
- Subagents as threads of their own, nested, asked, stopped and ended with the
  session (`session/subagents.rs`).
- Work OpenCode starts by itself (a background task ended) in a run of its own
  (`session/wake.rs`).
- Rollback and fork, through a fork of OpenCode's session (`session/history.rs`).
- Titles, branch names and commit and pull request texts (`text.rs`), in a
  session that may only read and is removed again.
- The models of a folder with a configuration of its own.
- OpenCode Go's usage limits (`go.rs`), against what upstream reads of the same
  made-up home folders (`tests/oracle/limits.mjs`).

## Processes and access

- `process.rs` starts `opencode` (each in a process group of its own) and ends
  that group.
- `ledger.rs` records the servers talia started under its state folder. After a
  crash it ends a group only when the running process still is the one recorded,
  and it deletes only its own entries. A server somebody else started is never
  in it.
- `owner.rs` and `server.rs` share one server among the sessions of an instance.
  `session/open.rs` gives a server talia started the MCP token of the session,
  and gives an external server none.
- `permissions.rs` decides what OpenCode may do without asking, and
  `session/children.rs` writes that into the sessions of subagents: when one
  appears, when a `task` call names it, and before each prompt.
- Beyond upstream: where a folder outside the project is asked for, the folder
  of the attachments (that one only) is read without a question, since a message
  or an answer names files there. Changing a file in it is asked for each time.
  Not for a server somebody else runs, and not where nothing may be asked.
  Where nothing would ask before such a change, the folder is asked for as
  upstream does: OpenCode 1 with edits accepted (it does not say where a patch
  moves a file; the card of such a patch shows only the old place), and
  OpenCode 2 once a shell command is allowed for the session, or when it has
  saved an approval of edits or commands itself, of any project, which answers
  over the session's rules. A client that sends OpenCode 1 `acceptAlways` for an
  edit or a command opens the folder to it too; no app of ours offers that. A
  command that names the folder has its own question, but no second one for the
  folder. OpenCode follows a link in it without a question.
- A question or request that no turn takes is refused, so that OpenCode does not
  wait for ever.
- talia writes none of OpenCode's own files. It reads two, only in `go.rs` and
  only once the user allows usage access: `auth.json` and, read-only, the
  credential table of `opencode.db`, for OpenCode Go's key. The key goes to
  `https://opencode.ai/zen/go/v1/usage` and nowhere else; what is published is
  its SHA-256. Never for a server somebody else runs.

## Missing

- What OpenCode 2 lacks is listed in its own part below.
- Go usage limits were never tried against opencode.ai itself. A redirect is
  not followed.

## OpenCode 2 (`v2/`)

Another protocol (`/api/...`, Basic `opencode:<password>`), chosen by the
version: 2.x goes here, 1.x as before (`versionProbe.ts`).

- The provider list: installed, version, signed in (it lists models), the models
  with their variants, OpenCode's own pick, legacy releases, the runtime modes
  (all four) and plan mode, and each folder's models, skills and commands.
- `v2/server.rs`: the server of an instance, started once or the configured one.
  A configured server is only spoken to; it is never stopped or restarted.
- `v2/catalog.rs`: the loader waits out a location that activates its plugins
  (503) and reads until two answers agree, as upstream's.

- The lists OpenCode changes by itself (`v2/watch.rs`): until its discovery
  ends it answers with a startup snapshot. `model.updated` reads the server's
  models and those of each folder asked about again (a burst once, after
  250ms) and publishes them without a check (`restate`, `rescan_instance_workspace`);
  a later `skill.updated` of a listed folder reads it again, and the
  `command.updated` with `skill.updated` that ends a folder's first scan is
  covered by the read that waits for it. The watch holds no server, so one
  talia started still idles out; its stream then ends it, as 45s of silence
  does, and the next read starts another. It ends too when the instance's
  settings change or nobody shows the instance. A session reads a folder's
  list again (`v2/session/models.rs`), and once more if it changed while read.
- A thread (`v2/session/`): streamed text and reasoning, tool calls, the list of
  steps, retries, failures, token usage, `/compact` and slash commands, Stop,
  permission requests and questions, the same session after a restart of talia,
  and T3's own tools and instructions for the session.
- An execution talia gave up (a request it could not answer, a prompt whose
  answer was lost, a turn nobody waits for) may still end later: that end is not
  the next turn's (`unsettled`, upstream's word for it). While OpenCode still
  runs it, the next message fails with upstream's sentence.
- A prompt to a session somebody else deleted fails, the thread is marked broken
  and forgotten, and the next turn starts a new session.
- A lost event stream, or one silent for 45 seconds, is opened again
  (`session/reconnect.rs`): five attempts, 2 seconds apart. A server of talia's
  own is asked as long as its process lives, with pauses of up to 30 seconds,
  unless it refuses for good. OpenCode sends an event once, so what was missed
  is read from it: the running turn from the history since its prompt, its
  command or its report (`session/turn/missed.rs`), then the goals, shells,
  scripts, images, permissions and questions. Everything keeps the id it was
  shown with and shows once. A turn ends as its history says; without a word
  there, as interrupted, for its server went down with it. A subagent beside
  the turns whose end was missed has no result to show, and what a report woke
  in the gap starts no run. A turn that begins meanwhile waits 30 seconds, and
  its prompt is not sent into the gap. Its counts are `partial` afterwards. If
  all attempts fail, the running turns fail and the session's own event stream
  ends, so the next message opens a new one.
- A session of OpenCode is set up by one request at a time, each by itself
  (`sessionGates`).
- A subagent that runs in its call's turn (`session/subagents.rs`) has a thread
  of its own below the caller's: its prompt, what it does, its turns and its
  report on the call. What it asks is shown on the thread at the top, and it
  gets that thread's rules. While it runs, the threads above it say that work
  is pending beneath them.
- What T3's tools showed from inside a Code Mode script (`html_render`,
  `send_to_user`) is recovered from the call's `toolCalls`
  (`session/turn/recovered.rs`).
- Undo and fork (`session/history.rs`): OpenCode cuts its own session
  (`revert`, staged and committed, the files left to T3's checkpoints) and
  copies it (`fork`), both before the first prompt after the kept turn. A
  command gets no id of ours, so its turn records where the history was. A
  session that runs, or has work beneath it, is refused. A revert that failed
  is cleared, at the latest before the next prompt. A thread can also be read.
- Steering (`session/steer.rs`): a message goes into OpenCode's inbox of the
  running turn. An execution that ends before it was read does not end the turn.
  What a turn did not read is taken back before the next prompt. When a tool
  runs that can go on beside the turn, OpenCode is asked to let it, so that the
  model reads the message at once.
- A goal (`session/goals.rs`, from 2.2.5): `/goal` runs in several executions,
  and an active goal holds the turn open between them. OpenCode can pause a goal
  without a word, so it is asked again when an execution ends; no answer lets
  the turn go.
- The user's MCP servers and skills (`session/user_tools.rs`): each thread
  registers the servers of the settings under its own name, again for every
  turn, and its rules allow only those; one that cannot be removed stays
  denied and is tried again. A skill a message or a steer names goes with it.
  As upstream, an edit of the settings reaches a thread only when its session
  is opened again.
- What runs beside the turns (`session/background.rs`): shells, scripts, images
  and subagents that outlast the call that began them, and their reports in the
  inbox, are counted and, when a session is loaded, asked for. Nothing is cut or
  closed under them, and a person's Stop ends them (not an image, as upstream).
  The thread lists them (`pendingBackgroundTasks`), with those the agent waits
  for and those only a person can end. If the scripts cannot be listed when a
  thread is loaded, it counts as at work until a later read succeeds.
- A shell (`session/shells.rs`) and an image (`session/images.rs`) keep their row
  after the turn that began them: its output is read every two seconds while one
  runs, and it says how they ended. What a row needs of its turn is a
  `session/place.rs`, which outlives the turn. Shells found after a restart get
  their row back, or one of their own if no turn of theirs is known.
- An idle thread can be forgotten (`unload`), with its subagents and the MCP
  servers it registered, unless something runs beside it. A server that OpenCode
  does not remove is tried again when the session closes.
- A session finds what the one before it left at OpenCode, when talia was
  started again or gave a lost server up: a revert that failed, and a steer
  nobody read. Both are taken back before the next prompt; upstream forgets them
  with its process.
- The wakes (`session/wakes.rs`): work that ends beside the turns reports, and
  the report makes OpenCode run by itself. That run is held as a wake, the
  server is asked for a run of its own ("continuation"), and what was held is
  read into it. Another client's prompt is held and shown in the same way. If a
  person's message comes first, what runs becomes the start of their turn. A
  report the running turn read is an item of that turn. Stop drops the wakes
  and interrupts what they run.
- The end of an execution that OpenCode began itself, heard before the prompt
  of a turn has gone, does not end that turn. Upstream ends it there and the
  prompt is never sent (read in the code).
- `v2/text.rs`: titles, branch names, commit and pull request texts and the
  other short texts. A session of its own that must ask for every tool and is
  refused each; 45s of a silent stream or 3 minutes end it; it is removed
  again, also when the text fails or is given up. Images go along only to a
  server talia started.
- `v2/usage.rs`: the budgets of a Console workspace (the Go plan's windows,
  each budget with the models or providers it is for, the workspace's name and
  its usage page), composed with the local Go key as `checkUsageLimits` does. A
  server without the route is remembered by its version and not asked again, a
  stopped server of talia's is not started just to reread. The holding back of
  delegated tasks on these readings is `talia-launch-slots`. With a Go key on a
  workspace without a Go plan or budgets the page shows the Go windows, and the
  workspace's reading is kept beside them (`workspaceUsage`), by the time of the
  check, for that crate to judge every other pool by.

A session of an OpenCode 2 is not recorded in the provider log: upstream logs
nothing of one.

The reconnect is upstream's, step by step, with what looks odd in it: a call of
a subagent or a question in the history shows as a tool's row until its own
events come, and a shell whose session is given up is shown to run on.

After an update, a configured server that is the registered background service
(`opencode serve --service`) and another release than the program is replaced
(`v2/service/`: `OpenCode2Service.ts` and the client it uses). It is the user's
process. Nothing happens unless the program is an OpenCode 2, the registration
answers with its own process id, the server URL is its listener, and the
program is found. Then the old one hands its persistent terminals over (or is
told to end them), gets SIGTERM, after 5s SIGKILL, and `serve --service` is
started with the instance's environment and what `service.json` of the
configuration adds. If it does not stop, nothing is started; if the new one
does not come up within 2 minutes, that is given up; what was started is left
to itself. The person is told nothing
either way (it is logged); the check that follows reports what runs. What
differs: the new service has a process group but not a session of its own, and
gets no variable of talia's own run that the instance's programs do not get.
Where agents have no scopes (they are switched on by hand) the service still
asks for one, or it would end with talia's unit; if systemd gives none and
talia is a unit, nothing is replaced. Once talia ends, nothing is replaced
any more, and a replacement that runs is waited for.
As upstream, and worth knowing: whatever is registered at the moment of the
stop is stopped, also one that somebody replaced a moment before; versions are
only compared for being the same, so a service newer than the program is
replaced too; the registration's password goes to the address it names before
anything proves who listens there.
There is no Windows, so no refusal of a shell shim.

Differences in the watch: a list published by it is not written to the status
cache until the next check; a session does not wait for a list another of its
threads is reading, and does not read a list again when a turn ends without
knowing its model's window (upstream does both). `talia-providers`' `restate`
now expires the folders when the models change, as `mergeProviderSnapshot` does.

Proof: `tests/it/service.rs` against what upstream does to real processes
(`tests/oracle/service2.mjs`, `tests/fixtures/service2.json`) and
`80-opencode2-update.mjs`; `tests/it/watch.rs` (the watch cases of upstream's `status.test.ts`),
`tests/it/second/lists.rs` and the last step of
`63-opencode2-providers.mjs`; `tests/fixtures/catalog2.json` (`tests/oracle/catalog2.mjs`) and
`parity/scenarios/63-opencode2-providers.mjs`, `64-opencode2-thread.mjs`,
`72-opencode2-subagents.mjs`, `73-opencode2-undo.mjs`,
`78-opencode2-steer.mjs`, `79-opencode2-user-tools.mjs`,
`79-opencode2-wakes.mjs`, `80-opencode2-left.mjs`, `81-opencode2-goals.mjs`,
`82-opencode2-stop.mjs` and `83-opencode2-reconnect.mjs`
(all but the first compare every request OpenCode
gets) against the scripted server
`parity/fake-opencode2`; `tests/it/second.rs` and `orphan.rs`; for texts
`tests/fixtures/texts2.json` (`tests/oracle/texts2.mjs`, upstream's client and
generator on a scripted server) and `parity/scenarios/65-opencode2-texts.mjs`;
for budgets `tests/fixtures/usage2.json` (`tests/oracle/usage2.mjs`) and
`parity/scenarios/77-opencode2-budget.mjs`. Never run against a real OpenCode.

Found by scenario 63, in `talia-providers` and not in this crate: an instance
whose settings changed starts with no models, where upstream keeps those listed
before until the next check, so a server that cannot be reached shows none.

## Background compaction

Labs, `backgroundCompactionEnabled`, off unless set (`session/compaction.rs`;
upstream's `provider-opencode/src/server/adapter.ts`). The server decides when
(`talia-settlement/background.rs`, `talia-turn-start/compacted.rs`).

- With the switch on, a running root turn reports its context after each step,
  and the point where OpenCode compacts by itself, from `GET /config` and the
  model's limits. Without those reports no copy is ever started. Off, nothing
  is asked and nothing is published differently.
- A copy is a fork before the message after the last completed reply, checked
  against the source and compacted with `summarize` (`auto: false`, 20
  minutes). A failed or abandoned preparation aborts only its own summary and
  deletes only a copy nothing else wrote to.
- Taking it: only while the source is idle and unchanged. What came after the
  cut goes into the copy as one synthetic `noReply` message that names the old
  session (`metadata.t3CompactedFrom`, upstream's key, kept so both read each
  other's sessions). Rewind and fork to a turn before the switch follow it back.
- Closing the session stops preparations and deletes the unused copies.
- The switch reaches the crate through `Host::background_compaction`
  (`feature.rs` reads the settings).

Proof: the cases of upstream's `adapter.test.ts` against a fake server in the
test binary (`tests/it/compaction.rs`, `tests/it/fake.rs`) and
`parity/scenarios/62-opencode-compaction.mjs`. Never run against a real
OpenCode.

## What surprised

- OpenCode's answer to a prompt does not say the prompt was taken: the turn is
  admitted only when the server has also shown the message, and an `idle` that
  comes first must be asked about again (`session/events.rs`).
- Upstream against itself differs in the order of events when a scripted agent
  answers at once, so the fake waits between them.
- A server ended by a signal has exit code 0 in upstream's sentence.
- After OpenCode died, upstream's next turn on that thread fails too.
- In both versions a turn of an earlier run that is still open is stopped by the
  next one (a Stop can end a run before its turn shows), where upstream refuses
  the new turn.
- OpenCode 1 says late that an aborted execution failed (`session.error`), as
  it says late that it is idle: an abort is not the end of a turn whose prompt
  is not taken yet.
- OpenCode 2's client takes what it adds flat and sends it wrapped: an MCP
  server's configuration goes inside `config`. A scenario that leaves requests
  out does not see such a difference.
- OpenCode 2's events name a session and no turn, so a late end of one execution
  could end the next turn.
- A server somebody else runs that stops answering leaves its turn running, in
  upstream too: it watches the exit of its own server only, and its SDK opens a
  broken stream again for ever (read in the code, not run). Only a stream the
  server ends in order fails the turn.
- OpenCode 2's history calls a background shell and an image done when they are
  launched, and has no text of a block that is still written: the rows that run
  must not be ended by it, nor the shown text emptied.
- A turn OpenCode starts by itself has no prompt: its events are held until a
  run takes them, and only then read, in the order they came.
- In a fork, upstream names OpenCode's thread record in rows and requests, and
  the thread the turn was asked of in the turn and its end. The two ids differ.

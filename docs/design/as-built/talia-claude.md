# talia-claude

The Claude `DriverFactory` and session (T10b), on top of `talia-claude-cli` (the
process and its protocol) and `talia-claude-events` (lines in, events out).

## What exists

- `ClaudeFactory::new(Host)`: `Host` is what the server gives (time, ids, its
  environment, the places of settings files, the attachments directory, how to
  spawn). `Host::new` runs real CLIs.
- `session/`: one adapter session. `mod.rs` holds the state behind one lock and
  does the `Action`s of the event translation; `open.rs` starts a turn and
  decides which CLI gets it (`openQuery`: keep, change live, or replace);
  `runtime.rs` is `SessionRuntime`; `permissions.rs` answers the CLI; `steer.rs`
  sends messages into a running turn and moves calls that take long to the
  background for them; `change.rs` changes the model and the title of an open
  session; `rollback.rs` takes a thread back to an earlier turn or to its start.
- **Compaction.** `/compact` is a turn whose prompt is `/compact`
  (`compact_thread`); what Claude says about it, and about a compaction it starts
  itself, becomes the thread's item in `talia-claude-events`. Compared in
  `turns.rs` (typed, failed, stopped, dying, by itself, after a restart) and over
  the wire, live and reloaded, by `parity/run 11-compact`.
- **Compaction in the background** (the Labs switch; `session/compaction.rs`,
  `compaction/`). A turn that completes is forked at its latest complete cut, and a
  CLI of its own runs `/compact` on the fork. At the thread's next turn what the
  session got since the cut is added to the copy and the thread moves to it. When
  Claude cannot be asked to leave its own precomputed compaction off, nothing is
  prepared. The transcripts are read as `claudePreparedCompaction.ts` reads them
  (`compaction.rs`, 200 cases) and whole cases are compared in `turns.rs`.
  Rollback and fork find a turn's cursor in a copy with `copied_cursor` of
  `talia-claude-cli`. Upstream's cases 36–40 are in
  `talia-claude-session-cases.md`.
  - What deletes or rewrites files is in `compaction/files.rs`. Only a copy that
    nothing but `/compact` ran on is appended to or removed.
  - When the server stops, ready copies are removed (at most 10 s) and copies
    being made are cancelled; their removal may not run before the process ends.
    After a crash the files stay. They are harmless: `talia-projects` does not
    import a session titled "T3 Code (background compaction)".
- **Waking the thread.** A command left in the background is on the thread's list of
  background work. When it ends and no turn runs, Claude goes on by itself: what it
  says is held back, the session asks for a turn through `talia-provider`'s
  `Continuations`, and `talia-session-effects` sends the message that starts it. That
  turn sends no prompt and takes what was held back. `await_background_tasks` marks
  tasks that the agent waits for (for `t3_background_wait`).
- **What is scheduled** (`talia-claude-events/src/wakeups.rs`). `ScheduleWakeup`'s
  results and the jobs that the `Stop` hook lists (`CronCreate`, `/loop`) are
  background work, shown as "Scheduled wakeup" and "Scheduled job (…)", so the
  idle timeout does not end the process that holds them. As upstream, they live
  only in the CLI: a restart of the server, or the end of the process, loses
  them, and the next prompt names them to Claude. `what_claude_scheduled_keeps_the_process`
  in `turns.rs`; `parity/scenarios/26-wakes.mjs` for all that wakes Claude.
- **A goal and a delegated task.** While a goal is active and a delegated task
  will wake the thread, the `Stop` hook ends the turn, so that the goal does not
  ask again and again (`a_goal_waits_for_a_delegated_task`; the rule is
  `talia-rules`, checked against upstream's).
- `skills/`: `Instance::skills(cwd)` is `discoverClaudeSkills` (the machine's,
  the user's, the project's, those of `--add-dir`, plugins and the claude.ai
  account), and `plan` turns `$name` in a message into the `/name` block that
  Claude expands. A steer that names a skill is declined, so that it gets a turn
  of its own. `tests/oracle/skills.mjs` compares both with upstream on made-up
  homes. `talia-providers` should list the same skills for the web app; it does
  not call this yet (`"skills": []`).
- `tail.rs` and `session/tails.rs` show what a command prints while it runs
  (`tailClaudeTaskOutput`): the CLI writes it to a file in its folder for
  temporary files and says which with `task_started`. A look every 250 ms, and a
  last one before the call's result goes out. `tests/oracle/tail.mjs` compares the
  looks. The CLI (2.1.353) sends `task_started` only once a command ran for about
  three seconds, so a shorter one still shows nothing before its result.
- What goes into a CLI: `settings` (instance, environment, Claude's settings
  files), `launch` (the user's arguments), `catalog` (models), `policy`
  (permission mode), `instructions` (system prompt), `prompt` (attachments, app
  context, commands), `query_options` (all of it together).
- What a captured window says of itself (an image's `source`: the app, the
  title, its accessibility tree made small) is put after the attachment lines for
  every agent (`captured.rs`; `prompt::text_with_attachments` is what the other
  crates call). `tests/oracle/captured.mjs` records upstream's text.
- **Compared with upstream** (`tests/it/turns.rs`): `tests/oracle/turns.mjs` runs
  upstream's adapter with its real query runner and the real SDK against a fake
  `claude`, and records the arguments, the environment, every line written to
  the CLI and the order of the events. The cases (`scenarios.mjs`): text turns, a
  tool call in `full-access`, a second turn on the same process, the runtime
  modes, plan mode, model options, launch arguments, workspace folders,
  attachments, app context, changes of model, effort, thinking and mode between
  turns; an interrupt during text, during a tool and after the turn; a CLI that
  dies before its first line, during text, during a tool, between turns, or ends
  without a result; a restart with and without a transcript, and a turn that
  resumes a cut-off one; permission requests (each decision, for the session,
  withdrawn, in each mode, interrupted or killed while a person is asked),
  questions, a proposed plan and the dialog before a costly resume, each with
  the records of its card; steers (during text, before and during a command, with
  files, notes, another effort or model, read, discarded, left unread by a stop);
  a new selection or title while idle and during a turn, also refused; closing
  the session during text, a command and a question; going back to a turn, to the
  start and to a turn without an answer, with the thread and the memory files that
  come out of it. `CASE="restart" cargo test …` runs one of them.
- One more turn runs over a real process, and `examples/live` runs turns with
  the installed `claude`: one, or with `--stop` an interrupt during a command, a
  next turn, and a turn left behind and resumed by a new session. `--steer` sends
  a message and a title into a turn whose command runs, `--ask` allows one
  command and denies another, `--back` takes turns back, `--skill` names a
  skill of the folder, `--output` watches a slow command print, `--wake` waits for a
  command in the background, `--compact` and `--auto-compact` compact. All of it works with
  2.1.353; it costs money, so it is not a test.
  It needs `CLAUDE_CONFIG_DIR` and uses only the login of it: `guard.rs` starts
  every `claude` with `--strict-mcp-config --setting-sources=project`, and a first
  one is sent `/cost` (no request to the API) to check that `init` lists no MCP
  server and no plugin but the CLI's own (`…@builtin`). `init` only comes after a
  message. The driver sees an empty configuration directory with a link to the
  transcripts of the run, which are deleted at the end.
- **Questions of MCP servers** (`elicitation.rs`, the card in
  `session/permissions.rs`). The card is an approval ("App access approval") with
  the server's name and message: Approve, Decline, Cancel, and "Always allow this
  session" where the form offers it (kept by server and message, for the life of
  the session). As upstream, a person only consents: a form that needs something
  typed and a page to sign in on are cancelled without a card, and so is a
  question while no turn runs. `elicitation.mjs` compares what a yes sends;
  the "server asks" cases of `turns.mjs` the cards and the lines.
- **Workflows Claude runs itself.** `stop_workflow.rs` answers
  `orchestration.stopWorkflow` under the thread's lock (`not-running`,
  `unsupported`, `unavailable`, `stop-failed` after 15 s), and goes on when the
  client leaves. `workflow_files.rs` answers `orchestration.getWorkflowScript`:
  it reads only a `.js` file that, with links resolved, lies under `projects` of
  Claude's configuration directory, and at most 256 KiB of it.
  `parity/scenarios/24-workflow-files.mjs` and `25-workflow.mjs`.
- **Stop on one subagent.** `stop_subagent` tells the CLI and waits 2 s for its
  word on how the subagent ended, which the thread then shows
  (`stopSubagent`). Without that word the effect fails and is tried again, as
  upstream's: a warning in the log, and the subagent stays shown at work.
  `parity/scenarios/49-stop-subagent.mjs`. Not as upstream: a subagent in the
  background whose turn has ended takes a late word only if nothing of it is
  held back.
- **What agents did, from their transcript files.** The threads of a workflow's
  agents show their calls, thinking and replies, a forked skill its work and
  report, and a subagent the effort nobody named. A subagent of an earlier
  session that gets a message is tied to the call that started it, and one no
  line named a model for gets it from its file. `talia-claude-events`
  (`transcript.rs`) reads them through `Lookup`: every second while something
  runs and once when it ends. The files are found and read only in
  `workflow_files.rs`, inside `projects` of Claude's configuration directory,
  at most 512 KiB at a time. Where upstream holds everything for half a second
  to let an ended agent's last lines arrive, this looks again after it.
- **Claude in Chrome.** A session with the server's browser tools sets
  `CLAUDE_CODE_ENABLE_CFC` when a browser of the server's user has the
  extension and nothing says otherwise (`chrome.rs`, which only looks).
- **A `claude` that was updated** while a CLI runs: another model than it
  started with goes to a new CLI, which knows it, unless background work runs.
- `session/fork.rs`: `forkThread`. The transcript is copied up to the turn that is
  forked (`Transcripts::fork_session`) and the copy is resumed like any other
  session; the CLI's own `--fork-session` is not used. A live CLI of the source
  thread is closed first, because the file must be whole.
- `session/history.rs`: where a cut-off turn is taken up (`claudeResumeSessionAt`)
  and when the CLI must not repeat the last request by itself. Before a turn
  goes to a live CLI, the end of the transcript is read (`missed_messages`): a
  message the CLI never emitted came from a terminal's `claude --resume`, so a
  new CLI resumes the session, unless background work runs.
- **MCP apps** (`apps.rs`, `session/apps.rs`). With a CLI that names the three app capabilities, the result of a successful call of a user's MCP tool in the main conversation is held until the tool's `ui://` document is read and stored as an `-html` attachment, 20 s at most; `talia-claude-events` puts the reference in the result (`app_captured`). The session serves `McpApps`: listing, calling (never past a deny rule) and reading, on the live CLI only. `tests/oracle/apps.mjs` compares the rules, the stored file and the reference with upstream.
- **The models** (`manifest.rs`, `models.rs`, `online.rs`, `catalog.rs`). The list
  comes from upstream's manifest: a copy ships with the build
  (`data/model-manifest.json`), and a newer one is downloaded from upstream's
  address as upstream downloads it (`ModelManifest.ts`): at a check of a CLI
  when the one at hand is an hour old, after five minutes for somebody who
  looks at the model list, at once for "refresh models", never with
  `enableProviderUpdateChecks` off. A download has 10 s; a failed, older or
  strange answer keeps what is there; the last good one is kept in
  `model-manifest.json` of the state folder. `Host.models` is one
  `ClaudeModels` for the whole server, also in `app.provides` for the checks
  (`talia-providers`), Codex, Antigravity and the title writer
  (`talia-launch`).
- **The other drivers** (`compatibility.rs`, `provider_catalog.rs`): the same
  manifest rates every program's version (`providerCompatibility.ts`, asked for
  upstream 0.1.17) and says which models of Codex and Antigravity are old, new or
  the default (`ModelCatalog.ts`). `talia-providers` rates the list whenever it
  is shown, so a download applies without a new check. `tests/it/ratings.rs`
  compares both with upstream (`oracle/ratings.mjs`).
- **Cloud model ids** (`Catalog::with_routes`, `models::Routes`,
  `withClaudeCodeModelRoutes`): the ids an instance's `initialize` lists on
  Bedrock, Vertex and the like are sent for the models they name, in folders
  whose settings read a model name as those of the check did, and not when the
  launch arguments name a model. A turn waits for the first check, 120 s at
  most. `tests/it/manifest.rs` and `tests/it/routes.rs` compare both with
  upstream (`oracle/manifest.mjs`, `oracle/routes.mjs`).
- **Agent feedback.** With the setting on and the server's tools there, the
  instructions say when to send `t3_feedback` (`mcp::feedback_line`).
- **A session that starts** (`onSessionInit`): at the first `init` of each CLI
  process the provider list is told the turn's folder, and reads it again if it
  had read it, so that what session-start hooks and plugins bring shows. Nothing
  waits. A thread without a folder tells nothing. `tests/oracle/session-init.mjs`
  records when upstream does.
- `tests/oracle/regenerate.sh` makes all expectations again. `upstream.mjs` can
  export upstream's private functions in memory (`exposing`).

## What is missing

Against upstream's `ClaudeAdapter.ts`, both this crate and `talia-claude-events`,
in the order of how much a person notices it. What each line says about talia
comes from reading the code; none of it was run.

1. **Signing an MCP server in through Claude itself** (`talia-mcp.md`).

## Questions of the server's own tools

An elicitation of the server `talia` whose message `McpSessions::approvals`
holds for the thread is talia's own: the card carries `pushHooks` instead of an
app name, offers no choice for the session, and the person's answer is left with
the request before the CLI gets one. The MCP request carries no tool name, so it
is matched by server and message, as upstream does (`it::own_questions`).

## A CLI that is slow to start

As upstream: the thread shows `launch`, then `mcp` while the servers connect.
After 90 s the CLI is started again, and the third time with only this server's
own MCP server. If that hangs too the turn fails with "Claude timed out while
registering its MCP tools…". Stop during any of this ends the start, and the
prompt is never sent (`talia-run.md`). `servers_that_do_not_register` and
`dies_before_it_is_ready` in `tests/it/turns.rs`, and
`parity/scenarios/12-slow-start.mjs`, cover it. Upstream kills the CLI that
hangs with SIGKILL at once; here it is closed, and killed when it stays.

## MCP servers that do not start

When `init` lists a server that is not ready, the end of the turn asks the CLI
for the state of all of them (2 s at most) and reports the ones that failed or
need a sign-in to `McpSessions`. While one is still starting, the next turn's end
asks again. Servers left out on the third start are reported too. Upstream waits
for the answer before it ends the turn; here the turn does not wait.
Proof: `parity/scenarios/15-mcp-servers.mjs`.

## A CLI that answers nothing

- Stop asks the CLI to interrupt and waits ten seconds. Then it closes the CLI,
  and the turn ends as interrupted. A CLI that goes away while it is being asked
  is a Stop that worked, not a failure.
- Not as upstream: a turn of an earlier run that is still open when the thread's
  next turn starts is stopped first (`end_orphan`). Upstream refuses the new one
  with `previous_turn_active`; a Claude continuation is still refused so.
- Force stop goes through `SessionRuntime::force_close`: SIGKILL to the group at
  once, then the sweep for marked processes in other groups. A normal close
  waits for the CLI first, up to about seven seconds.

## Where talia differs on purpose

- A CLI that cannot be started is an error of `start_turn`, not a failed turn.
  This includes a CLI that dies while its MCP servers connect. A reason meant for
  the user is wrapped in `talia_provider::failure::UserFacing` (`for_the_user` in
  `open.rs`), where upstream goes by the error's tag
  (`knownProviderFailureMessage`).
- A CLI is only replaced once the old one of the same thread is gone, or ten
  seconds have passed.
- A downloaded manifest may be 4 MiB at most (upstream sets no limit), and a
  redirect is not followed. `TALIA_MODEL_MANIFEST_URL` names another address,
  or none when empty; tests set it.
- **A copy for a compaction in the background, with a task that still runs in the
  original.** Claude Code (seen in 2.1.346 to 2.1.358) writes a note into the copy
  ("This conversation is a copy. …") and gives it a turn of its own before
  `/compact`. While the original's CLI is open no `task_notification` line comes
  first, only `origin.kind: "task-notification"` on the result. Upstream takes that
  result for the end of `/compact`, fails with "did not report the copy's size" at
  every turn, and leaves the file, because the note's entry has no `promptSource`.
  talia goes by `origin`, and by `local_command` for the result of `/compact`,
  which is a success without a boundary when it failed.
  - It takes the `shell` out of a `task_status` attachment as it takes out
    `backgroundTaskId`: after a compaction of the original that attachment alone
    names the shell. Then most copies get no note.
  - A copy with that note (a resumed subagent still brings one) can be adopted and
    can be deleted; one with a report of how a task ended can only be deleted.
  - What keeps an adopted copy is turn start (`Taken::keep`), once the thread's
    move to it is written. The adapter cannot know: an applied copy whose move is
    refused has to go.
- Going back and closing a session wait for the process too, at most as long.
  Upstream only starts the close there. A closed CLI's lines end at once, but it
  can still write its transcript, and a command it moved to the background is
  only killed after it.

## What surprised us

- `/compact` in a conversation without a message to compact ends as a completed
  turn that shows nothing: Claude Code only prints an error, which upstream drops.
- Claude Code reports a compaction twice: `status` ends it, and only the
  `compact_boundary` after that brings the token counts.
- A compaction Claude starts itself can fail (`too_few_groups`: too few messages to
  drop); the turn goes on and the item says "Context compaction failed".
- Launch arguments are split by rules of their own, not a shell's: outside
  quotes a backslash escapes only quotes and whitespace. Only
  `--append-system-prompt` takes a next word that starts with `--`.
- Ultracode is both an effort (in the manifest and old selections) and a switch
  (in the adapter). A custom model gets the switch when it joins the catalog.
- A custom model named like an alias (`opus`) takes it from the shipped model,
  and going to or from it needs a new process.
- Removing an effort needs a new process, setting one does not.
- A thread carries the title and the attachments its Claude session has
  (`nativeMetadata`). After a restart they must be read from there before the
  first turn, or the title is sent again.
- The id of a Claude provider thread does not contain the provider instance,
  though the id function takes one.
- Full access still asks a person when Claude insists on asking (a rule of the
  user's, a removal it finds dangerous is refused). Only `approvalPolicy: never`
  denies without asking.
- Upstream handles a question that arrives together with the message of its tool
  before that message. The fake `claude` therefore waits a moment before it asks.
- What an interrupted turn used is in the `result` that Claude writes after it
  answered the interrupt. Upstream only hears it because `close` lists the
  processes first; talia waits for it, at most half a second.
- Every turn publishes the thread once more after its prompt, even if the prompt
  used nothing (`reserveClaudePdfBudget`).
- While a CLI is replaced, upstream shows `launch` before `resume` only if the old
  one is gone early enough. The comparison leaves that event out. A resumed turn
  shows `resume` at once, as there: upstream does not wait for the old one then.
- Upstream writes a steer with `priority: "next"`, not `now`: `now` could cut off
  an answer. Claude reads it between two calls, so after three seconds a running
  command is moved to the background; Claude may refuse that at first (the call
  is shown before it can move), so it is asked again every second, for 15 seconds.
- A steer that starts with a slash is held by Claude for a turn of its own,
  unless `client_composed` says that it is text. Upstream sets that only for paths
  (a second slash in the first word).
- Another model waits for the end of the turn, another effort does not. A failed
  change leaves the model unknown, so the next turn sets it again.
- An applied title is not an event: the next update of the thread carries it.
- Claude expands one skill of a message, and only when `/name` starts the last
  text block. So the whole text goes first, with every `$name` as `/name`, and
  then the last skill once more with the text after it.
- Any currency sign names a skill (`€review`), but `$20k` is money.
- Going back does not touch the transcript: the thread remembers the last message
  to keep, and the next turn starts Claude with `--resume-session-at`. Only going
  back to the start gives a new Claude session, and so another provider thread id.
- Claude's memory files (`~/.claude/projects/*/memory/`) are not part of a session,
  so going back undoes what the removed turns wrote there, unless the file changed
  since. Nothing else that Claude wrote outside the workspace is undone.
- Upstream closes the running CLI before it looks whether it can go back, so a
  refusal costs the process too.
- Closing a session says nothing about its running turn. Only open questions
  are closed. Whoever closes has to end the turn in its own records.
- The settings files are read by upstream (for the entrypoint and what is
  forbidden) and again by the CLI itself; nothing of them is on the command line.

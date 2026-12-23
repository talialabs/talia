# talia-cmd-thread

The thread commands. `CmdThread` registers one handler for 23 types: `thread.create`, `visit`,
`metadata.update`, `model-selection.set`, `runtime-mode.set`, `interaction-mode.set`, `archive`,
`unarchive`, `settle`, `unsettle`, `snooze`, `unsnooze`, `auto-settle.set`, `pin`, `unpin`,
`pin.reorder`, `active.reorder`, `mark-unread`, `tag.set`, `title.regeneration.complete`,
`tool-overrides.set`, `delete` and `created.record`. Since the move of a thread also the server's own `thread.workspace.move`
(`moves.rs`): only the thread changes (project, folder, the branch is forgotten) and its sessions
end. No file and no branch is touched, so uncommitted work stays where it is. It is refused while
a run or a request is open or a checkpoint is being saved, for a folder that is not there, and
while the agent has background work.

`thread.tool-overrides.set` (`tools.rs`) stores a thread's switches for MCP servers and skills.
Switches that say the same as before change nothing; a change is refused while the thread has
unfinished work, and it ends the thread's sessions, so that the next message starts one with the
new tools.

`metadata.update` with a `continuation` (`continuation.rs`) is how an agent moves its own thread:
the update and the follow-up message are decided in one plan, the message queued behind the run.
With `resumeRunId` the message is the server's notice "Resumed thread"; none is sent once that run
has ended or was stopped, and the update is refused if another run has taken over.

`metadata.update` with `linkedPullRequest` sets the thread's one linked pull request, the form older
clients and the web's replacement of a finished one send. The link among `pullRequests` follows, by
the rule `thread.pull-request.sync` uses (`talia_fold::relinked`).

## Proof

`tests/cases.mjs` holds the cases; `tests/regenerate.sh` runs them through upstream's orchestrator
(`tools/upstream-decide`) and writes `tests/expected/`. The test compares events, effects and
cancelled effects of each, or the refusal. Where upstream's plan also holds another handler's work
(a first message, answering a question while settling), only this crate's part is compared and the
nested command's type checked.

The refusal for a session with background work has its own test, since upstream's stub agent is
never busy. Not compared with upstream: the same refusal for a session that serves several provider
threads, thread groups turned on, and a run held `waiting` for its checkpoint while archiving.

## Not built

- `thread.auto-settle` and issue links. Of the groups,
  `thread.group.set` is built (`group.rs`, compared with upstream in `tests/expected/`).

## Needs from others

- `message.dispatch` (a thread created with its first message), `runtime-request.respond` and
  `queued-run.cancel` (settling) are nested into their owners' handlers.
- The threads an archive or a delete takes along come from `talia-engine` in `Decide::cascade`,
  which holds their locks.
- Added: `Reads::has_provider_thread` and `Reads::live_nested_threads`, implemented in
  `talia-reads`; `AdapterCatalog::metadata` with `InstanceMetadata`, whose default is upstream's for
  instances without settings.

## Written here, could be shared

Usage limits (`limits.rs`), the run a list row shows (`presented.rs`), background work that holds a
settle (`work.rs`), thread opens (`opens.rs`), the session transition of a model change
(`model.rs`).

## What surprised me

- A delete finds nested threads by lineage, not by the parent's
  subagent records, which a provider can report after the child.
- `hasProviderThread` takes a thread id and ignores it in the query.
- The contract types always write a provider thread's `pendingBackgroundTasks` and `goal`, where
  upstream's import writes neither. Both read back the same.

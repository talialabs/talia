# Upstream's `ProviderSessionManager.test.ts` against talia

One line a case, in the file's order. "replay" is a case of
`crates/talia-sessions/tests/upstream/cases.mjs`, which `it::upstream` runs
against what upstream's own manager stored. Test names are those of
`crates/talia-sessions/tests/it` unless another crate is named.

| # | Case | State |
| --- | --- | --- |
| 1 | opens independent sessions concurrently | same: `an_id_opens_once_and_others_beside_it` |
| 2 | closes every live session for a provider instance | read: sign-out and sign-in end them through `SignInGate` (`a_sign_in_that_begins_ends_what_is_opening`), updates through `release_idle` |
| 3 | an update waits for a busy shared runtime to close | same: `a_held_instance_loses_its_idle_process_and_opens_none`, `an_instance_whose_turn_runs_keeps_its_process` |
| 4 | an update waiting on background work closes it at a later check | same (repaired): `an_update_leaves_work_in_the_background_alone`. talia's update gives up after its time limit instead of closing at the next idle check |
| 5 | releases sessions when their instance retires | same: `a_new_program_ends_the_process_and_the_turn_in_it` |
| 6 | a superseded adapter's session finishes its turn, then reopens | same: `new_custom_models_let_the_turn_finish`, `the_next_turn_after_a_change_gets_a_new_process` |
| 7 | opens a duplicate session only once | same: `an_id_opens_once_and_others_beside_it` |
| 8 | cleans up an open interrupted mid-handshake | same: `an_open_nobody_waits_for_undoes_itself`, `an_open_that_fails_gives_its_credential_back` |
| 9 | keeps a shared session a sibling is busy on | same: `release_after_first_run`, used by `a_refused_turn_does_not_keep_the_session` |
| 10 | stays live while a second thread attaches | same: replay "a thread joins while the process idles" |
| 11 | releases an idle session after 2 or 30 minutes | same: replay "idle", "idle, an agent that forgets", "idle, an agent with a time of its own". **Missing**: the variant with a viewer (Codex keeps the session of a thread someone looks at for 8 minutes) |
| 12 | defers idle release for a background compaction | missing: compaction in the background is not built (T59) |
| 13 | keeps a session while its baseline waits | same: replay "idle after a start that was held", `a_held_turn_keeps_the_session` |
| 14 | ends event subscriptions on server shutdown | read: talia's streams go silent instead (`a_shutdown_leaves_the_runs_as_they_are`); either way the run records no failure |
| 15 | drains subscribers when the provider stops | same: `an_agent_that_stops_ends_its_streams_without_an_error` |
| 16 | sweeps cut-off tool calls once, not once per subscriber | read: `released.rs` sweeps once per thread after the last reader drained |
| 17 | issues MCP credentials before opening, revokes on close | same: `a_credential_ends_with_the_process` |
| 18 | no preview capability without agent browser access | same: talia-mcp `capabilities_follow_the_settings_and_the_provider` |
| 19 | honours a project's browser-access opt-out | read: talia-mcp `credentials.rs` |
| 20 | terminal detach revokes the credential | read: talia-session-effects asks for it; `a_thread_that_is_detached_ends_its_routes` for the routes |
| 21 | one shared runtime, broadcast, detach each on its own | same (repaired for the Codex load key): `two_threads_use_one_process`, `detaching_a_thread_stops_its_turn_and_keeps_the_others`, `a_thread_is_loaded_once`, `another_effort_does_not_load_a_codex_thread_again` |
| 22 | rejects a second thread on an exclusive runtime | same: replay "a second thread on an exclusive session" |
| 23 | rejects a missing or file workspace | same: `a_missing_folder_is_not_opened` |
| 24 | no device tools while device support is off | read: talia-mcp `credentials.rs` |
| 25 | a listening agent server defers idle release | same: replay "idle, the agent's server listens" and the four beside it |
| 26 | command output refreshes a pinned idle session | same: replay "idle, work that outlives the process and prints" |
| 27 | archives a delivered delegated child only once | same: replay "a finished task, acknowledged", "a finished task that is not archived" |
| 28 | marks a shared session stopped after the last idle unload | same: replay "the last thread is idle" |
| 29 | marks a shared session stopped after the last detach | same: replay "detach threads until none is left" |

## Repaired here

- A Codex thread was loaded again when only the reasoning effort changed
  (`normalizeCodexThreadLoadModelSelection`).
- An agent update ended idle processes that still had work in the background or
  a server listening. A Codex update now waits for them; the others keep
  running through their update.

## Still different

- No viewer count, so no 8-minute hold for a Codex thread that is open in a
  client (`ThreadViewers`, `codexViewedIdlePolicy`). It needs a port from
  `talia-thread-stream` to here.

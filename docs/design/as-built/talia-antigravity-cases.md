# Upstream's Antigravity test cases against talia

The pin is `scripts/upstream-pin.sh`. Numbers count the cases of a file in
order. **same**: the test or fixture named shows it. **read**: looks the same,
no test shows it. **different**, **missing**, **n/a**: said why. Test names
without a crate are in `crates/talia-antigravity/tests/it/`.

## `AntigravityAdapter.test.ts` (53)

| # | case | status |
|---|------|--------|
| 1 | native goals and advertised compaction | goals: read (`flavor.rs` capabilities); compaction is the compaction task's |
| 2 | another process's cache does not release a waiting prompt | read: talia reads no cache; `startup` |
| 3 | a steer is sent after the prompt that waits on profile MCP | same, repaired: `startup::the_first_prompt_waits_for_the_servers_and_a_message_for_the_first` |
| 4 | a steer is held until `agy` works on the prompt | same, repaired: as 3 |
| 5 | Stop drops a steer that still waits | same, repaired: `startup::a_stop_while_the_servers_start_sends_neither_message` |
| 6 | an idle session stays open 30 minutes | read (`IDLE_MS`) |
| 7 | a failed open asks for a sign-in only when one is needed | read (`needs_sign_in`); `spawner::an_agent_that_asks_for_a_sign_in_is_not_waited_for` |
| 8 | file reads are served confined | same: `files::reads_are_served_from_the_workspace_and_its_attachments_only` |
| 9 | reads are confined to the turn's workspace | same: `files::reads_follow_the_folders_of_the_turn_in_progress` |
| 10 | the policy's added folders, until they change | same: as 9 |
| 11 | a silent prompt whose log has the reply completes | same: `watch::a_reply_that_the_log_has_completes_its_unanswered_prompt` |
| 12 | `html_render`'s page from a summary | same, was missing: `recovery::a_page_is_shown_when_agy_reports_only_a_summary` |
| 13 | T3 MCP results recovered | same, was missing: `recovery::an_answer_is_recovered_when_agy_reports_none_or_a_summary` |
| 14 | a finished daemon's wake goes on in the same run | read: `held::a_command_holds_the_turn_until_it_and_the_reply_are_over` |
| 15 | a full disk is told apart | same: `storage` |
| 16 | the run stays open while an awaited command runs | same: `held::a_command_holds_the_turn_until_it_and_the_reply_are_over` |
| 17 | a silent background command is given up | same: `held::a_command_that_says_nothing_is_given_up_and_runs_on` |
| 18 | two parallel background commands | read (`at_work`) |
| 19 | `t3_background_wait` releases the run | same: `session::a_command_that_is_not_waited_for_holds_the_turn_no_longer` |
| 20 | a steer leaves the running work alone | read |
| 21 | a silent coordinator stays open while its worker works | read (`watch.rs`) |
| 22 | a continuation that keeps working is steered | read |
| 23–27 | where a steered reply ends | same: the boundary itself, `steer::a_message_is_taken_as_read_when_upstream_takes_it` (160 runs); one bug repaired: `steer::an_approval_of_a_shown_call_is_no_new_reply`. The stored projections: read |
| 28 | a detached subagent runs until it reports | same: `held::a_child_the_records_show_holds_the_turn_until_it_reports` |
| 29–31 | subagent transcripts, live, late and reactivated | 29, 30 same: `transcript`; 31 read |
| 32 | a parked worker is adopted, its wake retried | read: `held::a_sleeping_worker_that_wakes_gets_a_turn`, `…_that_is_killed_is_no_longer_watched` |
| 33 | a held turn is released when the woken worker parks | read |
| 34 | how a held run ends | same: `held::stop_ends_a_held_turn`, `…a_new_message_ends_a_held_turn…`, `…a_held_turn_fails_when_agy_dies` |
| 35 | the model the transcript reports | same: `watch::the_finished_turn_names_the_model_that_the_transcript_reports` |
| 36 | a picked mode stays under the thread's | read: talia never applies a picked mode for `agy` |
| 37 | leaving Plan keeps the permission mode | read (`mode_for_policy`) |
| 38 | resume rather than load | read (`prefer_resume`) |
| 39 | the session is activated again after a rejected model | read: `session::a_session_that_could_not_be_set_up_is_reopened_again` |
| 40–41 | a session of another checkout; of the same | same: `session_files` |
| 42 | PR linking once a turn on 1.5.1 | read: `protocol::a_session_is_opened_with_what_the_release_understands` |
| 43 | `update_steps` is the task list | same: `protocol::a_checklist_becomes_a_plan` |
| 44 | a silent prompt completes after usage, and the runtime recycles | read (`watch.rs`) |
| 45 | a detached command lets queued turns run | same, repaired (the list): `roster::a_command_left_running_is_listed_until_the_turn_its_end_asks_for` |
| 46–47 | the list, when the wake turn starts or never does | same, was missing: as 45, and `roster::a_turn_that_is_asked_for_and_never_runs_takes_the_command_off_the_list` |
| 48 | a silent detached command is waited for no more | same, was missing: `roster::a_command_silent_for_half_an_hour_is_waited_for_no_more` |
| 49 | a woken turn's command keeps `agy` after its hold | same: `roster::a_command_of_a_turn_that_was_asked_for_keeps_agy_after_its_hold` |
| 50 | pending tool calls keep the prompt | same: `outcome::a_prompt_is_judged_as_upstream_judges_it` |
| 51 | the runtime is recycled after Stop | read (`restarts_after_interrupt`) |
| 52 | cancel before a restart continuation | read: `talia-acp` `resumed_work_*` |
| 53 | forwarded child updates are dropped | same: `protocol::what_a_subagent_does_is_not_the_threads` |

## Other files

| file | cases | status |
|------|-------|--------|
| `AntigravityChildWork` | 1–20 | same: `at_work` and, for 10–14, `transcript` (both from upstream's answers, not matched case by case) |
| `AntigravityProtocol` | 1–23 | same: `protocol` (fixtures from upstream), `questions`; 6–8 were different for long labels, repaired |
| `AntigravityAcpSupport` | 1–3 sign-in ways | read: `protocol::a_way_to_sign_in_that_is_gone_is_not_asked_for` |
| | 4–5 system prompt, eager MCP names | same: `protocol::a_session_is_opened_with_what_the_release_understands` |
| | 6–9 modes and what runs unasked | same: `protocol::permissions_are_decided_as_upstream_does` |
| | 10–13 the model | read (`select_model`) |
| | 14–21 the prompt's files and media | read (`prompt.rs`) |
| | 22 servers of loaded plugins | same: `profile_mcp` unit test |
| | 23 a profile's server is left out of the session | read (`loaded_mcp_servers`) |
| | 24 early polls | read (`profile_mcp::settle`) |
| `AntigravitySessionFiles` | 1–3 whose workspace, what is removed | read (`session_files.rs`) |
| | 4 | same: `session_files` |
| | 5 retired temp folders | n/a: they are leftovers of older T3 Code releases; talia makes none |
| `AntigravityTurnOutcome` | 1–2 | same: `outcome` |
| `AntigravityEditLocation` | 1–3 | same: `protocol::an_edit_is_placed_in_its_file` |

An `agy` older than 1.5.1 at a path of the user's own is refused since this
audit (`startup::an_agy_that_serves_only_other_editors_is_refused`); upstream
also refuses a release its manifest calls broken; in talia the session manager does
that for every driver (`BrokenRuntimes`).

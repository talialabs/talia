# Upstream's `ClaudeAdapter.test.ts` against talia

One line a case, by its place in the file. **same**: the named test shows it (a
scenario is one of `crates/talia-claude/tests/oracle/scenarios.mjs`, a fixture
one of `crates/talia-claude-events/tests/fixtures/`, both recorded from
upstream). **read**: looks the same in the code, no test shows it.
**different**, **missing**, **n/a** with why.

## Subagents, background tasks, Stop, retry, limits, delegation, steering (T106)

| # | Case | Verdict |
|---|---|---|
| 42 | declines steering an installed skill | same (scenario "steer with a skill") |
| 43 | a leading path is literal text | same ("steer with a path") |
| 44 | steers: unread before Stop, requeued, moving a command | same ("steer that nobody read before the stop", "…comes again", "steer during a command") |
| 45 | a foreground command stays while its batch waits | same ("steer during a command that a later call waits on") |
| 46 | a steer is pending until Claude starts it | same (fixture steers) |
| 47 | model id Claude Code reported; alias custom models | same ("custom models named like Claude Code's own"; the ids in `it::routes`) |
| 48 | a running turn keeps its catalog for a steer | was different, repaired: `a_steer_keeps_the_models_its_turn_began_with` |
| 49 | live model, effort, fast beside a background shell | same ("another model and effort beside a command in the background", "thinking off beside a command in the background") |
| 50 | project's repositories change beside background work | same ("the project's repositories change beside a command in the background"); a command that just ended read |
| 51 | model change on a steer and before a wake turn | same for the wake turn ("the thread has another model when it wakes"); on a steer read |
| 52 | restart after a CLI update only when the model changes | same ("another model after claude was updated", "the same model after claude was updated") |
| 53 | renegotiates auto after a fallback to default | same ("auto mode that claude opened otherwise, and another effort and model") |
| 54 | follows a refusal fallback model | same (fixture notices, "the first model again after claude switched") |
| 55 | follows the model the organization allows | same (organization_restricts_the_model, `a_refused_model_switch_starts_a_new_cli_on_the_pick`) |
| 68 | thinking blocks | same (reasoning_streaming) |
| 69 | text deltas before the snapshot | same (text_streaming) |
| 70 | withdraws abandoned attempts | same (abandoned_attempts, abandoned_tool) |
| 71 | non-execution, WebSearch errors, patches | same (patches, tools_kinds, tape_web_search) |
| 72 | terminal reasons with steers and exits | same (tape_message_steering, steer_new_segment); the exit read |
| 73 | API error redaction and failure classes | same (api_error_result); redaction read |
| 74 | expired login named | same (signed_out); with its own config folder read |
| 75 | `/compact` stopped by the limit | same ("a compaction that the usage limit stopped" and the three beside it) |
| 76 | retried terminal failures: limit or not | same (limit_then_api_error, limit_then_answer_then_api_error); the other variants read |
| 77 | cooldowns from 503 and 429 | same (seven gateway_* fixtures); the other variants read |
| 78 | a resumed process charges its own growth | was different, repaired: `a_later_provider_session_knows_what_the_last_one_was_told` (the ledger and the windows were per session, not per adapter, as were the notices of auto mode and bypass given once) |
| 79 | prompt suggestions only when the query can resume | same (`suggestions_change_only_when_the_query_can_resume`, upstream's own assertions) |
| 80 | suggestions on user-driven threads | same ("suggestion", "suggestion switched off") |
| 81–84 | compaction | n/a here: T59 |
| 85 | TodoWrite, ExitPlanMode, Task plans | same (plans, task_list, proposed_plan) |
| 86 | stored tasks on the first TaskUpdate after a restart | same (`a_task_update_shows_the_stored_list`, upstream's own assertion) |
| 87 | API retry resolves, budget cancelled | same (api_error_result and the retry scenario) |
| 88 | retries outlast the budget | same (retries_outlast_the_budget; `retries_past_the_budget_end_a_turn_whose_cli_hangs`) |
| 89 | actively retrying turn lives, fails when silent | same (retries_go_silent) |
| 90 | `blocking_limit` by rate-limit evidence | same (blocking_limit_allowed, blocking_limit_rejected) |
| 94 | resume after a stop | same ("resume turn", "resume turn in the same session"); buffered wake read |
| 95 | resumes the session `/clear` selected | same (`the_session_a_clear_selected_is_the_one_resumed`); adoption: other_session |
| 96 | roster fallback, sleep timers | same (timers_and_monitors) |
| 97 | holds only awaited tasks | same (waiting_for_tasks) |
| 98 | waits and interrupts after an adopted session id | same for the Stop between turns and the resume (`a_stop_between_turns_reaches_an_adopted_session`); waits and wakes read |
| 99 | partial wake of an exited process is interrupted | same (wake_of_a_dead_process) |
| 100 | Monitor wake tagged | same (timers_and_monitors); absorbed forms read |
| 101 | session cron keeps the session | same (`what_claude_scheduled_keeps_the_process`, scheduled_jobs) |
| 102 | ScheduleWakeup across turns | same (wakeup_scheduled, wakeup_taken_back); fired read |
| 103 | early wakeup with an empty result | same (wakeup_that_came_early) |
| 104 | wake owed after the last model request | same (notified_in_the_turn) |
| 105 | both notices pending | same (two_notices_together, two_notices_the_second_later) |
| 106 | exit clears tasks; API failure then wake | same (stopped_with_work, failed_with_work) |
| 107 | `stop:true` and Stop release the wakeup | same (wakeup_taken_back; "stop ends a command in the background") |
| 108 | Stop acknowledged before close, bounded | same ("interrupt during a tool", `an_interrupt_that_is_not_answered`) |
| 109 | background work blocks replacement until Stop | same ("a change that would end a command in the background") |
| 110 | conversation gone stays gone | was different, repaired: `a_conversation_claude_lost_stays_lost_for_the_next_session` |
| 111 | exit before init: prompt dropped, fresh | same ("dies before the first line") |
| 112 | completed without started fails | same (completed_without_starting; a started one: fixture steers) |
| 113 | a quiet Claude surfaces | same (silence) |
| 114 | a focused mod pane fails the turn | same (mod_pane_that_wants_focus, mod_pane_beside) |
| 115 | wake run on wake init, empty continuation | same (wake_command, wake_never_told) |
| 116 | cancelled wake not offered again | same (wake_retired, wake_retired_before_it_opened) |
| 117 | exited command stays listed until its wake | same (wake_command) |
| 118 | rejected wake limit carried into the failure | same (rejected_wake_limit) |
| 119 | wake behind a user turn | same (wake_taken_in); late suggestion read |
| 120 | wake a user turn absorbed | same (wake_taken_in) |
| 121 | zero-turn notification result ignored | same (lifecycle_results) |
| 122 | empty wake result, then the wake turn | same (empty_wake_result_then_the_wake) |
| 123 | subagent of a process a Stop closed | was different, repaired: `a_stop_overtaken_by_a_turn_leaves_that_turns_background_work` (the Stop dropped the new turn's background commands from the thread) |
| 124 | background subagent streams while idle | same (subagents_that_go_on) |
| 125 | completed subagent resumes while idle | same (resumed_subagent) |
| 126 | nested launch in order while idle | same (tape_claude_nested_subagent_model) |
| 127 | plain background subagent settles | same (tape_claude_background_subagent_after_root) |
| 128 | late progress naming its tool use | same (late_progress_names_the_call_before, …_between) |
| 129 | frames before `task_started` held | same (frames_before_the_subagent_starts) |
| 130 | stop one native subagent | same (parity 49-stop-subagent, T86) |
| 131 | subagent model, not the parent's | same (subagent_effort, tape_claude_nested_subagent_model) |
| 132 | forked skill in its subagent thread | same (forked_skill) |
| 133 | forked skill's result from the Skill call | same (forked_skill) |
| 134 | thinking change that would kill a subagent | same ("thinking off beside a subagent, and after a stop") |
| 135 | stop a live workflow | same (workflow_stopped, workflow_stop_reported); the request itself read |
| 136 | workflow members as subagent threads | same (workflow) |
| 137 | live workflow stopped after the root result | same (workflow_after_root_api_error, …_aborted_streaming; the stop sent to Claude too) |
| 138 | settled members from transcript or excerpt | same (workflow_transcripts) |
| 139 | running member's transcript streams | same (workflow_transcripts) |
| 140 | resumed run's reused answer | same (`a_resumed_workflow_reuses_an_answer_as_a_message_of_its_own`) |
| 141 | transcript past 512 KB, across a restart | same (`a_long_workflow_transcript_is_read_whole_and_the_same_again`) |
| 142 | answers a Stop hook continued past | same (goals) |
| 143 | `/goal` through unmet checks and clear | same (goals) |
| 144 | `/goal` stays at the block cap | same (goal_at_the_stop_hook_block_cap) |

No case of the file is about delegated tasks: that rule is above the adapter.

# Upstream's `ClaudeAdapter.test.ts`, the half about sessions, against talia

Undo, fork, restart and resume, questions, permissions, plan mode, attachments
and MCP. Numbers count the `it` calls of upstream's file in its order. Not here:
subagents, background work, Stop, retry, limits, delegation and steering
(their own table), compaction (T59) and models (T102).

"oracle" is a case of `crates/talia-claude/tests/oracle/scenarios.mjs`, which
`it::turns` compares with upstream's adapter. "read" means the code does the
same and no test was looked for or found that shows the whole case.

| # | Case | State |
| --- | --- | --- |
| 1 | resume head after an interrupted reply | same: oracle "resume after …" cases |
| 2 | `--permission-mode` from the launch arguments | same: oracle "options" |
| 3 | workspace folders, `--add-dir`, `--plugin-dir` | same: oracle "workspace"; `it::launch` for the words |
| 4 | a resumed session waits for its MCP servers | same: oracle "restart" records the environment |
| 5 | runtime policy to Claude's query policy | same: oracle "approval required", "accept edits", "plan", "mcp in a read-only sandbox" |
| 6 | read-only sandbox pre-approves only reading tools of the server | same: oracle "mcp in a read-only sandbox" |
| 7 | a new MCP credential or new folders reopen the CLI | same: oracle "mcp with a new credential", "mcp with the same credential" |
| 8 | the user's servers and skill switches, reopened on change | read: `mcp.rs`, the policy key in `session/open.rs` |
| 9 | credentials redacted in logged options | does not apply: talia logs no query options |
| 10 | subagents get browser and device text with that access | read: `mcp.rs` `SubagentStart` |
| 11 | appended prompt after the server's instructions, `--settings` merged | same: `settings_and_prompt_files_are_read_or_refused_as_upstream_does` |
| 12 | a missing `--append-system-prompt-file` | same: the same test |
| 13 | each process opens inside the installation gate, startup phases | read: phases in `session/open.rs`; an update holds the instance's sessions (`talia-sessions`), not each process |
| 14 | MCP servers over stdin, title via `initialize` | same: oracle "mcp" records arguments and lines |
| 15 | when a session is resumed or made new | same: oracle "restart", "a turn on the same process" cases |
| 16 | an empty or missing transcript cannot be resumed | same: oracle "restart without a transcript", "restart with an empty transcript" |
| 17 | a session of another Claude home is not resumed | read: `session/runtime.rs` `resume` |
| 18 | the title is synced when it changes, retried after a timeout | same: oracle "title that is refused"; `session/change.rs` |
| 19 | closing a query while it reads | same: `dropping_the_query_closes_it` (`talia-claude-cli`), oracle "closed during" cases |
| 20 | full access marks what it could not allow, ANSI stripped | read: `approvals.rs` |
| 21 | refusals stay the user's, session permissions | same: `a_yes_and_a_choice_for_the_session_are_upstreams` |
| 22 | Auto-accept edits asks before Bash | same: oracle "accept edits" |
| 23 | full-access safety checks, AskUserQuestion, ExitPlanMode, resume dialog | same: oracle permission, question, plan and dialog cases |
| 24-26 | managed policy and project policy | read: `policy.rs` |
| 27 | Claude in Chrome only when allowed | read: `chrome.rs` |
| 28 | asks before restricted Full access tools, over turns | read: `policy.rs`, `session/permissions.rs` |
| 29 | feedback on an approval goes to the tool that asked | same: oracle "approval declined with words"; a subagent's: read |
| 30 | a tool sent back in Auto, the notice once | same: oracle "sent back where Auto cannot run" |
| 31 | an approval in a held wake turn | same: oracle "a permission asked before Claude names the prompt" |
| 32 | cards closed when Claude withdraws a request | same: oracle "withdrawn" cases |
| 33 | PDFs, images and paths on sends and steers | same: oracle "attachments"; page budget in `prompt.rs` |
| 34 | attachment budget after resume, compaction and fork | same: oracle "attachments count after …", "a compaction frees…", "…keeps the attachments counted"; a fork: "fork without a turn" |
| 35 | fork after the workspace moved | read: `session/fork.rs` searches every folder |
| 41 | earlier skill instructions on sends with attachments | read: `skills/`; `it::skills` |
| 43 | a leading path is literal text | same: oracle "a path at the start of a message", "steer with a path" |
| 56 | a warm process replaced when its transcript gained messages | was missing, repaired: oracle "a warm process …" cases, one of them on a compacted copy |
| 57 | the one-time elicitation choice however spelled | same: oracle "server asks: this time however it is spelled" |
| 58 | late MCP display data and tool images | read: `talia-claude-events` |
| 59, 60 | a command, and the exit code of a failed one | same: oracle "a PowerShell command", "a command that failed" |
| 61, 62 | MCP apps and their failures | same: `tests/oracle/apps.mjs` |
| 63 | tool permission rules make an app's tools read-only | read: `apps.rs` |
| 64 | MCP startup failures and sign-in | same: `parity/scenarios/15-mcp-servers.mjs` |
| 65 | app context with turns and steers | same: oracle "context"; after a compaction: read |
| 66 | approval-only forms of MCP servers | same: oracle "server asks" cases |
| 67 | the server's own recorded approval | same: `it::own_questions` |
| 85 | typed plans across turns and subagents | same: `talia-claude-events` fixtures "plans", "task_list", "proposed_plan"; a subagent's: read |
| 86 | tasks read back from the store after a restart | same: `stored_tasks_come_back_from_either_store_after_a_restart`, `a_task_update_shows_the_stored_list` |
| 91, 92 | rollback of a fork and of an interrupted turn | same: oracle "back to" cases |
| 93 | rollback cursors, `/compact`, fork bounds | same: oracle "back to a compaction without an answer", "fork during a turn" |
| 94 | a stopped query resumes with the resume prompt | same: oracle "resume turn in the same session" |
| 95 | the session a `/clear` chose is resumed | same: `the_session_a_clear_selected_is_the_one_resumed` |
| 110 | a lost conversation stays lost for the next session | same: `a_conversation_claude_lost_stays_lost_for_the_next_session` |
| 111 | a new process that exits before `init` drops the prompt | same: oracle "a CLI that exits before and after it starts" |
| 112 | a prompt completed without starting fails | same: oracle "a prompt completed …" cases |

## Prepared compaction (36–40)

| # | Case | State |
| --- | --- | --- |
| 36 | only the copy's own `/compact` and task notification account for an enqueue | same: `it::compaction` "upstream enqueue …", upstream's own rows |
| 37 | a cut needs every tool result; the tail stands on its own | same: `it::compaction` "upstream cut …", upstream's own rows |
| 38 | Claude's compaction comes first; an idle fork; work after the cut and undo are kept | same: oracle "no copy while claude compacts by itself", "a copy compacted in the background and taken", "a copy that somebody went on with", "a copy of a session that went another way since", "a copy of a session that compacted since", "back to a turn that a copy holds" (also "a copy of a copy"); `it::turns` for an apply while a turn runs. Read: the source is read again after its CLI closed, and `--settings` of the launch arguments beats the settings files |
| 39 | a copy whose cut records a background task | same: oracle "a copy of a session with a command that runs"; of the three settings files that switch precompute off, only the project's is tried |
| 40 | a failed copy that only answered an inherited notification is removed | same: oracle "a copy that only answered a notification" |

Beside upstream's cases, the oracle holds the server stopping while a
permission or a question is open ("… open at a restart": the card is cancelled
and the next message resumes the session), and a permission asked in a turn
Claude started by itself: shown once the server has that turn, refused before.

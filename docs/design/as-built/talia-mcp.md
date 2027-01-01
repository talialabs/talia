# talia-mcp (T31)

The server's own MCP server: every session of an agent gets it, as `talia` and with talia's names of the tools (`talia-agent-names.md`). Here they are named as they are stored, by upstream's.

## What exists

- **Credentials** (`credentials.rs`, `registry.rs`): `McpCredentials::prepare` gives a thread's session a bearer token and a lease; the token is revoked when the last lease is dropped. `touch` keeps it valid while a turn runs, `revoke_thread` ends all of a thread's. The user's own MCP servers and switched-off skills travel with it (`agent_tools.rs`).
- **`/mcp`** (`http.rs`, `methods.rs`): protocol `2025-06-18` with sessions and `2026-07-28` without, sign-in, limits, errors.
- **The catalogue** (`data/tools.json`, generated): all 102 tools with upstream's exact text, who is listed which, `tool_search` and `tool_call` for agents that load tools late, and upstream's words for arguments that do not fit. What is refused, and in what words, is decided by upstream's own parameter schemas (`talia-schema`), since the advertised ones merge the shapes of a union; the advertised one says which arguments are kept (`arguments.rs`; `tests/fixtures/unions.json` has a call for each option).
- **Tools.** Any feature brings one with `add_tool(app, name, tool)`. **A tool is listed and callable only if somebody brought it and its `is_available()` says yes**, so an agent never sees one that can only answer "not available":

| Tools | State |
| --- | --- |
| `send_to_user` | works |
| `t3_thread_list`, `t3_thread_read`, `t3_thread_send`, `t3_thread_wait`, `t3_thread_launch`, `t3_thread_organize` | work, here and in linked environments |
| `create_threads` | works once `DelegatedTasks` is provided (it decides what a new thread runs with) |
| `t3_thread_group` | works; listed while Labs → Thread groups is on |
| `t3_queue` | works, here and in linked environments |
| `t3_thread_configure` | reads, and changes the provider, the model and its options (`provider.switch` for another provider) |
| `t3_thread_search`, `t3_thread_update`, `t3_thread_interrupt` | work, here and in linked environments |
| `t3_project_list` | works, here and in linked environments; a default model of a switched-off provider is not dropped |
| `t3_project_read`, `_create`, `_update`, `_delete`, `_clone` | work, here and in linked environments (`talia-projects` answers them as `ProjectActions`, `talia-pull-requests` clones) |
| `t3_environment_links`, `t3_environment_link`, `t3_environment_unlink` | work; `talia-peers` answers them (`LinkedEnvironments`) |
| `t3_background_wait` | works, for a session that can (claude, opencode); with `needsUserAction` it also takes what the user has to do, see below |
| `t3_workflow_stop` | works, here and in linked environments; `talia-claude` answers it (`ClaudeWorkflows`) |
| `t3_thread_handoff` | works; `talia-handoff` answers it (`ThreadMoves`) |
| `t3_thread_transfer` | works, here and in linked environments; not compared with upstream's answers |
| `t3_environment_read`, `t3_environment_preferences_update` | work, here and in linked environments; `talia-settings` writes (`SettingsWriter`), `talia-host` says how loaded the computer is (`HostMachine`, Linux, one reading without a slice for the agents); not compared with upstream's answers |
| `request_secret` | works: card, one-use `secretRef`, `delivery: "file"`, `fields`, pasted `value` |
| `html_render` | works; `heights` once talia-preview's browser is installed, as upstream |
| `html_preview` | works, with talia-preview's browser; without one, upstream's "not available" |
| `t3_theme_read`, `t3_theme_set` | work; `talia-themes` answers them (`EnvironmentThemes`) |
| `talia_import` | not upstream's, and listed only where T3 Code is on this computer (`dyn AppImport`, `talia-import`); `look` and `import`. The yes is the person's: asked through the client (`ClientInput`, as push hooks are), so it is the approval card of the thread also with full access, and an agent whose adapter shows no such question is refused. Not for subagents, work from another machine or clients from outside a thread. The import goes on if the call is cut |
| `talia_report` | not upstream's, in the list of this machine's agents until a person switches it off; `talia-reports.md` |
| `t3_feedback` | works; `talia-feedback` keeps the report or shows its card, and nothing is sent |
| `t3_thread_force_stop` | works, for clients from outside; `talia-cmd-control`'s force stop behind the port `ThreadForceStop` |
| `t3_thread_send_attachments` | works, here and in linked environments; the uploads are `talia-handoff`'s (`t3_attachment_prepare_upload`/`_discard`) |
| `t3_workflow` | lists, reads, starts, resumes, cancels, hooks, the key-value store; signals and questions are not built. `talia-workflows` answers it (`WorkflowRuns`); only clients from outside are listed it |
| `t3_submit_output`, `outputSchema` of `t3_thread_send` and `t3_thread_launch` | work; the checks are `talia-run-output` |
| `delegate_task`, `task_status`, `task_cancel` | work once something provides `talia_kernel::DelegatedTasks` (`talia-cmd-delegation`); until then not listed |
| `orchestrator_capabilities` | works; `talia-cmd-delegation` answers it (`DelegatedTasks::capabilities`) |
| `tool_search`, `tool_call` | work, for agents that defer tools |
| the link tools, the other `pull_request_*` tools | work, on GitHub |
| the rest of the 102 | not built, not listed |

## Linked environments

- **They call us.** `/mcp` takes a link's token (`LinkSessions` of `talia-auth`) and refuses a request with an `Origin`. A link sees the tools as a caller with its access; the header for the mode limit lowers it further, and a thread it did not start is out of its reach for writing. `add_tool` refuses links: a tool that lets them in says so with `add_open_tool` and names its check. `it::linked` compares every tool for the five accesses, on a thread of the link and on one of the user's, with upstream's answers (`wire/linked-callers.json`); tools that are not built are skipped there.
- **A client that is no link** (`t3 thread`, or one an upstream home signed in) comes in by its bearer token too (`LinkSessions::authenticate_mcp`, `OutsideClient { linked: false }`). It has its access and the mode limit, and none of what holds for a link alone: no fence around threads it did not start, no link origin on what it starts, the headers about a sender, a label and questions unread, the usual bound on a wait, no new end told. Its open streams end with its session. `it::linked` compares three accesses of such a client with upstream. The links to threads it is told are web addresses at the origin it reached this server at (`links::thread_link_for`), as upstream gives where its hosted app may not connect; an agent and a linked environment get `t3-thread://` ones. A web link given back as a thread id is not read, as upstream reads only those of its hosted app.
- A stream open to a link ends at once when the link is revoked or expires (`LinkSessions::ended`).
- A request to `/mcp` may have 64 MiB and is answered 413 beyond; upstream reads one of any size.
- `DELETE /mcp` ends the session it names, whoever's it is: upstream asks only for the id too, which is random and told only to who began the session.
- **We call them** (`tools/routed.rs`). A tool added with `add_routed` checks its caller, then runs here, or with an `environmentId` there. Work that a link started never uses this environment's links.
- The server announces `mcpModeLimitHeader`, `linkFence` and `runScopedThreadWait`; upstream links only to one that says the first two.

## The instructions

The text agents get about these tools is upstream's (`talia-claude`'s `data/mcp-instructions.json`). While tools are missing, `McpSession::missing_tools` names them and `talia-claude` leaves out every line that names one of them, and a heading with nothing left under it. A line that names a built and a missing tool goes too. With every tool offered the text is untouched.

## What the user has to do

`t3_background_wait` takes four more fields beside `needsUserAction`, talia's own: `action`, `why`, `link {url, label}` and `steps[] {text, command, code}` (`tools/user_action.rs`). They stand on the pending background task as `userAction`, free JSON, so that nothing written there keeps a thread from being read. `data/tools.json` stays as recorded from upstream: `data/tool-additions.json` is merged into it when the catalogue is read.

- Everything is an agent's text that a person acts on. The tool refuses, in words, what is too long and any link that is not http(s) or names somebody before its host; the app checks both again and draws all of it as plain text.
- `action` is asked for and not required: an agent that leaves it out still gets its mark.
- `waiting: false` ends the wait for the work too, as upstream. A mark alone is taken off by a call without `needsUserAction`, and the texts for agents say both.
- The user can also write something about it: a message that begins with `About: <action>`. It is not done by that and the mark stands; the texts tell the agent to answer, to change the action, or to take the mark down.
- **Where the agents are told.** Upstream's instructions stay as they are. Talia's own paragraph is `talia_provider::USER_ACTION_INSTRUCTIONS`; claude and opencode put it behind upstream's text, and it goes with the tool where that is missing. The tool's description has one more sentence with the same.
- Cursor and Antigravity refuse `needsUserAction`, as upstream.

## What an answer is kept for

An agent that reports only a summary of an MCP result (`agy`) would lose what the
client shows of these tools: a page of `html_render`, an image, an id. `kept.rs` keeps
every answer to a thread's agent, at the one place where a tool's answer leaves, and
`talia-acp` takes it back for the call it shows (`McpSessions`, `talia-provider`
`tool_results.rs`, upstream's `McpProviderSessions`). A new tool needs nothing for it.

## Home Screen widgets

`t3_widget_set`, `t3_widget_list` and `t3_widget_delete` (`tools/widgets.rs`) over `talia-widgets`, registered by `WidgetToolsFeature` only when `T3CODE_FEATURE_FLAGS` turns `home_widgets` on, as upstream's server does. Their definitions are a file of their own (`data/widget-tools.json`) and their arguments are decoded by upstream's schema (`talia-schema`), because the advertised one merges the elements' union. `tests/upstream/TaliaMcpWidgets.test.ts` records upstream's answers with the flag on; `tests/it/widgets.rs` makes the same calls. `talia-prims::feature_flags` reads the list as upstream does, one bad switch turning every flag off (also the GitHub App's client id in `talia-pull-requests`); the warning is logged once, by `WidgetToolsFeature`. Claude's and Codex's orchestration texts carry upstream's line on `t3_widget_set`, which `offered` leaves out while the tool is missing.

## HTML pages

`page/` is upstream's `HtmlRender.ts` and `htmlRender.ts`: the refusal of viewport height units, the script and `<meta>` tags put into the page, local images made into `data:` URIs, and which files may be read (`path` only for a full-access thread; never the server's `secrets/` or database). The page is stored as `attachments/<thread>-<uuid>-html.html`; `talia-web` already serves such ids sandboxed, and `talia-timeline` and `talia-shell` already read the `htmlRender` reference in the result. `data/html_bootstrap.html` and `data/entities.json` are upstream's (`data/LICENSE.upstream`).

The browser is a port, `talia_kernel::PageRenderer`, which talia-preview brings (its notes, "Drawing an agent's page"). `page/theme.rs` makes the theme that goes behind the page's address: upstream's T3 colours with the measuring fonts (`data/render_themes.json`), with the colours of whoever looks at the thread (`subscribeHtmlPreviewTheme`) over them when their mode is the one drawn (`tests/upstream/themes.record.mjs`, compared by `page::theme::tests`).

## Secrets

`secrets/` is upstream's `secrets/SecretRequests.ts`, and `McpFeature` brings all of it: the service `Secrets`, the command `secret_request.record` (the card), the methods `secrets.answerRequest` and `secrets.storePasted`, the `pastedSecretFiles` flag and the hourly sweep. A value goes from its payload into `<state>/secrets` (under an HMAC ref, 24 hours) or into an owner-only file under `secrets/files`; the command and the events have no field for it, and no error or log line quotes it or a payload that did not decode.

- `Secrets::consume(ref, project)` is how another part of the server takes a `secretRef`. **Nothing does yet**: the tools upstream gives refs to are not built, so only `delivery: "file"` and a pasted `value` are of use to an agent.
- A `reference` answer is read through `SecretReader` (`talia-secrets`, which also advertises the `reference` flags): read afresh, and one that cannot be read is answered `reference_unreadable`.
- A card closed by a steer: upstream waits up to 500 ms for the steer to reach the provider; here the call always waits 500 ms.
- As upstream, a pasted `value` is in the thread's timeline as an argument of the agent's own tool call (written by the provider's adapter, not by this crate).

## The port for delegated tasks

`DelegatedTasks` has one method per tool. talia-mcp has already refused arguments that do not fit the schema, dropped those that were `null`, and checked that the caller's agent still works (`actsAsCaller`). `AgentCaller` carries what `McpInvocationScope` does: thread, instance, `request_namespace` (the start of ids made from a `clientRequestId`), `may_orchestrate` and `environment_id`. The service checks `may_orchestrate`. It may return the fields in any order: `tools::output` puts them into the order of the output schema, as Effect does.

## Proof

`tests/upstream/record.sh` runs upstream's own endpoint in a private worktree and records `tests/fixtures/`: requests and answers on the wire, the lists of six kinds of caller, and 2,639 argument sets with upstream's refusals. For the HTML tools it records what upstream makes of some 130 pages and paths (`html_pages.json`, compared by `page::tests`) and 32 calls (`wire/html-tools.json`, compared by `it::html`). For `request_secret`, `TaliaMcpSecrets.test.ts` runs upstream's real orchestrator, secret store and `SecretRequests` with a fixed salt and records 28 calls with their answers, files and stored events (`wire/secret-tools.json`); `it::secrets` does the same over the real log and engine and compares all of it, and checks that no value is in the database, an answer or the log. `it::tools` runs this crate's tools over rows that upstream wrote (`talia-shell`'s fixture) with a fake task service. The texts of its two refusals were read in `threadAccess.ts`, not recorded.

## Thread tools

`tools/threads/` is `OrchestratorMcpService`'s thread calls and `toolkits/thread`. `TaliaMcpThreads.test.ts` records upstream's answers to 103 calls over a small set of threads, and three more sets with their own threads or settings: groups, `create_threads` and a project's own settings (46), a wait that gives up on the caller's own task (8), and the queue (30). `it::threads` stores the same events and compares every answer, and for a launch also what the launch service is asked for. The read asks for all of a thread's runs and keeps the newest itself, because `talia-reads` has not built the `latestRunLimit` filter.

A send that will start a turn first brings the thread's missing worktree back (`WorktreeRestore`) and is refused as `thread_not_sendable` when that fails, so that `thread send --wait` does not report a send whose turn cannot start. `ScheduledTaskService`'s sends do not do that here: their turn start restores.

`t3_thread_interrupt` with `stop` sends `thread.stop` without the delegated tasks and then stops those through `DelegatedTasks::stop_delegated_tasks`, under the caller's modes: a helper its user raised above them goes on, with what it delegated, and the call is refused with its name. A thread its user raises while the call is on its way is refused under its lock with `*_mode_escalation_denied` too, with or without `stop`.

Not built, and said so or left out:

- A wait does not follow a restart's continuation.
- A repeated send whose steering target is gone is refused: upstream reads the command's receipt first.
- `t3_thread_organize` settling the calling thread waits in this process: a restart forgets it, and the settle is not guarded against a run that starts between its last look and the command (upstream's `settleThreadIfUnchanged`).

`t3_thread_wait` with `untilDelegatedWorkSettled` asks `talia-cmd-delegation` through `DelegatedTasks::work_result` (`delegatedWorkResult`) and names `resultRun`. The reads have no `monitorNotificationsOnly` filter, so it picks the monitor's messages out itself. A restart's continuation is not followed here either. Compared with upstream: finished and failed runs, a thread without a run, one open delegated task and a turn still running; not compared: a named run with later messages, and a task's follow-up wake.

Refused because it is not built, in these words:

| Asked | Answer (`invalid_request`) |
| --- | --- |
| `t3_thread_launch` with `notifyOnCompletion` on a server without delegation, or `scratch` without projects | `<argument> is not built on this server yet. No thread was created. Call again without <argument>.` and then what to do instead: `t3_thread_wait`/`_read`; your own project with a worktree |
| `t3_thread_wait` with `untilDelegatedWorkSettled`, on a server without delegation | `untilDelegatedWorkSettled is not built on this server yet. Call again without untilDelegatedWorkSettled.` |

A result under a schema: `t3_thread_send` and `t3_thread_launch` refuse a schema that cannot be used and send it with the message, `tools/threads/submit.rs` picks the run a result goes to and checks it (`talia-run-output`), and `talia-cmd-message` stores it (`run.output.submit`). `it::threads` compares 23 calls with upstream's answers (`wire/output-*.json`). Upstream's retry of a submission from its command receipt is left out: every call is a command of its own.

`orchestrator_capabilities` scans the folder of the calling thread for the models that its own config adds (`talia-cmd-delegation`, `tools/folder.rs`).

`t3_thread_launch` with `reviewPullRequest` only puts a link to the pull request on the new thread (`reviewTarget`, through `AgentLaunch::review_pull_request`); upstream checks nothing out for it, so the workspace and its setup script are those of any launch (`wire/launch-review*.json`).

`t3_thread_configure` to another provider is `provider.switch`; what refuses it (wider modes, a running turn, a waiting rewind, an instance that is off) is compared with upstream (`wire/configure-*.json`). Upstream does not ask whether the instance is signed in.

`t3_thread_launch` asks `talia-launch` through `ServerLaunches::launch_for_agent`, and `talia-cmd-delegation` through `DelegatedTasks::launch_selection` whether a model and options the caller names may be used.

A caller outside a thread that names no model gets the project's default over the server's (`tools/threads/starting.rs`): a project's own default counts only on a provider the project has on and with a model that is not hidden, and while the default's account is used up the fallback model is taken if its account has room (`resolveNewThreadModelSelection`). `it::threads` compares six such launches with upstream's (`wire/thread-starts*.json`). Such a caller that names no workspace starts in a worktree when the project's setting, its row, the server's setting or, when none says, its `t3.json` asks for one. A link's `workflowRun` is kept beside its link origin, and a thread launched in a linked environment joins the caller's group (`threads/grouping.rs`). The other caller of that rule upstream, a workflow's agent step, starts no thread here yet (`talia-workflows.md`).

## New threads, groups, notices and the queue

`create_threads` asks `DelegatedTasks::created_thread` for each thread's agent, model, options and modes (never more than the caller's), then creates them in the caller's project and folder and sends each its prompt. `t3_thread_group` decodes its tagged `group` argument by hand (`thread_group.rs`) and sends `thread.group.set`. Threads a caller launches or creates join its group, which is made if it has none (`threads/grouping.rs`); only upstream's recorded refusals and the server test cover that, because the recorder's launch service makes no thread.

`notifyOnCompletion` waits in this process, as upstream does: a restart forgets it. The notice is a `message.dispatch` of the server's that `talia-cmd-message` lets through for launches only.

`t3_queue` reads the queued runs and their messages and sends the `queued-run.*` and `queued-message.promote-to-steer` commands. A successful steer is not among the recorded calls (the recorder has no provider turn); the command is `talia-cmd-message`'s to prove.

The path through a running server with the scripted agent is `first_turn/thread_groups.rs` in talia-server.

## Scheduled task tools

`tools/schedules.rs` is `schedule_task`, `list_scheduled_tasks`, `delete_scheduled_task` and `run_scheduled_task_now` over `ScheduledTaskTools`, with upstream's access rules: creating needs a working caller, changing and deleting also a task within the caller's modes, running now a full-access/default caller. `TaliaMcpSchedules.test.ts` records 79 calls with what upstream's tools asked its service (a stand-in) and answered; `it::schedules` compares both, with real git repositories for the branch a new task starts from. The 6 calls of a credential without `Orchestration` are skipped: talia gives every credential that capability. The port's own behaviour is `talia-schedules`' to prove, and webhook triggers are refused there.

## Pull request link tools

`tools/pull_requests.rs` is `link_pull_request`, `link_pull_requests`, `unlink_pull_request`, `unlink_pull_requests` and `list_thread_pull_requests`. `TaliaMcpLinks.test.ts` records upstream's answers to its calls over a few threads; `it::links` compares every one, with the real log, engine and link commands of `talia-pull-requests`. Added for them: `talia_fold::change_request_key` (which pull request a URL names) and `talia_settlement::resolve_chains` (stacks and branch chains with their depths). Linking one that is linked already reads it again (`requestSync`).

- Upstream asks for a fresh read of a pull request that is linked again. talia has no port for that, so nothing is asked.
- A URL is written from a repository and number for every built-in forge, as upstream's `resolveTarget` does; `tests/fixtures/pull_request_urls.json` holds upstream's own answers (`tests/upstream/pull_request_urls.mjs`). On any other host the tool asks for `url`.

## Pull request tools

`tools/forge.rs` is `pull_request_create`, `pull_request_list`, `pull_request_read`, `pull_request_update`, `pull_request_review`, `pull_request_respond`, `pull_request_merge`, `ci_logs` and `ci_rerun`; `review_position.rs` places line comments in the diff as upstream does. Opening pushes through `talia_kernel::AgentPullRequests` (`talia-git-actions`); the rest reaches GitHub only through `talia_kernel::PullRequestActions` (the web app's `pullRequests.*` by name), which `talia-pull-requests` provides. `TaliaMcpForge.test.ts` records upstream's real service against an invented GitHub (`TaliaMcpForgeGitHub.ts`); `it::forge` answers the same requests and compares every answer and every write.

- The conversation is read as the web app reads it, so GitHub is asked for more than upstream's lighter read asks; the answer is the same.
- A read does not first refresh a pull request after a push of the checkout, as `pullRequestRead` of `GitManager` does.
- A project on no forge is listed these tools, where upstream hides them (see forge detection below).
- A merge with `stack` reads the stack afresh (linking the branch chain first where there is none), pins the head of every open layer up to the target and sends one request; `pull_request_create` links the new pull request the same way. `it::forge` replays `wire/forge-stack.json` for both. For GitHub and GitCafe: a project of a host with no native stacks is told so. **Only the target's head is one the agent named** (`expectedHeadSha`): those of the layers below are talia's own read just before the merge, as upstream's, so they stop a layer that moves during the call, not one that moved since the agent looked. The result's note names every layer and head that was sent, and marks the drafts. Beyond upstream: a target whose head moved is refused before anything is written, and so is a draft layer on GitHub; a GitCafe stack with a draft layer is sent, for GitCafe to decide, as upstream sends it.
- A merge takes agents' credits out of the commit message when `removeAgentCreditsOnMerge` is on, from the tool and the web app alike.
- `ci_rerun` reopens the checks of the thread's watches, so a rerun is reported again.
- `watch_pull_request` and `unwatch_pull_request` are `set_watching` in `tools/pull_requests.rs` (`PullRequestWatchService`); `it::watch` holds upstream's cases of it, the watching itself is `talia-pull-requests`. Unlike upstream, before its first answer calls the checks passed (or finds none) it asks for the required checks the head does not list yet (`WATCHED_DETAIL`), and with some still to come it says `pending` and names them in `next`; it promises a wake only where the watch gives one (not where a maintainer must approve workflows first), and where the names could not be read it does not call the checks passed.
- Below full access (by the thread's modes or an administrator's `maxRuntimeMode`), `pull_request_create` asks the person before a repository's push hooks run, and pushes with every hook off for a client that can ask nobody. An approval is for a digest of the hooks: an edit re-asks (three times a call at most). See "Asking the person behind a client".

## Asking the person behind a client

`client_input.rs` is `McpClientInput.ts`: a client with a session is sent `elicitation/create` over the stream of its own call, which ends with the result; a client without one gets `input_required` and calls again. Only "accept" approves; a decline, a dismissal, an error, a cancelled call or an ended session do not. The question is left in `McpSessions::approvals` (`talia-provider/src/approvals.rs`) while it waits, with the hooks it names. An adapter that knows it there (Claude, Codex; `shown_by`) shows it to the person even in full access, and for such an instance only the person's answer in the app counts, whatever the client replies. An adapter that does not is taken at its client's word, as upstream. `it::client_input` replays upstream's frames (`TaliaMcpElicit.test.ts`); `talia-server`'s `first_turn::pull_request` runs the whole path, from the hook file to the request at a played GitHub.

`pull_request_create` is the only tool that asks. Upstream's other questions (none at this pin) would use the same `ClientInput::ask`.

`tools/guides.rs` is `write_pull_request_guides` and `read_pull_request_guide`: both need the `pull-requests` capability, which the guide service does not ask for itself, and writing also a calling turn that runs and no link. The guides are `talia-pull-requests`' (`writeReviewGuide`, `reviewGuide`, and `guideProject` for the checkout a pull request is read from). `it::guides` compares with `TaliaMcpGuides.test.ts`, upstream's handlers over a guide service that is scripted on both sides.

`tools/issues.rs` is `toolkits/issues`: the eight issue tools over `talia_kernel::IssueActions` (`talia-issues`) and the thread's `thread.issue.link` and `.unlink`. `it::issues` holds upstream's handler cases.

The worktree tools are `tools/worktrees.rs` over the kernel's `ThreadWorktrees` (`talia-vcs`).

## Servers that failed to start

`McpSessions` (`talia-provider`) keeps which MCP servers an agent could not use, with where each is defined: the machine's settings, the project's, or the agent's own configuration. `McpSession::project` is there for that. A server that connects later is taken off the list. So is one the user changes, removes or switches off (`agent_tools::settles`, run by a task that follows the settings). `talia-providers` shows the list as `mcpStartupFailures` to clients with `providers:manage`.

## The user's own MCP servers

What the machine's and the project's settings name goes to every session when it opens (`agent_tools.rs`, `McpSession`), each adapter handing it over in its own words. A change in the settings reaches a session that runs only when it opens again, as upstream. `parity/scenarios/23-mcp-servers-given.mjs` compares what the three scripted agents are given.

- `${NAME}`: the server's environment first, then the login shell for what it lacks (`login_shell.rs`), read each time. A server that names a variable neither has, without a default, is left out. The shell is started as the leader of its own session (`process-wrap`, for `setsid` without `unsafe` and on macOS too): in a process group only, an interactive shell of a server started from a terminal stops itself. A lookup that times out or is dropped kills that group.
- Values of headers and variables are in the settings' secret store, in what the agent is handed (on its standard input or in a file of its own, never a command line) and nowhere else.
- `mcpGateway.servers` (`gateway_list.rs`) is what Settings → Tools lists. A server that is reached over HTTP is asked for its headers only (`outbound.rs`), to tell `unreachable` apart.
- `tools.list` (`tool_list.rs`) is what a thread's sessions get, or what a new thread of a project would: the servers with their switches and the skills of every agent, those of the thread's folder first asked for. The web app of the pinned commit calls neither it nor `thread.tool-overrides.set`; other clients do. A thread whose worktree is gone is not scanned from the project's folder instead, as upstream does (`workspaceScanDirectory`).
- `mcpGateway.serverIcons`, and `icon` in the list, come from `icons.rs`: what a server talia holds a grant for advertises first in `initialize` (inline, or at its own origin), else the favicon of its site. 24 KiB at most, redirects within the origin, kept 6 h (10 min when there is none), signed in and not apart. Compared with upstream by the two scenarios `26-mcp-server-*`. A request the server makes of the client during `initialize` is not answered.
- **The seam for signing in** is `McpSignIns` (`sign_ins.rs`), which `McpSignInFeature` provides; without it no sign-in is held and a server that wants one says `no-sign-in`.

## The gateway for the user's servers

`gateway.rs` is `McpGateway` and `mcpGatewayPolicy`, `relay.rs` is `McpGatewayHttp`. With `mcpGatewayEnabled` on (Labs → MCP gateway; off unless turned on), an HTTP server a sign-in is held for, at an address a token may go to (`outbound::destination`: HTTPS anywhere, HTTP to this machine only), is given to agents as `/mcp/up/<name>` with the session's own credential; the token is added here. A request needs that credential, a route of it and settings that still give the thread the server; an open answer is cut off when the credential ends, the thread leaves its session (`McpLease::end_routes`, which `talia-sessions` calls), the settings change or `McpGatewayRoutes::server_changed` is called. Connections to a server wait as upstream's `fetch` does (`outbound.rs`): 10 s to connect, TLS included, 300 s for the headers of an answer and 300 s between two pieces of its body. Redirects are refused, a refused token is renewed once, and only the protocol headers go either way. Nothing of a request or an answer is logged. `tests/upstream/gateway-cases.tail.ts` records 20 requests and 31 policy cases against upstream's; `it::gateway` and `gateway::tests` compare them (one needs a credential upstream's registry would have revoked, and is skipped). Not recorded: `GET` and `DELETE`.

## Signing in to the user's servers

`McpSignInFeature` (`signin.rs`) is `mcpGateway.signIn.start`, `.complete`, `mcpGateway.signOut`, `provider.mcpSignIn.start` and `.complete` (a thread's card, `signin/card.rs`), upstream's `McpSignInNotices` (`notices.rs`, written past the commands as upstream writes it) and the `McpSignIns` the gateway was waiting for. It is apart from `McpFeature` so that a test can bring its own.

**The files that store or send a token**, for review: `oauth/mod.rs` (the flow, refreshing, signing out), `oauth/grant.rs` (what is stored and whom a token may go to), `oauth/wire.rs` (every request to an authorization server), and `relay.rs`.

- A grant is `secrets/mcp-client-oauth-<hash of name and URL>.bin`, upstream's JSON (0600 in a 0700 directory). It serves only the exact URL and OAuth client it was granted for.
- A refresh, a finished sign-in and their saving run in tasks of their own, which stopping waits for: a caller that goes away loses no rotated token. One lock per grant; a sign-out or a newer start during a slow one wins. A rotated grant that cannot be saved stays in memory and is used.
- Refreshed 5 min ahead, also while nothing asks (at least 60 s apart), from the first time the grant is used or Settings → Tools reads it: nothing starts that at the server's own start. Only `invalid_grant` forgets a grant.
- As upstream, every address a server's metadata names (`authorization_servers`, `token_endpoint`, `registration_endpoint`) is asked if it is HTTPS or this machine (`outbound::destination`), so a hostile MCP server can make this server send requests to hosts of its choosing, private ones among them.
- After a sign-in the server's startup failures are cleared, it leaves `dismissedMcpSignIns` (through `talia_settings::SettingsWriter`) and live sessions that are offered it get it: one that is routed to it reconnects it, another idle one is released, so its next turn has it.

Compared with upstream: `tests/upstream/TaliaMcpOAuth.test.ts` runs upstream's `McpClientOAuth` against a scripted server through the 23 scenarios of `oauth-scenarios.py` and records every request it sends and every answer (`wire/oauth.json`). The words of `McpGateway`'s refusals and of the notices were read, not recorded. In a browser: the walk steps "an MCP server signed in to" and "an MCP server signed in to for a thread".

Not as upstream:


## Sign-ins the agent runs

The card asks this server first, for what the gateway serves, and else the live agent (`talia_provider::McpSignIn` on `SessionRuntime::mcp_sign_in`). Who it is is fixed at the start. A server that sends its sign-in somewhere untrusted is not handed to the agent either. After this server's own sign-in, a running session that is routed to the server reconnects it, and has two minutes to.

**The files that see a pasted address**, which holds a code: `talia-mcp/src/signin/card.rs`, `talia-claude/src/session/sign_in.rs` (`mcp_authenticate`, `mcp_oauth_callback_url`), `talia-codex/src/session/sign_in.rs` (`mcpServer/oauth/login`; it asks the loopback address itself, as upstream does, and only `127.0.0.1`, `[::1]` or `localhost`, over HTTP, without following a redirect) and `talia-provider/src/sign_in.rs` (which pasted address answers which sign-in; compared with upstream in `tests/upstream/oauth-callback.json`). Nothing logs the address or repeats what the agent says about it.

Proof: `parity/scenarios/54-mcp-agent-sign-in.mjs` (Claude, the same answers as upstream), `talia-codex` and `talia-claude` `tests/it/sign_in.rs`, and the walk step "an MCP server signed in to by the agent". Codex's sign-in was not played against upstream or a real Codex. OpenCode and ACP agents have none, as upstream.

## MCP apps

`apps.rs` is `mcpApps.toolInfo`, `.callTool`, `.readResource` and `.updateModelContext` (`McpAppRequests.ts`) and the notes apps leave for the model (`McpAppModelContext.ts`, table `mcp_app_model_context`), which `AppContextNotes` hands to each turn (`talia-run`) and steer (`talia-session-effects`). An app is a tool item whose output holds `t3McpApp`; its requests go to the live session of the item's provider thread (`SessionRuntime::mcp_apps`) and never start one.

Compared with upstream: `tests/upstream/TaliaMcpApps.test.ts` plays `apps-scenarios.py` through upstream's two services and `it::apps` plays the same here (`wire/apps.json`). In a browser: the walk step "an MCP app in a thread". The app's document is served by `talia-web` (`mcp_app.rs`). Claude and Codex sessions serve apps (`talia-claude`, `talia-codex`); both keep the document with `talia_claude::snapshot_mcp_app`. What an app may do is checked here, the same for both.

## The tools for the servers

`t3_mcp_servers_read` and `t3_mcp_server_update` (`tools/mcp_servers.rs`), compared with upstream's recorded answers over its real settings service (`tests/upstream/TaliaMcpServerTools.test.ts`). An update needs a live full-access or default caller, checked again right before the save; a `secretRef` is only good in the project of the calling thread. A project's own entry is written by `SettingsWriter::update_project_mcp_server` (added to the port for this). What an agent's save does to sign-ins is in `signin/save.rs`: one left over at the new address is cleared, the old address is signed out of unless a project's own server still uses the grant, and the thread gets a card when the new server wants a sign-in. The save and what follows it run in a task of their own. As upstream, the check and the save hold the calling thread's lock, so two calls of one thread do not overlap and its modes cannot change between the two; it is let go before the card, which takes the lock itself. A server that neither offers a sign-in nor answers when it is saved is asked anew next time (`GatewayList::offer`, the same question Settings → Tools asks).

As upstream, `{ stored: true }` keeps a secret across a change of address: a caller with full access can point a server somewhere else and keep its header. Calls of two different threads, and a change in Settings, can still overlap a save.

## Workflow stop tool

`t3_workflow_stop` (`tools/threads/workflow_stop.rs`) stops a workflow Claude runs in its own session, as the app's button (`orchestration.stopWorkflow`) does: both go through `talia-claude`'s `stop_workflow.rs`. The six refusals are upstream's (`wire/agent-tools.json`, compared by `it::threads`). A stop that works is not among them, since the recorder has no live session. The caller's mode limit is checked before the thread's lock is taken, not under it as upstream does.

## Pending question tool

`t3_pending_request` (`tools/pending.rs`) lists, reads and answers the questions
a thread waits on; a parent is told to use it when its child asks. It never
answers a permission. Compared with upstream's answers
(`tests/upstream/TaliaMcpPending.test.ts`), and run through a whole server in
talia-server's `first_turn/agent_tools.rs`.

## Workflow runs

`tools/workflows.rs` is upstream's `toolkits/workflows`; the runs are `talia-workflows`' (`agent.rs`). Reading a list, a run, the questions or the store needs no more than the sign-in. Everything that changes something, and `hooks`, whose paths hold the secret token that starts a run, needs a linked, working caller with full-access/default access (`Calling::broadest_access`). The catalogue's non-blank check covers only tools a thread is listed, so this tool checks its own texts.

`it::threads` compares five callers' calls with upstream's answers over a stand-in for the engine (`wire/workflow-*.json`); the queries are tested in `talia-workflows`. Not compared with upstream: what a real engine's runs look like through this tool, and the filters and paging of `list`. `signal` and `withdraw` check their arguments and then refuse, saying nothing was done.

## Missing

- The OpenCode adapter does not ask for a page its agent left out of a result (`take_html_render`); the ACP adapters do.
- A local image of a page is checked and then opened by name (`page/files.rs`), much as upstream does: one swapped for a pipe in between holds a thread for good. It takes a full-access thread.
- The rest of preview; the rest of devices (interaction, recording).
- The methods for skills. Events and webhooks: `talia-milestones.md`.
- For Codex: ending a turn while a delegated task will still wake the thread (`talia-claude` does it).
- Forge detection: tools for forges count as listed for every project, as upstream does while it does not know.
- `schedule_task` decodes the fields of each schedule kind itself (`decoded_schedule`), since the advertised schema lists them all as optional; it names one problem at a time. A webhook schedule is passed on as it is.
- 418 of the 2,639 argument sets are refused in other words than upstream's (`KNOWN` in `arguments.rs`): the unions with a tag. They are refused all the same.
- `tool_call` under `2026-07-28` is not recorded.

## What surprised

- Upstream refuses a call to a tool the caller is not listed exactly like one that does not exist.
- A caller counts as working while a subagent of it still runs in the background, also without an active run.
- Upstream's decoder checks more than the advertised schema says (a URL, a pattern, unique names, the length of a `clientRequestId`); `arguments.rs` has those of `request_secret`, and the length for every tool.
- `html_preview` fails in a shape of its own, also for arguments that do not fit: a result with `_tag: "AiError"`, not a `-32602` error.
- `regress` looks for `[\s\S]*?` to the end of the text at every attempt, which made a large page quadratic. The patterns say `(?:\s|\S)*?`.

## Handover: porting the missing agent tools (`feat/agent-tools-2`)

The task, in this order: ~~`t3_workflow_stop`~~; ~~`outputSchema` + `t3_submit_output`~~; ~~`t3_workflow`~~; ~~`t3_thread_configure` to another provider instance and `t3_thread_launch` with `scratch`~~; ~~`t3_attachment_prepare_upload`/`_discard` and `t3_thread_send_attachments`~~; ~~`t3_theme_read`/`_set`~~; `t3_widget_set`/`_list`/`_delete` with `homeWidgets.applyEdits`/`.delete`/`.subscribe`; `t3_thread_import`, ~~`t3_thread_force_stop`~~, ~~`t3_feedback`~~. Others have pull requests, issues, CI, projects, MCP servers, environments and handoff, preview and devices.

### How a tool is added

- `data/tools.json` already has its text, schema and `listedTo` (**read `listedTo` first**: `hiddenFromThreads` means no agent of talia's ever sees it, only a link). The widget tools are not in it: upstream registers them only with its `homeWidgets` flag on (`McpHttpServer.ts`), so the recorder that writes the catalogue has to switch that on.
- Implement `Tool` (`src/tool.rs`); arguments arrive checked against the schema, `null`s dropped. Answer with `output(name, &json)` (it orders the fields), refuse with `ToolError::orchestrator(code, message)`.
- Register it: `add_routed(app, services, name, Check::…, tool)` runs here or on a linked environment (`tools/threads/mod.rs` has most); `add_tool` is for agents only, `add_open_tool` lets links in. Access rules are in `tools/access.rs` (`writing_caller`, `caller`, `not_found`, `dispatch`).
- A tool that needs another crate asks it through a port in `talia-kernel/src/ports.rs`: that crate `app.provides`, the tool `app.wants`, and `is_available` says whether anyone did. `tools/threads/workflow_stop.rs` is the smallest whole example.

### How it is recorded and tested

- `tests/upstream/TaliaMcpThreads.test.ts`: seed with `event(…)` and cut it off with `seed.splice(…)` so the older recordings stay; add calls and an `it.live` that `record`s a file under `wire/`.
- `TALIA_MCP_ONLY=src/mcp/TaliaMcpThreads tests/upstream/record.sh <private upstream worktree> <temp dir>`, then copy only the new file: the others change by clock times. One such worktree is at `~/code/t3code-wt/agent-tools-2`, installed; remove it when the task is done.
- `tests/it/threads.rs`: `replay("wire/<file>.json", json!({}))` makes the calls as thread `t-running`. A new port's provider has to be registered in `Stack`.
- `it::linked` holds every built tool that links may call to upstream's answers for the four accesses, without being asked.

# The first morning

Using talia as its user will, by hand, in the redesigned web app and in the nightly's, with the
real `claude` (haiku) and a made-up full setup: hooks for SessionStart, UserPromptSubmit,
PreToolUse, PostToolUse and Stop (one prints, one takes four seconds, one blocks a command, one
fails), three MCP servers (one works, one never answers, one has 100 tools), a local plugin with a
command, a skill and an agent, an own skill and command, CLAUDE.md files, allow and deny rules, an
output style and a status line. Programs `da9a7b0e`, `70933cb4` and `e5481716`, night of 2026-12-22.

How bad: **blocks** work, **annoying**, **cosmetic**.

## Findings

| # | What I did and saw | What upstream does | How bad | State |
|---|---|---|---|---|
| 1 | A background command ended: Claude's own turn about it never appeared, the thread stayed on "Waiting". | Shows a turn "Command finished" with the answer. | blocks | fixed in `70933cb4`; checked while idle, with two commands, and during another turn |
| 2 | Killed the server in the middle of a turn and started it: the turn says "You stopped after 12s" and nothing goes on. Log: `no feature runs this effect kind="provider-runtime.continue"`. The setting "Continue threads after restarts" is on. | Carries the cut-off run on by itself. | annoying: work stops without a word | open (talia-recovery) |
| 3 | "Commit" with an empty message: "Commit failed. Text generation failed in generateCommitMessage: This server cannot write a commit message yet." A typed message works. | Writes the message. | annoying, every day | open (talia-git-actions) |
| 4 | "Limits: Unavailable" beside every thread, "No limits to show" on the Usage page; its other tabs ask `server.getUsageSummary`, which fails. | Shows the limits of each account. | annoying with several accounts | limits merged (T39) and costs built (`talia-usage`, Claude only); both seen in both web apps |
| 5 | `$` in the composer: "No skills found", though the same skills are in the `/` menu and work. | Lists the skills of the folder (`skills` in the provider's snapshot, `discoverClaudeSkills`). | annoying | fixed (talia-providers); seen in the app |
| 6 | A thread in a new worktree keeps the branch `t3/bf8ada96`. | Renames it after the first message (`generateBranchName`, ThreadLaunchService). | annoying | fixed; seen in the app and for delegated tasks |
| 7 | First screen, "Find my projects": "Could not check projects. The environment request failed." | `agentSessions.scan` lists folders from the CLIs' history. | annoying: the first button one sees | the list works, seen in the app; taking over the old sessions (`agentSessions.import`) is not built: the project is added and a notice says "Some history was not imported" |
| 8 | "No project" is off with the reason "its data folder is inside a git repo", which is not true. | `workspace.taskFolder` names a folder; `null` means just that reason. | cosmetic | fixed (`6c106ac3`); a thread without a project works |
| 9 | Settings, Source control: "Nothing detected yet. Install Git", with git there. | `server.discoverSourceControl` | cosmetic | fixed; seen in the app |
| 10 | A second start on the same data says "use a different home directory". | The same words. | cosmetic: the option is `--base-dir` | open |
| 11 | The app offered no side chat, `/clear` was Claude's own, no "Turn into project", no price of one's own, and more. | A server names in its descriptor what it can do (`capabilities`); talia named 17 of about 75. | blocks what is hidden | see "Capabilities" |
| 12 | "Enjoying T3 Code? Star on GitHub" after some minutes; the button's method is not built. | Asks too, unless the account has starred it. | cosmetic | fixed: the placeholder says it is starred |
| 13 | Claude calls `html_preview` before `html_render`, as the instructions say, and is told that no headless browser is available. The picture then comes anyway. | Has a browser of its own. | cosmetic | open (talia-mcp) |
| 14 | Pull request, Artifacts: "Could not load artifacts"; "Retry stack lookup" on every pull request; a warning sign beside "viewed" | `pullRequests.artifacts`, `.stack`, `.filesViewed` were missing in that build | annoying | built; the stack button is gone in `b98501d4`. The fake GitHub had no answers for artifacts and viewed files, so those two were not seen filled |
| 15 | Claude's `t3_thread_wait` with `untilDelegatedWorkSettled` fails: "is not built on this server yet" | the flag is refused | cosmetic: Claude tries it first, then waits without it | fixed, seen; so is renaming a thread (`t3_thread_update`) |
| 16 | The pull requests page stays empty after a project with pull requests is added, until "Refresh" | the app shows the answer it had; `pullRequests.subscribeRefreshes` is silent | cosmetic; seen once, not compared with upstream | open |

## Capabilities

What the server can do is in `/.well-known/t3/environment`; the app hides the rest. Announced on this
branch, each after a click through it in both web apps with the real Claude: `freshContext`,
`questionAttachments`, `threadTitleRegeneration`, `commandOutputStreaming`, `requiredWorktreeBootstrap`,
`worktreeLaunchWithoutBaseRef`, `vcsBranchStatus`, `projectSettingsOverrides`,
`projectProviderInstanceOverrides`, `environmentName`, `environmentIcon`, `oneTimeSchedules`,
`scheduledTaskThreadModes`, `scheduledTaskSendMode`, `scheduledTaskGateScripts`, `usagePriceOverrides`,
`usageModelAliases`, `threadProjectFromScratch`, `threadAutoSettlement`, `threadAutoSettlementScope` (the
switch only), `providerWorkspaceSnapshotsOnDemand`, `modelCatalogRefresh`, `secretSourceCheck` (it says that no secret provider is supported), `htmlPreviewTheme` (its colours are kept;
`html_preview` takes no screenshot yet).

Left out:

| Capability | Why |
|---|---|
| `triage`, `agentFeedback`, `hostPressure`, `serverBrowser`, `localServerStop`, `previewTunnelSetting`, `projectCloneTracking`, `npmReleaseLookup`, `otlpEndpointCheck`, `voice…`, `cloudVoiceTranscription`, `environmentThemes`, `usageLimitSources`, `serverSelfUpdate…`, `storageCleanup…`, `peerLinks` and its kin, `threadHandoffBlocked`, `linkThreadStream` and the other `link…`, `threadImport`, `mcp…` | the method or the work behind it is not built |
| `pullRequestChecks`, `threadPullRequests`, `threadPullRequestLinking`, `threadPullRequestWatch`, `pullRequestStackActions`, `linkedThreadRefreshes` | `talia-pull-requests` is being built and announces them itself |
| `threadRestartContinuation` | belongs to talia-recovery, whose work on it goes on; no web app reads it |
| `ignoredFileListing`, `ignoredFileSearch` | built, but only used by "Add project to another machine", which needs a second linked server |
| `textGeneratorUpdates`, `agentMcpServerUpdates`, `worktreesDirectory`, `projectWorktreeCleanup`, `settledWorktreeCleanup` | the setting is stored, nothing here acts on it (or not proven) |
| `threadGroups` | a beta that is off; not tried |
| `accessTokenRenewal`, `sessionKeyPairing` | for native clients; not tried |
| `inlineMessageContext`, `serverResolvedCommandContext`, `runScopedThreadWait` | read only by old or native clients; not checked |
| `fastWorktreeCheckout`, `windowsDrivePaths`, `desktopApp…` | other systems |

## Works

- Full setup: every hook ran, the blocked command was refused with its reason, the failing and the
  slow hook disturb nothing, the silent MCP server does not hold up a turn, a tool of the server with 100
  tools was called, a failing tool is reported. Slash command, plugin command, skill, plugin agent,
  output style, allow and deny rules, project CLAUDE.md.
- Conversation: approval, question, plan, stop, a message during a turn, picture, long answer with
  table and code, `/compact`, reload in the middle of a turn, title from Claude.
- Accounts: a second one with its own folder, one that is not logged in (it says what to run),
  switching in a running thread (the context goes along), rename, remove.
- Two projects, one without git; worktree thread; diff; commit with a message; push with the question
  about the default branch; terminal; search and Ctrl+K; `@file`; rename, pin, archive and back, snooze,
  settle, delete, drag, remove a project.
- Fifteen seconds without network, phone width, dark, two windows; an orderly stop during a question,
  which can still be answered after the start.
- Beginner's errors: no `claude`, a used pairing link, none, port taken, second start on the same data,
  a deleted project folder, `PATH=/usr/bin:/bin` with `claude` in `~/.local/bin`. Each says what is wrong.
- Second round (`7610f565` and this branch): thread without a project, `html_render`, `request_secret`, a task
  delegated into a worktree whose result comes back, one cancelled (its process is gone), a fork that
  remembers, `/side`, `$` skills, a project's own action, scheduled tasks (once with a gate script, every
  minute in one thread, "Run now", paused).
- `talia import`: a home by upstream's server with 35 threads, one of 200 turns (opens in 1.3 s, 2 s
  to its top, find in thread), which goes on with its session; the threads that were running, asking, in a worktree and in
  a deleted worktree each take a message. A home with sessions of the real Claude: they remember.
- A Claude that no longer answers at all (stopped with SIGSTOP): Stop ends it within 10 s and the thread
  takes the next message. `threadForceStop` is announced since; its button comes only after 15 s
  without an answer, as upstream's, and Claude is ended before that, so I never saw it.
- Third round (`bf0e42d7`), both web apps. Pull requests, with the recorded answers of
  `talia-pull-requests` behind a fake GitHub: list, detail, checks, conversation, timeline, diff, "Ask a
  question", close question; a refused approval or comment says why; signed out it is an empty page.
  Create PR asks nothing: it pushes and creates at once, with a title and text by Claude.
- Third round, Claude's own tools asked for in plain words: a thread in a worktree from `origin/main` or a
  local branch with a chosen model, a message to it and its answer, settle, list, a scheduled task made,
  listed and deleted.

## Not checked

- CLAUDE.md in the home folder: the CLI loads none from the folder the test ran in (a session's scratchpad).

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
| 4 | "Limits: Unavailable" beside every thread, "No limits to show" on the Usage page; its other tabs ask `server.getUsageSummary`, which fails. | Shows the limits of each account. | annoying with several accounts | limits merged (T39, a9fe1933); the cost tabs: `talia-usage`, Claude only |
| 5 | `$` in the composer: "No skills found", though the same skills are in the `/` menu and work. | Lists the skills of the folder (`skills` in the provider's snapshot, `discoverClaudeSkills`). | annoying | built on this branch (talia-providers); compared with upstream's answers |
| 6 | A thread in a new worktree keeps the branch `t3/bf8ada96`. | Renames it after the first message (`generateBranchName`, ThreadLaunchService). | annoying | open (talia-vcs) |
| 7 | First screen, "Find my projects": "Could not check projects. The environment request failed." | `agentSessions.scan` lists folders from the CLIs' history. | annoying: the first button one sees | the list is built on this branch (talia-projects); taking over the old sessions (`agentSessions.import`) is not |
| 8 | "No project" is off with the reason "its data folder is inside a git repo", which is not true. | `workspace.taskFolder` names a folder; `null` means just that reason. | cosmetic | open (placeholder) |
| 9 | Settings, Source control: "Nothing detected yet. Install Git", with git there. | `server.discoverSourceControl` | cosmetic | merged after `e5481716`, not seen by me |
| 10 | A second start on the same data says "use a different home directory". | The same words. | cosmetic: the option is `--base-dir` | open |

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

## Not checked

- CLAUDE.md in the home folder: the CLI loads none from the folder the test ran in (a session's scratchpad).

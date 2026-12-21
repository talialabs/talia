# What the redesign changes in the server

This compares the merged tree with the plain nightly, for the parts talia has to copy: the wire
contract, what the server stores and computes, and its HTTP and CLI surface.

- Nightly: `e6cb4d2b65` (tag `v0.1.18-nightly.20261221.6587`), the pin talia builds against.
- Redesign: `1d5700a6cc` (pull requests #28839, #28840, #28841, #28842, #28844, #28845).
- Merged tree: branch `talia/base` of the clone behind `$TALIA_UPSTREAM`, checked out at
  `~/code/t3code-base`. All paths below are in that tree.
- To see the source of any item: `git diff e6cb4d2b65 talia/base -- <path>`.

Everything here is an addition to nightly unless it says "changed" or "removed". Every new wire field
is optional, so a nightly server is a valid server for the redesigned client; it only shows less.

**There are no database migrations.** New stored fields live inside existing `payload_json` columns.
No RPC method was removed or renamed, and no existing payload lost a field.

## 1. RPC methods

One new method, `agentSessions.importWithProgress` (`packages/contracts/src/rpc.ts`, `agentSessions.ts`).

| | |
| --- | --- |
| Payload | `AgentSessionImportInput`, the same as `agentSessions.import` |
| Result | a stream of `{"type":"progress","processedCount":n}`, then one `{"type":"complete","result":AgentSessionImportResult}` |
| Errors | `AgentSessionImportProjectChangedError`, `AgentSessionImportProjectNotFoundError`, `AgentSessionScanError`, `EnvironmentAuthorizationError` |
| Scope | orchestration operate (`auth/RpcAuthorization.ts`) |
| Telemetry | instrumentation group `workspace`; feature `agent_session.import`, as for the plain import |

- `processedCount` is imported + skipped so far. It is reported after a conversation is handled, at
  most every 250 ms by the clock; the first one is reported at once (`project/AgentSessionImporter.ts`).
- The stream ends after `complete`. A failure fails the stream with the import's own error. Closing the
  stream stops the import (it is forked in the stream's scope).
- The server advertises it with the capability `agentSessionImportProgress: true`
  (`environment/ServerEnvironment.ts`). Without it, clients use the plain import.
- `CLIENT_GUARDED_RPC_SCOPES` now lists both import methods. That table is only read by clients.

## 2. Orchestration

### `retryOfRunId` (optional `RunId`)

On the `message.dispatch` command, the conversation message and the `user_message` turn item. It marks
a message that retries an earlier run, so the client can hide the repeated text.

- `Orchestrator.ts` copies it from the command to the message and to the turn item on every dispatch
  path, including a message that waits in the queue and is started later. It is absent, not null, when
  the command has none.
- Thread find skips a `user_message` whose payload has it (`ThreadFind.ts`).
- Message search adds `AND json_extract(messages.payload_json, '$.retryOfRunId') IS NULL`
  (`ThreadSearch.ts`).

### `messageCount` on the thread shell (optional)

- Filled only in `orchestration.getArchivedShellSnapshot`; live shells omit it. In the archived
  snapshot every thread has it, 0 when no message matches.
- It counts messages with `streaming = 0` and role `user` or `assistant`, in threads that are archived
  and not deleted (`ProjectionStore.countArchivedThreadMessages`).
- It is also a key of the shell patch, with the shell wire policy `"keep"`
  (`orchestrationV2ShellWire.ts`).

### `breakdown` on token usage (optional)

On `ThreadTokenUsageSnapshot` and the provider turn's `tokenUsage`: an array of at most 16
`{kind, tokens}`. Kinds: `system_prompt`, `system_tools`, `mcp_tools`, `t3_tools`, `memory_files`,
`skills`, `custom_agents`, `messages`, `other`. Only Claude produces it.

In the Claude adapter (`Adapters/ClaudeAdapter.ts`):

- When a turn's result arrives and its context usage is known, the adapter sends the SDK control request
  `getContextUsage({detail: "summary"})`, with a 2 second timeout. Any failure means "no breakdown" and
  is only logged at debug level.
- Mapping: nothing if no category has an `id`. Otherwise only categories with `kind: "used"` count; an
  unknown or missing `id` goes to `other`; tokens are rounded and not negative. The tokens of loaded MCP
  tools of the server `t3-code` move from `mcp_tools` to `t3_tools` (never more than `mcp_tools` has).
  Categories with 0 tokens are dropped.
- The extra usage update is sent if there is a breakdown **or** the result reports a new context window.
  Nightly sends it only in the second case, so recordings can gain one `provider-turn.updated`.
- **Changed order:** the turn stops accepting steers *before* this request, so a late steer cannot join
  a finished turn. The exception is a result that continues a steer (an abort caused by steering, or a
  pending steer whose prompt the result echoes).
- **Changed:** after a `compact_boundary` the adapter always sends usage, with `breakdown: []`. The
  tokens are the count after compaction, else the previous usage, else `pre_tokens`. Nightly sends it
  only when the count after compaction is known.

In the event sink, for `provider-turn.updated` events with driver `claudeAgent`, before the event is
stored (`EventSink.ts`, `ProjectionStore.carryProviderTurnContextUsage`):

1. No `tokenUsage`, or `breakdown` is `[]`: store the event as it is.
2. Take the event's own breakdown. If it has none, take the one in the provider turn of the same thread
   and provider thread that has the newest `tokenUsage.updatedAt` (ties: highest ordinal).
3. None, or an empty one: store the event as it is.
4. Otherwise drop `messages`, add up the rest, and append `messages = usedTokens - rest`. If the rest is
   more than `usedTokens`, the breakdown is `[]`.

This reads the projection, so such an event cannot take the short path that nightly has for progress
events (`EventSink.write` skips the normal checks for a single usage update). The merged tree sends
`claudeAgent` usage through the normal path. A test for the merge caught this; it is easy to miss.

### What the wire projection derives

`WireProjection.ts` moved to `packages/shared/src/wireProjection.ts`. It is otherwise unchanged; byte
lengths now come from `TextEncoder` instead of `Buffer`, with the same result. Two new derivations:

- **`failedTestCount`** (optional, on `command_execution`). Set when the command failed (same test as
  `outputIndicatesFailure`), its input matches the test runner pattern, and the last 32,768 UTF-16 units
  of the output contain a count. Pattern and count rules: `commandRunsTests` and `countFailedTests` in
  `packages/shared/src/toolOutput.ts`.
- **`additions` / `deletions`** on `file_change`, when the provider gave neither. Not set on a failed item
  that keeps its diff text. The rules, in this order (`fileChangeLineCounts`):
  1. one change with operation `add` or `delete` and a `diffStr` without a `@@ ` line: all its lines;
  2. a diff that does not start with `{`: count `+` and `-` lines inside the hunks, or nothing if there
     is no hunk;
  3. JSON with `"structuredPatch":`: scan the hunks' `lines` strings without parsing the JSON;
  4. JSON starting with `{"type":"create"`: the lines of `content`;
  5. `oldStr` / `newStr`: the lines left after removing the common start and end.

## 3. Terminal

`lastCommandExitCode` (optional integer) on terminal summaries and on the `activity` event
(`terminal/Manager.ts`).

- Read from a command-finished mark, OSC `133;D` or `633;D`:
  `^(?:133|633);D(?:;(-?\d+))?(?:;|$)`. If one chunk has several, the last wins. Oversized sequences are
  ignored. A mark without a code clears the value, and then the field is absent.
- When the value changes, the server advances the event sequence and publishes an `activity` event right
  after the output event.
- Start, restart, close and exit clear it.

## 4. Git and source control

- **`status`** (optional) on working tree files: `added`, `modified`, `deleted`, `renamed`, `untracked`
  (`vcs/GitVcsDriverCore.ts`). From `git status --porcelain=v2`: `?` is untracked, `2` renamed, `u`
  modified. For `1`: worktree column `D` or exactly `D.` is deleted; `A` in either column is added; anything
  else is modified. The old path of a rename is listed as `deleted`. The source of a copy has no status.
- **`lastCommitAt`** (optional) on `VcsRef`: Unix seconds of the last commit, only when above 0.

Pull requests (`packages/source-control-github`, `pullRequest/PullRequestService.ts`), all optional:

| Field | Meaning |
| --- | --- |
| check `startedAt`, `completedAt` | from the check run; absent on a commit status |
| review thread `snippet` | last 3 lines of the first comment's diff hunk, each `{kind, line, text}` with kind `added`, `deleted` or `context` |
| reviewer candidate `suggestion` | `touched these files`, `commented on these files` or `suggested by GitHub`; candidates already listed and the author are skipped |
| reviewer candidate `requestedAt` | newest review request for that person or team |
| commit `checks` | `{state, passed, total}` from the commit's status rollup; absent when there are no checks |
| activity `reviewRequests` | `{actor, reviewer, createdAt}`, oldest first; a team's login is its combined slug |

- The GraphQL queries changed (`pullRequestReads.graphql`, `pullRequestReviews.graphql`): they ask for
  `suggestedReviewers`, the last 100 `REVIEW_REQUESTED_EVENT` items, `diffHunk` and `statusCheckRollup`.
  `ReviewThreads` has a new required variable `requestEvents`, true when reviewers are requested. If the
  token may not read review requests, the fallback covers `reviewRequestEvents` too.
- **Changed:** a reader that joins a shared lookup which its previous reader cancelled now retries once,
  for every pull request cache. Nightly does this for the list and the list statistics only.
- The Bitbucket install hint now reads "Add a Bitbucket token below to enable Bitbucket pull requests and
  issues."

## 5. Settings and keybindings

### Server settings

- Server settings still have no `layout`. An earlier version of the redesign stored one in
  `settings.json`, and the server keeps it so that each client can migrate: it is read at load, kept on
  every write, returned by `getSettings` and in `ServerConfig.settings.layout`, and no patch can set it
  (`serverSettings.ts`). An invalid value is ignored. A server that never saw such a file can skip this.

### Keybindings

- New commands: 25 `layout.*` commands (`LAYOUT_KEYBINDING_COMMANDS`), `pullRequests.toggle`, `tab.new`,
  `tab.next`, `tab.previous`, `tab.close`, `git.commitPush`.
- `rightPanel.new` is retired: it still decodes, but does nothing and is not offered.
- **Changed defaults:** the list (`packages/shared/src/keybindings.ts`) now has 151 rules, in an order that
  matters because later rules win. The defaults digest therefore changes.
- **New at startup:** the server removes the four rules in `RETIRED_DEFAULT_KEYBINDINGS` from
  `keybindings.json` when key, command and `when` are all equal, and rewrites the file even if it adds
  nothing else. `mergeWithDefaultKeybindings` filters the same four from custom rules.
- **Clash to know about:** the redesign binds Ctrl+Tab to `tab.next`; nightly binds it to `thread.next`
  on desktop. The merged list has both and nightly's is later, so Ctrl+Tab switches threads on desktop
  and tabs elsewhere. The same holds for Ctrl+Shift+Tab. Whether that is wanted is a product decision.

### Client settings

These are stored by the client. They matter to talia only where it decodes or passes on client settings.

- Added: `layout` (`LayoutSettings`, absent until migrated), `layoutThreeFingerSwipe`,
  `scrollingWorkspacesEnabled`, `surfaceStyle` (default `gradient-rim`; unknown values decode to it),
  `appIcon` (any string, default `default`), `turnWorkFoldEnabled`,
  `hideWindowControlsWhenSidebarCollapsed`. The booleans default to false.
- Changed: `panelAnimationDurationMs` defaults to 150 instead of 0.
- Removed: `glassOpacity`, `persistComposerContextStrip`.
- A patch may contain a partial `layout`; each of its fields is saved on its own.

## 6. Agent session scan

After a scan that was cut short, the next scan has twice the limits, up to 16 times: transcripts per source,
bytes, records and operations, and the per-transcript limits (`project/AgentSessionScanner.ts`). Nightly
always uses the same limits. The multiplier lives in memory and does not go down again.

## 7. T3 Connect sign-in from the CLI

`cloud/CliTokenManager.ts`, `cloud/cliAuthHtml.ts`, `packages/shared/src/connectAuth.ts`.

- The authorize URL's fragment gets `device`: host name and shell as `host · shell`, white space
  collapsed, at most 80 characters.
- The terminal prints "The browser shows this code: `XXXX-XXXX`". The code is derived from `state`:
  64-bit FNV-1a, folded to 40 bits with `(h ^ (h >> 40)) & 0xffffffffff`, written as eight Crockford
  base32 characters.
- The callback accepts `error=access_denied` with the matching `state`: the login fails with
  `CloudCliAuthorizationDeniedError`, and the browser gets the text "T3 Connect authorization was
  cancelled. You can close this tab."
- The page shown after signing in (`cliAuth.raw.html`) is new.

## 8. Relay client installation

Progress events have two new optional fields: `downloadedBytes` on `verifying`, and
`checksumVerified: true` on `installing` (`packages/shared/src/relayClient.ts`).

## 9. Not server work

Listed so that nobody searches for them in the server: the desktop bridge gained `setBlackChrome`,
`setWindowButtonsVisible`, `setForwardedKeyChords`, `onForwardedKeyChord`, menu item `shortcut` and
`accelerator`, and confirm dialog `title` and `confirmLabel` (`packages/contracts/src/ipc.ts`).
`packages/shared` gained theme palettes, app icons and mobile surface styles, which only clients import.
Parts of `assistantStreaming.ts` and `graphemePrefix.ts` moved from the server to `packages/shared`.

## 10. Where nightly was kept over the redesign

The redesign branched from `71469b0f91` (December 12). Where both sides built the same thing, the merged tree
has nightly's version:

- Codex token counts after compaction: nightly's own code (`CodexAdapter.ts`).
- The redesign's hook for context usage in ACP prompts is left out: no provider implements it.
- Nightly deleted or merged some test files the redesign had edited. The redesign's tests for Claude context
  usage were moved to `ClaudeAdapter.test.ts`. Two in `client-runtime` were not carried over: the
  operate permission per method, and history identity in the thread state.

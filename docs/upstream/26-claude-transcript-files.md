> Read at upstream `5c94125b`. Drift to the pin `e6cb4d2b65`: **low** trust, 0/1 (0%) of cited lines unchanged, 37% churn in cited files ([drift table](drift.md)). Not yet corrected.

# 26. Claude's transcript files

Claude Code writes every session to a JSON Lines file. Upstream reads these files through the Agent SDK in three ways: `getSessionMessages`, `forkSession` and `getSubagentMessages`. It uses them to resume a session, to fork one, and to learn two facts about a subagent. Note 20 (section 6.9 and its gaps) left the files for a study of their own. This is that study.

## What was read

- **Upstream.** `apps/server/src/orchestration-v2/Adapters/ClaudeAdapterV2.ts`:
  - 1547–1632: the decoders, `claudeHistoryEndsOnFailedRequest`, `claudeMessagesBeforeTrailingAborts` and `claudeResumeSessionAt`.
  - 1676–1735: `claudeConfigDirOf` and `runClaudeWorker`.
  - 1905–1935: the resume read in `openQuery`.
  - 2453–2570: `forkSession`, `subagentLaunchToolUseId` and `subagentModel` of the live runner.
  - Also `apps/server/src/claudeHistoryWorker.ts`, whole.
- **The SDK.** `@anthropic-ai/claude-agent-sdk` 0.3.321, the version the pinned checkout installs. The recordings were made with 0.2.111 and 0.3.276.
  - `sdk.mjs` is one minified bundle. It was formatted with the checkout's own prettier 3.8.3 (`prettier --parser babel` on a copy) and read there. The line numbers below are in that formatted copy, and the names are the bundle's minified ones.
  - Read:
    - 64882–65020: the exports.
    - 21019–21336: the project directories and the session-file lookup (`Et`, `eo`, `rd`, `hl`, `yC`, `zo`, `Zn`, `_l`, `Is`).
    - 20583–20612: `Ho`, which runs `git worktree list`.
    - 28424–28560: reading and parsing (`Bn`, `wke`, `vke`, `YF`, `ZF`).
    - 28572–28780: the chain (`Hd`, `xke`, `Fd`).
    - 28780–29090: normalisation and output (`kke`, `Pke`, `RO`, `Ike`, `Dke`, `Lke`, `OO`, `TO`, `Mke`, `QF`, `eH`).
    - 27290–27445: queued commands and origins (`lF`, `cF`, `Ld`, `gO`, `hO`, `uF`, `dF`, `pF`, `_O`, `fF`, `mF`).
    - 20418–20446: `Xu`, `mC`, `mM`.
    - 21600–21645: `jM`, `GM`, `WM`.
    - 30305–30720: `forkSession` (`aIe`, `cIe`, `VH`, `qH`, `pIe`, `JH`, `mIe`, `UO`, `WH`, `gIe`).
    - 30730–30990: `getSubagentMessages` (`t$`, `r$`, `s$`, `HO`, `CIe`, `AIe`).
    - 21340–21600: the pre-compact skip (`HM`, `FM`, `$M`, `CM`, `AM`, `RM`, `OM`, `TM`, `zM`) and 28436–28456 (`wke`).
    - 20685–20735, 20930–20975: `Nm`/`OTe`, `gC`, `Ji`, `gl`, `rd`.
    - 18085–18150: `UL`, `tC` (pasted content); 20515–20545: `Yi`; 20783–20810: `Fm`.
    - 10606, 13762: `Ze` and `Ut` (NFC).
- **Not read:**
  - The session-store backends (`sessionStore`, `hoverRestOn`, `be()`) beyond seeing that every one of them is behind `be()`. Upstream never passes a store, and `be()` is false outside Claude Code's own daemon, so those paths are dead for upstream.
  - `nd`, the file write.

## 1. Where the files are

`Et()` is `<config>/projects`. `<config>` is `CLAUDE_CONFIG_DIR` when set, else `~/.claude`, NFC-normalised either way and on every platform (`Ut`). Other paths go through `Ze`, which normalises to NFC on macOS only: the realpath of the dir (`zo`), each `git worktree list` path (`Ho`) and a transcript's recorded `cwd` (`UM`). The SDK reads `process.env` once for this and caches the result per value of `CLAUDE_CONFIG_DIR`. That is why upstream runs these calls in a worker process (`runClaudeWorker`) whenever the instance's config directory is not the server's own (`claudeConfigDirOf`, 1676–1680).

A working directory's project folder (`hl(dir)`) is `<projects>/<eo(dir)>`:

- `eo(dir)` is `CLAUDE_CODE_PROJECT_DIR_NAME` when that is set, `CLAUDE_CONFIG_DIR` is also set, and the name matches `^[A-Za-z0-9_-]{1,64}$` and is not a Windows device name.
- Otherwise it is `rd(dir)`: every character that is not `[a-zA-Z0-9]` becomes `-`.
- A result longer than 200 characters is cut to 200 and gets `-` plus a hash in base 36 (`eC`, Java's `String.hashCode`, absolute value).
- `yC(dir)` is `rd(dir)` when the override made `eo` differ from it.

`Is(sessionId, dir)` finds `<id>.jsonl` (21239–21336). A file only counts when its size is above 0.

- **With a dir.**
  - The dir is resolved with `realpath` (`zo`; on error, the dir as given).
  - For it, `Zn` gives these folders, each only when it exists:
    - `hl(dir)`;
    - the `yC` folder;
    - when there is no `yC` folder and `rd(dir)` is over 200 characters, the folders that start with its first 200 characters and a `-` (in `readdir` order, directory entries only, so not a symbolic link, and not `hl(dir)` itself) where any `*.jsonl` regular file records the dir (`_l`). A file's directory is the `relocatedCwd` of the last `"type":"relocated"` line in its last 64 KiB (`Nm`), else the first line's `cwd` in its first 64 KiB (`gC`); it records the dir when `gl` of the two are equal, so `/a/b` and `/a.b` match.
  - Then the same for every other checkout in `git worktree list --porcelain` run in the dir (`Ho`, 5 s timeout). Each folder is tried in order.
  - The first file found wins.
- **Without a dir.** Every entry of `<projects>` in `readdir` order.

A subagent's transcript is `<session file without .jsonl>/subagents/**/agent-<agentId>.jsonl`. The listing (`r$`) walks the folder in `readdir` order, going into subfolders. Beside it, `agent-<agentId>.meta.json` holds `toolUseId` and `parentAgentId`.

## 2. `getSessionMessages(sessionId, {dir})`

This is `eH`, then `QF`. Upstream calls it from `openQuery` before a resume, with `dir` = the query's cwd. It also calls it after a fork, to find the copy's last message.

1. **Read for load** (`wke`). A file over 5 MiB (`HM`, strictly more) is read from its last plain compaction unless `CLAUDE_CODE_DISABLE_PRECOMPACT_SKIP` is `1`, `true`, `yes` or `on` (`zM`). Smaller files, the fork and the subagent reads take the whole file.
   - The file is read in 1 MiB pieces; a piece's partial last line is carried into the next.
   - A whole line is a boundary candidate when `"compact_boundary"` begins in its first 256 bytes, and is a boundary when it parses as a `system` entry of subtype `compact_boundary` (`$M`). One whose `compactMetadata` has a truthy `preservedSegment` or `preservedMessages` changes nothing; any other drops everything read so far, and reading goes on from that line.
   - A line carried across a piece's edge is checked only when the carry is at least 30 bytes, and then only when it starts `{"type":"system"` (no 256-byte window). A shorter carry is read with the rest of the piece as ordinary lines.
   - Lines that start `{"type":"attribution-snapshot"` are left out, but the last one after the last boundary is put at the end, after a newline when the output does not end in one. A carried snapshot counts too, as does a last partial line that is one.
2. **Parse** (`vke`). Lines are split on `\n`; leading whitespace is skipped, and blank lines and unparsable lines are dropped. An entry is kept when its `type` is `user`, `assistant`, `progress`, `system` or `attachment` and it has a string `uuid`.
   - Every line, kept or not, also feeds `YF`, which counts queued messages. These are queue-operation `remove` lines with `reason: "absorbed_mid_turn"`, keyed by `deliveryId` or `commandUuid`, and the copies of each `queued_command` attachment. `ZF` turns the counts into `delivered`.
3. **The chain** (`Hd`).
   - First, entries are re-parented by every `compact_boundary`'s `preservedMessages` or `preservedSegment`.
   - The leaf is the newest entry (by file position) that is not a sidechain, team or `progress` entry and not a `fork_briefing` attachment, and that has no child of the same kinds. Walking up from it must reach a `user` or `assistant` entry.
   - Otherwise the leaf is the newest `user`/`assistant` entry reached from a childless entry, non-meta and non-sidechain ones first.
   - The chain is the leaf's ancestors, from the root down.
   - `xke` then puts back what a chain walk loses: other fragments of the same assistant message (same `message.id`), and parallel tool results whose `tool_use_id` belongs to the message. Each group is sorted by `timestamp`.
4. **Trailing queued commands** (`Mke`). These are the `queued_command` attachments hanging off the leaf, in timestamp order, and not already on the chain.
5. **Normalisation** (`RO`, with `keepMeta: false`).
   - A `queued_command` attachment becomes a `user` message with `isQueuedCommand: true` (`Dke`/`lF`; the uuid is the attachment's `source_uuid` when it has one). This happens when it was delivered (`Ike`) or a reply follows it (`kke`). The trailing ones from step 3 are always converted.
   - Local-command output after a caveat is flagged `isCompletedLocalCommand` (`Pke`, `mF`).
6. **Filter** (`Lke`). It keeps `user` and `assistant` entries (and `system` with `includeSystemMessages`, which upstream never passes). It drops sidechain entries, team entries, and meta entries whose origin is not a channel, observer, observer-activity, slack-ping, voice-call or peer (`_O`).
7. **Output** (`OO`):
   - always: `{type, uuid, session_id, message, parent_tool_use_id: null, parent_agent_id: null, timestamp}`;
   - `interruptedByShutdown`, `toolDenialUnanswered` (only `"stream-closed"`), `isCompactSummary`, `is_meta`, `isQueuedCommand` and `isCompletedLocalCommand` when set;
   - `origin` (`mC`) when there is one.

### What upstream does with the result (1905–1935, 1574–1632)

It decodes only `type`, `uuid`, `isQueuedCommand`, `message.content` and `message.model`. The history is cut after the caller's `resumeSessionAt` when one is given (`findIndex + 1`; a uuid that is not found gives an empty history). Then:

- **ends on a failed request:** the last message is an `assistant` whose `model` is `"<synthetic>"`. When true, the resume environment variables are left out.
- **resume at:** trailing `[Request interrupted by user]` and `[Request interrupted by user for tool use]` messages are dropped, and so are the denied tool results after the latter. If anything was dropped, it then steps back over `isQueuedCommand` messages, and the answer is the uuid of the message before them.

## 3. `forkSession(sessionId, {dir, upToMessageId, title})`

This is `qH`, then `pIe`/`JH`. The adapter (`ClaudeAdapterV2.ts` 17020–17033) passes no `dir` and no `title`, only `upToMessageId` = the native message to fork at, when there is one: "A moved project still has its transcript under the original cwd", so the SDK searches every project folder of the Claude home. The runner forks in the server's process when the thread's environment names the server's config folder (`path.resolve` of `CLAUDE_CONFIG_DIR`, else `<home>/.claude`), and in the history worker with the thread's environment otherwise (2470–2491).

1. **Find the file** (`aIe`). The lookup is `Is`'s, but in order: `Zn(realpath(dir))`, then each other worktree. The whole file is read; an empty file counts as missing.
   - When none is found: `Session <id> not found in project directory for <dir>` (or `Session <id> not found`). A non-UUID id is refused.
2. **Parse** (`cIe`/`VH`). It keeps `user`, `assistant`, `attachment`, `system` and `progress` entries with a uuid, and notes these lines:
   - `history-suppression`;
   - this session's `atis-latch`, `tools-used`, `content-replacement` and `relocated` lines.
3. **Select** (`JH`).
   - Sidechain entries are dropped. With `upToMessageId`:
     - the cut is at the chain's or the file's position of that message (or of the `queued_command` whose `source_uuid` it is, `hO`);
     - `mIe` then prunes the cut. It takes the chain `Hd` gives for the cut plus a sentinel child of its last entry. Entries before the chain's first entry, and every ancestor of the chain and of the last entry, are kept (`UO`). A `compact_boundary` none of whose kept uuids (`dF`) is kept leaves, with its ancestors and then the entries whose parent left (`WH`). Then, while `Hd` without the sentinel gives a different chain, the leaf its walk started from leaves the same way, as long as it may.
     - An id that is not found is refused: `Message <id> not found in session <id>`.
4. **Copy.**
   - Every kept entry gets a fresh UUID. `progress` entries are dropped, and a `parentUuid` that pointed at one is moved up to the nearest non-progress ancestor.
   - `logicalParentUuid`, the `compactMetadata` uuids (`pF`), a queued command's `source_uuid` (`uF`) and a `deferred_tools_record`'s announcements (`gIe`) are remapped.
   - `sessionId` becomes the new session's id.
   - The last entry's `timestamp` becomes now; the others keep theirs.
   - `isSidechain` becomes `false`; `teamName`, `agentName`, `sessionKind`, `slug`, `sourceToolAssistantUUID`, `summarizedTurnPromptUuids`, `droppedPromptUuids` and `turnAttributionKey` are removed (`ZH`).
   - `pF` drops `compactMetadata.runningTurnSends` and moves `preservedMessages` and `preservedSegment` to the end of `compactMetadata`, when any of the three was there.
   - Keys keep their places; new ones follow in the order `neutralizedByFork`, `uuid`, `parentUuid`, `logicalParentUuid`, `sessionId`, `timestamp`, `isSidechain`, `forkedFrom`.
   - `forkedFrom: {sessionId, messageUuid}` is added.
   - A `model_refusal_fallback` system entry is marked `neutralizedByFork`.
5. **Trailer.**
   - Before the entries: a `history-suppression` line (`cause: "fork_inherit"`) when the source had one.
   - After the entries: `content-replacement`, `atis-latch`, `tools-used` and `relocated` lines when the source had them.
   - Last, `custom-title`: the given title, trimmed, else `<source title> (fork)`, `Forked session (fork)` without one. The source title is the first non-empty of:
     - the last `"customTitle":"…"` in the file's last 64 KiB, read as text (`Qt`); without one, the session's `<projectDir>/<id>/custom-title.json` (`Tl`, cleaned by `oH`: format and control characters become spaces, 200 code points), then the last `customTitle` in the first 64 KiB;
     - the last `aiTitle` in the last 64 KiB, then in the first;
     - the first prompt of the first 64 KiB as the CLI shows it (`Fm`/`Yi`): a plugin's prompt as `Prompt from the <name> plugin: <text>`, `! <command>` for `<bash-input>`, skipping meta and compact-summary lines, tool results, tags and interrupt markers, cut to 200 UTF-16 units and `…`; else the first `<command-name>`. Each text first has its pasted content expanded (`tC`/`UL`): a `<pasted_content id="xxxx">` block (four lowercase hex digits, then a newline) up to the next newline and `</pasted_content id="xxxx">` is replaced by its body, taking up to two newlines on each side with it; a malformed opening is left as text, and an unclosed one ends the expansion there. Trimming is JavaScript's `trim`, which strips U+FEFF and not U+0085.
6. **Write.** The copy is `<projectDir>/<newId>.jsonl`, in the source's project folder, mode `0o600`, one `JSON.stringify` line per entry, each ending in a newline (`nd`). The call returns `{sessionId}`.

Upstream then reads the copy's last message uuid with `getSessionMessages` (section 2, with the fork's `dir`) as `headMessageId`, in either process (2500–2514; the worker in `claudeHistoryWorker.ts`). A failure of that read, or a copy without messages, leaves it out.

## 4. `getSubagentMessages(sessionId, agentId, {dir, limit})`

This is `s$`, then `HO`. The steps:

- the session file is found as in section 1, and the agent's transcript under its `subagents` folder;
- the meta sidecar gives `toolUseId` and `parentAgentId`;
- `CIe` keeps `user`, `assistant` and `attachment` entries with a uuid;
- `AIe` walks up from the last `user`/`assistant` entry;
- `RO` runs with `keepMeta: true`;
- `user`/`assistant` entries are kept, and `OO` sets `parent_tool_use_id` to the sidecar's `toolUseId` (when it matches `^[A-Za-z0-9_.:-]{1,128}$`) and `parent_agent_id` to its `parentAgentId` (when it matches `^[\w-]{1,128}$`).

Any failure gives `[]`.

Upstream asks two things (2520–2568):

- **subagentLaunchToolUseId** (`limit: 1`): the first message's `parent_tool_use_id`. That is the sidecar's `toolUseId` when the agent's chain has any message, else `null`.
- **subagentModel:** the `message.model` of the last `assistant` message that has a string one, else `null`.

## 5. What the recordings and the daily key exercise

None of them reads a real transcript file:

- The replay runner answers `session.fork` and `subagent.lookup` from the recording: 5 forks and 1 lookup in upstream's own fixtures, none in the 37 answer-key recordings.
- Under replay, upstream's resume does not run `getSessionMessages` at all.
- `verifier/expected-daily/` has no fork, rollback or subagent lookup.

So the answer key does not depend on these files. A real server does, for:

- resuming a session that ended on a failed request or an interrupt;
- forking a thread;
- linking a subagent's work to its `Agent` call after a restart;
- showing the model a subagent ran on.

## 6. What talia ports

`talia_claude_cli::Transcripts` does sections 1 to 4: `session_messages`, `subagent_messages` and `fork_session`. `tests/it/transcripts.rs` compares it with what the SDK under Node made of written transcripts (`tests/oracle/transcripts.mjs`); a fork's copy is compared byte for byte, with the fresh uuids and the fork's time replaced by placeholders.

At the pin (`e6cb4d2b65`) the adapter is `ClaudeAdapter.ts`, and `resumeThread` does not use the SDK to learn whether a session can be resumed: `claudeTranscriptState` looks for `<id>.jsonl` in every project folder and for one `user` or `assistant` line in it (`Transcripts::state`).

Not ported:

- the session-store paths, which need `be()` (above);
- Windows path forms (`SC`, the case-insensitive comparisons).

The macOS-only NFC step (`Ze`) is ported but cannot be compared with the SDK on Linux.

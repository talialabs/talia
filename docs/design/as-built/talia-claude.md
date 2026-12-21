# talia-claude

Meant to be the Claude `DriverFactory` and session (T10b). **So far it is only
two of its inputs. There is no driver, no session, and no turn can run.**

## What exists

- `launch`: the user's launch arguments. Flags, `--add-dir`, `--plugin-dir`,
  the `--settings` value or file, and `--append-system-prompt-file`, with
  upstream's error texts.
- `catalog`: the models upstream ships (`data/model-catalog.json`, generated),
  custom models, and `compile`, which turns a model selection into the API model
  id, effort, settings and prompt effort. `can_become` and `live_settings` say
  whether a running process can take over a new selection, and with what
  settings. `Catalog` implements `Models` of `talia-claude-events`.
- Proof: `tests/oracle/regenerate.sh` runs upstream's functions under Node.
  `upstream.mjs` loads its modules and can export private ones in memory
  (`exposing`), so the next oracles need no patched checkout.

## What is missing

In the order of T10b; none of it is started:

1. Open a new session and run a text turn.
2. `canUseTool`: permission requests and questions.
3. Interrupt.
4. End and death of the process.
5. Resume after a restart.
6. Steer.
7. Model and mode changes. Only the decision (`can_become`) exists.

The recording stub that compares command lines and written lines with upstream
is not ported either. Start from the first attempt's
`crates/talia-claude/tests/oracle/launch-oracle.mjs`; `makeClaudeQueryOptions`
and `makeLayerQueryRunner` are now in `Adapters/ClaudeAdapter.ts`.

Not in the catalog: the downloaded model manifest and the ids of cloud backends
(`withClaudeCodeModelRoutes`).

T10b leaves out elicitation, hooks for MCP, compaction, rollback and fork. Each
must return the plain error. Steer cannot yet move a running tool to the
background (`ClaudeAdapter.ts:11130`): `talia-claude-events` does not expose the
state of tool calls.

## Where upstream decides what

Read at the pin while preparing the session, not yet built or tested. Lines are
of `ClaudeAdapter.ts` unless a file is named.

- **Options**, 2691-2939. Settings merge from weakest to strongest: launch
  settings, selection, `autoCompactWindow`, an `env` block,
  `showThinkingSummaries`. Permission mode: launch `permission-mode`, then
  `dangerously-skip-permissions`, then the policy (about 4029).
- **Environment**: `instanceEnvironment.ts`, then `ClaudeHome.ts`, then the
  policy's. A resuming process also gets `MCP_CONNECTION_NONBLOCKING=0`.
  `CLAUDE_CODE_RESUME_INTERRUPTED_TURN` and `CLAUDE_CODE_RESUME_REASON` are only
  for a resume turn, and only if the history does not end on a failed request.
- **System prompt**: `packages/provider-core/src/server/runtimeInstructions.ts`,
  then the launch file's text without one trailing newline, then the inline text.
- **`openQuery`**, 15545-15897: a continuation keeps the live process; the same
  identity reuses it; otherwise a live change; otherwise a new process. Running
  background work blocks the replacement. Files are read before the old process
  is closed.
- **Resume or new**: resume if the head is pinned, the thread was opened before,
  or `nativeThreadHasTurns ?? providerTurnOrdinal > 1`.
- **Interrupt**, 16750: 10 s for the control request, close, then 10 s for the
  exit, else `InterruptTimeout`.
- **Approval cards**, 10708: opened as node, runtime request, turn item;
  withdrawn as runtime request, node, turn item.
- **Bypass mode**, `ClaudeModeAvailability.ts`: a settings file that cannot be
  read disables it.

## What surprised us

- Launch arguments are split by rules of their own, not a shell's: outside
  quotes a backslash escapes only quotes and whitespace. Only
  `--append-system-prompt` takes a next word that starts with `--`.
- Ultracode is both an effort (in the manifest and old selections) and a switch
  (in the adapter). A custom model gets the switch when it joins the catalog.
- A custom model named like an alias (`opus`) takes it from the shipped model,
  and going to or from it needs a new process.
- Removing an effort needs a new process, setting one does not.

# talia-codex

Codex as a provider: `CodexDriver.ts` and `CodexAdapter.ts` on top of
`codex app-server` (`talia-codex-client`). `CodexFeature` registers it.

## What exists

- One app-server per session, which serves every thread of the instance.
  `session/` holds it behind one lock and asks it for things; `events/` turns
  what it reports into adapter events and does no I/O itself.
- Turns with text, images and mentions; steering; Stop, which also ends the
  commands Codex left running; a turn that fails, and the retries before it.
- Items: messages, reasoning, commands, file changes, web search, MCP and other
  tool calls, images, the list of steps, proposed plans, compaction that Codex
  starts itself.
- Approvals of commands, file changes and permissions, questions, the four
  runtime modes, plan mode.
- The same thread after a restart of the server (`thread/resume`).
- The provider list: account, models and their options.

## Proof

- `parity/run 16-codex 17-codex-items 18-codex-restart`: both servers run against
  `parity/fake-codex/codex.mjs` and are compared step by step. That fake was
  written from the protocol schema and upstream's code, not from a recording of
  Codex. It shows that talia does what upstream does with the same lines, not
  that Codex sends these lines.
- `src/oracle_tests.rs`: what approvals say, answers, permissions, the default
  effort. `tests/oracle/regenerate.sh` records them from upstream's functions.
- The walk's step "a thread of Codex".
- The real `codex` was never started and no real turn was made.
- Not used yet: `apps/server/testkit/fixtures/*/*codex_transcript.ndjson` in
  upstream's checkout, about 100 recorded sessions with the expected outcome.
  Replaying them through `events` is the best next proof.

## What is missing

- Rollback and undo, fork, and reading a thread's history answer "… is not
  available yet". A thread imported from Codex is meant to resume like any other,
  but nobody tried it.
- Subagents and collaboration items, goals, `/compact`, `/feedback`; the list of
  slash commands is empty. Titles written by Codex. Prompt suggestions.
- A form of an MCP server: accepted from its defaults in full access, otherwise
  cancelled, without a card. Asynchronous agent messages with questions are shown
  as messages only. The old `execCommandApproval` and `applyPatchApproval`
  requests are answered with "method not found".
- Usage limits and version advice in the provider list, the skills of one folder, the configured defaults
  of service tier and Cyber Access, signing in and installing (`canInstall` and
  `canAuthenticate` are false).
- A separate home for an account (shadow home, `CodexHomeLayout.ts`). Such an
  instance is refused with a sentence: without its home it would run with the
  login of another account.
- A second try for a turn refused because Codex is overloaded, or because the
  thread is just closing. Reading the config again after servers were removed.
  Giving the context back after a compaction by Codex before 0.171. MCP apps.
  Audio as audio. Embeds of generated images are simplified.

## Deliberate differences

- The texts Codex gets leave out what speaks of MCP tools talia does not have.
- `parity/ignored.tsv` leaves out these texts and the `durationMs` of steps.

## Surprises

- The status check starts the installed `codex app-server` with the user's own
  Codex home to read account and models, as upstream does. It calls no model.
- After a resume Codex does not repeat the model, so `thread/resume`'s answer has
  to be kept, or the turn's token usage names none.
- A default effort can come from upstream's own table, not from the catalogue:
  a custom entry of `gpt-6-astra` gets `medium`.

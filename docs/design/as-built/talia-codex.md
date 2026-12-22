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
- An account with a home of its own (`shadowHomePath`): `home.rs`, after
  `CodexHomeLayout.ts`. See below.

## An account with a home of its own

Everything is shared by links; `auth.json`, `auth.lock`, the caches of models,
`log`, `memories`, `tmp` and databases are not (`CODEX_SQLITE_HOME` names the
shared ones). `Layout::prepare` is the only code that writes in a Codex home. It
runs before the first check and before the first session of an instance, off the
async threads, and after a failure again at the next try. It looks for everything
that can be in the way first, so a home that is refused is as it was. One
exception: when the shared home is missing and named inside the account's own, such
as `own/sessions`, its folders are made before the refusal. All it writes:

- the two homes and eleven folders of the shared one, when they are missing;
- in the account's home a link for each of these folders and for each other
  entry of the shared home. A link that leads elsewhere is replaced;
- there too a link for `.sqlite-maintenance.lock`, even before the shared home has
  one: Codex opens it with `create`, which makes the file through the link
  (`codex-rs/state/src/runtime/reclamation.rs`, 0.160 to 0.180, read, not run);
- in the account's home it takes away links (never files) named like a cache of
  models, `auth.lock` or a database.

The log keeps where a link led that was taken away or replaced.

It differs from upstream where upstream removes something real or could:

- When something shared leads into the account's home (the two homes were set the
  wrong way round once), the links back would lose what the user had linked.
  Refused; upstream makes a loop of links. When a link of the account is to be
  replaced, links one folder down in the shared home are followed too, not deeper
  ones: such a link could become a loop, though no file is lost.
- Upstream writes until it meets what is in the way; talia writes nothing then.
- Codex may have made locks in the account's home before the links were there.
  Upstream deletes and links them (`thread-writer-locks` only when it holds no
  lock). talia never deletes them. With `thread-writer-locks` of its own the
  account is refused, as two accounts could write one thread. With
  `mcp-oauth-locks` it runs, its status is a warning that names them and says what
  to do, and every check looks again. The web app does not offer the models of an
  account with a warning unless it is signed in. A `.sqlite-maintenance.lock` is
  only logged: Codex takes that lock beside the databases, not in `CODEX_HOME`,
  and those are shared.
- Two names of one folder are refused; upstream compares only the names.
- A home of a disabled instance is not touched.

An account signed in from the provider settings (`setupMode: "managed"`, what
"add account" in the web app makes) has a login that `talia-sign-ins` keeps
(`managed.rs`). It needs a Codex that the server installs: whoever provides
`managed::Programs` gives its path and version. Nobody does yet, so such an account
is refused with a sentence, which the form for a new account shows too; `codex`
would run with the user's own login instead. Once somebody does, sign-in, sessions
and checks work, without another switch:

- The Codex runs with OpenAI's token sharing as its provider and asks talia for a
  token every 30 seconds (`talia-sign-ins`). `ACCESS_TOKEN`, `OPENAI_API_KEY`,
  `OPENAI_BASE_URL` and the person's own arguments are left out. Every account but
  `codex` has its home in `<state>/providers/codex/<id>/shadow`.
- The models are those OpenAI lists for the account (`status/managed.rs`), with what
  the running Codex says of those it knows.
- A turn names no service tier, and Codex is not told about agents of its own: they
  are off, as OpenAI refuses them with a shared subscription.
- The program is held while a session runs from it.
- Upstream also marks the first state of such an account in its cache, and asks each
  project's folder for its skills with the kept login. talia does neither.

`tests/oracle/managed.mjs` records what upstream's provider list says of such
accounts; `tests/it/managed.rs` compares. No real Codex has run this way.

Codex lets one app-server write to a thread, for as long as it is loaded there
(`thread-writer-locks`, which the homes share). So the first account lets go of a
thread before the second resumes it: `session/unload.rs`. Threads that are idle
for long are unloaded the same way. When Codex refuses `thread/unsubscribe` and
then says `notSubscribed`, the handoff waits for the ten seconds of the session
manager, as upstream's does. Archiving the threads of finished tasks in
Codex (`archive`) is missing; they are only unloaded.

`talia-terminal` gives a terminal of such an account the same two variables.

## Undo, forks and another server's threads

`session/rollback.rs` is the only code that makes Codex forget something
(`thread/revert`), and `session/fork.rs` the only one that copies
(`thread/fork`). Codex keeps no turn it was told to forget, so the oldest turn to
forget always comes from the list Codex itself gave a moment before: with a turn
that stays, only when that turn is in the list; without one, only among turns
this server recorded, as the conversation may have begun in Codex. Threads with
the old history (before Codex 0.156) are refused.

A thread that came with `talia import` is used by T3 Code too. Upstream has no
such case. talia never continues or cuts such a conversation: the first resume or
undo asks for a copy, which is the thread's own from then on (`Host::is_shared`).
The copy keeps the ids of the turns (upstream's recording
`thread_merge_back_siblings` shows it). A thread that a user brings in from Codex
itself (`importedNativeThread`) is continued in place, as upstream does.

`thread/fork` has the two minutes of every request, upstream's has no limit.
Undo does not stop running subagents yet: there are none.

## Proof

- `parity/run 16-codex 17-codex-items 18-codex-restart`: both servers run against
  `parity/fake-codex/codex.mjs` and are compared step by step. That fake was
  written from the protocol schema and upstream's code, not from a recording of
  Codex. It shows that talia does what upstream does with the same lines, not
  that Codex sends these lines.
- `parity/run 40-codex-undo 41-codex-fork 42-codex-own-thread`: undo before and
  after a restart, forks of an earlier and of the last answer, and a conversation
  held in Codex itself. `tests/it/history.rs`: what Codex is told, page by page.
- `src/home_tests.rs`: homes, arguments and errors, compared with what upstream's
  functions make of the same files (`tests/oracle/home.mjs`), and that nothing
  real is ever gone. `tests/it`: `codex` played over pipes, for a thread that goes
  to another account and back, and for the status. `parity/run
  30-codex-account`: the same way there and back with both servers (the scripted codex keeps the writer locks). Its order of
  events varies by chance in two places, which the scenario names.
- `src/oracle_tests.rs`: what approvals say, answers, permissions, the default
  effort. `tests/oracle/regenerate.sh` records them from upstream's functions.
- The walk's step "a thread of Codex".
- The real `codex` was never started and no real turn was made.
- Not used yet: `apps/server/testkit/fixtures/*/*codex_transcript.ndjson` in
  upstream's checkout, about 100 recorded sessions with the expected outcome.
  Replaying them through `events` is the best next proof.

## What is missing

- Subagents and collaboration items, goals, `/compact`, `/feedback`; the list of
  slash commands is empty. Titles written by Codex. Prompt suggestions.
- A form of an MCP server: accepted from its defaults in full access, otherwise
  cancelled, without a card. Asynchronous agent messages with questions are shown
  as messages only. The old `execCommandApproval` and `applyPatchApproval`
  requests are answered with "method not found".
- Usage limits and version advice in the provider list, the skills of one folder, the configured defaults
  of service tier and Cyber Access, installing (`canInstall` is false).
- A second try for a turn refused because Codex is overloaded, or because the
  thread is just closing. Reading the config again after servers were removed.
  Giving the context back after a compaction by Codex before 0.171. MCP apps.
  Audio as audio. Embeds of generated images are simplified.

Order the coordinator set for what is left: the recorded sessions (see Proof),
then rollback, fork, imported threads and history; cards for MCP forms and
asynchronous questions; limits, version advice, titles, a folder's skills and
`/compact`; subagents, goals, `/feedback` and the second try. Number new parity
scenarios from 31.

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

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
- Compaction beside the turn (`backgroundCompactionEnabled`, Labs): Codex does it
  itself and is told so as a session opens (`talia-sessions`). Upstream also
  reloads a loaded thread when the switch is turned; here that waits for the
  session to close.
- Approvals of commands, file changes and permissions, questions, the four
  runtime modes, plan mode.
- Of a request for permissions only what upstream's decoder knows is asked for and granted
  (`approvals::known_permissions`); a kind that a newer Codex adds is left out, and a request
  that cannot be read is refused without asking.
- The same thread after a restart of the server (`thread/resume`).
- The provider list: account, models and their options.
- An account with a home of its own (`shadowHomePath`): `home.rs`, after
  `CodexHomeLayout.ts`. See below.

## MCP apps

As upstream's `CodexAdapter`: a finished `mcpToolCall` with a `ui://` document
keeps its row running while the document is read (`mcpServer/resource/read`,
20 seconds), also past the end of its turn; a turn that is stopped or fails
leaves a plain row and no document (`events/apps.rs`, `session/apps.rs`). The
app's requests are `mcpServerStatus/list`, `mcpServer/tool/call` and
`mcpServer/resource/read` of the thread, which is resumed if Codex unloaded it.
Codex has no permission rules to ask: `mcpServer/tool/call` runs what
`talia-mcp` let through, as upstream. `parity/run 76-codex-mcp-apps` and
`it::apps`; only against the scripted `codex`.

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
(`managed.rs`). It runs on the Codex that `talia-install` provides through
`managed::Programs` (the person's own `codex` when it serves, else the server's own
download). While none is there, a session is refused with a sentence.

- The Codex runs with OpenAI's token sharing as its provider and asks talia for a
  token every 30 seconds (`talia-sign-ins`). `ACCESS_TOKEN`, `OPENAI_API_KEY`,
  `OPENAI_BASE_URL` and the person's own arguments are left out. Every account but
  `codex` has its home in `<state>/providers/codex/<id>/shadow`.
- The models are those OpenAI lists for the account (`status/managed.rs`), with what
  the running Codex says of those it knows.
- The check says nothing of newer releases: it names the program it ran
  (`ProviderStatus::program`), and `talia-maintenance` offers the update of the
  one that the server installed.
- A turn names no service tier, and Codex is not told about agents of its own: they
  are off, as OpenAI refuses them with a shared subscription.
- Whatever starts a `codex` (a session, a check, the skills of a folder, a title) gets
  its instance from `Host::ready`: with the kept login, or not at all. A new caller has
  to do the same, or the person's own login pays.
- The program is held while something runs from it.
- A sign-in or sign-out ends a title that is being written (`Ready::pass`), as it ends
  the sessions. Checks only start with the login, as upstream's do.
- Upstream also marks the first state of such an account in its cache. talia does not.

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

## A login in a terminal

`codex login` and `codex logout` rewrite `auth.json` behind the server's back.
`login.rs` watches the home an account keeps it in (`CodexDriver.ts:480-560`),
and the folder around it, so a home that is made or replaced later is watched
too; a missing one is looked for every second. Reading the file does not count,
so the check that follows does not set off another. After 250 ms without another
rewrite the app-server that tells skills is stopped and the account is checked
(`ProviderStatus::outside_changes`, which `talia-providers` follows). At once
when the rewrite comes, as upstream:

- a session opened before no longer reports limits, and says for waiting tasks
  whether its login is still the account's (`is_usage_login_current`);
- a person looking at one of its threads no longer keeps its process
  (`SessionRuntime::viewed_idle_invalidated`, followed by `talia-sessions`).

Where no watcher can be made (a user's watchers are limited, and shared by all
programs), or it no longer answers, `auth.json` is looked at every two seconds instead.

The watch starts with the first check of an enabled instance. An account whose
login the server keeps has none. One difference: the folder around a home that
could not be watched at first is tried again when the home turns up.

Proof: `tests/it/login.rs`, on real folders with the clock in hand, after
upstream's cases in `CodexDriver.test.ts`.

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

`thread/fork` has two minutes, upstream's has no limit. What undo asks
(`thread/read`, `thread/turns/list`, `thread/revert`) has none, as upstream's.
Undo first stops the subagents of the thread whose turn still runs, and their
commands; when Codex does not confirm that in ten seconds, nothing is undone. A
background command of a subagent that is done already goes on, as upstream's
does.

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

## Questions of MCP servers and in messages

`elicitation.rs` turns an MCP server's question into a card (which app asks, its
buttons, what each answer sends back), after `CodexMcpElicitation.ts`; the
expectations in `tests/fixtures/elicitation.json` come from that file. Full
access answers yes at once. A lasting yes to one of the server's own tools is
kept in the settings (`rememberCodexMcpToolApproval`, through the port
`SettingsWriter`), because Codex's own configuration does not have these servers;
any other lasting yes is Codex's to keep. A completed agent message with
`delivery: "async"` and questions is a card whose answer is sent as a message.
Proof: parity scenario `43-codex-forms`, walk step "questions in Codex".

A question of the server's own tools (matched by server and message in
`McpSessions::approvals`) is shown even in full access, is never remembered and
carries `pushHooks`; the person's answer is left with the request
(`it::own_questions`).

## Subagents

A subagent is a thread of Codex's own on the same app-server. `events/agent.rs`
says what one is and which records it makes, `events/subagents.rs` when: a
`collabAgentToolCall` (older models) or a `subAgentActivity` item (newer ones).
A `thread/started` is not looked at, as upstream. A turn that starts in a thread
nothing named yet waits until something does (`Early`); whatever else such a
thread says before that is dropped, as upstream. Its turns go through the same `events/` code as the
person's, with `Turn.subagent` set, into a thread of their own; its requests for
approval are shown in the thread the person wrote in. A subagent whose model
nobody named is asked for (`Action::ReadModel`, one `thread/read`).
Stop and undo end them all, also those that start meanwhile. A Stop
(`session/stop.rs`) tells every turn before it reports a refusal, and then ends
what is left here, so that nothing below a stopped run works on unseen. When it is
cut off (the session manager waits 15 s) or Codex does not confirm it in ten
seconds, it goes on by itself: it waits for the turn it was asked to stop, not for
the subagents, and then ends those that are left. A second Stop asks again. Two
differences from upstream: a refusal for a turn that has ended meanwhile is no
failure, and after a true refusal background commands are ended as well (upstream
leaves them running). An ended turn is kept while a subagent below it works,
because its questions belong to that turn. One that ends after
its turn asks for a new one (`ProviderContinuation`), as Codex tells nobody.

Proof: parity scenarios `45-codex-subagents` (one, one inside another with a
request, one spoken to again, before and after a restart, Stop),
`46-codex-late-subagent`, `47-codex-undo-subagent`; walk step "a subagent of
Codex"; and `49-codex-agent-tools` for the tools of older models.

## The provider list, short texts and `/compact`

- `status.rs` checks an instance: account, limits, models, skills, and what the
  user's Codex configuration sets as defaults (service tier, Daybreak).
  `routes.rs` decides whether the login's quota is what gets spent: with another
  endpoint configured, no limits are read. After a ChatGPT login the models are
  listed again once the app-server has renewed `models_cache.json`.
- `catalog.rs` holds what upstream ships about Codex versions and models
  (`data/catalog.json`): the rating of the installed version, which models are
  old, which need a newer Codex.
- The limits alone and the skills of one folder each start an app-server for the
  one question; upstream keeps one warm for 30 seconds.
- `text/bare.rs` asks without any tool, for a report about talia (`talia-report-sender.md`).
- `text.rs` writes titles, branch names and commit messages with one run of
  `codex exec`, with every MCP server, plugin and hook of the user off.
- `/compact` is `thread/compact/start`; Codex makes a turn of its own for it.

Proof: parity scenario `44-codex-provider`, walk step "a shorter context in
Codex".

## Around it

Installing and updating are not here: `talia-install` runs OpenAI's script and keeps
the server's own download, `talia-maintenance` offers updates, and `talia-sign-ins`
redeems a banked reset of the limits (`credits.rs`).

A check's app-server that still runs git or ssh for plugin marketplaces is left to
finish, for a minute at most, while the answer is shown (`Control::busy`, only where
there is a `/proc`). The skills of folders are read by one Codex that stays for thirty
seconds (`helper.rs`).

## A second try

`events/again.rs` and `session/again.rs` (`retryTerminalFailure`). When Codex
gives a turn up because its model is overloaded, a new turn without a prompt goes
on in the same run after 2, 4, 8, 16 and 30 seconds; the thread shows one row
that counts the tries. The same, twice, after an interrupt that came too late for
Codex's upstream connection. `Events.runs` keeps which native turns make up a
run: a Stop, a steer and a subagent can still name an earlier one. Between the
end of one turn and the name of the next the run is in `Events.continuing`; a
Stop then keeps the next turn from being sent, or stops it once Codex names it. A
steer waits for the next turn. Proof: `tests/it/again.rs`, after upstream's own
cases, and parity scenario `48-codex-overloaded`. Scenario `49-codex-agent-tools`
compares one wait for two subagents, one that fails, `closeAgent` and
`resumeAgent`.

## Goals

`/goal` never reaches Codex as a prompt: `session/goals.rs` asks for the goal
(`thread/goal/get`, `set`, `clear`) and `events/goals.rs` keeps what is known of it.
Codex goes on with an active goal in turns it starts itself, milliseconds after
the last one, with the settings of the turn before. So:

- A new goal is set paused, the first turn is this server's, and then the goal is
  made active. Nobody sees the states between (`Hidden`).
- A turn that ends well while the goal is active says nothing yet. The next turn
  joins the run; without one in five seconds the goal is paused and the run ends.
  When a delegated task will wake the thread (`goal_may_wait`), the goal pauses at
  once with `resumeOnWake`, and the message that wakes the thread makes it active.
- A Stop pauses the goal first, for one second at most, and then ends the turn that
  runs by then.
- A turn of a goal that no run owns is stopped and its goal paused. After a restart
  Codex starts one as soon as the thread is loaded. That one is stopped too, but the
  goal stays active for the run that was cut off (`Load`), whose prompt names it.
  When that run ends without a turn, `end_restart_load` pauses the goal
  (`talia-cmd-queue`), and so does a continuation that is not made again
  (`talia-recovery`, `carry_on.rs`).

Proof: `tests/it/goals.rs`, parity scenarios `50-codex-goals` and
`51-codex-goal-restart`. A goal that waits for a delegated
task is only in `tests/it/goals.rs`. Codex tells of a changed goal right behind its
answer; when that is handled first, a thread is shown twice, in upstream too.

## What the person may write next

After a run that a person started, Codex is asked for their next message in a turn it
forgets (`thread/sample`, `session/suggest.rs`), if the setting is on. Codex writes no
file about it, so its tokens go to `<state>/usage/codex-samples`, where `talia-usage`
reads them. Proof: parity scenario `52-codex-suggestion`.

## Attached audio

A model that hears (`supportsAudioInput`) is given an attached `.wav`, `.mp3`, `.m4a`,
`.ogg` or `.webm` as `localAudio`, with a message and with one into a running turn
(`src/audio.rs`, upstream's `CodexAudio.ts`). The file must hold what its name says, and
all the clips of a message must fit Codex's limits, or none is sent. Nothing is said of a
file that is not sent, as upstream: the message carries its path either way. Proof:
`src/audio_tests.rs` (upstream's answers for made-up files, `tests/oracle/audio.mjs`, and
the limits of upstream's tests), parity scenario `84-codex-audio`.

## What is missing

Every case of upstream's tests, with the test that shows it, is in
[talia-codex-cases.md](talia-codex-cases.md).

- The plan that a turn's limits name (`usageAuthLabel`) does not relabel the account:
  `ProviderStatus::reported` carries the windows only (`managedProvider.ts:430-470`,
  `talia-providers`).
- A picture that a reply shows with an `<img>` tag is embedded once more.

A question of an MCP server that needs text from a person is cancelled, as upstream
does.

## Loading and archiving

- Codex keeps the config that a thread was loaded with. Before each turn the config is
  read again, and when a server is gone from it, or the user switched the compaction
  beside turns, the thread is let go and loaded anew (`refresh`, `session/threads.rs`).
- Codex archives the thread of a delegated task once its result was delivered, and no
  other (`talia-sessions/src/idle.rs` decides, `session/unload.rs` does it). It is asked
  first whether an earlier session did it. When it fails, the thread is only unloaded.
  So is one that another server on this machine goes on with (imported data).
  A resume, a fork, an undo and a turn take it out. talia's own archive does not touch
  Codex.
- History of other agents goes in as items (`thread/inject_items`,
  `session/context.rs`), and so do the notes that Codex before 0.171 forgets when it
  compacts.
- What a version can do is in `Version` (`session/mod.rs`).

## A version that is too old

Upstream's manifest rates Codex before 0.149.0 broken. The check still learns the
version from `codex --version`, the provider list warns, and `talia-sessions` opens
no session of it (`BrokenRuntimes`, `talia-providers`). Proof: `tests/it/status.rs`,
parity scenario `53-codex-too-old`.

## Deliberate differences

- A turn that an earlier run left open (a Stop came before the server had read that
  the turn began) is stopped before the next one is sent (`end_orphan`,
  `session/turns.rs`), as `talia-claude` does. Upstream sends the new turn beside
  it, Codex answers with the old one, and every later message is refused.
- The texts Codex gets leave out what speaks of MCP tools talia does not have.
- `parity/ignored.tsv` leaves out these texts and the `durationMs` of steps.

## Surprises

- The status check starts the installed `codex app-server` with the user's own
  Codex home to read account and models, as upstream does. It calls no model.
- After a resume Codex does not repeat the model, so `thread/resume`'s answer has
  to be kept, or the turn's token usage names none.
- A default effort can come from upstream's own table, not from the catalogue:
  a custom entry of `gpt-6-astra` gets `medium`.

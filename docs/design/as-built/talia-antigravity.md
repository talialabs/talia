# talia-antigravity

Google's Antigravity (`agy acp`) on top of `talia-acp` (T49). Upstream:
`AntigravityAdapter.ts`, `provider/Drivers/Antigravity*.ts`.

## What exists

- `launch.rs`: the profile of an instance
  (`<state>/providers/antigravity/<sha256 of the instance id>`), its environment and
  the command. Never the user's own `~/.gemini`.
- `flavor.rs`: sign-in, model and thinking level, modes for a policy, errors in words.
  `steer.rs`, `questions.rs`, `prompt.rs`: a message into a turn, the agent's questions,
  files with a message.
- `subagents.rs`: which calls start a subagent or a swarm worker, and what they say of it.
- `normalize.rs`, `edit.rs`, `bounds.rs`, `files.rs`: the agent's reports in the general
  form: titles of its tools, edits as diffs, `update_steps` as the plan, long output cut.
- `session_files.rs`: the folder `agy` recorded for a session, read from its database, so
  that a session of another folder is not resumed. `spawner.rs`: each launch has a mark of
  its own, so that what `agy` starts in process groups of its own ends with it.
- `links.rs`: Google's link in what `agy` prints or opens in `$BROWSER`. Without a sign-in
  that shows it (`talia-sign-ins`), `agy` is ended and the thread says to sign in. What it
  opens in `$BROWSER` may also be the sign-in of a tool, such as an MCP server or `gcloud`:
  only a link that `authorization.rs` takes for `agy`'s own ends it.
- `profile_mcp.rs`: the MCP servers of the profile and its plugins, whose names are not
  given to a session again. The first prompt of a process waits up to ten seconds for them,
  and a message sent meanwhile waits behind it (`talia-acp`'s `opening.rs`). A release older
  than 1.5.1 is refused when it greets, as in the provider list.
- `records.rs`, `at_work.rs`: what `agy` writes about its subagents, and who of them still
  works, sleeps or was killed by it, and whether a reply of `agy` is still to come. A
  resumed session is not cancelled while a child works, a turn stays open while one does,
  and a sleeping swarm worker that wakes gets a turn.
- `managed.rs`: the runtime that the server downloads (`talia-install.md`), used where no
  `agy` on `PATH` serves. `on_path.rs` asks every `agy` on `PATH` for its version and
  `acp --help`, up to the first that serves; one that does not say is run only when there
  is nothing else.
- `usage_probe.rs`, `usage_limits.rs`, `usage.rs`: what the Google account has left and whose
  it is, by `agy usage --json` with a copy of the profile's login in a folder of its own that is
  removed once `agy` has ended: also on a timeout, a sign-in, changed settings or a server stop,
  and at the next start after a kill. Only with usage access; a key or an Agent Platform has no quota. A check
  does not wait: it shows the last reading and the list is restated when the next ends, at most
  every five minutes, at once for another account or a person who asks. A client that asks of
  itself (`fresh: false`) starts such a reading and does not wait. `usage_probe.rs` alone
  opens the login.
- `skills/`: the skills the composer offers, from the folders `agy` reads them in
  (`AntigravitySkills.ts`), beside its built-in ones that it lists as commands.
- `transcript.rs`: what a subagent thought, did and answered, from the transcript `agy` keeps of
  it, and which transcript belongs to which call. `talia-acp` follows it while the subagent
  works and reads it once more, a few times if the closing reply is late, when it is over.
- `child_work.rs`, `native_work.rs`: what the helpers of a subagent did, for the view of its
  thread (`orchestration.getNativeChildWork`, which every provider's thread asks and only
  Antigravity has records for).
- `text.rs`: titles and other short texts, asked in a session of their own in an empty folder
  that may use no tool and is removed afterwards. Not for a profile with global hooks or MCP
  servers.
- `outcome.rs`, `beside.rs`, with `talia-acp`'s `session/watch.rs`: a prompt that fails
  behind `end_turn` fails as the session's log says, and is sent on once where the connection
  dropped after the model had answered; one that says nothing for 15 minutes is given up, one
  whose reply the log has complete 10 seconds after it ended is completed; a swarm worker or a
  command of one that still runs holds the deadline. The finished turn names the model that
  the transcript reports.
- `storage.rs`: an `agy` that left with status 2 and logged a full disk or database says so.
- `status.rs`: its place in the provider list. `catalog.rs`: models, modes and commands
  learnt from sessions, kept in `<profile>/talia-catalog.json`.

`agy` cuts the inline result of an MCP tool at about 10 KB. Upstream meets that in two
places, and talia in both: `tool_search` keeps its schemas under 8000 bytes (`talia-mcp`,
`exposure.rs`), and what a thread shows of a call of the server's own tools comes from the
MCP endpoint where `agy` reports nothing or a summary (`talia-acp`, `session/recovery.rs`,
also through `tool_call`). The model itself reads the cut result, as upstream.

## What differs from upstream

- The profile is talia's own, so a login made in T3 Code or in a terminal is not in it:
  sign in under Settings > Providers (`talia-sign-ins.md`).
- Until a sign-in, a sign-out or a session has told whether somebody is signed in, talia
  opens one session in `<profile>/talia-probe`, which also tells the models. Upstream says
  "not checked yet" and has none. No such session opens while somebody signs in or out
  (`Catalog::look`, `Catalog::setting_up`). Such a session also opens once after the
  server's own runtime has been installed or updated, to learn its models.
- A session that starts does not read the limits; the next check does.
- The folder with the copy of the login is `<profile>/talia-usage/…`, not in the temporary
  directory, so that a start can remove what a killed server left.
- A pre-release such as `1.5.22-rc.1` counts as 1.5.22; upstream refuses it, here `agy` answers
  for itself.
- `agy usage` runs without `DISPLAY`, so that no browser can open on the server's machine.
- A turn of an earlier run that is still open when the thread's next run starts is stopped
  first (`end_orphan`, `talia-acp`, so every ACP agent): a Stop can end a run before the
  server has read that its turn began. Upstream refuses the new turn with
  `previous_turn_active`; a turn the agent goes on with by itself is still refused so.
- The follower of a subagent's record is one for all its runs; a reply that a parked worker
  wrote between turns is read when it is seen to have ended.

## What is missing

(The history of the Usage page is `talia-usage`'s.)
The parent's inbox is read into memory whole; upstream reads it as a stream. Importing
`agy`'s own conversations and their usage is `talia-import`'s.

As upstream, a record that cannot be read counts in different ways: a cut-off stop notice,
transcript or roster keeps a child at work, but a cut-off subagent record or child's inbox
drops that child, and one unreadable message in the parent's inbox drops every child that
is not a swarm worker. A cancel then ends their work, and a turn does not wait for it.

A command that `agy` starts in a session of its own with a cleared environment carries
no mark and lives on. So does any `setsid` child of `agy` after a crash of talia itself:
no later start looks for the mark of an earlier one.

## What only a real session can confirm

Real `agy` 1.6.1 was asked for `--version`, `--help` and one `initialize` with an empty home;
the shapes of the rest come from upstream's code and tests, and `parity/fake-agy` repeats them.

- The answer to `authenticate` without a login, and that it does not wait for a browser.
- The titles and inputs of 1.6.1's tools, its modes and options.
- When `usage_update` comes, and how both prompts are answered after a message into a turn.
- `session/resume` of an old conversation, and `session/cancel` during a command.

## Checked by

`tests/it` against upstream's own functions (`tests/oracle/regenerate.sh`; the watch itself by
`tests/it/watch.rs`, after upstream's adapter cases), `parity/run`
19 to 23, 33 to 36, 59, 69 and 70 (23 compares a worker's transcript and its helpers, 59 a title,
69 undo and a fork, 70 an imported thread), and the step "a thread on Antigravity" of `crates/talia-server/tests/web/walk`.
A test with real processes checks that nothing survives the agent.

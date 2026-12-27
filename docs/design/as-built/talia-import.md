# talia-import

Two ways in, one copy. `talia import [--from ~/.t3] [--to ~/.talia] [--replace]` makes a new talia of another server's
home, in which nothing goes on that the other server still does. `merge/` brings what is not here yet from such a copy into
a talia in use, asked for by an agent (`talia_import` in `talia-mcp`, which agents know as `import_from_t3_code`). For users: `docs/running.md`.

| File | |
|---|---|
| `lib.rs` | the order of things: checks, copy into `userdata.importing-<time>`, migrate, park |
| `place.rs` | the last step: old and new change places |
| `source.rs` | reads the source; copies its database |
| `newer.rs` | brings the copy of a newer T3 Code's database back to what talia knows |
| `files.rs`, `settings.rs` | attachments, themes, keybindings, settings; what is left out |
| `antigravity.rs` | the conversations of `agy`, without its login |
| `park.rs` | stops all work in the copy |
| `no_project.rs` | "No project" gets the target's folder |
| `unreadable.rs` | threads with a record that cannot be read |
| `shared.rs` | `imported.json` and `ImportedWork`: what both servers still use |
| `sign_ins.rs` | the issue trackers to sign in to again |
| `report.rs` | what the command prints |
| `legacy/` | threads in T3 Code's old format, converted by the server (not by the command) |
| `merge/` | the import into a talia in use: `mod.rs` the order of things, `look.rs` what would come, `rows.rs` the rule of each table, `files.rs`, `journal.rs` (`importing.json`), `report.rs`, `port.rs` (`dyn AppImport`) |
| `access.rs`, `steps.rs` | linked machines, devices, sign-ins by name; what is left for a person after a merge |

## Works

- **Source**: only read, from a read-only connection: `readonly_shm` while there is a
  write-ahead log, `immutable` when there is none (then the file must not have changed meanwhile, or it tries
  again). Opening a database the usual way would leave `-wal` and `-shm` beside it. A database of any migration up
  to head is accepted and upgraded in the copy. A home that only has the first
  generation's `state.sqlite` is copied to `statev2.sqlite` and upgraded there, as upstream does at its first
  start; its threads are converted by the server (below).
- **Why there is a copy at all**, though the source is only read: its rows are brought to talia's migration, and the work in
  them is ended, which writes to them. Reading them out of the source thread by thread was looked at and not done: all of the
  upgrade would have to be written a second time for single rows, and one read transaction from start to end keeps the log
  of a T3 Code that is at work from being emptied, so that log grows on the same disk.
- **Three ways of copying the database** (`source.rs`, `How`), the first that this disk and database can:
  - *Shared*: the file system shares its blocks (APFS, btrfs, XFS; source and target on one disk): `cp -c` or
    `cp --reflink=always` of the file, then of its log, while a read transaction is open. It takes no room but for what is changed in it
    afterwards. Why the two are one state though T3 Code goes on writing is at `share`; the test writes and empties
    the log without a pause. Not for a new talia from a file with `auto_vacuum` off: such a copy could never shrink.
  - *Anew*: `VACUUM INTO` from the read-only connection. Free pages do not come, and the copy shrinks on its own from then on. What the upgrade
    drops is given back in one step (`talia_store::shrink_copy`, without a log; `incremental_vacuum` looks through all free pages for each).
  - *Pages*: SQLite's backup in one step, only for a database that a damaged page keeps from being written anew. Then, with
    `auto_vacuum` off, written anew after the upgrade.

  Old pairing codes are in the free pages of a file that is copied as it is with `auto_vacuum` off: of 20 000 in a home at migration 25, most
  could still be read. Written anew they are gone. While a copy is made it says every five seconds how far it is, from the size the new
  file has: SQLite tells nothing meanwhile.
- **A newer T3 Code** (`newer.rs`): the pin is a nightly, and the stable versions go past it. Migrations after
  talia's head mostly add an index, a column or a table. So the copy is compared with an empty database at head
  (`talia_store::empty_at_head`) and brought back to it: tables, columns, indexes and triggers that talia does not know go,
  tables whose statement differs are made anew, and the ledger ends at head. What held something is
  named in the report (`table.column`). A table or column of talia's that is gone or of another kind
  refuses the import and is named; nothing is guessed. The threads of such a copy are all read once, also those at rest, because a
  record may say something talia cannot read. It is the shape that decides, not a list of versions, so a new T3 Code
  needs no new talia as long as it only adds.
- **Space** (`space.rs`): asked for before anything is copied, from what the database holds, its messages, its release, and
  whether blocks can be shared. `tests/space/measure` found the parts, with made-up homes of six releases (0.0.45 to the nightly) and up
  to six shapes on disks of their own (`space.yml`; ext4, XFS, btrfs, APFS): the worst of each, and 10 % on top, at least 256 MB. On Linux
  each import then ran on a disk with no more free than it asked for. What is asked for a stable T3 Code
  with 1 GB of attachments, in GB; in use, talia has 2 GB of its own (`what_is_asked_for`):

  | T3 Code's database | into | disk | before | now | of that stays | only while it runs |
  |---|---|---|---|---|---|---|
  | 12 | a new talia | APFS | 25 | 1.0 | 0.7 | 0.3 |
  | 25 | a new talia | APFS | 51 | 1.8 | 1.5 | 0.3 |
  | 12 | one in use | APFS | 51 | 11.7 | 8.9 | 2.8 |
  | 25 | one in use | APFS | 103 | 22.0 | 17.5 | 4.5 |
  | 12 | a new talia | ext4 | 25 | 15.1 | 13.4 | 1.7 |
  | 25 | a new talia | ext4 | 51 | 30.3 | 26.8 | 3.5 |
  | 12 | one in use | ext4 | 51 | 19.7 | 10.0 | 9.7 |
  | 25 | one in use | ext4 | 103 | 36.3 | 17.5 | 18.8 |

  A talia that shares blocks grows as either app changes its file. Used at the worst moment, in parts of the database (0.1.18, mostly tool
  outputs, without the copy of talia's own): new on ext4 1.0 at 3 GB; in use on ext4 1.1 at 2 GB, on APFS 0.25 at 3 GB. Converting the threads
  of 0.0.45 takes far more, up to 7.4 for one that is nearly all messages.
  - XFS sets blocks aside for a file that grows, and gives them back when the disk is short: what is measured there with room is too high.
  - A btrfs that is really full kills the process with SIGBUS, as SQLite maps its `-shm`. That is as any kill: nothing of T3 Code is
    touched, and the next import removes the rest.
  - Looked at and not done: deleting the rows of the copy as their threads arrive, a smaller way back than a whole copy of talia's own
    database where blocks cannot be shared, and leaving out a new talia's event log.
- **One import at a time** on a target: a `flock` on the folder itself, from before leftovers are removed until
  the new state is in place; it leaves no file and goes with the process. A server asks for it
  (`talia_import::is_running`) before it writes into `userdata`, and while it is held does not start: one
  sentence, exit code 78, no waiting. `place::put` refuses a new state folder without a database.
- **Target**: empty, or `--replace`, which keeps the old state folder as `userdata.backup-<time>`. A server that
  runs on it is refused at the start. The import holds the owner lock of `userdata` from its start to its end,
  also in an empty folder, for which it makes `userdata` with the lock in it, so that no server of another
  version starts either. A `userdata` with only that lock, logs and empty folders (a killed first import, a
  server start that was refused; empty `caches` and `worktrees` beside it too) counts as no `userdata` and is
  exchanged. Of the old folder only the lock and empty folders are removed: if anything else is in it, also what
  came in while the import ran, it becomes `userdata.backup-<time>` and the report names it. A `userdata` that
  something is mounted on cannot be exchanged and is refused at the start (not tried with a volume of a
  container). A refused or failed
  import leaves the target as it was: the folders that this run made for it go again while they are empty
  (`remove_dir`; only the lock of a `userdata` made by this run is removed with it), and one that was there stays (`tests/it/refused.rs`). A run that is
  killed cleans up nothing. Old and new change places in one step (`RENAME_EXCHANGE`), so an import that is killed
  leaves one of them there; only on a file system that cannot do that are there two steps, and between them
  no `userdata`: a server that starts so warns and names the backup (`left_aside`). Between the steps the new
  copy is `userdata.backup-<time>.swapping`; a kill after the swap leaves the old data under that name.
  All of this is about `--replace`. A kill between the last renames of a first import leaves, with the exchange,
  the whole new copy as `userdata.backup-<time>.swapping` (a server may name it as the old data); without it no
  `userdata`, a backup folder with nothing of anyone's and `userdata.importing-…`. The next import then says that
  the folder is not empty; the source is untouched.
  Only `userdata` is replaced:
  talia's own worktrees stay below its home.
- **Copied**: the database, `attachments`, `themes`, `keybindings.json`, `settings.json`, the Usage page's saved
  reading and price list (`usage-*.json`, so that deleted transcripts still count). Files are never
  hard-linked, since each server writes and deletes its own; `fs::copy` shares blocks on file systems that
  copy on write. Attachments are addressed by id, so no path needs rewriting.
- **Antigravity**: `agy` keeps conversations and login in one folder, `providers/antigravity/<sha256 of the
  instance's id>/antigravity-acp`. talia names it alike, so a thread finds its session there. An allow list copies
  what upstream's `removeAntigravitySessionFiles` names: `conversations/<id>.db` (by SQLite, as the database, since
  `agy` may have it open) and `.meta`, `annotations/<id>.pbtxt`, `brain/<id>/`. Links are not followed. All other
  entries of these three folders are named in the report; the login, settings, logs and everything else beside
  them stay behind, and the report names the accounts to sign in to again. The saved reading of the Usage page has the
  conversations under their paths, which are rewritten: talia forgets those outside the folders it reads.
- **Not copied**: secrets, sessions, pairing links and sign-ins (rows deleted with `secure_delete`), the
  environment id, logs, caches, browser artifacts, workflow definitions. Each secret that settings name is listed.
- **Both databases there**: only `statev2.sqlite` is taken, as upstream does. Threads that only `state.sqlite`
  has (an older app run again) are counted and said; one that cannot be read is said too.
- **Issue trackers** (`sign_ins.rs`): the added accounts and the bindings are kept, no key. The report lists each
  sign-in to repeat (first account, added account by its place in the settings) and the projects that read it.
  Which first accounts had a key is told from the names of the source's secret files, as upstream names them
  (`tests/home/secret-names.mjs`). The web app shows such a row as not connected, and a key entered there goes
  to the same account id (`talia-issues`, `tests/it/trackers.rs`), so the bindings work at once. Such a row has
  no account name, and upstream's app offers no way to remove it before somebody signs in.
- **Settings with their default again**: those that make a server remove, pull or update something shared by itself,
  those that hold a path or an address outwards, and "Delete old tool calls", which talia asks about itself.
- **Parked**: `Recovery::recover` with continuation off ends the turns as after a crash. Then the queue, unread
  steers, delegated tasks, limit waits (also the note that a settled thread keeps of one), guest links and pull request watches are ended by events. Schedules are
  switched off, and so is "Automatically pull" of each project (in the settings; in the project's row until T3 Code has
  moved it there). The report names both, and the webhooks, which lose address and secret; outbox effects, wakes, workflow runs and settle scripts that wait are deleted. Queued messages are
  cancelled, not held: a held queue goes on with the next message.
- **Moves to another machine** (`thread.handoff`): `pending` and `departing` (also `confirmingImport`, also
  archived) end as `failed`, with the reason on the thread and on the accepted request's card, because the server
  would take them up at its first start, fail them for want of a link and could start a turn to say so, or retry
  an unconfirmed import for ever while the thread takes no message. Nobody is told by a message. The report names
  them: the other app may finish the move. `departed` and `failed` stay, and so does a request nobody answered,
  which only a person's answer acts on. A departed thread's page leads to the other machine, so its history
  opens in talia only once that machine is linked again; the report says so. Open runs of deleted threads end
  too: recovery passes over them and the host counts them as work.
- **A record that cannot be read** in a thread at work: `recover_all` stops at the first such thread and names it.
  The import then ends that thread by its rows (every status, in the column and in the JSON) and starts
  recovery again. Left out (deleted in the copy) is one that still counts as at work afterwards, or that the thread list
  (`talia-shell`) cannot show: a row it cannot read empties the whole list. So the import reads the list
  once at the end, and if that fails asks for each thread alone, at work or not. The open runs of a thread that is
  left out end too: `talia-host` keeps the machine awake for every open run, also of a deleted thread. The report names each with the kind
  of record, not with the error, which may quote it. If all of the thread can be read, the failure is another one and
  refuses the import. A broken record that neither
  recovery nor the list reads is not looked for: it is copied as it is.
- **What talia does not have** (`not_here.rs`): the settings are read with talia's own schema, key by key, and what is
  not in the result is named by its place. One of a project that cannot be read is no error in the schema, it is
  missing: its entries are then read one by one, and only those that are unknown are named. Left alone is what a
  server reads before the schema: MCP servers in the short form of other agents. An agent that no crate here runs (an account of GitHub Copilot, and Grok
  Build, whose driver is still called `cursor`) is named with its threads, which can be read; its account does not stand
  among the settings that came, and nobody is asked for its keys. Copilot itself runs here, from the ACP Registry. A column of a newer
  database is said in words where a person can have seen what it holds, and left out of the report where nobody can.
- **"No project"** is the project whose folder is `<home>/scratch`. In the copy it gets the target's folder, so that
  the server knows it and makes no second one. Its threads keep the folders they have below the source's `scratch`;
  one that worked in that folder itself gets it as its own. The old `scratch` is a tracked folder of the project,
  because files are written and changes shown only in folders of a project, `talia-projects` makes projects of the
  threads' folders there too, and `talia-handoff` moves them. After an import of an import these two, and the
  return of a missing folder, know only the last home it came from. Homes imported before December 24, 2026 had two:
  the next start of the server merges them (`talia-projects`, `one_scratch.rs`).
- **Counted**: threads in the old format too, said as such, and of them only those that will be listed: each is
  read as the conversion reads it, and those that do not read are said apart. **Named**: attachments that were there before the
  database was copied and are gone afterwards, and Codex accounts whose login the app keeps itself (`setupMode: "managed"`).

**talia's own service** under the lock: systemd does not restart after exit code 78
(`RestartPreventExitStatus`), so the service stays stopped, also after the import, until `talia service restart`.
The launchd agent has `KeepAlive`: macOS starts it again every five seconds, each time refused, and then for
good once the import has ended. Not tried on a Mac.

## Into a talia in use

`Merger::look` says what would come and writes nothing; `Merger::merge` does it. The other home is copied, brought to head,
parked and its old threads converted beside the state folder (`userdata.merging-<time>`), all as for a new talia. That
copy is attached to the writer's connection as `stage`, and rows go from it into the tables here.

- **Only adds.** `rows::TABLES` names every table of the database and what becomes of its rows; a test fails for one that a later
  migration adds. A thread that is here stays as it is, also when it went on in T3 Code since (the report names those), and one that was
  deleted here stays deleted. Rows are inserted, never replaced; a thread with a row whose id is taken is left out whole and named.
- **What was removed here stays away.** `imported.json` keeps under `came` the settings, keybindings, files (themes, attachments,
  workflow definitions) and rows (scheduled tasks, widgets, issue trackers, viewed files, workflow runs) that came, as nothing here says
  later that they were there; of settings and keybindings also those that are others here, or the other app's would take the place of one
  that somebody removes. The settings and keybindings of a plain `talia import` are not in it: one that somebody took back since comes
  again. An import of before December 25, 2026 noted none of it: then whatever is older there than that import is taken to have come
  (`Shared::unnoted`). If the file cannot be read, nothing is imported.
- **Forks** show what was said before them from the rows of the thread that they go on from. T3 Code keeps those when it is deleted there, so
  they come along, deleted as they are (`Thread::begins_in_deleted`). If that thread does not come, or is here without the turn (it came
  before, and went on there), the fork does not come either. A side chat shows nothing of before, so there the turn does not matter.
- **Workflow runs** come whole: not the steps of one that is here, nor of one that began for the same reason (`workflow`, `idempotency_key`).
- **An old thread** whose transcript cannot all be converted is left out: `orchestration_v2_legacy_imports` says which.
- **Not brought**: the saved numbers of the Usage page (the report says so). And a session of an agent that T3 Code itself had made a
  thread of counts as here in the list of sessions, also when more was said in it since (its row of `provider_session_runtime` stays there).
- **Ids stay.** That is how the next import knows what is here, and how a thread finds its agent's session.
- **A session of an agent does not come twice.** Where threads here were made of all the sessions of a T3 Code thread
  (`agentSessions.importChosen`; those of its subagents do not count), that thread is left out and named (`rows::made_here`), unless it may say
  more (a session that never began, or messages of the old format, which are in no session) or one that comes goes on from it or worked for
  it: then both are here and the report says so (`twice`). Rather twice than missing. The other way round the list of the sessions has it as here already.
  The session that a thread had in the old format is only in `provider_session_runtime`, which a newer database keeps: `twice` and that
  list read it there too.
- **Each thread that came is told of** (`announce`), which writes its row once more from what talia knows of a thread: a field that only a newer
  T3 Code has is gone then (`lastResultAt` of the nightly of December 26), and the column `updated_at` has the thread's own time.
- **Projects** on the same folder are joined (also "No project"): the one here keeps its id, title and settings, and gets what it lacks
  (scripts, model, icon, added folders). `imported.json` keeps which id there is which here (`projects`), for the next import and for one
  whose folder changed. Where "Automatically pull" is on by default here, the new ones have it off before they are here
  (`SettingsWriter::hold_pulls`), as T3 Code's agents work in the same folders.
- **Settings and keybindings**: `talia-settings::take_in`, entry by entry; what is set here stays, and the report has both lists.
  Settings that talia cannot read (one value of a newer T3 Code is enough) do not come at all, and the report says at which place.
  Of the secrets only API keys are read, and only with the person's tick (below). Workflow definitions go to `workflows-imported`, where nothing runs them, but for `.env` files, which hold keys.
  Scheduled tasks come switched off.
- **The database is copied first**: `statev2.sqlite.before-import-<time>` (`talia-store`). The two newest stay. To go back: stop talia, and in
  `~/.talia/userdata` remove `statev2.sqlite-wal` and `-shm` and put the copy in the place of `statev2.sqlite`. Settings, themes and
  attachments that came stay, and do no harm.
- **Cut off**: every thread is one transaction, so there are only whole ones. `importing.json` is there from the copy of the database until
  the end; an import from the same home that finds it says that it goes on, and keeps and names the copy from before the first one (one entry
  for each home). It also tells the apps of threads whose rows it finds without an event. The stage of an import that was
  killed goes at the next start of the server or the next import. One import at a time in a server.
- **The apps hear of it while it runs**: `ProjectActions::arrived` writes an event for each project, the merge one `thread.created` for each
  thread (`cleanup`, so that it keeps its place in the list), `ScheduledTaskTools::arrived` has the tasks read again.
- **Checked**: threads, messages, turns and timeline entries of what came are counted in the copy and here; the report says "NOT ALL OF IT IS
  HERE" if they differ. The whole report is `userdata/imported-<time>.txt`; an agent gets at most twenty names of a kind.
- **What is left** (`steps.rs`), in the order to do it in: agent accounts, keys, MCP servers, issue trackers, machines, devices,
  T3 Connect, webhooks, drafts. Two only for somebody who moves for good: scheduled tasks and "Automatically pull".
- **API keys** (`merge/keys.rs`, `talia-settings::take_keys`): come only where the person ticked "Also copy API keys" in the app, which
  is off. The app names the thread that it is about to start for the import (`appImport.allowKeys`, talia's own, needs
  `settings:write` and `providers:manage`), and only an import of that thread brings them: a tick whose thread never started is nothing to
  another. With `allow: false` the app takes it back. It is kept in memory, for the usual home alone, and is taken when the import begins, as the caller may leave on the way; an
  import that failed gets it back. A restart forgets it. The agent's tool has no word for it, and the question on the card says each time
  whether keys come, how many at most and which (six names, the look has all). Only the places that the person was told of are read. If the
  tick went to another thread between the question and the yes, nothing at all is imported.
  - What comes: `config.apiKey` of Antigravity, variables that end in `API_KEY`, `textGenerators.*.apiKey`, the keys for speech. What does
    not: sign-ins, OAuth and self-renewing tokens, tokens of source control, server passwords, the management key of a usage source,
    secrets of MCP servers.
  - A key goes from secret file to secret file, through the settings' own save, and only into the same entry (address and all) that has
    none. An entry counts as the same when only secrets are different, so a second import with the tick can bring the keys of the first.
    A file that is a link, a pipe or longer than 64 KiB is left. An account that keeps something else than a key, token, secret or
    password as a secret gets none, as that may be its address.
  - A key that is typed into the other `settings.json` by hand and was never read by that server does not come, and neither does the saved
    one that it replaces.
  - The report has the places, never a key, also of those that did not come and why; what came or was here is no step. Agents that run
    with an account get its key in their environment, as with one that is typed in.
- **Secrets that stay there**: every other one, and API keys too without the tick. `Report::secrets` has the names. The other app keeps a
  variable or a header that nobody marked as a secret in `settings.json` in clear. `settings.rs` tells those that hold one by the name (a part that ends
  in KEY, TOKEN, SECRET, PASSWORD and the like) or by a key in the value (`sk-`, `ghp_`, `Bearer ` …), empties and names them, and marks
  them, so that what is entered again goes to the secret files. It is a list and not complete, and the question says so. None of them:
  numbers and switches (not under the name of a password), a path, and `${NAME}` alone or after a scheme, which a server fills in when a
  session starts. A server that was pasted in as other agents write one (`env` and `headers` as `{NAME: value}`) is read before the
  settings are, so its variables are listed first. A key inside of a command, its arguments, an address or a file of a workflow is not
  looked for: cut out, the entry would not work or not even be read. With the tick an unmarked key does not come either: only what lies in
  a secret file does.

Not copied and so not undone by the copy of the database: worktrees and branches, which both apps share.

## What both servers use

`imported.json` lists the threads, Claude sessions and folders of the source at the time of the import. Others ask
through `talia_kernel::ImportedWork`:

- `talia-claude` resumes a session of the list with `--fork-session` and a new id, which then is the thread's own.
  The task list gets a name of its own, and a rewind in an imported thread undoes none of Claude's memory files:
  the other conversation still counts on them.
- `talia-checkpoints` names the refs of an imported thread differently, reads the old ones and never deletes
  or overwrites them. Both servers would otherwise use one name for different turns.
- `talia-checkpoints` restores no files in a listed worktree, one that has a listed folder in it, or one below
  the source home, also not for a thread made since: the other server's agents may be changing files there, and
  going back to a checkpoint would remove all of it, untracked files too. Undo without files works.
- `talia-vcs` refuses to remove a listed worktree or one below the source home. Settling, archiving and
  deleting a thread change only talia's rows. An imported thread whose worktree is gone gets it back at the
  same path, below the source home, so the other server sees it too.
- `talia-git-actions` opens a pull request in such a worktree without moving it to the newest commit or running the
  setup script there, and switches a project folder of both only when nothing in it is uncommitted.
- If the file cannot be read, everything counts as shared.

Whoever builds automatic worktree cleanup, moving worktrees or settle scripts has to ask it too.

## Old threads

T3 Code converts the threads of its old format itself, in the background, and a database can be copied before it
is done: a thread then shows its latest two messages, or is not listed at all. `legacy::LegacyImporter` is
upstream's `LegacyV1ThreadImporter`, and `ImportFeature` runs it in every server:

- at `Phase::Recover`, a shell (record and latest messages) for every thread without one;
- at `Phase::Background`, once settlement's first sweep is over (`talia_kernel::FirstSweep`), the transcripts,
  one thread after the other, 50 messages to a write;
- at once through `talia_kernel::LegacyTranscripts`: before every command but the read state and settlement's own
  `thread.auto-settle` (`talia-engine`), when a client opens the thread (`talia-thread-stream`, `talia-peers`) and
  when its messages or items are read (`talia-reads`).

The order of conversion and settlement matters for the times. Settling sets a thread's `updatedAt` to now; each message converted
afterwards sets it to that message's old time, so an old thread that settles at a start keeps its place. Upstream's
sweep goes straight to the orchestrator, past `ensureCommandTranscripts`, and is there before the background
import. A thread whose two latest messages are all it has gets nothing more, and shows now on both. A thread opened
before the sweep reaches it, or settled by a later sweep (a branch whose pull request was not asked yet), is
converted first and shows now.

The reads of the handler that decides a command convert nothing (`Reads::records_as_stored`), as upstream's
orchestrator reads its store as it is: `thread.settle` asks for turn items.

The old tables are only read. A conversion that stops goes on where it was. Clients are told through the
lifecycle event `legacyThreadMigration`, their "Migrating threads" toast.

A thread whose old row does not read (a blank project id, bytes for a title, broken JSON of a pull request) is
left out with a warning and tried again at the next start; an error of the database still stops the start.
Upstream stops the start for both. Such a thread counts in the toast again at every start.

One difference more: upstream writes a shell and the note that its transcript is missing in one transaction. Here the
note comes first, so a stop in between leaves a thread without a shell, which the next start does.

## Proof

- **Released versions**: `tests/versions/homes` has a home for each of thirteen released T3 Codes (0.0.45, 0.1.0,
  0.1.10 to 0.1.18 and the nightlies of December 24 and 26, 2026), made by that version's own server with a scripted agent and
  made-up words, and what that server said of its projects and threads. `tests/it/versions.rs` imports each and
  finds the same again: titles, order, messages, pictures, groups, pins, snoozed, settled, archived; and that no key came
  along and no schedule is on. A new release: `scripts/heavy crates/talia-import/tests/versions/make 0.1.19`, or
  `--recent` for all that are not there yet; then `git add` the two files. It downloads the release, compares its checksum,
  and takes about a minute. What a release refuses (no groups before 0.1.16, no schedules in 0.0.45) is
  noted in its `.json`. `.github/workflows/import-versions.yml` does this for all new releases, of Claude Code and Codex too;
  its weekly clock is written and not switched on.
- **Into a talia in use**: `tests/it/merge.rs`. Every released home into a talia with threads of its own: what was here is the same row for row,
  what the release said it had is there. Again: nothing new. Killed (`abort`) at each of its steps in a process of its own and
  imported again: before, whole threads only; afterwards the same database as without the kill, and the first copy still there. Also joined projects, deleted
  ones, a thread that went on, ids that are taken. `talia-server`, `tests/it/first_turn/import_app.rs`: an agent asks, no, nothing; yes, everything, seen without
  reloading.
- By hand on December 25, 2026, in a browser on a made-up home of 0.1.17: a real Claude Code (2.1.353, Sonnet 4.6, asking for approval)
  given the words of the app's button looked, said what would come, asked with the card, imported, told what came and what did not and
  why, and began with the first step that is left.
- `tests/it/newer.rs`: a database with more than talia knows, and one that lost something.
- Old threads: `upstream/legacy.mjs` records what upstream's importer makes of the rows of `legacy-seed.mjs`,
  `tests/it/legacy.rs` compares talia's row for row. `talia-server`, `tests/it/legacy.rs`: import, open, write.
- Rows and schema after an upgrade from older migrations are upstream's: `talia-store`, `tests/it/parity.rs`.
- `upstream/prove <talia>`: upstream's server makes a calm and a busy home with the scripted `claude`. The
  import leaves the source as it was, the thread list and the threads answer as upstream's do on the same home,
  each thread takes a message, in a fork, and nothing else starts.
- `upstream/prove-antigravity <talia>`: upstream's server and the scripted `agy` make a conversation, which is open during
  the import. In the copy the thread first says to sign in, then the same conversation goes on.
- `upstream/prove-daily <talia>`: the same clicks on the same home, on upstream's server as it is and on talia after
  an import: a long thread, undo to before the import, undo with files in an old worktree, a new worktree, a thread
  whose worktree is gone, a secret entered again. What a person sees is the same, except that talia refuses
  the undo with files.
- `upstream/prove-settle <talia>`: that home, unused for ten days. The first sweep, right after the start, settles
  the same threads on both, also the one that had waited for an answer; the one whose turn the import ended
  counts as just used. (`talia-settlement/upstream/prove-first-minute` does it with many threads.) In a home that is in use the
  two can differ only for threads that work in T3 Code holds open, since that work has ended in the copy.
- `tests/home/make <folder> [--turns N] [--threads N]` makes the home of these; `--home <folder>` uses it again.

## Not confirmed

No real Codex has been asked to import; that its question reaches the person is tested with a scripted one. The run of
`import-versions.yml` at GitHub has never been started.

No real `agy` has reopened a copied conversation. From the text in the program of 1.6.1: it keeps an index of the
conversations (`conversation_summaries.db`) and reconciles it with them, so the index is not copied. Whether a
conversation needs anything outside the allow list is unknown.

## Surprises

- SQLite's `mode=ro` still creates `-shm`; closing the last connection of a database checkpoints it.
- Upstream's workflow engine makes `cluster_messages` and `cluster_replies` outside its migrations.
- The isolation check of a rewind with files knows only this server's threads. Two threads of one app are refused
  in a shared folder, so a thread of the other server has to count too.
- A worktree that the other server makes outside its home after the import is unknown here, and so not protected.
- A link to a thread names its environment, so links to the old server do not open in the copy.
- "Undo with files" is refused outside a worktree, by both servers.
- The newest nightly keeps the time a thread moved last only in the column `updated_at`; `payload_json.updatedAt` stays behind by
  milliseconds. `newer.rs` takes the column's where it is later.
- A comparison that passes can compare nothing: the first `prove-daily` found the same refusals and empty answers on
  both sides. It prints the values for that reason.

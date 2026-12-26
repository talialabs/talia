# talia-projects

Projects: their rows and events, `projects.mutate`, and what the rest of the
server asks about them.

## What exists

- `ProjectsFeature` serves `projects.mutate` (create, update, delete) with
  upstream's command ids, receipts, events, rows, answers and errors.
- The same over HTTP: `GET /api/projects` and `POST /api/projects/mutate`
  (`project/http.ts`). `upstream/http.mjs` records upstream's server answering
  them, `tests/it/http.rs` compares status, headers' framing and body.
- `faviconUpload` of `project.update`, talia's own (`src/pictures.rs`): the id of a pending upload
  (`attachments.createUploadUrl`) that becomes the project's icon. The server copies it to
  `<data>/project-icons/<sha256>.<kind>` and sets that as `faviconPath`, so upstream's web app draws it like any picture
  outside the project. No new method and no new right: both calls need `orchestration:operate`. The kind is read from the
  contents, never from the name (PNG, JPEG, GIF, WebP, AVIF, BMP, ICO, ICNS, SVG; up to 10 MB); an SVG is served with
  the policy of every icon. A picture that no project names any more is removed when a project gets another icon or is
  deleted. Only over RPC, not in `POST /api/projects/mutate`. The capability is `projectIconUploads`.
- Repository identity (`src/identity/`): upstream's resolver (`git`, `ssh -G`
  for an SSH alias) behind its cache, asked in the background by every read,
  and once for every project when the server starts, as upstream's startup does.
  `upstream/identity.mjs` records upstream's answer for 28 made-up
  repositories. "No repository" is looked up again once `.git/config` has
  changed, which upstream does not do: its first lookup is slow enough to see a
  remote added right after the project was made, talia's was not. The
  sidebar's list waits for that second look, because a page decides on the
  first one it gets (`/new?pr=`).
- `agentSessions.scan` (`src/history/`), the welcome page's "Find my
  projects": the folders in which Claude, Codex or Pi have sessions, from every
  account that is on, a linked worktree counted to its checkout, the server's
  own folders and temporary ones left out. `upstream/sessions.sh` records
  upstream's server scanning a made-up home; a test plants the same home.
- `agentSessions.import` (`src/history/import/`, upstream's
  `AgentSessionImporter.ts` and the reading half of `AgentSessionScanner.ts`):
  the sessions Claude, Codex and Pi left in a project's folder or a linked
  worktree of it within 30 days, newest first, at most 100 and 4 GiB a call,
  become settled threads with `historyOrigin: v1_import` and their latest 200
  messages. The next turn resumes the agent's own session. Importing again adds
  what was said since, never to a thread that was taken up here, and makes a
  deleted one anew (`dyn DeletedContent`, a new port, `talia-log`).
  **The other programs' files are only read**: opened read-only in
  `read.rs`, which leaves a file that changes while it is read.
  `upstream/make-transcripts.mjs` records upstream's parser on 51 made-up
  session files (`import/tests.rs`); `parity/scenarios/36-agent-import.mjs`
  compares the calls.
- `agentSessions.list` and `agentSessions.importChosen` (`history/list.rs`, capability `agentSessionList`),
  talia's own, for a person who chooses session by session. The list has every session of every agent that is on,
  by project, of any date (the scan's limits do not hold; 200 000 files, 8 GB read), with title, first words, time and how
  it stands to talia: `new`, `changed` (its thread is here and it went on since), `here`, `deleted`, or `elsewhere`:
  T3 Code has the session, so it comes with more by that import (`ImportedWork::sessions_elsewhere`, read from
  the database of `~/.t3` or of the home that was imported). Sessions whose folder is gone, or that ran in no
  project, are counted. The import takes the paths it is given, all messages of each instead of the last 200, as
  text only and without what Codex itself put before a prompt (the folder, `AGENTS.md`; upstream shows it as the user's words for the releases that write no `user_message` event), says how far it is, and ends with the counts and with each session that did not come and why.
  What `agentSessions.import` answers did not change. Test: `talia-server`, `tests/it/sessions.rs`, also on
  `tests/agents/homes`: what five released versions each of Claude Code and Codex wrote (the newest of December 25, 2026
  and those of two, four, six and eight weeks before) when a scripted model on the same computer answered them. A new release:
  `scripts/heavy crates/talia-projects/tests/agents/make codex 0.181.0`, or `--recent`.
- `ProjectActions::arrived` (`src/arrived.rs`): an event for each project whose row an import wrote, and a look for the
  repositories in its folder.
- `dyn NativeHistory` (kernel port, `import/native.rs`, upstream's
  `importNativeHistory`): opens the native session a thread is bound to through
  its adapter, admitted by `dyn SignInGate`, gives it two minutes, and writes
  what it replayed as run-less history under the thread's lock. Asked by the
  ACP registry's session import.
- It provides `dyn ProjectFolders`, `dyn ProjectShells` (the sidebar),
  `dyn ProjectActions` (`src/actions.rs`: what the agents' project tools read
  and change) and `Projects`. It needs `Store`, `Env` and `ServerOptions`, and takes
  `dyn ProjectSettings` and `dyn Dispatcher` if somebody provides them.
- The repositories inside a project's folder are listed as its tracked folders
  (`src/discovery.rs`, `WorkspaceFolders.projectFolders` and
  `syncFolders`), at most every 30 s for a project and its folder. One folder
  is looked through at a time, never the same one twice at once.
- With `auto_bootstrap_project_from_cwd` it adds the folder the server started
  in, once, in the `Welcome` phase. The same phase names the project and a
  thread of it for the client to open (`welcome.rs`): the oldest listed one,
  else a "New thread" launched through `ServerLaunches`. `talia start` asks for
  this, `talia serve` does not.
- Deleting a project with `force` deletes its threads first, one
  `thread.delete` each, with upstream's command ids.

- The folders the server manages (`project/ManagedProjectFolders.ts`,
  `src/managed.rs`): `projects.ensureScratch`, `projects.createNew`,
  `projects.createFromThread`, `scratchWorkspaceRoot` and `newProjectsRoot` in
  the server config, the decision of `thread.project.adopt-folder`, and
  `dyn ScratchFolders` (new port), through which `talia-launch` gives each No
  project thread a folder of its own.
  `upstream/make-managed.mjs` records upstream's names, files, icons, refusals
  and promotions; `tests/it/managed.rs` compares them.

- One "No project" after an early import (`src/one_scratch.rs`, not in upstream):
  a home imported before `talia import` moved that project has the imported one
  in `<source>/scratch` and one of its own. In the `RecoverDelegatedTasks` phase
  the imported one takes the other's threads, scheduled tasks and issue tracker,
  then in one transaction the other is deleted and the imported one gets
  `<base>/scratch`. Threads keep their folders and `updatedAt`; no file moves.
  Only a project older than the import counts as the imported one, and only one
  made after it as the other: a project that a person makes of the old folder
  later is left alone.
  A failure is logged and tried again at the next start. Not carried over: the
  settings, scripts, title and icon of the one that goes, and an unsent draft begun in it, which stays on
  the app's disk but is not shown. `talia-server/tests/it/one_no_project.rs`.

- `threads.moveWorkspace` (`src/workspace/moves.rs`, upstream's
  `ThreadWorkspaceService.moveWorkspace`): a thread goes to another project, to
  No project or to another folder on the machine, or its project follows a
  folder that was renamed. It sends `thread.workspace.move`
  (`talia-cmd-thread`), takes the scheduled tasks along, and touches no file of
  the user's. The capability `threadWorkspaceMoves` is announced.
  `upstream/make-move.mjs` records 32 requests with what upstream answers and
  sends; `tests/it/moves.rs` compares them.

- Cloning a repository as a project (`src/clones/`, upstream's
  `ProjectCloneTracker`): `projectClone.{start,cancel,retry}`,
  `subscribeProjectClones`, the capability `projectCloneTracking`, and
  `dyn ProjectClones`, by which `talia-launch` refuses a thread in a project
  that has no repository yet. Git and the forge are behind `dyn
  RepositoryCloner` (`talia-pull-requests`). Nothing is stored: a server that
  starts again knows of no clone, and a clone into the folder of the project it
  left behind is that project's. Upstream's recorded runs:
  `talia-vcs/tests/upstream/cases/launch-clone*.json`, replayed by
  `talia-server/tests/it/launches.rs`; the walk has
  `a repository cloned as a project`.
  Unlike upstream, git clones into `<destination>/.talia-clone-<32 hex>/repo`
  and what it made moves up when whole. Only that folder is ever deleted
  (`remove_staging` in `clones/staging.rs`). So the files appear at the end, a
  clone fails if the destination got files meanwhile, a hook that writes
  absolute paths sees the staging path, and a killed server leaves the folder
  until the next clone there. A move never replaces a file (`renameat2`
  `NOREPLACE`; where a file system has none, a look first). A killed server
  also leaves a git that waits on the network running until it gives up
  (`talia-server/tests/it/clone_killed.rs`).

- An identity goes through `dyn ForgeLogins` (`talia-pull-requests`), upstream's
  `refine`: the forge of a host that no forge's name claims, from the login of
  `gh`, `glab`, `fj` or `gt`, and the web address of a Forgejo or Cursor Origin
  repository. A found identity is kept 15 minutes, as upstream keeps it. After a
  run, `talia-checkpoints` has a project without a repository looked up again
  (`ProjectFolders::find_repository`), for a first remote the run added.

## What others have to do

- **`talia-settings`:** implement `dyn ProjectSettings` (new port in
  `talia-kernel`). Without it those defaults stay in the project row, and the
  clients, which read them from the settings, do not see them.
- **`talia-cmd-thread` with `talia-engine`:** `thread.delete`. Without a
  `Dispatcher` a project with threads cannot be deleted.

## Proof

`upstream/make-fixtures.mjs` runs `upstream/scenario.mjs` through upstream's
project service and records each answer, the project rows, events and receipts
and the settings overrides; `tests/it/scenario.rs` compares all of them.
`upstream/make-monogram-fixtures.mjs` records 1,526 monogram lengths.

## What is missing

- The scan reads git's small files itself where upstream runs `cat` with two
  seconds to answer, so a network folder that hangs holds one blocking thread.
  It reads the folder of an imported session again, where upstream takes it
  from the import's record.
- Favicons are not looked for.
- Upstream says in a project's favicon address whether its clone is still
  running (`projectCheckout`); there are no favicons here to say it of.
- `isScratchProject` is not asked yet by the scheduled tasks.
- If the first Git check of the T3 home fails, the config leaves No project off
  until the next subscription; upstream sends a later snapshot.
- Upstream removes a half-made folder when the client of `createNew` leaves;
  here the call runs to its end.
- A payload that does not decode, or breaks a limit of its schema (`input.rs`),
  is a defect with a text of our own, not upstream's schema text.
- Not compared with upstream: the change feed, a failing settings write, and a
  run against the web app.

## Surprises

- `ws.ts` answers a failed call with the whole chain of errors behind it as
  `cause`. The message and the first error are upstream's; a Git or store error
  further down has talia's text.
- There is no command that reorders projects: the web app keeps their order
  itself. `listShells` orders by creation time.
- A refused command is stored with the last log sequence, so a retry is told the
  same thing although the refusal no longer applies.
- `unicode-segmentation` 1.14 has Unicode 18 and joins conjuncts that upstream's
  segmenter (Unicode 17) keeps apart, so `Cargo.lock` holds 1.13.3. The monogram
  test fails if it moves.
- Upstream deletes a project's threads without cascading; `thread.delete` takes
  side chats and subagents along, so a later delete in the same cascade may find
  its thread gone and skips it.

## What the redesigned web app reads

- `agentSessions.importWithProgress` and the capability
  `agentSessionImportProgress`. The method is in
  `talia_contracts::ADDED_METHODS`, without types of its own.

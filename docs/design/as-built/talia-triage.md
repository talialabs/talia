# talia-triage

`server.prepareTriage` (upstream `triage/`), the web app's "Triage an issue".
The server writes `<state>/triage/<time>/context.md` and `triage-playbook.md`,
starts a clone of talia's source into `<base>/source/<commit>`, and answers the
text the new thread opens with. It announces the capability `triage`.

`talia triage` (`talia-cli`) writes the same files with `write_terminal_session`: no clone, no
"runs inside talia", and `launch_prompt` is the agent's one argument.

## Differences from upstream

- The playbook and the context are talia's own: upstream's send the agent to
  file the bug at T3 Code.
- The commit is the one in the package's `VERSION`; without one, `main`.
  Upstream clones the release tag of its version. The server also writes it into
  `server-runtime.json` (`package_commit`), for `talia triage`.
- Old clones are pruned as upstream prunes them, but under more conditions
  (below). A clone that was half made or half deleted when the server stopped is
  removed at the next start (`<base>/source-staging`).

## Pruning

After a session is sent to the source, each other folder in `<base>/source` is
deleted if all of this holds (`source/prune.rs`); else, or when one of it cannot
be told, it stays:

- The cache and `source-staging` are folders, not links.
- The folder is named like a commit, is not this session's, and is a folder
  itself, as is its `.git`, which shares no other repository and has no linked
  worktrees.
- `.git/talia-triage`, which only the server writes, names this folder's commit
  and says that no session was sent to it for 14 days.
- No terminal is open in it (`TerminalActivity`), and `FolderInUse` (talia-vcs)
  finds no project, thread, program, repository inside or other disk.
- Its one remote is the repository clones are made from.
- No changes, hidden or ignored files (a `node_modules` folder does not count),
  half-done operation, lock, stash, or commit that origin does not have, named
  by a ref, a reflog or `HEAD`.
- No object that origin did not send: none is loose, and every pack has git's
  `.promisor` mark. This also sees tags, tagged files, commits nothing names
  and branches that origin has dropped. A clone in which something was committed
  and then pushed stays too.

All of it is asked twice: first while sessions go on, then again while none is
sent to a clone, and the clone is renamed away right after. git may not fetch
into the clone while it is asked (`GIT_NO_LAZY_FETCH`; a git too old to know it
may).

What this does not cover:

- Clones made before this, and those an agent made by hand, stay. So does a
  clone of a server that ignores `--filter`, whose packs are not marked.
- Only Linux tells which programs run in a folder, and only by their current
  folder: on macOS nothing is pruned.
- A thread that reads a clone by its path alone is covered by the 14 days only.
- What somebody put into `.git` itself (a hook, a patch, a local setting) goes
  with the clone.
- Another server on the same base folder (`--dev-url` keeps its data in
  `<base>/dev`, both use `<base>/source`): its projects and threads are not
  asked about. A talia from before pruning writes no time when it sends a session
  to a marked clone.
- Another repository that borrows a clone's objects (`git clone --shared`) is
  not seen.

## Proof

`tests/upstream/record.sh` runs upstream's `TriageService` and records the
session folder's name, how the client is described and the prompt's file link;
the unit test compares talia's. The clones are tested against a repository on
disk. The walk step "a triage session" presses the command.

Not tried: a clone of the real repository from GitHub.

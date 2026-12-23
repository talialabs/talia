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
- Old clones are not pruned by the server; the playbook has the agent do it.
  A clone that was half done when the server stopped is removed at the next start
  (`<base>/source-staging`).

## Proof

`tests/upstream/record.sh` runs upstream's `TriageService` and records the
session folder's name, how the client is described and the prompt's file link;
the unit test compares talia's. The clones are tested against a repository on
disk. The walk step "a triage session" presses the command.

Not tried: a clone of the real repository from GitHub.

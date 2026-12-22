# talia-files

The files and folders of a project, as upstream's `apps/server/src/workspace/`
answers for them.

## What exists

- `projects.readFile`: workspace-relative, absolute and `~/` paths, the 1 MiB
  limit, binary detection, `allowMissing`, links out of the project
  (`readOnly`), the server's own secrets and database refused.
- `filesystem.browse`, the folder picker of "Add project".
- `filesystem.getMetadata`: kind, size and, for a file without an extension,
  the type its first bytes show.

All are compared with upstream's server, request by request and key by key:
`tests/upstream/record.sh` makes the folders of `tests/upstream/trees/` under a
running upstream, records its answers into `expected/`, and `tests/it` asks
talia the same over the same folders.

## Surprises

- A path with a backslash is an ordinary relative path on Linux, although it
  looks like a network path: upstream resolves it against its own directory,
  which is why the service takes that directory.
- Upstream's `realpath` is the native one, falling back to Node's walk for
  errors other than a missing entry, so a link loop names `stat`.

# talia-files

The files and folders of a project, as upstream's `apps/server/src/workspace/`
and `project/ProjectFaviconResolver.ts` answer for them.

## What exists

- `FileIndex` for `talia-checkpoints`: after a run, an index searched in the last minutes is built again.
- `projects.readFile`, `projects.writeFile` (known workspaces only: projects and
  their tracked folders, thread worktrees, managed worktree folders),
  `filesystem.browse`, `filesystem.getMetadata`.
- `projects.searchEntries`, `listEntries`, `listIgnoredFiles` over `fff-search`,
  the engine upstream uses, one cached index per folder.
  The descriptor says `ignoredFileListing` and `ignoredFileSearch`, without
  which the app does not offer to copy ignored files to another machine.
- `projects.searchContents`: from the content index, and through `git grep`
  while it is being built.
- A project's icon, as the `ProjectFavicons` port of `talia-kernel`;
  `talia-web` signs its URL and serves it (`.icns` as the PNG inside).
- Which files of the machine a browser may read (`assets.rs`, the `FileAssets`
  port; `AssetAccess.ts`): an absolute, `~/` or thread-relative media file
  anywhere but in the server's secrets and database, previewable files of a
  thread's folder, and an HTML page with the files beside it (nothing hidden,
  nothing whose real path leaves the folder). Everything is checked again when
  the URL is fetched. Compared with upstream over HTTP in
  `talia-web/tests/it/files.rs`.

- The sizes of the local pictures an answer shows (`media_sizes.rs`, the `MediaSizes` port;
  `assets/MessageMediaSizes.ts`), so that the app keeps their place while they load. Upstream finds
  the pictures with the parser the app draws with; here `pulldown-cmark` and a small reader of HTML
  do. Compared on the 1198 invented answers of `media-sizes.mjs`.

As upstream has it, any signed-in client can read every previewable file of the
account, and every file at all as a download (`disposition: "attachment"`),
except the server's `secrets/` and `*.sqlite*`.

All are compared with upstream's server, request by request:
`tests/upstream/record.sh` (and `never-ready.sh` for the `git grep` path) makes
the folders of `trees/` under a running upstream and records into `expected/`.
The icon scanner of pages and route files is compared case by case with
upstream's functions (`gen-icon-hrefs.mjs`, `gen-entities.mjs`).

A project's icon, or that it has none, is kept (`favicon/kept.rs`): 10 minutes
for a hit while the file is there, 1 for a miss. When the file last changed
(`favicon/changed.rs`) is kept with it, for that version of the file.

## What is missing

- `shell.openInEditor`. talia lists no `availableEditors`, so the web app
  offers nothing that sends it.

## Where talia differs

- The answer to `assets.createUrl` for a project's icon has one more field, `sourceChangedAt`: when the file last
  changed, in milliseconds. Upstream's web app drops it (its schema does not have it); the native app draws all copies
  of a project with the newest. It is the committer time of the last commit that touched the file, in the repository the
  file is in (a submodule's own); the file's own time where it is changed or not committed; missing where git ignores
  the file, outside a repository, for a picture outside the project, and when a git command needs more than three seconds. In a
  shallow clone it can be the time where the history ends, which is still right to compare by: the clone has the file as
  it was then. It is never in the future.
- `projects.writeFile` takes `expected`, the SHA-256 in hex of the contents as `projects.readFile`
  answered them (UTF-8, no byte order mark). It is compared through the handle that then writes, with
  the file locked (`flock`), so of two such saves at once one is refused (it is unlocked by hand: a program that is started
  meanwhile has a copy of the open file, and with it the lock, until its `exec`); a program that writes between that look and the write, a moment
  later, is still overwritten. Upstream's schema drops the field, so `talia-server` (`keep_added`)
  carries it past the decoding.
- A save writes over the file and cuts it to length, where upstream empties it first.
  When the write fails (a full disk), the old bytes are put back; if that fails too
  the error says that the file is damaged. Stricter than upstream. A file that can
  be written and not read cannot be put back, and a new file that fails stays,
  empty.
- `git grep` gets `LC_ALL=C.UTF-8` when the server's locale is not UTF-8.
  Upstream passes its own on, and then `\p{…}` finds nothing and `-i` misses
  accented letters until the index is ready.
- Saving onto a FIFO fails at once instead of waiting for a reader.

## Surprises

- A path with a backslash is an ordinary relative path on Linux, although it
  looks like a network path: upstream resolves it against its own directory,
  which is why the service takes that directory.
- Upstream's `realpath` is the native one, falling back to Node's walk for
  errors other than a missing entry, so a link loop names `stat`. Effect's
  `FileSystem.realPath` is Node's walk, whose errors name `lstat`.
- Upstream's binary of the engine walks with `zlob` (needs Zig and libclang),
  ours with `ignore`. They differ on `.git/info/exclude`, global excludes and
  submodules' `.git` files; talia hides those, but equally ranked entries of a
  short page can then swap.
- `fff-search` 0.11.0 builds with `notify` 9.0.1 only through the repaired
  `native/vendor/fff-notify-debouncer-full` (its README says when it can go),
  and depends on a vendored libgit2 with no feature to leave it out. It adds
  about 17 s, 210 MB and 68 crates to a clean debug build of this crate (8
  jobs, no compiler cache, one run).
- What `git grep -P` calls Greek depends on its PCRE2: with Unicode 16 it
  counts a combining accent.

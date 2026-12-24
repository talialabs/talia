# The checks on GitHub

How it works: `docs/ci.md`. This page is what exists, what is missing and what surprised.

**Exists.** `task.yml` (a finished task, and at most every four hours the newest commit of `main` in full), `command.yml` (one cargo command of somebody who is
writing), `warm.yml` (the compiled build folders), and the scripts `scripts/ci-*`. Outside the repository, on the shared
machine: `bin/ci-task`, `bin/on-github`, `bin/elsewhere`.

**Not proven.**

- A run of `main` takes builds only from earlier runs of `main` (`scripts/ci-kept`). On `rewrite`, the line before it, that worked
  in the one run whose log was read for it (51619056505). `main`'s first run finds nothing it may take, and compiles everything or what `rust-cache`
  still has.
- `ci.yml`, `slice.yml` and the parts and named tests of `native.yml` still exist beside it. `rust-cache`, the way out when
  there is no compiled folder, was filled only by their runs on `main`, which a push does not start any more.

**Surprised.**

- Cargo goes by the time of a file, not by its text, and a checkout is always younger than any build folder. Files whose text is the
  same get an old time (`scripts/ci-warm`); without that the folder saves nothing.
- `ubuntu-latest` builds programs that need a newer glibc than the shared machine has. Everything runs on `ubuntu-24.04`.
- A debug build of the app reads files of its worktree by the path it was compiled at. `ci-command` builds under a path of 120
  letters, which `bin/on-github` writes over in the finished program.
- `cargo test <a name nobody has>` is green with no test run. `on-github` ends with exit code 4 then.
- One test decides how long a complete run takes: `scripts/ci-slow-tests` lists them. The walk over every control alone took more
  than 25 minutes on one machine; it now has four parts.

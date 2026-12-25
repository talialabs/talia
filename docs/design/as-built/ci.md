# The checks on GitHub

How it works: `docs/ci.md`. This page is what surprised.

- Cargo goes by the time of a file, not by its text, and a checkout is always younger than any build folder. Files whose text is the
  same get an old time (`scripts/ci-warm`); without that the folder saves nothing.
- `ubuntu-latest` builds programs that need a newer glibc than the machine where talia is written. Everything runs on `ubuntu-24.04`.
- `cargo test <a name nobody has>` is green with no test run.
- One test decides how long a complete run takes: `scripts/ci-slow-tests` lists them. The walk over every control has four parts for that reason.
- A run on `main` takes builds only from earlier runs of `main` (`scripts/ci-kept`): what a branch built must not get there.

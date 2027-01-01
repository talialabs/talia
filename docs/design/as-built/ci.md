# The checks on GitHub

How it works: `docs/ci.md`. This page is what surprised.

- Cargo goes by the time of a file, not by its text, and a checkout is always younger than any build folder. Files whose text is the
  same get an old time (`scripts/ci-warm`); without that the folder saves nothing.
- `ubuntu-latest` builds programs that need a newer glibc than the machine where talia is written. Everything runs on `ubuntu-24.04`.
- Clippy keeps nothing that a test build can use. While the tests of the app's small crates stood in the lint job, it linted for one minute and
  then compiled 400 dependencies for eight, for tests of three seconds. So the lint job only lints, and its build folder holds only what that needs.
- The app's tests are done when the last of their machines is. One of eight had all other tests to run before its share: 11 minutes, the others 3 to 6.
  Cut by time (`scripts/ci-cut`) the parts are even, and still one ends after 7 minutes and another after 20: GitHub's machines took from 0.6 to
  2.4 times as long as the middle one for the same tests, measured in 16 runs. Newer times in `scripts/ci-slow-tests` do not help there.
- `cargo test <a name nobody has>` is green with no test run.
- One test decides how long a complete run takes: `scripts/ci-slow-tests` lists them. The walk over every control has six parts for that reason.
- A run on `main` takes builds only from earlier runs of `main` (`scripts/ci-kept`): what a branch built must not get there.

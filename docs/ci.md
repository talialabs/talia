# CI

The machine on which talia is written does only quick checks; all others run on GitHub. There is one pipeline,
`.github/workflows/task.yml`, for a finished task and for everything.

| who | how | what |
| --- | --- | ---- |
| somebody who is still writing | `scripts/heavy cargo test ...` | that one command, `command.yml`, also with uncommitted work |
| every finished change of code (AGENTS.md) | `~/talia-restart/bin/ci-task` | lint, the tests of what the branch changed and of what depends on it |
| the newest commit of `main` | by itself, every four hours, counted from the start of the last one, when there is something new | everything; what is red is repaired beside the other work. It stops no merge and no version |
| the newest commit of `main` | by itself, every two hours, when there is something new for the app | a new version (`version.yml`, docs/design/as-built/versions.md) |

`ci-task` returns at once. `ci-task result` reads the answer: exit code 0 green, 1 red, 3 still at work.
`ci-task last-green` prints the last commit of `main` whose complete run is green.

A push to `main` makes the run of that commit and leaves it empty: all jobs are skipped, and GitHub calls the run `skipped`, not
green. The complete run is the second attempt of that same run (`ci-task complete`, or "Re-run all jobs" on its page), so it is still "a push
to `main`" of exactly that commit. What starts it is the shared machine (`bin/ci-news`, once a minute): GitHub's own `schedule` works only from the
default branch, may come late or not at all, and its runs carry the default branch's name and not the commit's push.

A merge starts `task.yml` (that empty run) and `warm.yml`, nothing else, and no Mac (`scripts/ci-test` tries it).

**The line was `rewrite` until December 24, 2026.** The first commit of `main` as the line has the tree of the last one of `rewrite`, which is its
first parent, so `git log --first-parent main` goes on through the older merges. `rewrite` stays as it is and takes nothing more.

## The pipeline

`scripts/ci-plan` decides what runs; `.github/task.json`, which `ci-task` puts into the commit it pushes, says what was
asked for. Without that file it is everything. On `main` the file must not exist: there the plan fails, and `result`
is red unless each part that `scripts/ci-result` names was there and ran. A new job of `task.yml` needs its name there too (`scripts/ci-test`, the first step of every run, tries these rules).

| job | a task | everything |
| --- | ------ | ---------- |
| `lint` | format and clippy of the changed crates; of `native/`, with the tests of its small crates and of its signing scripts | all |
| `crates` | tests of up to six crates, on one machine | |
| `archive`, `test` | of more crates: built once, run on four machines | the whole workspace |
| `server` | the server and the stand-in agent, when something below needs them | yes |
| `chosen` | the walk's steps and the scenarios that were named | |
| `walk`, `parity` | | all, on four and three machines |
| `native-build`, `native` | the libraries' tests, a trial (the program draws three scenes, the tests with a real server) and the tests of the app that belong to the changed files or were named (`--tests all`: every one), on one to eight machines by the time they take | the same with all tests of the app on eight machines, the slow ones (`scripts/ci-slow-tests`) dealt out by their time |
| `result` | green when nothing failed | green only when every part ran |

A change of the app does not run all 2,700 of its tests for a task: `ci-task --tests "<words>"` names more, and the
four-hourly run of `main` runs them all. `result` prints what failed on any machine, and nothing else. A test, scenario or walk step that
passes only the second time is named as `FLAKY`.

Macs are not part of it: `native.yml` (its `mac` job), `macos.yml` and `release.yml`.
Not on GitHub: the walk of the redesigned web app (not public), whatever needs a login, and `scripts/acceptance`.

## What is not compiled again

- `warm.yml` compiles `main` after each push and keeps the build folders (for builds and tests, and a smaller one for check and clippy), with our own crates and the compiler's
  incremental state, as artifacts for three days (`scripts/ci-warm`). Every other run starts from the newest, and compiles what
  differs. Files whose text did not change get an old time, or cargo would compile them all.
- The server program is kept under the name of its sources (`scripts/ci-kept`): the same sources are built once, on whatever branch.
- Without either, the older way: `rust-cache`, dependencies only. Nothing fills those caches since `main` is the line; GitHub drops one that nobody read for a week.

Artifacts and not caches: a cache is seen by its own branch and `main` only, and all of them together have 10 GB. Artifacts
of forks are never used. A run of `main` takes only what earlier runs of the same branch left, of
commits that GitHub's list of pushes names as its head (`scripts/ci-kept`).

All of it runs on Ubuntu 24.04, as the shared machine: a program built on a newer one does not start there.

## A failed run

`ci-task result` has the failures and the address of each failed job. Pictures, logs and both sides' records of a walk or
of parity are artifacts for three days: `gh run download <id> -R talialabs/talia -n walk-1` (`parity-1`, `walk`).
One test again: `scripts/heavy cargo nextest run -p <crate> <name>`.
`parity/known.tsv` lists the steps let through because talia does not serve that yet.

## A red complete run

On the shared machine, each a command of its own (`bin/red --help`): `red-again <run>` asks the red tests alone once more, `red-since <run>`
finds the merge that made them red by asking them on each merge since the last green run, `take-out <run>` reverts that merge, and
`red-run <run>` does all of it with the solver between them. They push commits to `ci-again/**`; `again.yml` and `scripts/ci-again` run there.
What that does not settle, and a commit of `main` that `warm.yml` cannot compile, goes to `fix-main`: a Claude fixer in a worktree of its own, one at a time, that lands
its repair as everybody does. `take-out` is switched off since December 25 (`run/take-out.off`).

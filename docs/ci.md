# CI

| when | what runs | what it decides |
| --- | --- | --- |
| a pull request | `ci.yml`: format, lint, the source rules, and the tests of what it changes and of what depends on that | `Check` must be green to merge. `Tests` is read by whoever merges |
| after a merge | `warm.yml`: `main` is compiled. After several merges the run that has begun ends, and then the newest `main` alone | nothing; red gets repaired |
| every four hours, if something is new (`clock.yml`, as GitHub's own clock leaves out most of its times) | `ci.yml`: everything | nothing; the fixer of issues runs it once more and makes an issue of what stays red, which it then repairs (`autofix/README.md`) |
| every two hours | `version.yml`: a version of the app from the newest `main` (docs/design/as-built/versions.md) | does not wait for the tests |

The idea is that of T3 Code and Hex: a change is checked by itself and merged at once. There is no queue, and nobody has to bring in `main`
first. When two changes that are each good break `main` together, that is repaired afterwards.

Why `Tests` is not required by GitHub: a test that is red on `main` would then stop every pull request, also the one that has nothing to do with it.

`scripts/ci-plan` decides what a pull request needs: the crates it changes and those that depend on them; for the app all tests but the longest
(marked `complete` in `scripts/ci-slow-tests`), and of those the ones named after a changed file. A file of the server's crates that the app's
sources name by its path counts for the app too.
All of `names::` runs too when a file of scenes, a part in `native/crates/parts` or Rune's kit changes: it looks at every scene, whether each
control has a name and Tab stays in a dialog. That is one machine more.
The app's tests are cut by time, once, where they are built (`scripts/ci-cut`). Nobody has to keep the times: a long test that is not in
`scripts/ci-slow-tests` only makes its machine end later, and `scripts/ci-times` measures all of them anew from the logs when the parts have
become uneven. `Tests` counts that every test ran in one of the parts.
When it changes a file with pictures (`*_scenes.rs`, not the common `scenes.rs`), or a view or a state that has one of its name
(`writing_view.rs`, `app/writing.rs`: `writing_scenes.rs`), every control of that file's screens is pressed on one more
machine (`App tests screens`), for at most 60 screens, those of the changed files with pictures first: what is above that is named there and left
to the complete run, as are the screens of other files that borrow from the changed one, and those a change in `native/crates/parts` reaches. A control that many screens share is pressed on one of them only, here maybe
on another one than in the complete run: is it right to do nothing there, its reason goes into `EXPECTED_ON` (`tests/it/walk.rs`).
It runs everything when the checks themselves change. All of it by hand, on any branch:
`gh workflow run ci.yml --ref <branch>`. Some slow tests of the app: `gh workflow run native.yml --ref <branch> -f mac=false -f named="keys:: threads::"`.

The rules of `main` at GitHub: only by pull request, squashed, `Check` and `Agent policy` green, no reviewer needed; no deleting, no rewriting.

## What is not compiled again

- `warm.yml` keeps the build folders of `main`, with our own crates and the compiler's incremental state, as artifacts for three days
  (`scripts/ci-warm`). Every other run starts from the newest. Files whose text did not change get an old time, or cargo would compile them all.
- The server program is kept under the name of its sources (`scripts/ci-kept`): the same sources are built once, on whatever branch.
- Artifacts and not caches: a cache is seen by its own branch and `main` only, and all of them together have 10 GB. Artifacts of forks are never used.

## A failed run

The last job, `Tests`, has the failures of all test jobs in one log. A test that passes only the second time is named there as `FLAKY`. Pictures and logs of a walk or of parity are artifacts for
three days: `gh run download <id> -n walk-1`. `parity/known.tsv` lists the steps let through because talia does not serve that yet.

An agent repairs issues by itself: `autofix/README.md`. `agent-policy.yml` holds its branches, `agent/…`, to `autofix/gate.py` of `main`; every other
pull request passes it at once.

By hand only: `native.yml` (the app on a Mac; `-f built=<run>` tries the red button again with the app that run built, and with `-f trial=tab` a browser's tab instead; the run may be one of `version.yml`, so a change of `mac-run` is tried on a branch in minutes, with no version made), `macos.yml` (the server on a Mac), `scenarios.yml` (upstream's end-to-end scenarios),
`space.yml` (how much of a disk an import takes on ext4, btrfs, XFS and APFS, and the import's tests on each; also by a push to `ci-space/<name>`).

Talia Connect's account service has its own two: `connect-tests.yml` tests a pull request that changes it or the pin, `connect.yml` puts it
up, by hand, and asks the owner only when more than its program and settings changes (connect/service/README.md). `connect-page.yml` builds its page when a pull request changes
that, and by hand, looks at it and keeps it as an artifact. It puts nothing online (connect/page/README.md).
Not on GitHub: the walk of the redesigned web app (not public), whatever needs a login, and `scripts/acceptance`.

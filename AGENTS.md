# Working on talia

talia is a Rust rewrite of the T3 Code server (`pingdotgg/t3code`, MIT). The first goal is a server that the unmodified upstream web UI runs against, so behaviour and wire format match upstream exactly. There is one line, `main`; the branch `rewrite`, where it was written until December 24, takes nothing more. A first attempt exists on the local branch `rust-server`.

## Upstream is the spec

- `. scripts/upstream-env.sh` sets `$TALIA_UPSTREAM` (a checkout of the pinned nightly, dependencies installed) and puts upstream's Node and pnpm on `PATH`. The pin is in `scripts/upstream-pin.sh`.
- Do not guess at upstream behaviour. Read the code for everything you implement, and say in your report what you could not confirm.
- Some strings on the wire contain "T3 Code"; keep those as upstream has them. Everywhere else talia does not use that name or branding.
- The checkout is shared by several agents. Never change a tracked file in it or leave files in it. To patch upstream, make your own copy: `git -C "$TALIA_UPSTREAM" worktree add --detach ~/code/t3code-wt/<task>`, then `ELECTRON_SKIP_BINARY_DOWNLOAD=1 PLAYWRIGHT_SKIP_BROWSER_DOWNLOAD=1 CI=1 pnpm install --frozen-lockfile --offline` in it, and remove it when done.
- Never boot upstream's server against `~/.t3`. Give it a private state directory and unset `XDG_RUNTIME_DIR` for it (otherwise it changes systemd slices the installed app uses), and stop it when done.
- Never read `~/.t3/userdata/secrets`. Tests and tools use a temporary `HOME`. No private data (account names, thread titles, tokens, real transcripts) goes into this repository; it is public.

## The first attempt

A read-only checkout is at `~/talia-restart/first-attempt`. Its study notes (`docs/upstream/`), answer key and tapes (`verifier/`), design notes and JavaScript/shell tools are material to reuse, but they describe an older upstream commit (`5c94125b`), so check them against the current pin and fix what changed. Its Rust is not copied: write new code. You may read its Rust and its `docs/design/as-built/` notes to learn which upstream details caused trouble.

## One crate per builder

Each task owns one crate (or one directory). Do not edit another crate. If you need something from one, make the smallest additive change and name it in your report. `talia-server` only connects crates; features do not live in it.

## Proof

Compare against upstream, not against your own reading: run upstream's own code under Node on the same inputs and compare the output, or use its recorded answers. Commit the generated expectations (with the script that made them) so that `cargo test` needs no Node; a separate script regenerates them.

## Rust conventions

- Pinned toolchain, edition 2024. Dependencies are declared once in the root `Cargo.toml` and used with `name.workspace = true`; add one only if you need it.
- Every crate has `[lints] workspace = true` and `publish = false`. No `unsafe`, no `unwrap()` outside tests, no `todo!()` in committed code. Libraries use `thiserror`; `anyhow` is for the binary and tests.
- JSON that talia writes goes through `talia-json`, which writes as JavaScript's `JSON.stringify` does.
- tokio for async. `rusqlite` is synchronous: keep it off the async worker threads. All git goes through the `git` command.
- Time and random ids are injected, never read directly. Tests never really sleep.
- Integration tests of a crate are one binary: `tests/it/main.rs` with modules.

## Machine rules

The user works on this machine all day, so it does only quick checks; everything that takes long runs on GitHub (docs/ci.md).

- Put `scripts/heavy` in front of every cargo command and install; it sends each where it belongs. Here, on four cores: `cargo fmt`, `cargo check` and clippy of the crate you work on, the tests that only read source. On GitHub, by itself, also with what you have not committed: every other test and every build. The command waits (1 minute for a small crate, 3 to 5 for the native app), prints the result and ends with its exit code; a program that was built comes back into `target/`, and `cargo run` starts it here.
- Exit code 75: it could not be done there, and nothing ran. 64: not a command for `heavy`; it says which one to use. 4: no test has that name.
- `TALIA_HERE=1` keeps a command on this machine. Only for what GitHub cannot do (a login, an app that is not public), and say so in your report. Never for a build.
- One command per call, no `sh -c "cargo ... && cargo ..."`. While you work, only your own crate and preferably single tests.
- **Check rarely.** Make all the edits of a round, then check once. While you work, lint only the program: `scripts/heavy cargo clippy -p <crate> --lib --bins` (without `--bins` or `--lib` where the crate has none). Lint once with `--all-targets`, before `ci-task`. Never lint right before a test run only to see whether it compiles: the test run says so. After a repair: commit, and `ci-task` once more.
- **Every change of code goes the same way; there are no levels of risk.**
  1. On your branch: compiled, linted, formatted.
  2. Commit, then `~/talia-restart/bin/ci-task`: the related tests on GitHub, which it chooses by the files you changed. More, where you know better: `--tests "keys:: threads::"` (the native app), `--walk "<words of a step>"`, `--parity <scenario>`. It comes back at once with the address of the run; `ci-task result` says green or red and prints only the failures. Go on with other work or end your turn meanwhile. No sleep loops.
  3. At the same time one round of the skill `sol-loop`, by an agent that did not write it. A second, short one only when the first found a blocker or a should whose repair changed behaviour; it looks at that repair only. Nits cause no round. Up to three rounds only for sign-in and secrets, deleting data, the updater and signing, and what agents are allowed to do. What is still open then does not land: show both sides in your thread, and the user decides.
  4. Green and approved: `land`, at once (below). A test that is just as red on `main` does not hold you up.
  A change of notes alone needs none of it.
- Waits for the user's yes, whatever else it is, and does not go through `bin/land`: it weakens a rule about signing or access, can lose the user's data with no way back, changes something on their machines or sends something outside, or changes what they decided. Ask in your thread.
- Nobody runs everything for a single change, and nothing waits for it: every two hours the newest `main` becomes a version, and every four hours all tests run on it. A `main` that does not compile, or a red complete run, starts a fixer; it holds back no merge and no version. Say in your commit which tests you changed or expect to change.
- Kill every process you started, by its process id. Keep temporary files in one directory of your own (`export TMPDIR=...` for walks and `parity/run`) and delete only that one. Never delete by a pattern in `/tmp`, and never `pkill -f` a script's name: others run the same tools. When your work is committed, delete your worktree's `target/`.

## Git

- Work in your own worktree on a branch named after your task, made from the newest `origin/main`: one branch, one fix. Commit small, described steps; uncommitted work is lost.
- You merge your own finished change: `~/talia-restart/bin/land <commit> "<what a person gets>" --read "<who>: approved"` puts it onto `main`, in seconds; it asks GitHub for the green `ci-task` of that commit. There is no queue and nothing is compiled again. Nothing else pushes there. Open no pull requests and add no reviewers. Also allowed: `scripts/heavy` and `~/talia-restart/bin/ci-task` push your work to a `ci-cmd/` or `ci-task/` branch, after a scan for private words, so that GitHub runs the checks.
- Never post or send anything outside this machine (chat apps, issues, comments, email), even if you have a tool that can.
- Do not merge `main` into your branch to be up to date. Only when `land` says there is a conflict: `git fetch origin main && git merge origin/main`, settle it, and `ci-task` once more. When two good changes do not fit together on `main`, that is repaired afterwards.
- What you built goes into `docs/design/as-built/<crate>.md`: short, what exists, what is missing, what surprised you.
- Read large upstream files in the ranges you need, not whole: your context is what limits you. When it has been summarised a third time, finish the step you are on, commit what passes, report PARTIAL and list the rest. Do not stop before that, and never while the main path of your task is missing.

## Report

End with at most 25 lines: status (DONE, PARTIAL or BLOCKED), branch and commit, checks run with results, what is not verified, what in the notes was wrong, files changed outside your area.

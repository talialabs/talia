# Working on talia

talia is a Rust rewrite of the T3 Code server (`pingdotgg/t3code`, MIT). The first goal is a server that the unmodified upstream web UI runs against, so behaviour and wire format match upstream exactly. This branch, `rewrite`, starts the Rust over; a first attempt exists on the local branch `rust-server`.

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

The machine is shared, and another job on it has priority.

- Put `scripts/heavy` in front of every build, test run, clippy run and install (`scripts/heavy cargo nextest run -p talia-json`). It limits how many run at once and freezes them while another job needs the machine. "waiting for a free slot" and "on hold" are normal: wait, do not work around it. This replaces `offload` in this repository.
- While you work, build and test only your own crate, and preferably single tests. Never use `--workspace`. Before you report, run `cargo fmt -p <crate>` and `scripts/check-changed.sh` once.
- Do other useful work while a long check runs in the background. No sleep loops.
- Kill every process you started, by its process id. Keep temporary files in one directory of your own (`export TMPDIR=...` for walks and `parity/run`) and delete only that one. Never delete by a pattern in `/tmp`, and never `pkill -f` a script's name: others run the same tools. When your work is committed, delete your worktree's `target/`.

## Git

- Work in your own worktree on a branch named after your task. Commit small, described steps; uncommitted work is lost.
- Do not push, open pull requests or ask anyone for review. The coordinator merges. One exception, which the user allowed: `~/talia-restart/bin/final` pushes your commit to a `ci/` branch, after a scan for private words, so that GitHub runs the big checks.
- Never post or send anything outside this machine (chat apps, issues, comments, email), even if you have a tool that can.
- Before your final check, `git merge rewrite` and resolve conflicts.
- What you built goes into `docs/design/as-built/<crate>.md`: short, what exists, what is missing, what surprised you.
- Read large upstream files in the ranges you need, not whole: your context is what limits you. When it has been summarised a third time, finish the step you are on, commit what passes, report PARTIAL and list the rest. Do not stop before that, and never while the main path of your task is missing.

## Report

End with at most 25 lines: status (DONE, PARTIAL or BLOCKED), branch and commit, checks run with results, what is not verified, what in the notes was wrong, files changed outside your area.

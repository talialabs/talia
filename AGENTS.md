# Working on talia

talia is a Rust rewrite of the T3 Code server (`pingdotgg/t3code`, MIT). The first goal is a server that the unmodified upstream web UI runs against, so behaviour and wire format match upstream exactly.

## Upstream is the spec

- `. scripts/upstream-env.sh` sets `$TALIA_UPSTREAM` (a checkout of the pinned nightly, dependencies installed) and puts upstream's Node and pnpm on `PATH`. The pin is in `scripts/upstream-pin.sh`.
- Do not guess at upstream behaviour. Read the code for everything you implement, and say in your report what you could not confirm.
- Some strings on the wire contain "T3 Code"; keep those as upstream has them. Everywhere else talia does not use that name or branding.
- The checkout is shared by several agents. Never change a tracked file in it or leave files in it. To patch upstream, make your own copy: `git -C "$TALIA_UPSTREAM" worktree add --detach ~/code/t3code-wt/<task>`, then `ELECTRON_SKIP_BINARY_DOWNLOAD=1 PLAYWRIGHT_SKIP_BROWSER_DOWNLOAD=1 CI=1 pnpm install --frozen-lockfile --offline` in it, and remove it when done.
- Never boot upstream's server against `~/.t3`. Give it a private state directory and unset `XDG_RUNTIME_DIR` for it (otherwise it changes systemd slices the installed app uses), and stop it when done.
- Never read `~/.t3/userdata/secrets`. Tests and tools use a temporary `HOME`. No private data (account names, thread titles, tokens, real transcripts) goes into this repository; it is public.

## The first attempt

A read-only checkout is at `~/talia-restart/first-attempt`. Its study notes (`docs/upstream/`), answer key and tapes (`verifier/`), design notes and JavaScript/shell tools may be reused, but describe an older upstream commit (`5c94125b`): check them against the current pin and fix what changed. Its Rust is not copied: write new code. You may read it and its `docs/design/as-built/` to learn which upstream details caused trouble.

## One crate per builder

Each task owns one crate (or one directory). Do not edit another crate. If you need something from one, make the smallest additive change and name it in your report. `talia-server` only connects crates; features do not live in it.

## Proof

Compare against upstream, not against your own reading: run upstream's own code under Node on the same inputs and compare the output, or use its recorded answers. Commit the generated expectations (with the script that made them) so that `cargo test` needs no Node; a separate script regenerates them.

A bench that compares the two apps (speed, memory, behaviour) uses T3 Code's released desktop app with its own server, not its web app in a browser (`bench/apps`).

## Everywhere

The most common fault is a change that works where it was tried and is missing elsewhere. Before you call a change done, go through what it touches, and say in the pull request where it works and where on purpose not.

- **Ways in:** button, menu (on a Mac the bar too), right press, command palette, key: all do the same and are greyed for the same reason.
- **And back:** each has a way out, one sees the state, and a second press gives back what was there, the keyboard too.
- **Places:** a second pane, a tab, the side panel, a side chat or subagent, a thread of a linked machine, a window 400 points wide.
- **Machines:** this computer's own server; one paired by address, over SSH, over Talia Connect; one that is offline, on a slow line, not saved, or older. A press works there or says why not.
- **From before:** what an older version saved, a restart, a second running app.
- **Looks:** light and dark, Mac and Linux.
- **Agents:** a decision for every provider, even if it is "not supported".
- **The web app:** the unmodified one goes on working with the server.
- **Words:** settings, documents, scenes and `site/` that still say how it was.

## Rust conventions

- Pinned toolchain, edition 2024. Dependencies are declared once in the root `Cargo.toml` and used with `name.workspace = true`; add one only if you need it.
- Every crate has `[lints] workspace = true` and `publish = false`. No `unsafe`, no `unwrap()` outside tests, no `todo!()` in committed code. Libraries use `thiserror`; `anyhow` is for the binary and tests.
- JSON that talia writes goes through `talia-json`, which writes as JavaScript's `JSON.stringify` does.
- tokio for async. `rusqlite` is synchronous: keep it off the async worker threads. All git goes through the `git` command.
- Time and random ids are injected, never read directly. Tests never really sleep.
- Integration tests of a crate are one binary: `tests/it/main.rs` with modules.

## A change, from start to end

One change, one branch, one pull request. You take it all the way yourself.

1. **Branch** from the newest `origin/main`, in your own worktree.
2. **Write it.** Here only what is quick: `cargo fmt` and `cargo test -p talia-source-rules --test it`, each through `scripts/heavy`, and a picture of the running app when the change is one that is seen (skill `try-the-app`: it takes the app from GitHub's build; a build for it here goes through `scripts/heavy` too). Clippy, tests and builds that only check run on GitHub: push, and the pull request runs them, a draft too (`gh pr create --draft`, then `gh pr ready`). A command here that takes longer than 15 minutes is stopped by the one who started it, by its process id, and goes to GitHub. Delete your `target/` when you no longer need it.
3. **Open the pull request** early, as a draft while it does not compile yet: `gh pr create`. End your turn while GitHub works, and repair what it finds in one push, not one push for each find. The title is what a person gets, in plain words, as `fix(native): a sent message shows at once`; it goes into the list of what is new. The body says the problem, the change, and how you know that it works. Add no reviewers.
4. **CI starts by itself.** Once `Lint` is green, one round of review by an agent that did not write it (the skill `sol-loop`), which goes through "Everywhere" too. A second short round only when the first found a real bug and its repair changed behaviour; up to three for sign-in and secrets, deleting data, the updater and signing, and what agents may do. Small remarks never cause a round. Notes alone need no review.
5. **Wait without waiting:** `watch_pull_request`, then end your turn. No loops, no `sleep`. T3 Code wakes you. If you were started by another agent you cannot watch: say the pull request in your answer, and that agent watches it and wakes you to merge.
6. **Merge it yourself:** `gh pr merge <number> -R talialabs/talia --squash --delete-branch`, when `Check` is green, the review is fine, and no test in `Tests` is red because of you. A test that is as red on `main` does not hold you up; say so in the pull request. Bring in `main` only when GitHub says there is a conflict.

Merge small and early: a finished part goes in before you begin the next one. Do not run tests twice for the same commit, and do not run everything for one change.

**If `main` breaks** because two good changes do not fit together, it is repaired afterwards by a pull request like any other. Nobody stops merging for it.

**Ask the user first**, in your thread, and wait for the yes, when a change weakens a rule about signing or access, can lose the user's data with no way back, changes something on their machines or sends something outside, or changes what they decided. The same when you and the reviewer do not agree at the end.

After the merge: every two hours the newest `main` becomes a version, every four hours all tests run on it (docs/ci.md). Neither needs anything from you.

## This is a public repository, on a machine that others use

- What you push is public at once: the branch, the title, the body, every commit message, every picture. No names of people, accounts or machines, no thread titles, no tokens, no real transcripts. A hook looks for the known words in commits, file names and the branch before a push; never go past it with `--no-verify`. It does not see the title, the body and pictures: check those yourself, `grep -iE -f ~/.config/talia/private-words <file>`, before `gh pr create` or `gh pr edit`.
- Outside of your own pull requests, never post or send anything anywhere (chat apps, issues, comments, email), even if you have a tool that can.
- Kill only processes you started, by their id. Never `pkill -f`, never delete by a pattern in `/tmp`. Temporary files go into one directory of your own.
- When your pull request is merged, remove your worktree, or at least its `target/`: the disk is short.
- Uncommitted work is lost. Commit every step that compiles.
- What a maintainer could not see from the code goes into `docs/design/as-built/<crate>.md`, short.
- Read large upstream files in the ranges you need. When your context has been summarised a third time, finish the step, push what works, and list the rest.

## At the end

A few lines: what a person gets, the pull request, what is not verified, what is left.

# Speed: what Ferrum did, where talia's time goes, and what to change

Written 2026-12-09 against `rust-server` at `d145e95` (51 hours after talia's
first commit). Every number below was measured for this note unless it is
marked **estimate**. The measurements and how they were taken are in
[Evidence](#evidence) at the end.

## Summary

- **Ferrum did not do it in a day.** Its history covers three weeks
  (2026-11-19 to 2026-12-09): 489 merged pull requests from one person working
  with Claude Opus 5.5, 252k lines of Rust. After a day it had 35k lines; after
  51 hours it had 58k. At 51 hours talia had 356k.
- **Ferrum is comparable in what it aims at**: the whole headless server, wire
  compatible with the TypeScript one, and checked against it. It checks
  differently: it runs the real upstream server next to the Rust one on the
  same scripted sessions and compares what clients see. It still lists 101
  expected failures in live provider turns and a long list of gaps.
- **talia does not write code slowly. Its builders wait.** Before 18:30Z
  today, 40% of builders' active time was spent waiting on a cargo command.
  Workspace-wide test runs used 79 of the 100 CPU-hours that checks took.
- **63% of all test time goes to tests whose upstream side runs under Node.**
  That side gives the same answer for the same inputs, and every builder
  recomputes it. One run of the core oracle takes 107–223 s on this machine;
  a cache hit from another checkout takes 0.7 s (in this PR).
- **The machine runs out of memory.** 16 cores, 31 GB, no swap, load 40–65.
  While this note was written, the out-of-memory guard killed 16 `rustc`
  processes in ten minutes.
- **The biggest lesson from Ferrum is where it runs its checks.** Builders
  run only fast Rust tests (about 7 s). The comparisons against upstream run
  on 14 GitHub-hosted jobs per pull request, not on the machine the agents
  share.

## 1. Ferrum

[github.com/ttulttul/Ferrum](https://github.com/ttulttul/Ferrum), cloned at
`b74721f` (2026-12-09).

### What it covers

- The headless T3 Code server (`t3 serve`) and the standalone relay, pinned to
  upstream `d6af543d` (v0.1.15, 2026-12-08). talia pins `5c94125`
  (2026-12-07), the tip of the redesign stack. GitHub's compare puts them on
  different lines: talia's pin has 1,962 commits that Ferrum's lacks, and
  Ferrum's has 106 that talia's lacks. Both are the same server; neither is a
  subset of the other.
- Its README claims 261 WebSocket RPC methods, 91 HTTP operations and 58
  orchestration commands. It also claims ten providers (Codex, Claude, Grok,
  ACP registry agents, Pi, OpenCode 1.x and 2, Antigravity, Kiro, fx, Muse),
  T3 Connect, devices and 94 MCP agent tools. That is broader than talia today.
- It is a single crate (`src/`, 242k lines) plus `agentd` (a separate
  workspace process) and a `wasm32` control plane.

### How it checks exactness

- **Differential, black box.** Python suites (31k lines of Python and
  JavaScript under `scripts/`) start upstream's TypeScript server and the
  Rust server on fresh homes. Both get the same fake provider CLIs, which
  replay recorded Codex and Claude sessions and scripted ACP, Pi and OpenCode
  sessions. The suites compare RPC responses, thread state and files. A
  suite fails on any difference that is not listed in an expected-failure
  file, and on any listed one that starts to match.
- **What it admits.** The README lists 0 expected failures for client RPC
  (260 steps), shared store and provider status. For live provider turns it
  lists 101 expected failures across 251 scenarios, 48 of them races. It also
  has a long "Known gaps" list (provider extras, steering with attachments,
  Cursor turns, and more).
- **What it does not do**, compared with talia: it has no answer key of final
  projections replayed byte for byte. Nor does it compare stored rows against
  upstream's own stores under Node. It checks what a client sees, and the
  database only through the shared-store suite (both servers on one home).

So Ferrum is not stricter than talia, and not obviously looser. It is a
different trade: wide black-box coverage of the wire, against talia's
row-level checks of the core.

### How it was produced

| | Ferrum | talia |
|---|---|---|
| Calendar time so far | 21 days | 51 hours |
| Rust lines after 6 h / 24 h / 51 h | 26k / 35k / 58k | 89k / 212k / 356k |
| Rust lines now | 252k after 21 days | 356k after 51 hours |
| Authors | one person; 450 of 493 commits co-authored by Claude Opus 5.5 | one coordinator thread and 9–13 builder agents (Claude and Codex) |
| Unit of work | a pull request: median 364 added lines, p90 2,570 | a merged branch: median 2,892 added lines, p90 14,530 |
| Pace at its peak | 94 PRs merged in a day, 12 in an hour; 112k lines added on the busiest day | about 76k lines in the last 6.5 building hours |
| Parallelism | up to 17 PRs open at once | 9–13 builders |
| Open to merged | median 28 min | serial coordinator merges; full run 10–20 min each |
| Where heavy checks run | GitHub-hosted runners: 1 Rust job and 13 parity shards per PR, about 11 min each | the 16-core machine every agent shares |
| Builder's local test run | `cargo test`: about 7 s of tests after compiling (their `docs/parity-ci-speed.md`) | scoped `nextest` runs: mean 104 s; a workspace run 484 s |

Ferrum publishes no agent prompts or orchestration setup. There is no
`AGENTS.md` or `CLAUDE.md`. Its pull requests read like the output of a
long-running agent session each: a "what changes" section, a parity scenario
and a verification list. Its first big step was a 29k-line PR, 2.5 hours
after the first commit. That suggests the work before it happened outside
the repository; the history cannot show how long it took.

Its own speed report, `docs/parity-ci-speed.md`, is the most useful file in
the repository for talia. Ferrum hit the same wall: one serial 30-minute
parity job. It fixed it with a job matrix, dependency caches, and readiness
signals in place of fixed sleeps. Concurrency inside suites took CI from
about 29.5 minutes to 5.

## 2. Where talia's time goes

### Builders wait on cargo

From 60 Claude transcripts of talia builders (72.7 active hours before
18:30Z; idle gaps over 10 minutes left out), the share of active time spent
in a foreground cargo command:

| Command | Share of active time | Calls | Median | p90 |
|---|---:|---:|---:|---:|
| tests of named crates | 19.1% | 840 | 16 s | 181 s |
| `cargo build` / `check` | 7.0% | 318 | 18 s | 125 s |
| workspace test runs | 6.8% | 62 | 268 s | 600 s (the tool's limit) |
| clippy | 6.3% | 265 | 18 s | 169 s |
| other cargo | 0.5% | 149 | 2 s | 8 s |
| **all cargo** | **39.7%** | | | |

Codex builders are not in this table; their transcripts are elsewhere.

### Workspace runs used most of the CPU

`offload` logs every check it runs. Between 2026-12-07 18:40Z and
2026-12-09 18:30Z it logged 1,281 talia jobs:

| Kind | Runs | Wall hours | CPU hours | Mean wall |
|---|---:|---:|---:|---:|
| `nextest run --workspace` | 211 | 28.4 | **79.3** | 484 s |
| tests of named crates | 483 | 14.0 | 8.1 | 104 s |
| `clippy --workspace` | 278 | 11.4 | 10.6 | 147 s |
| clippy of named crates | 150 | 2.0 | 2.0 | 48 s |
| build, check, other | 159 | 1.6 | 0.3 | |

A workspace test run costs about 22 CPU-minutes. Since 18:30Z builders test
only the crates they change, and there have been no workspace runs by
builders since (64 jobs logged). This note writes that rule into
`AGENTS.md`, so a builder started from an old brief does not go back to it.

### The Node oracles are most of the test time

From 783 tests seen passing in builders' nextest output (their median
durations):

- 100 tests of 10 s or more take 91% of one serial pass of all of them
  (5,338 s).
- The talia-core `upstream::*` tests and the talia-projection `reads::`,
  `history::` and `upstream::` tests take **63%**, both of one pass and of all
  33,778 test-seconds the transcripts show. Each one runs a script under Node
  against upstream's code: `commands.mjs`, `reads.mjs`, `history.mjs`,
  `fold.mjs`.
- The upstream side of these tests depends only on the script, the
  answer-key files and the pinned upstream checkout. `commands.mjs` over all
  158 answer-key files took 223 s and 173 s in two runs here (107 s in a
  third, at lower load), and wrote 38 MB.
  The two runs, from checkouts at different paths, differed in exactly one
  field, `effect_sql_migrations.created_at` (the wall-clock time of the
  migration), in all 158 files. The test removes that field before comparing.
  No output contains the checkout's path.
- Several builders run the same oracle at the same time. During this
  session, one builder's talia-core run had 11 `node` processes going at once.

### The machine is overcommitted

- 16 cores, 31 GB of memory, no swap. Load was 40–65 throughout this
  session.
- `~/.cargo/config.toml` limits each build to 3 jobs, but nothing limits how
  many builds run at once. Thirteen builders mean up to 39 `rustc` processes.
  The big crates take 1–1.4 GB each.
- `earlyoom` kills the biggest `rustc` when free memory drops below 5%. It
  sent 16 SIGTERMs to `rustc` between 19:16Z and 19:25Z today. Two of those
  were this note's own builds of `talia-contracts` (one 198 s into the
  build). Every kill throws the compile away, and the builder sees a failed
  check it did not cause.
- The disk is 94% full (20 GB free). Each worktree's `target/` is 8–15 GB.
- The offload VM has 2 cores. That is why it is slow; it is not a second
  machine of the same class.

### Merges conflict on shared files

Replaying all 94 first-parent merges of `rust-server` with
`git merge-tree`, 30 conflict:

| File | Conflicting merges |
|---|---:|
| `Cargo.lock` | 10 (5 with nothing else) |
| `docs/upstream/00-overview.md` | 5 |
| `docs/design/mcp.md`, `docs/design/core.md`, `Cargo.toml` | 3 each |
| `talia-server/src/methods.rs`, `talia-core/src/ports.rs` | 2 each |

These are the merges as the coordinator made them. Branches that builders
rebased first do not show here, so this undercounts. Merged branches are
large (median 2,892 lines), so each one stays open long enough to collide.

### What was checked and found fine

- **The compile cache works across worktrees.** `talia-json` built in a fresh
  copy at a new path came from sccache. The Rust hit rate overall is 71%.
- **`talia-contracts` is at the bottom of the graph.** It is 51k lines, and
  13 of the 19 other crates depend on it. Any change to it rebuilds nearly
  everything. This is the design working as intended, but contract changes
  are expensive and should be batched.

## 3. Changes, ranked

The effect is the expected gain in builder throughput. The ones marked
**in this PR** are files here. They are made so the coordinator can copy them
onto `rust-server` (see "Applying this to rust-server" below).

### 1. Cache the Node oracles (in this PR)

`scripts/oracle-cache.py` runs an oracle script, or returns the saved output
of the same run. The key covers everything the run reads: the script folder,
the inputs' contents and paths (inputs outside `verifier/expected/` by absolute path), `TALIA_*` variables, and upstream's commit,
cleanliness, dependency install and Node version. The cache is shared by every
worktree on the machine, so one Node run serves all builders until the script
or the answer key changes. Saved output is raw bytes, never rewritten. A run
goes straight to Node, with nothing saved, whenever the cache cannot be sure:
- a call that prints its result or writes a single file,
- a `NODE_*` variable or a path-valued `TALIA_*` variable other than
  `TALIA_COLLATE`,
- a dirty upstream checkout,
- a SQLite journal beside an input,
- a failed run,
- output that contains a checkout or temporary path. [`speed/oracle-cache-runners.patch`](speed/oracle-cache-runners.patch)
routes talia-core's and talia-projection's `run.sh` through it.

- **Measured**: see [Evidence](#oracle-cache). For talia-core's
  `commands.mjs` over all 158 answer-key files, a hit from another
  checkout took 0.7 s, against 107–223 s for Node, and the output was
  byte-identical.
- **Expected**: these tests are 63% of test time. A builder working in
  talia-core or talia-projection gets most of that back on every run after
  the first. The coordinator's full run loses most of its Node time.
  **Estimate**: full runs go from 5–9 minutes (median 299 s, and 544 s with
  `--no-fail-fast`, at today's load) to 2–4.
- **Risk**: an input the key misses would hide a difference. Run the batch
  check with `--fresh-oracles` (Node every time) every few batches and before
  any milestone.
- Not covered: talia-core's oracles that write one output file
  (`coalesce.mjs`, `titles.mjs` and others) or print their result
  (`projects.mjs`) run Node every time. They take seconds, not minutes. The
  oracles in talia-store, talia-search, talia-mcp and talia-terminal-output
  take their arguments in another order. Together those crates' tests are
  under 3% of test time.

### 2. Builders never run the whole workspace (in this PR)

`scripts/check-changed.sh` runs fmt, clippy and nextest for the crates the
branch changed, worked out from `git diff` against the merge base with
`rust-server`. `--dependents` adds the crates that depend on them. A change
to the root `Cargo.toml`, the toolchain or `.config/` checks everything.
[`speed/agents-md.patch`](speed/agents-md.patch) makes it the documented
check in `AGENTS.md` and forbids workspace runs by builders.

- **Measured**: on the last 40 merges of `rust-server`, it would have checked
  1–5 crates for 32 of them, and the whole workspace for 7. Before 18:30Z,
  workspace runs used 79 of 100 check CPU-hours.
- **Expected**: keeps what the 18:30Z change already won, and stops a
  builder that reads `AGENTS.md` rather than its brief from going back to
  workspace runs. Today `AGENTS.md` on `rust-server` still says
  `offload cargo nextest run --workspace`.

### 3. Admit heavy checks one queue at a time, and add swap (machine; needs the user)

Not in this PR: it changes `offload` and the machine, both outside the
repository.

- Make `offload` a machine-wide queue: at most N cargo checks at once (N = 4
  to 5 at 3 jobs each fills 16 cores), first come first served.
- Add 16 GB of swap. With swap, a memory spike slows a build down instead of
  getting it killed.
- **Expected** (**estimate**): the same CPU work in about the same total time.
  There are fewer kills and fewer failed checks to rerun, and less memory
  thrash. Builders wait in the queue instead of in a slowed-down build.

### 4. Move the heavy checks off the shared machine (needs the user)

This is what Ferrum does. Options, cheapest first:

- A second machine of the same class as the devbox for `offload`. The current
  VM has 2 cores.
- CI runners on a private mirror of `rust-server`. `talialabs/talia` is
  public and `rust-server` is meant to stay unpushed, so this needs a private
  repository and paid Actions minutes. **Estimate** of the load: builders
  and coordinator made 211 workspace runs in two days at about 22
  CPU-minutes each, so roughly 40 CPU-hours a day before the oracle cache,
  and a good deal less after it.
- **Expected**: builders' clippy and tests stop competing with 12 other
  builds. **Estimate**: the 40% of builder time spent waiting falls toward
  the time of the check itself.

### 5. Merge in batches, and resolve `Cargo.lock` by script (in this PR)

`scripts/merge-branches.sh [--check [--fresh-oracles]] <branch>...` merges
branches one after another. When only `Cargo.lock` conflicts, it keeps the
integration branch's lock file and lets `cargo metadata` add what the merged
manifests need. A branch with any other conflict is skipped and reported.
`--check` runs the workspace once for the whole batch and lists the merged
branches in order for bisecting.

- **Measured**: on the 6 historical merges whose only conflict was
  `Cargo.lock`, the script produced the same lock file, byte for byte, as the
  coordinator's resolution, and `cargo metadata --locked` accepted it. The
  4 merges that also conflicted in `Cargo.toml` or a doc were skipped, as
  they should be.

### 6. Builders stop writing into shared docs (in this PR)

The AGENTS.md patch tells builders to write "as built" notes to
`docs/design/as-built/<crate>.md`. Only the coordinator edits `core.md`,
`mcp.md` and `00-overview.md`. These three files appear in 11 of the 30
conflicting merges.

### 7. Smaller branches (in this PR, as rules)

The AGENTS.md patch and the [builder brief](builder-brief.md) cap a branch
at about 1,500 changed lines. When a task is bigger, the builder reports the
first part that passes, and the rest comes back as a new task. Ferrum's
median unit is 364 lines; talia's is 2,892. **Estimate**: fewer conflicts,
and less work lost when a builder ends early.

### 8. Builders end their turn only when done or blocked (in this PR, as rules)

The brief and the AGENTS.md patch both say how a turn ends. There are three
cases: done with checks passing, partial with the part that passes
committed, or blocked with the reason. This is aimed at Codex builders that
stop with uncommitted work. **Estimate** only; this note did not measure how
often that happens.

### Not done, worth trying

- **Incremental compilation for workspace crates.** `~/.cargo/config.toml`
  turns it off for the whole machine, so sccache can share workspace crates
  between worktrees. For a builder editing one crate in a loop, incremental
  builds are usually much faster to recompile, at the cost of disk and of
  losing that sharing for the crates being edited. It was not measured here:
  the measurement was stopped because the machine was out of memory. To try
  it, set `CARGO_INCREMENTAL=1` for one builder, then compare the
  edit-to-test time of a one-line change in its crate.
- **One integration-test binary per crate.** talia-server has 23 files under
  `tests/`, and each is linked as its own binary against the whole server. A
  single `tests/it/main.rs` with modules (as talia-core and talia-projection
  already do) links once. This is a Rust layout change, so it is left to the
  coordinator.
- **Readiness instead of sleeps in slow tests.** Ferrum cut its slowest suite
  in half by waiting on a server signal instead of fixed sleeps. talia's
  conformance sweeps wait "a second or more" for each missing feature
  (`.config/nextest.toml`).

## Applying this to rust-server

Everything here is new files except two patches, and both apply cleanly to
`d145e95` (`git apply --check`):

| File in this PR | What to do on `rust-server` |
|---|---|
| `scripts/oracle-cache.py` | copy as is |
| `docs/design/speed/oracle-cache-runners.patch` | `git apply`: changes `crates/talia-core/tests/upstream/run.sh` and `crates/talia-projection/tests/upstream/run.sh` |
| `scripts/check-changed.sh` | copy as is |
| `scripts/merge-branches.sh` | copy as is |
| `docs/design/speed/agents-md.patch` | `git apply`: changes `AGENTS.md` (Checks, Git, Reporting) |
| `docs/design/builder-brief.md` | copy; the coordinator uses it for new briefs |
| `docs/design/speed.md` | copy |

Create `docs/design/as-built/` when the first note is written there.

## Evidence

How each number was taken. The scripts ran in a scratch directory. They
read the transcripts and logs and printed only totals.

- **Ferrum history**: `git log` of a fresh clone. Line counts are `.rs` files
  at the last commit before each hour mark after the first commit. PR data
  comes from `gh pr list --state all`: 500 PRs, 489 merged.
- **talia history**: `rust-server` at `d145e95`, with line counts the same
  way along `--first-parent`. Merge sizes come from `--numstat` of each
  first-parent merge. Conflicts come from `git merge-tree --write-tree` on
  each merge's two parents, in a private clone.
- **Builder time**: the 60 Claude transcripts of talia builder threads on
  this machine. Each foreground
  Bash call containing `cargo` is timed from its call to its result. Active
  time is the sum of gaps under 10 minutes between transcript events.
- **Check CPU**: `~/.local/state/offload/events.jsonl`, talia jobs, wall and
  CPU time as `offload` recorded them.
- **Test durations**: `PASS [ n s]` lines of nextest output in the same
  transcripts, median per test.
- **Memory kills**: `journalctl -u earlyoom`.
- **Oracle determinism**: `commands.mjs` through talia-core's `run.sh` over
  all 158 answer-key files, from two copies of `d145e95` at different paths,
  then a JSON diff of every output file.
- **Cargo.lock merges**: `scripts/merge-branches.sh` run on the first parent
  of each historical merge with the second parent as the branch, then the
  result compared with the merge commit's `Cargo.lock`.

### Oracle cache

`scripts/oracle-cache.py` with `oracle-cache-runners.patch` applied to two
copies of `d145e95` at different paths. The cache directory was private to
the test, and load was 40–55. This is the final version of the script, after
review.

| Run | Result | Time |
|---|---|---:|
| talia-core `commands.mjs`, all 158 files, first copy | Node ran, 1 entry saved | 117.1 s |
| the same from the second copy | hit; output byte-identical to the first | 0.7 s |
| one file, cold | Node ran | 6.5 s |
| the same file again | hit | 0.6 s |
| after appending a comment to a helper script (`routing.mjs`) | miss, Node ran | 6.0 s |
| an outside input with changed contents | miss, Node ran | 6.4 s |
| `TALIA_ORACLE_CACHE=off` | Node ran, nothing saved | 6.0 s |
| `NODE_OPTIONS` set | Node ran, nothing saved | 5.4 s |
| `TALIA_SQL_LOG` set (an output path) | Node ran, nothing saved | 6.1 s |
| a missing input | Node failed (exit 1), nothing saved | 4.9 s |
| `projects.mjs`, no arguments, prints its result | passed to Node; stdout identical to running Node directly | |
| `coalesce.mjs`, writes one output file | passed to Node; file written | |
| talia-projection `reads.mjs`, `codex/simple.json`, first copy | Node ran | 7.1 s |
| the same from the second copy | hit; byte-identical | 0.2 s |
| the same with the cache off (first version of the script) | Node ran; byte-identical to the cold run | 9.1 s |

After the second review round, with outside inputs keyed by their absolute
path and output directories kept at their own permissions (all output
directories were mode 700, and stayed 700):

| Run | Result | Time |
|---|---|---:|
| `commands.mjs`, all 158 files, first copy | Node ran | 85.1 s |
| the same from the second copy | hit; byte-identical | 0.5 s |
| an input outside `verifier/expected/`, cold | Node ran | 5.5 s |
| the same bytes and file name in another folder | miss: keyed by path | 4.7 s |
| the first folder again | hit | 0.2 s |
| `TALIA_SQL_LOG` set to a relative path | Node ran, nothing saved | 4.9 s |
| `TALIA_COLLATE` as a relative path, cold, then again | Node ran, then hit | 5.1 s, 0.2 s |
| after the collation file changed | miss | 5.4 s |

The two earlier full `commands.mjs` runs without the cache (223 s and
173 s) are the determinism check above. They differ only in
`effect_sql_migrations.created_at`, which the talia-core test strips before
comparing. A cache hit returns the first run's value of that field. The
Rust tests themselves were not run here: compiling talia-core's tests would
have added two more large `rustc` processes to a machine that was killing
them.

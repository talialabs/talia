# Builder brief template

The coordinator fills in the `<…>` parts and sends the result as the builder's
whole task. The fixed parts carry the rules that keep builders off each
other's toes and off the shared machine's CPU; [speed.md](speed.md) says why
each one is there.

---

## Task: <one sentence: what upstream behaviour talia gains>

**Area.** You may change `<crates/talia-x>` and `<crates/talia-y/tests>`. Outside
these, make only the smallest change that works (a shared type, a workspace
dependency) and name it in your report.

**Spec.** Upstream `<apps/server/src/…>` lines `<a-b>`, and study note
`<docs/upstream/NN-….md>` section `<n>`. Read the upstream code itself for
anything you implement; where the note and the code disagree, the code is
right.

**Done means.** `<the answer-key files, oracle tests or tapes that must match:
e.g. "verifier/expected/codex/*.json replay with no differences" or
"talia-core upstream::the_queue_moves_as_upstreams_orchestrator_moves_it
passes">`. Nothing else in the workspace gets worse.

**Size.** Aim for one branch of up to about 1,500 changed lines. If the task is
bigger, finish and commit the first part that passes its checks, report it,
and say what is left; the coordinator merges it and sends the rest as a new
task. Small branches merge with fewer conflicts.

## Checks

```sh
cargo fmt --all
scripts/check-changed.sh               # clippy and tests of the crates you changed
scripts/check-changed.sh --dependents  # instead, when other crates use what you changed
```

- Never run `cargo nextest run --workspace` or `cargo clippy --workspace`. The
  coordinator runs the whole workspace once per merge batch.
- To repeat one failing test, name it:
  `offload cargo nextest run -p <crate> -E 'test(<name>)'`.
- A check that runs longer than a minute: start it in the background and read
  upstream for your next step while it runs. Do not edit the crate under test
  until it finishes.
- Oracle tests under Node reuse saved upstream output when nothing they read
  has changed (`scripts/oracle-cache.py`). If you change an oracle script, the
  next run is a fresh one; that is expected.

## Notes and shared files

- Write what you built into `docs/design/as-built/<crate>.md` (create it if it
  is missing), not into `core.md`, `mcp.md` or `00-overview.md`. Those are
  edited by the coordinator only, because every builder appending to them
  is the most common doc conflict.
- Add a dependency only if you need it, in `[workspace.dependencies]`, and say
  so in your report. Do not run `cargo update`.

## Ending your turn

Your turn ends in one of two ways, and no other:

1. **Done**: the work is committed and `scripts/check-changed.sh` passes.
2. **Blocked**: you cannot go on without an answer. Commit what you have, then
   say exactly what blocks you.

Do not stop because the task is long. If you are running out of room, commit
the part that passes and report it as **PARTIAL**, with the list of what is
left. Uncommitted work is lost to the coordinator.

## Report

- **Status**: DONE, PARTIAL or BLOCKED.
- **Branch and commit.**
- **Checks**: the exact commands and their results.
- **Not verified**: what you could not confirm against upstream.
- **Notes were wrong**: anything in `docs/upstream/` the code contradicted.
- **Outside your area**: every file you changed outside it.

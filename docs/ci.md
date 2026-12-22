# CI

`.github/workflows/ci.yml` runs on a push to `main` or `ci/**` (not one that changes only
`README.md` or `progress/`) and on pull requests. `rewrite` is not tested again when it is pushed: its
commits passed on a `ci/` branch first. Test a commit with `~/talia-restart/bin/away HEAD`.
A run is seven jobs, three of them on `main` (what saves the caches; the rest passed on `ci/` before);
the organisation has twenty at once.
On `ci-ui/**` only the walk and `parity` run: lint and the tests of that commit run on the developer's machine
(`~/talia-restart/bin/final`). On `ci-test/**` only lint and the tests run: when that machine had no room after all,
so that the walk and `parity` do not run twice. A test, scenario or walk step that fails is tried once more and named as `FLAKY`.

A finished slice of a branch is checked by `slice.yml` on one machine: the crates it changed, and the walk steps and
scenarios it names (`~/talia-restart/bin/final --walk "<step>" --parity <scenario>`). `ci.yml` runs all of it for
`rewrite` after each batch of merges, so a slice can pass and the batch still fail: then the batch is repaired at once.

| job | what | warm | cold |
| --- | ---- | ---- | ---- |
| `lint` | `cargo fmt --check`, clippy | 2 | 2.5 |
| `test` 1–3 | `cargo nextest run --partition count:n/3` | 6–7 | 6–7 |
| `walk` 1–2 (not on `main`) | `scripts/ci-walk.sh`: the walk in the upstream look in four parts, in a phone's window and on an imported home | 6–7 | 9–10 |
| `parity` | `scripts/ci-parity.sh`: every scenario against upstream and talia | 5 | 6–8 |

Minutes. Warm, all is done 7 minutes after a push; with upstream to be prepared, 10. Most is
compiling talia (4 minutes of a `test` job, 2 of a walk), cached or not, as only dependencies are
cached; then 4.5 minutes of walking and 2.5 of comparisons.

Not on GitHub: the walk of the redesigned app (not public), the walk and the checks with the real
`claude` (they need a login), and `scripts/acceptance` on a built package.

`parity/known.tsv` lists the steps let through because talia does not serve that yet.

## Caches

GitHub restores a cache only from the same branch or `main`, and drops the least recently used
beyond 10 GB per repository.

- The Rust caches (`lint`; `test`, shared with `walk` and `parity`) are saved on `main` only.
- `upstream-…` (650 MB): upstream's Node, checkout, the server's dependencies and the built web app
  (`.github/actions/upstream`, `scripts/ci-upstream.sh`). A new one for a new pin or a change to
  those scripts; saved by whichever run makes it. `chromium-…`: by Playwright's version.

## A failed run

`gh run view <id> -R talialabs/talia --log-failed`. A walk's lines start with its name
(`[part-2] FAIL  a fork (…)`); parity prints every step of every scenario. Pictures, `walk.log`,
server logs and both sides' records are artifacts of a failed run, kept three days:
`gh run download <id> -R talialabs/talia -n walk-1` (`walk-2`, `parity`).
Here: `crates/talia-server/tests/web/walk --only <word>` (or `--shard 2/4`), or
`scripts/heavy parity/run <scenario> --talia target/debug/talia --no-write --verbose`.

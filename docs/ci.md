# CI

`.github/workflows/ci.yml` runs on a push to `main`, `rewrite` or `ci/**`, and on pull requests.
Six jobs a run, so that three runs fit into the twenty GitHub runs at once.

| job | what | warm cache |
| --- | ---- | ---------- |
| `lint` | `cargo fmt --check`, clippy | TODO |
| `test` 1–3 | `cargo nextest run --partition count:n/3` | TODO |
| `walk` | `scripts/ci-walk.sh`: the walk in the upstream look in three parts, in a phone's window and on an imported home, side by side | TODO |
| `parity` | `parity/run --all --jobs 4`: every scenario against upstream and talia | TODO |

Still on this machine only: the walk of the redesigned app (not public), the walk and the checks
with the real `claude` (they need a login), and `scripts/acceptance` on a built package.

## Caches

Per branch: GitHub restores a cache only from the same branch or `main`, so test pushes go to the
fixed branches `ci/1` … `ci/6`. The first run on a branch is cold.

- `upstream-…`: upstream's Node, checkout, dependencies of the comparisons and built web app
  (`.github/actions/upstream`, `scripts/ci-upstream.sh`). A new one for a new pin or a change to
  the setup scripts.
- `chromium-…`: headless Chromium, by Playwright's version.
- rust-cache: one of `lint`, one `test` shared by the test, walk and parity jobs.

GitHub drops the least recently used beyond 10 GB.

## A failed run

`gh run view <id> -R talialabs/talia --log-failed`. A walk's lines start with its name
(`[part-2] FAIL  a fork (…)`); parity prints every step of every scenario. Pictures, `walk.log`,
server logs and both sides' records are artifacts of a failed run, kept three days:
`gh run download <id> -R talialabs/talia -n walk` (or `-n parity`).

Here: `crates/talia-server/tests/web/walk --only <word>` or `scripts/heavy parity/run <scenario>
--talia target/debug/talia --no-write --verbose`.

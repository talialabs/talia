# Upstream's scenarios against talia

Upstream has end-to-end scenarios (`scripts/scenarios/*.e2e.ts`): each uses the
web app as a person does and takes pictures. This runs the web ones with talia
as the server, and against upstream's server to compare.

```sh
scripts/heavy parity/scenarios-upstream/setup                      # once, and after moving the pin
scripts/heavy parity/scenarios-upstream/run --talia <binary> --list parity/scenarios-upstream/ten.txt
scripts/heavy parity/scenarios-upstream/run --server upstream,talia --talia <binary> replay-turn-streams
parity/scenarios-upstream/run --talia <binary> --shard 3/20        # what a job of the workflow runs
```

`--server` is `talia` (default), `upstream`, `upstream-dev` or a list of them.
`upstream-dev` is upstream's own run, untouched: its dev server and Vite.
Results go to `~/.cache/talia/scenarios/latest` (`--out`): `results.tsv`, one line
per scenario and server; `pictures.tsv`; `shots/`; `diff/` with a side by side
picture (upstream, talia, the difference in red) for each picture above
`--limit`; `logs/`; and for each failure its trace and the server's log.

A failure on talia that `expected-failures.tsv` does not list makes the run
exit 1: something that passed no longer does. Such a scenario is tried once more
first, because some race the browser; one that passes then is named at the end.
The list is grouped by cause.

## What differs from upstream's own run

`setup` makes a private copy of the pinned checkout and puts `harness/` and
`harness.patch` on it. For `upstream` and `talia`:

- one server serves the built web app, instead of the dev server and Vite, so
  both are drawn by the same bundle and it costs far less;
- the replay agent is written into the settings (upstream's server writes it
  itself only beside a dev server);
- the browser signs in with a pairing code from the server's API, not with the
  reusable development token;
- `t3 thread start` reaches a server with an agent's session, which talia
  refuses. There the threads a scenario starts from are made with the web app's
  own calls, and their messages count as the user's; scenarios that run the
  command themselves fail;
- scenarios that import the web app's source in the browser need the dev server
  and are not applicable (`not-applicable.tsv`);
- talia does not read `T3CODE_ENVIRONMENT_LABEL`, so its machine is named
  through the `environmentName` setting;
- before each picture, times, ids, ports and temporary folders are replaced by a
  fixed word and animations are stopped;
- every scenario gets a server and a home of its own.

The home is one fixed folder in the copy, so runs that share a copy take turns,
a scenario at a time (`.talia-run.lock` in the copy). `TALIA_SCN_COPY` names
another copy for a run that should not wait.

The environment of a run is built from nothing: a temporary `HOME`, no
`XDG_RUNTIME_DIR`, no tailscale, no agent CLIs, and a proxy that refuses every
outgoing request.

## On GitHub

More than a few scenarios run on GitHub (`.github/workflows/scenarios.yml`): six
jobs, three at a time, each a sixth of the list, then one that sums up
(`summary.mjs`) into the run's summary page. It never runs by itself: dispatch it,
or push to a branch `ci-scenarios/<name>`. A new run cancels the older one.

Upstream's side does not change for a pin and a harness, so it is recorded once,
kept in the Actions cache and only read after that (`--reference <folder>`; a
scenario the folder lacks is run and added). Dispatch with `record` to run it
again, say after a flaky failure was recorded. A branch sees only its own caches
and `main`'s.

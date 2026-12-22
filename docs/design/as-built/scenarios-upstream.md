# scenarios-upstream

Upstream's end-to-end scenarios (`scripts/scenarios/*.e2e.ts` at the pin) with
talia as the server, in `parity/scenarios-upstream/`. Its README says how to run
them.

## What exists

- A patched private copy of upstream (`setup`): one server serves the built web
  app, the replay agent is written into the settings, pictures are taken with
  times, ids, ports and folders replaced.
- A runner (`run`): a list or a shard, `upstream`, `talia` or both, one line per
  scenario, the pictures compared pixel by pixel. `expected-failures.tsv` lists
  what fails on talia by cause; anything else failing makes the run exit 1.
- `.github/workflows/scenarios.yml`: six shards, three at a time, only when
  dispatched or pushed to `ci-scenarios/**`. Upstream's results and pictures are
  kept in the Actions cache per pin and harness.

## What is missing

- The 8 phone scenarios, and 4 that import the web app's source from the dev
  server.
- Upstream's side runs on the built app, not on its dev server and Vite, so a
  scenario that needs the dev server's origin or headers fails on upstream too.
- A cache saved by a run on one `ci-scenarios/` branch is not seen by another.

## What surprised

- `t3 thread start` goes through `/mcp` with an `mcp-client` session, which talia
  refuses. Threads made by the web app's call are the user's, not an agent's, and
  scenarios look for that: seed with the CLI wherever the server takes it.
- talia does not read `T3CODE_ENVIRONMENT_LABEL`, and many scenarios find the
  machine by that name; the harness sets `environmentName` instead.
- A scenario's `.t3/scenarios` home is inside the copy, so two local runs in one
  copy collide.
- talia names every call it has no answer for in its log, which is the quickest
  way to a cause.

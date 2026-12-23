# Native app: machines (spreading new threads, SSH)

## New threads spread by load

The rule is the web app's (`load-balancing.ts`, `useDraftEnvironmentRouting.ts`):
`client/src/spread.rs`, held against upstream's own code (`client/tests/upstream/spread.mjs`).
State and moving: `app/src/app/spread.rs`. Views: `spread_view.rs`.

- A new thread whose project (grouped by repository) is on two paired servers or more has
  "Run on" in its strip: the machines, and "Auto balance" when load balancing is on.
- Load balancing and each machine's preference are on Settings, "Linked machines" (the web
  app's "Environments" page is not built here). Kept in `balancing.json` beside the sessions.
- Each server has a screen of its own, so a new thread that moves takes its words, pictures,
  files, mode and base branch to the other screen; files are uploaded again there.
- A send asks the loads anew, waits for them (5 s at most) and for the destination's branches.
  Words changed meanwhile are not sent.

Differs from the web app, or is missing:

- A thread stays on its machine also for what else only that machine has: terminal and review
  chips, a checked-out pull request, several models. The web app's routing by attached threads
  of other machines has no counterpart: drafts here cannot attach one.
- A screen moves only while the new thread is on it.
- A thread without a project has no "Run on"; the web app lets it move to a machine's scratch
  folder.
- No "primary" or pinned machine: the list is by name.
- A base branch carried over is not looked up on the destination beyond what its list holds.

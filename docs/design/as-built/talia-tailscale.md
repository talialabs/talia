# talia-tailscale

Upstream's `packages/tailscale/src/tailscale.ts`, plus the server's part of
`server.ts` and `environment/DirectEndpoints.ts` for Tailscale Serve.

**What exists:** reading `tailscale status --json` and `serve status --json`,
publishing and releasing a route, the 30 s repair, the probe of the https address
(`/.well-known/t3/environment`), and `Serving`, the feature `talia-server`
adds for `--tailscale-serve`. `tests/upstream/record.sh` records what upstream's
own package makes of the same inputs and which calls it makes at the start and
on the way out.

**Gives access:** `ensure_serve` makes the server reachable from the tailnet over
https. Sign-in still applies.

**A new name of the machine.** A route of ours counts only under the current
name. One under a former name alone is nobody's, so the next repair publishes
under the new one; the old entry is left as it is, and the log names it once.
This takes a `tailscale status` with every repair. Where the name cannot be had,
a route of ours alone still counts.

**`status` without the peers** (`--peers=false`), everywhere: talia reads only
what it says of this machine, and on a large tailnet the list of the others can
outlast the 3.5 s limit. A program that does not know the option is asked again
without it.

**Unlike upstream:** where a route of ours and another, live or dead, hold a port
(after the machine got a new name), ours counts only under the current name;
upstream takes the port for ours and overwrites a live one. If `tailscale status`
fails then, it says so (`Error::Unnamed`) and publishes nothing. On the way out
without the name, the route is taken down if every root of the port is this
server's.

- **Funnel** (`AllowFunnel` of Tailscale's `ipn.ServeConfig`), which upstream does
  not look at: where it is on for the port, or cannot be read, nothing is
  published, since talia would be open to the whole internet; a route of ours that
  is there goes, with or without a note. This holds for every `--tailscale-serve`,
  and is looked at again with every repair: on Funnel that somebody switches on
  later the route goes within half a minute, and comes back when Funnel is off. A
  running server keeps its route for two looks in a row that could not read this,
  as while Tailscale starts anew; with the third (one to one and a half minutes)
  the route goes. Where not even the routes can be read it is tried with every
  look, since only a route that is surely ours is taken down.
- **Not connected is not gone.** Until tailscaled has its network map, `serve
  status` is empty with exit 0 and `status` has no name; the routes come back with
  the connection. So "the route is gone" counts only with `BackendState: Running`
  and a MagicDNS name. Until then the note stays and it is tried again.
- **A route that a killed server left** (`left.rs`): `tailscale-serve.json` in the
  state folder names it from before it is published until it was taken down. The
  next start of the same folder without the option removes it, when the port has
  no other root and nothing listens where it leads; else it stays, with a warning.
  There is one note, so a server that is to publish at another port waits until
  the old route is down, also where it leads to another program by now.
- **Networks.** Tailscale keeps its routes for each login profile, so after
  `tailscale switch` a route is not listed and is still set. The note has the
  tailnet (the machine's name without its first part): in another one nothing is
  forgotten, taken down or published. `stands` in the note says why, for the app's
  row. Two profiles of the same tailnet are not told apart, and a tailnet that got
  a new name counts as another one: then the note has to be deleted by hand.
- **The managed policy** (`policy.rs`, read by `talia-managed-policy`): only what upstream asks
  before it serves (`limits.clients` includes `remote`), from the same places and as strict about
  what it does not know (`tests/upstream/policy.mjs`). Upstream's server does not
  start under a policy that denies it; talia's starts without publishing and logs
  why, since a service would try for ever. The server enforces nothing else of the policy.
- `look.rs` says for the desktop app's switch what stands in the way of a port,
  and the address. Without a port it does not run `tailscale`: on a Mac that alone
  can bring up a question of the system.

With ours under one former name and a live one under another, nothing under the
current one, talia still leaves the port alone, though it is free.

**Known gaps, as upstream:**

- A crash, SIGKILL or a second Ctrl+C leaves the route until talia starts again;
  until then it leads to whatever takes the port. `tailscale serve --https=443 --set-path=/ off` removes it.
- For `--lan` no managed policy is read, which upstream asks there too.

`talia pair --tailscale` uses the same calls and `who_answers`
(`talia-cli/src/pair/tailscale.rs`).

**Missing:** SSH information (`readTailscaleSshEnabled`, remote open targets).
`talia-config` has its own reading of `tailscale status` for the other addresses.

**Not verified:** against a real `tailscale`; the tests run a script in its place,
and the https probe has only been tried against http.

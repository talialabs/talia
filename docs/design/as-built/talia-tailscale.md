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

**Unlike upstream:** where a route of ours and another, live or dead, hold a port
(after the machine got a new name), ours counts only under the current name;
upstream takes the port for ours and overwrites a live one. If `tailscale status`
fails then, it says so (`Error::Unnamed`) and publishes nothing. On the way out
without the name, the route is taken down if every root of the port is this
server's. `funnel_on` reads `AllowFunnel` (Tailscale's `ipn.ServeConfig`), which
upstream does not look at.

With ours under one former name and a live one under another, nothing under the
current one, talia still leaves the port alone, though it is free.

**Known gaps, as upstream:**

- A crash, SIGKILL or a second Ctrl+C leaves the route; it then leads to whatever
  takes the port. `tailscale serve --https=443 --set-path=/ off` removes it.
- No managed policy is read, which upstream asks before it serves (as for `--lan`).

`talia pair --tailscale` uses the same calls and `who_answers`
(`talia-cli/src/pair/tailscale.rs`).

**Missing:** SSH information (`readTailscaleSshEnabled`, remote open targets).
`talia-config` has its own reading of `tailscale status` for the other addresses.

**Not verified:** against a real `tailscale`; the tests run a script in its place,
and the https probe has only been tried against http.

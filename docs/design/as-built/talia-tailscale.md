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

**Unlike upstream:** where a route of ours and a live one of somebody else hold a
port (after the machine got a new name), the one under the current name decides.
Upstream takes the port for ours and overwrites the other.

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

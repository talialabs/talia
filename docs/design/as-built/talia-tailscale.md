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

**Known gaps, as upstream:**

- After a rename of the machine, talia's old route under the former name hides a
  live route under the current one, which is then overwritten.
- A crash, SIGKILL or a second Ctrl+C leaves the route; it then leads to whatever
  takes the port. `tailscale serve --https=443 --set-path=/ off` removes it.
- No managed policy is read, which upstream asks before it serves (as for `--lan`).

**Missing:** `talia pair --tailscale` (the CLI can use this crate), SSH
information (`readTailscaleSshEnabled`, remote open targets). `talia-config`
has its own reading of `tailscale status` for the other addresses.

**Not verified:** against a real `tailscale`; the tests run a script in its place,
and the https probe has only been tried against http.

# talia-net

The way out: with `NODE_USE_ENV_PROXY=1` (or `--use-env-proxy` in
`NODE_OPTIONS`) talia's requests go through `HTTP_PROXY` / `HTTPS_PROXY`,
past those that `NO_PROXY` names, as upstream's server (Node) sends them.

## What exists

- `install()` takes the variables once, at the top of `main`. Without it
  everything is direct.
- `connector()` / `client()` are what every client that leaves the machine is
  built with; `dial()` gives a WebSocket its connection. The TLS configuration
  is the caller's (`talia-tls`), and checks a proxy over TLS too.
- Proxies: `http://`, `https://`, `socks://`, `socks5://`. A plain request is
  given to the proxy to send on, a secured one goes through `CONNECT`; a SOCKS
  proxy is given the name. A proxy that upstream cannot use (upstream then does
  not start) fails the requests it would serve: they do not go around it.
- A user name and password are kept apart from the proxy's address, so no error
  names them.
- `talia-source-rules` fails a client that opens connections of its own.

## Differences

- This machine (`localhost`, `127.0.0.0/8`, `::1`) is always direct. Upstream
  sends it to the proxy unless `NO_PROXY` names it.
- The probe of a tailnet address (`talia-tailscale`) is direct; upstream's
  takes the proxy.
- A WebSocket to a device hub over plain HTTP goes through `CONNECT`; upstream
  has the proxy forward it.
- A proxy over TLS named by an IP address works; upstream fails with it.

## Proof

`tests/upstream/record.sh` runs upstream's `outboundHttp.ts` under its Node
against made-up proxies and records each decision (`expected.json`); the tests
ask `talia-net` the same. `tests/it` sends requests through made-up proxies on
the loopback with a made-up authority.

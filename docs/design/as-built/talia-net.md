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
- Through a proxy, opening a connection has a limit: the caller's, else 10 s,
  or 300 s where the proxy is asked for a `CONNECT`, as upstream waits for its
  answer. The connection to an HTTP proxy itself always has 10 s. A proxy's 407
  to a request it was to forward is an error, not the server's answer.
- `RequestError::is_refused_by_proxy` tells a proxy that said no from one that is not there. For a
  `CONNECT` the status is not known (`hyper-util` keeps only a 407); a SOCKS refusal is not told apart.
- `talia-source-rules` fails a client that opens connections of its own
  (`HttpConnector`, `TcpStream::connect`, `connect_async`,
  `hyper::client::conn`), but for the files it names, which reach this machine,
  the tailnet or a local socket, or are direct in upstream too.
- `direct_client()` takes no proxy and resolves names with the caller's lookup,
  so that the caller judges the addresses it is connected to (MCP webhooks,
  whose upstream agent takes no proxy either).

## Differences

- This machine (`localhost`, `127.0.0.0/8`, `::1`) is always direct. Upstream
  sends it to the proxy unless `NO_PROXY` names it.
- The probe of a tailnet address (`talia-tailscale`) is direct; upstream's
  takes the proxy.
- A WebSocket to a device hub over plain HTTP goes through `CONNECT`; upstream
  has the proxy forward it.
- A proxy over TLS named by an IP address works; upstream fails with it.
- A SOCKS proxy (`hyper-util`'s handshake) takes less than upstream's: user
  name, password and host name together over 249 bytes fail ("failed serialize
  request"), and with a login set a proxy that asks for none refuses it, as
  only the login is offered. Upstream takes 255 bytes of each and offers both.

## Proof

`tests/upstream/record.sh` runs upstream's `outboundHttp.ts` under its Node
against made-up proxies and records each decision (`expected.json`); the tests
ask `talia-net` the same. `tests/it` sends requests through made-up proxies on
the loopback with a made-up authority.

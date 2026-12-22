# talia-acp-bridge

`talia acp-mcp-bridge` and `talia acp-mcp-call`: how an ACP agent that takes no MCP
over HTTP reaches the server's tools (`apps/server/src/mcp/AcpMcpStdioBridge.ts`,
`AcpMcpCall.ts`).

## What exists

- `relay.rs`: a stdio MCP server that posts each line to the endpoint and writes
  what comes back, with the session id and protocol version headers, the event
  stream of a `subscriptions/listen`, cancellation and `tools/list_changed`.
- `call.rs`: one tool call from a shell, its arguments as an argument or from
  standard input, the result on standard output.
- `http.rs`: the two share the request and the reading of JSON and event streams.
- The endpoint and the bearer come from the environment, never from the command
  line, and nothing is logged.

`talia-acp` decides which agent gets it (`servers.rs`); `talia-server` runs it
before anything else of the program.

## Proof

`tests/oracle/bridge.mjs` runs upstream's two against a scripted endpoint and
records every request and line; `tests/it` replays them.

## What is missing

- Nothing of upstream's two commands that is known.

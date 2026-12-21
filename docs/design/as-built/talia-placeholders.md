# talia-placeholders

`PlaceholdersFeature` answers, empty or disabled, what the web app calls while
it loads and no feature answers yet, and takes the app's browser traces
(`POST /api/observability/v1/traces`, dropped). A feature that registers one of
these methods replaces the answer without touching this crate. Streams that are
not listed stay open and silent through `talia-app`.

## To be replaced

- `orchestration.*`: shell stream, archive, older settled, thread search, titles.
- `subscribeAuthAccess`: sign-in; the current session is not listed.
- `server.getSettings` (upstream's defaults, from `talia-config`),
  `server.refreshProviders`, `server.discoverSourceControl`.
- `preview.*`, terminals, scheduled tasks, project clones and content search,
  issues, peer links, MCP servers.

## Proof

`tests/upstream/record.sh` asks an empty upstream server the same; the tests
list what may differ.

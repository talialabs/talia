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
  `server.refreshProviders`, `server.discoverSourceControl`,
  `server.getProviderRuntimeModeLimits` (no limits).
- `preview.*`, terminals, scheduled tasks, project clones and content search,
  issues, peer links, MCP servers.

## Missing

`projects.readFile`, which the app calls for a project's `t3.json`, still ends
in a defect: an answer has to depend on the file, so no fixed one is honest.

## Proof

`tests/upstream/record.sh` asks an empty upstream server the same; the tests
list what may differ.

# talia-placeholders

`PlaceholdersFeature` answers, empty or disabled, what the web app calls while
it loads and no feature answers yet, and takes the app's browser traces
(`POST /api/observability/v1/traces`, dropped). A feature that registers one of
these methods replaces the answer without touching this crate. Streams that are
not listed stay open and silent through `talia-app`.

It also handles the effect `preview.cleanup` (a deleted thread's browser
previews): there are none, so it succeeds and does nothing. Whoever builds
previews takes it over.

## To be replaced

- `orchestration.*`: shell stream, archive, older settled, thread search, titles.
- `subscribeAuthAccess`: sign-in; the current session is not listed.
- `server.getSettings` (upstream's defaults, from `talia-config`),
  `server.refreshProviders`, `server.getProviderRuntimeModeLimits` (no limits).
- `preview.*`, terminals, scheduled tasks, project clones and content search,
  issues, peer links, MCP servers, prompt suggestions, discovered local servers
  (`scannedAt` is 1970: nothing was ever scanned).
- `sourceControl.starred`: not starred, as for somebody who is not signed in.
- `workspace.taskFolder`, `workspace.layoutCommands`: none, as upstream says for a plain
  project. A project whose `t3.json` has a `worktreeLayout` gets the same answer, which
  is wrong: its commands are neither shown for approval nor run. They would run while a task
  folder is laid out, which talia does not do, so an approval would promise something false.
- `provider.install.subscribe` and `provider.auth.subscribe`: "nothing running" for
  the three agents the app asks about on its first page, by instance id. Another
  instance gets a silent stream where upstream answers from its settings or fails.
  The sign-in methods are upstream's, but starting one fails.

## Missing

`projects.readFile`, which the app calls for a project's `t3.json`, still ends
in a defect: an answer has to depend on the file, so no fixed one is honest.

## Proof

`tests/upstream/record.sh` asks an empty upstream server the same; the tests
list what may differ.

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
- `preview.*`, terminals, scheduled tasks, the list of project clones, content search,
  issues, peer links, MCP servers, prompt suggestions, discovered local servers
  (`scannedAt` is 1970: nothing was ever scanned).
- `sourceControl.starred`: not starred, as for somebody who is not signed in.
- `workspace.taskFolder`, `workspace.layoutCommands`: none, as upstream says for a plain
  project. A project whose `t3.json` has a `worktreeLayout` gets the same answer, which
  is wrong: its commands are neither shown for approval nor run.
- `provider.install.subscribe` and `provider.auth.subscribe`: "nothing running" for
  every instance, with no way to sign in (`methods: []`). The install state names the
  instance's driver from the settings; upstream fails for an instance it cannot install.

## Refused

- `projectClone.start`: upstream's `OrchestrationDispatchCommandError`, whose message
  the app shows under "Clone failed": clone with git, then add the folder. The app
  offers cloning whatever `projectCloneTracking` says, so it cannot be hidden.
- `agentSessions.import`: none of the method's errors carries a sentence, and the
  welcome page shows its own ("Could not import thread history.") whatever the
  server says. No capability or setting hides the import. The sentence, which names
  `talia import`, only reaches the logs.

## Missing

`projects.readFile`, which the app calls for a project's `t3.json`, still ends
in a defect: an answer has to depend on the file, so no fixed one is honest.

## Proof

`tests/upstream/record.sh` asks an empty upstream server the same; the tests
list what may differ.

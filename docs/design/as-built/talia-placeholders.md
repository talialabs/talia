# talia-placeholders

`PlaceholdersFeature` answers, empty or disabled, what the web app calls while
it loads and no feature answers yet, and takes the app's browser traces
(`POST /api/observability/v1/traces`, dropped). A feature that registers one of
these methods replaces the answer without touching this crate. Streams that are
not listed stay open and silent through `talia-app`.

It also handles the effect `preview.cleanup` (a deleted thread's browser
previews): there are none, so it succeeds and does nothing. Whoever builds
previews takes it over.

## What is still a placeholder

`talia methods --placeholder` lists them. "Home" is an imported T3 Code home.
"No task" means nobody was given it yet (2026-12-22).

| Method | Built by | True with several Claude accounts, MCP servers, worktrees, a home? |
| --- | --- | --- |
| `agentSessions.import` | no task | Refuses, truly. No account's history is imported; T3 Code's threads come with `talia import`. |
| `issueTrackers.list` | no task | Not for a home with trackers connected: none are listed. |
| `issues.list` | no task | As above: a connected tracker's issues are not shown. |
| `mcpGateway.servers` | no task | Only for the defaults. A home's own MCP servers are not listed, and a gateway that was on shows as off. |
| `orchestration.subscribePromptSuggestion` | no task | True: nothing is suggested. |
| `peerLinks.list` | T54 | Not for a home with linked machines: none are listed. |
| `peerLinks.names` | T54 | As above. |
| `preview.list` | no task | True: this server opens no previews. |
| `preview.reportProfiles` | no task | True: accepted and dropped. |
| `projectClone.start` | no task | Refuses, truly: clone with git, then add the folder. |
| `provider.auth.subscribe` | T48 (sign-ins) | True for every account: none can be signed in from here. |
| `provider.install.subscribe` | T48 (sign-ins) | True for every account: nothing is being installed. |
| `server.getProcessResourceHistory` | no task | Says that no history is recorded. |
| `server.getProviderRuntimeModeLimits` | no task | Not where a settings file of an account or folder switches Claude's Auto mode off: the app still offers it. |
| `server.getResourceTelemetryHistory` | no task | Empty, under a monitor that says it is not built. |
| `server.getTraceDiagnostics` | no task | Says that no trace files are written. |
| `server.reclaimDatabaseSpace` | no task | Refuses with the reason. |
| `server.reportClientActivity` | no task | True: nothing reads it. |
| `server.retryResourceTelemetry` | no task | True: not accepted. |
| `server.searchAcpRegistry` | no task | Says that the registry is not built. |
| `server.signalProcess` | no task | Refuses and names `kill`. |
| `sourceControl.starred` | nobody | Untrue on purpose: "starred", so the app does not ask for a star upstream wants. |
| `subscribeDiscoveredLocalServers` | no task | Not while a dev server runs, in a project or a worktree: it is not listed. |
| `subscribeProjectClones` | no task | True: nothing is cloning. |
| `subscribeResourceTelemetry` | no task | True: the monitor is unavailable and says why. |
| `workspace.layoutCommands` | no task | Not for a `t3.json` with a `worktreeLayout`: its commands are neither shown for approval nor run. |
| `workspace.taskFolder` | no task | The same project gets no task folder. A plain project's worktrees are right. |

The diagnostics, reclaim and signal answers are registered by `talia-host`, the
rest here. This crate also still registers `orchestration.subscribeShell`,
`getArchivedShellSnapshot`, `getOlderSettledThreads`, `getThreadTitles`,
`subscribeAuthAccess`, `server.getSettings` and `server.refreshProviders`;
features answer all of those.

The two provider streams answer for every instance id, whether or not the
settings name it, and the install state names the instance's driver from the
settings; upstream fails for an instance it cannot install.

## Refused

- `projectClone.start`: upstream's `OrchestrationDispatchCommandError`, whose message
  the app shows under "Clone failed": clone with git, then add the folder. The app
  offers cloning whatever `projectCloneTracking` says, so it cannot be hidden.
- `agentSessions.import`: none of the method's errors carries a sentence, and the
  welcome page shows its own ("Could not import thread history.") whatever the
  server says. No capability or setting hides the import. The sentence, which names
  `talia import`, only reaches the logs.

## Proof

`tests/upstream/record.sh` asks an empty upstream server the same; the tests
list what may differ.

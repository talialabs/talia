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
| `preview.list` | no task | True: this server opens no previews. |
| `preview.reportProfiles` | no task | True: accepted and dropped. |
| `provider.install.subscribe` | T48 (sign-ins) | True for every account: nothing is being installed. |
| `server.getTraceDiagnostics` | no task | Says that no trace files are written. |
| `server.reclaimDatabaseSpace` | no task | Refuses with the reason. |
| `server.searchAcpRegistry` | no task | Says that the registry is not built. |
| `sourceControl.starred` | nobody | Untrue on purpose: "starred", so the app does not ask for a star upstream wants. |
| `workspace.layoutCommands` | no task | Not for a `t3.json` with a `worktreeLayout`: its commands are neither shown for approval nor run. |
| `workspace.taskFolder` | no task | The same project gets no task folder. A plain project's worktrees are right. |

The trace diagnostics and reclaim answers are registered by `talia-host`, the
rest here. This crate also still registers `orchestration.subscribeShell`,
`getArchivedShellSnapshot`, `getOlderSettledThreads`, `getThreadTitles`,
`subscribeAuthAccess`, `server.getSettings` and `server.refreshProviders`;
features answer all of those.

The install state answers for every instance id, whether or not the settings name
it, and names the instance's driver from the settings; upstream fails for an instance it cannot install.

## Proof

`tests/upstream/record.sh` asks an empty upstream server the same; the tests
list what may differ.

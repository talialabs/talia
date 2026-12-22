# talia-placeholders

`PlaceholdersFeature` answers, empty or disabled, what the web app calls while
it loads and no feature answers yet, and takes the app's browser traces
(`POST /api/observability/v1/traces`, dropped). A feature that registers one of
these methods replaces the answer without touching this crate. Streams that are
not listed stay open and silent through `talia-app`.

## What is still a placeholder

`talia methods --placeholder` lists them: what talia refuses on purpose. No method waits for a task
(2026-12-22).

This crate also still registers `orchestration.subscribeShell`,
`getArchivedShellSnapshot`, `getOlderSettledThreads`, `getThreadTitles`,
`subscribeAuthAccess`, `server.getSettings` and `server.refreshProviders`;
features answer all of those.

## Proof

`tests/upstream/record.sh` asks an empty upstream server the same; the tests
list what may differ.

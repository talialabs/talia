> Read at upstream `5c94125b`. Drift to the pin `e6cb4d2b65`: **low** trust, 5/8 (62%) of cited lines unchanged, 18% churn in cited files ([drift table](drift.md)). Not yet corrected.

# 25. Workflows

Upstream's own workflow engine (`apps/server/src/workflows/`, about 10,000 lines of source and 6,000 of tests), not Claude's workflow tool. Read for the port of the ten `workflows.*` methods.

## What was read

- In full: `Workflows.ts` (the service, `disabled`, `off`, `wholeLists`), `WorkflowRuntime.ts` (the definitions folder, `make`, `gate`, `layer`), `api.ts`, `options.ts`, the handlers in `ws.ts` 3125-3162 and `toWorkflowRequestError` at 2050, `packages/contracts/src/workflow.ts` 135-400, `packages/contracts/src/rpc.ts` 2552-2609.
- Skimmed: `workflow.ts` 1-150 and `engineTag`, `text`; `WorkflowEngine.ts` 1-222 and its `layer` (1615-1642); `WorkflowAgentThreads.ts` 1-60; `WorkflowStore.ts` `detailCut`; the web `WorkflowsPage.tsx`, `WorkflowDefinitionEditor.tsx` and `LabsSettingsPanel.tsx` where they meet the server; Effect's `NodeFileSystem.remove` and `PlatformError.message`.
- Not read: the rest of `WorkflowEngine.ts`, `WorkflowStore.ts`, `workflow.ts`, `workflowAgent.ts`, `stepServices.ts`, `triggers.ts`, `WorkflowForge.ts`, `forgeApi.ts`, `runReferences.ts`, `WorkflowAgentLinks.ts`, and the MCP tool `t3_workflow`.

## How a workflow runs

1. **Definitions are code.** Every file in `<base>/workflows/` (or the folder or single file `T3CODE_WORKFLOWS` names) whose name matches `^[A-Za-z0-9_][\w.-]*\.(ts|mts|js|mjs)$` is imported into the server process with Node's dynamic `import` (`WorkflowRuntime.ts`, `evaluate`). Before the import the server puts `T3`, `Effect`, `Schema`, `Option`, `Duration` and `Schedule` on `globalThis`; a file calls `T3.workflow(…)` or exports what it returned. A file's local imports are reloaded with it through module hooks.
2. **A body is an Effect program.** `T3.step`, `T3.agent`, `T3.ask`, `T3.wait`, `T3.sleep`, `T3.invoke` and the rest (`api.ts`) are Effect values built on Effect's own durable workflow engine (`effect/workflow`: `Activity`, `DurableDeferred`, `DurableClock`; `effect/cluster`'s `ClusterWorkflowEngine` with a SQL runner). A body is replayed after a restart; anything that touches the world goes through `step`, whose result is journaled.
3. **Storage** is the `workflow_*` tables of note 10 plus the cluster engine's own journal tables. With no definitions registered but runs kept, the engine runs on `WorkflowEngine.layerMemory` and only reads the store, to serve their history (`WorkflowEngine.ts` 1630-1636).
4. **Agent steps are threads.** `WorkflowAgentThreads.ts` launches or reuses a thread through `ThreadLaunchService` and `ThreadManagementService` and asks the turn for a result; the result arrives as `run.output.submit` (`ThreadManagementService.ts` 1050, 1096), which talia's core already has.
5. **Questions** are `T3.ask` waits. `workflows.answer` sends `{choice, reason?}` with the answering client session's label (`ws.ts` 3132-3154); one answer per asking.

## The switch and the folder

`gate` (`WorkflowRuntime.ts` 896-1056) keeps the whole runtime behind `workflowsEnabled` (default `false`; Settings → Labs → Workflows). While off, `Workflows.off` refuses every request with `OFF`, except the two streams, which send one empty list (`{workflows: [], runs: [], questions: []}` and `{needsYou: 0, active: 0, total: 0}`), and the definitions read as `offDefinitions`: the folder, `single`, no files, `[{message: OFF}]`, revision 0, no problem. Save and delete answer `{changed: false, problems: [{message: OFF}]}`. Turning the switch runs `make` in a scope of its own, which turning off closes; both streams follow the turns.

`make` (`WorkflowRuntime.ts` 336-889):

- creates the folder, ignoring a failure;
- reloads on folder events (300 ms debounce) and every 15 s while a change is held back. A reload reads every definition file, loads the ones whose text or local imports changed, and reports (bumps `revision` and sets `problem`) when anything changed, when the set of misnamed files changed, or while problems stand between files;
- `problem` is every broken file's problem, every held-back change's, every misnamed file's (`It is not loaded. <NAMING>`, for a code file not starting with a dot) and the problems between files, each as `file: message`, joined by newlines;
- boots no engine while nothing loads and no runs are kept: the service is then `Workflows.disabled`, which refuses start, answer, resume and cancel with `This server defines no workflows yet. Add a file to the workflows folder of its T3 home.`, answers `get` with `Workflow run <id> was not found.` and `about` with no runs;
- adds `definition: {revision, problem}` to every whole list `workflows.subscribe` sends, and sends both streams a new frame on every report.

`save` refuses a bad name, writes the text to `.<name>.check-<n><ext>` beside the file, loads that draft, deletes it, refuses when it does not load or would clash with another file or drop a version an unfinished run needs, and only then writes the file and reloads. `remove` refuses a bad name (and always in single-file mode), refuses when it would drop a needed version, deletes, and reloads. A failed delete reads `Could not delete <name>: <Effect PlatformError>`, for example `NotFound: FileSystem.remove (<path>): ENOENT: no such file or directory, lstat '<path>'`.

All replies from the four states above were captured from upstream's real server by `crates/talia-server/tests/upstream/workflows-check.sh`.

## For talia

Running a workflow means running its file: JavaScript that expects Effect 4 as globals and Effect's cluster workflow engine underneath. talia has no JavaScript runtime. The routes are embedding one with Effect bundled and reimplementing the `T3` primitives and the durable engine to match Effect's journal, or running upstream's engine in a Node process beside talia. Neither is decided; see `docs/design/try-it.md`, section 14.3.

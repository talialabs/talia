// Writes expected/queue_rows.json: what the server's list says of a thread while its turns end and
// those of the messages in its queue begin, from upstream's own `threadShellFromProjection`, as it
// goes over the wire. Needs `. scripts/upstream-env.sh`, then `node queue_rows.mjs`.
import { createRequire } from "node:module";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const upstream = process.env.TALIA_UPSTREAM;
const of = createRequire(join(upstream, "apps/server/package.json"));
const load = (path) => import(pathToFileURL(path).href);
const { threadShellFromProjection } = await load(
  join(upstream, "apps/server/src/orchestration-v2/ProjectionStore.ts"),
);
const { OrchestrationV2ThreadShellJson } = await load(
  join(upstream, "packages/contracts/src/orchestrationV2.ts"),
);
const DateTime = await load(of.resolve("effect/DateTime"));
const Schema = await load(of.resolve("effect/Schema"));

const at = (seconds) => DateTime.makeUnsafe(Date.UTC(2026, 11, 21, 12, 0, seconds));
const run = (id, ordinal, status, rest = {}) => ({
  id,
  ordinal,
  status,
  userMessageId: `said-${id}`,
  requestedAt: at(ordinal - 1),
  rootNodeId: `root-${id}`,
  startedAt: status === "queued" ? null : at(ordinal === 1 ? 0 : 4),
  completedAt: ["completed", "failed"].includes(status) ? at(3) : null,
  ...rest,
});
const queued = run("next", 2, "queued");
const held = run("held", 2, "queued", { queueHeld: true });

const wentWrong = {
  id: "went-wrong",
  type: "error",
  status: "failed",
  runId: "run",
  nodeId: "root-run",
  ordinal: 3,
  updatedAt: at(3),
  failure: { class: "provider_error", message: "The provider closed the connection.", code: null },
};
const last = (runs) =>
  runs
    .flatMap((run) => [run.requestedAt, run.startedAt, run.completedAt])
    .filter((one) => one !== null)
    .toSorted((one, other) => DateTime.toEpochMillis(one) - DateTime.toEpochMillis(other))
    .at(-1);

// The runs, and when the thread was seen.
const CASES = {
  runs: [[run("run", 1, "running")]],
  "waits for its work": [[run("run", 1, "waiting")]],
  ended: [[run("run", 1, "completed")]],
  "ended and seen": [[run("run", 1, "completed")], at(3)],
  failed: [[run("run", 1, "failed")]],
  "runs before one in the queue": [[run("run", 1, "running"), queued]],
  "ended before one in the queue": [[run("run", 1, "completed"), queued]],
  "the next begins": [[run("run", 1, "completed"), run("next", 2, "starting")]],
  "the next runs": [[run("run", 1, "completed"), run("next", 2, "running")]],
  "runs with one held": [[run("run", 1, "running"), held]],
  "ended with one held": [[run("run", 1, "completed"), held]],
};

const thread = (runs, seen) => ({
  createdBy: "user",
  creationSource: "web",
  id: "t1",
  projectId: "p1",
  title: "The lamp",
  providerInstanceId: "codex",
  modelSelection: { instanceId: "codex", model: "gpt-5.4" },
  runtimeMode: "full-access",
  interactionMode: "default",
  branch: null,
  worktreePath: null,
  lineage: { parentThreadId: null, relationshipToParent: null, rootThreadId: "t1" },
  forkedFrom: null,
  activeProviderThreadId: null,
  createdAt: at(-120),
  updatedAt: last(runs),
  archivedAt: null,
  settledOverride: null,
  settledAt: null,
  lastVisitedAt: seen,
  deletedAt: null,
});

const rows = Object.entries(CASES).map(([name, [runs, seen = at(-60)]]) => {
  const shell = threadShellFromProjection({
    thread: thread(runs, seen),
    runs,
    attempts: [],
    nodes: [],
    runtimeRequests: [],
    messages: runs.map((run) => ({
      id: run.userMessageId,
      role: "user",
      createdBy: "user",
      text: "Light it",
      createdAt: run.requestedAt,
      updatedAt: run.requestedAt,
    })),
    providerSessions: [],
    providerThreads: [],
    turnItems: runs.some((run) => run.status === "failed") ? [wentWrong] : [],
    visibleTurnItems: [],
    plans: [],
    updatedAt: last(runs),
  });
  return [name, Schema.encodeSync(OrchestrationV2ThreadShellJson)(shell)];
});
writeFileSync(
  new URL("expected/queue_rows.json", import.meta.url),
  `${JSON.stringify(Object.fromEntries(rows), null, 1)}\n`,
);

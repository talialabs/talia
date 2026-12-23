// Writes expected/merged.json: the one thread list the web app makes of the made-up threads of two
// servers (`partitionThreadList`, with the "Working" shelf on), and of each server alone, run from
// the web app's own code. Needs `. scripts/upstream-env.sh`, then `node merged.mjs`.
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { withPackages } from "./web.mjs";

const NOW = "2026-12-23T12:00:00.000Z";

const at = (hour, minute) => `2026-12-21T${String(hour).padStart(2, "0")}:${String(minute).padStart(2, "0")}:00.000Z`;

/** A thread as a server's list sends it. */
const thread = (id, rest = {}) => ({
  id,
  projectId: "p",
  title: id,
  createdBy: "user",
  creationSource: "web",
  status: "completed",
  providerInstanceId: "claudeAgent",
  modelSelection: { instanceId: "claudeAgent", model: "claude-opus-5-5" },
  runtimeMode: "full-access",
  interactionMode: "default",
  branch: null,
  worktreePath: null,
  lineage: { parentThreadId: null, relationshipToParent: null, rootThreadId: id },
  forkedFrom: null,
  activeProviderThreadId: null,
  latestRunId: "r",
  activeRunId: null,
  latestRunRequestedAt: at(10, 0),
  latestRunCompletedAt: at(10, 0),
  pendingRuntimeRequest: null,
  latestVisibleMessage: null,
  latestUserMessageAt: at(10, 0),
  hasActionableProposedPlan: false,
  itemCount: 1,
  visibleItemCount: 1,
  settledOverride: null,
  settledAt: null,
  createdAt: at(8, 0),
  updatedAt: at(8, 0),
  archivedAt: null,
  deletedAt: null,
  ...rest,
});

const returned = (id, minute, rest = {}) =>
  thread(id, { latestRunRequestedAt: at(10, minute), latestRunCompletedAt: at(10, minute), ...rest });
const working = (id, minute, rest = {}) =>
  thread(id, {
    status: "running",
    activeRunId: "r",
    latestRunCompletedAt: null,
    latestRunRequestedAt: at(10, minute),
    latestUserAuthoredMessageAt: at(10, minute),
    ...rest,
  });
const pinned = (id, key, rest = {}) =>
  thread(id, { pinnedAt: at(9, 0), ...(key === null ? {} : { pinOrderKey: key }), ...rest });
const snoozed = (id, until, rest = {}) => thread(id, { snoozedUntil: until, snoozedAt: at(11, 0), ...rest });
const settled = (id, when, rest = {}) =>
  thread(id, { settledOverride: "settled", settledAt: when, ...rest });
// A place the user gave a thread, written at 11:00 unless said otherwise. A thread that returned
// later is back where its return puts it, and so is one whose place has no time.
const placed = (id, minute, key, stamped = at(11, 0), rest = {}) =>
  returned(id, minute, { activeOrderKey: key, ...(stamped === null ? {} : { activeOrderAt: stamped }), ...rest });
const departed = (environmentId, threadId) => ({
  handoff: { state: "departed", handoffId: "h", environmentId, label: "Elsewhere", threadId },
});

// One id on both servers, with times that are the same too, wherever a tie can be. `keyAt` is
// the web app's key of a thread that returned at a time.
const servers = (keyAt) => ({
  "env-a": [
    pinned("pin-b", "b"),
    pinned("pin-tie", "m"),
    pinned("pin-loose-old", null, { createdAt: at(7, 0) }),
    returned("act-new", 40),
    returned("act-tie", 20),
    thread("act-unsettled", { unsettledAt: at(10, 35) }),
    working("work-new", 50),
    working("work-tie", 10),
    working("ask", 45, {
      status: "waiting",
      pendingRuntimeRequest: { id: "q", kind: "command", createdAt: at(10, 45), responseCapability: { type: "live" } },
    }),
    snoozed("snooze-late", "2026-12-25T09:00:00.000Z"),
    snoozed("snooze-tie", "2026-12-24T09:00:00.000Z"),
    snoozed("snooze-pinned", "2026-12-24T12:00:00.000Z", { pinnedAt: at(9, 0), pinOrderKey: "a" }),
    settled("done-old", at(9, 30)),
    settled("done-tie", at(9, 0)),
    returned("child", 55, {
      lineage: { parentThreadId: "act-new", relationshipToParent: "subagent", rootThreadId: "act-new" },
    }),
    returned("moved-away", 33, departed("env-b", "moved-here")),
    returned("moved-to-nothing", 22, departed("env-b", "not-listed")),
    returned("moving", 11, { handoff: { state: "pending", handoffId: "h2", environmentId: "env-b", label: "Elsewhere" } }),
    returned("other-project", 25, { projectId: "q" }),
    // Written lower than it returned, between two that nobody placed, and at the very end.
    placed("by-hand-middle", 5, `${keyAt(Date.parse(at(10, 26)))}`),
    placed("by-hand-end", 59, "m"),
    // Out of date: it returned after it was placed, or nobody knows when that was.
    placed("by-hand-returned", 38, "m", at(10, 15)),
    placed("by-hand-unstamped", 36, "m", null),
    // Written far above the first row: a later return still has to beat it.
    placed("by-hand-top", 1, "0a"),
    placed("by-hand-tie", 2, "n"),
    // Its place says nothing while it works.
    working("by-hand-working", 15, { activeOrderKey: "b", activeOrderAt: at(11, 0) }),
    // Woken at 11:00: it is where it was, not on top.
    snoozed("woke", at(11, 0).replace("21T", "23T")),
    snoozed("woke-placed", at(11, 0).replace("21T", "23T"), { activeOrderKey: "m", activeOrderAt: at(11, 30) }),
  ],
  "env-b": [
    pinned("pin-a", "a"),
    pinned("pin-tie", "m"),
    pinned("pin-loose-new", null, { createdAt: at(9, 30) }),
    returned("act-mid", 30),
    returned("act-tie", 20),
    working("work-mid", 30),
    working("work-tie", 10),
    snoozed("snooze-soon", "2026-12-23T18:00:00.000Z"),
    snoozed("snooze-tie", "2026-12-24T09:00:00.000Z"),
    settled("done-new", at(9, 45)),
    settled("done-unstamped", null),
    settled("done-tie", at(9, 0)),
    returned("moved-here", 34),
    returned("other-project", 26, { projectId: "q" }),
    placed("by-hand-middle", 4, `${keyAt(Date.parse(at(10, 24)))}`),
    placed("by-hand-tie", 2, "n"),
    placed("by-hand-returned", 39, "0b", at(10, 39)),
  ],
});

await withPackages(async (dir) => {
  const program = join(dir, "packages/client-runtime/program.mjs");
  writeFileSync(
    program,
    `
import * as Schema from "effect/Schema";
import { OrchestrationV2ThreadShell } from "@t3tools/contracts";
import { partitionThreadList } from "./src/state/threadList.ts";
import { presentThreadShell } from "./src/state/models.ts";

const decode = Schema.decodeUnknownSync(Schema.toCodecJson(OrchestrationV2ThreadShell));
export { activeOrderKeyAt as keyAt } from "./src/state/threadSort.ts";
export const list = (servers, scope, now) => {
  const threads = Object.entries(servers).flatMap(([server, wire]) =>
    wire.map((one) => presentThreadShell(server, decode(one))));
  const partition = partitionThreadList({
    threads,
    now,
    scopedProjectKeys: scope === null ? null : new Set(scope),
    workingShelfEnabled: true,
  });
  const keys = (section) => section.map((one) => one.environmentId + " " + one.id);
  return {
    pinned: keys(partition.pinnedThreads),
    active: keys(partition.activeThreads),
    working: keys(partition.workingThreads),
    snoozed: keys(partition.snoozedThreads),
    settled: keys(partition.settledThreads),
  };
};
`,
  );
  const { list, keyAt } = await import(program);
  const SERVERS = servers(keyAt);
  const only = (server) => ({ [server]: SERVERS[server] });
  const cases = [
    { name: "both", servers: ["env-a", "env-b"], scope: null },
    { name: "the first alone", servers: ["env-a"], scope: null },
    { name: "the second alone", servers: ["env-b"], scope: null },
    // One project of each, under the id both use for it.
    { name: "narrowed", servers: ["env-a", "env-b"], scope: ["env-a:p", "env-b:q"] },
  ];
  const answers = {
    now: NOW,
    servers: SERVERS,
    cases: cases.map((one) => ({
      ...one,
      expected: list(Object.assign({}, ...one.servers.map(only)), one.scope, NOW),
    })),
  };
  writeFileSync(new URL("expected/merged.json", import.meta.url), `${JSON.stringify(answers, null, 1)}\n`);
  for (const one of answers.cases) console.log(one.name, JSON.stringify(one.expected));
});

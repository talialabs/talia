// Writes expected/merged.json: the one thread list the web app makes of the made-up threads of two
// servers (`partitionThreadList`, with the "Working" shelf on), and of each server alone, run from
// the web app's own code. Needs `. scripts/upstream-env.sh`, then `node merged.mjs`.
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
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
const departed = (environmentId, threadId) => ({
  handoff: { state: "departed", handoffId: "h", environmentId, label: "Elsewhere", threadId },
});

// One id on both servers, with times that are the same too, wherever a tie can be.
const SERVERS = {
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
  ],
};

// The upstream packages as they are at the web app's commit, their dependencies as installed.
const dir = mkdtempSync(join(tmpdir(), "merged-"));
try {
  execFileSync("tar", ["-x", "-C", dir], {
    input: execFileSync("git", ["-C", upstream, "archive", WEB, "packages"], { maxBuffer: 1 << 29 }),
  });
  mkdirSync(join(dir, "node_modules/@t3tools"), { recursive: true });
  for (const name of readdirSync(join(dir, "packages"))) {
    symlinkSync(join(dir, "packages", name), join(dir, "node_modules/@t3tools", name));
    const installed = join(upstream, "packages", name, "node_modules");
    if (!existsSync(installed)) continue;
    mkdirSync(join(dir, "packages", name, "node_modules"));
    for (const dependency of readdirSync(installed)) {
      if (dependency === "@t3tools") continue;
      symlinkSync(join(installed, dependency), join(dir, "packages", name, "node_modules", dependency));
    }
  }
  const program = join(dir, "packages/client-runtime/program.mjs");
  writeFileSync(
    program,
    `
import * as Schema from "effect/Schema";
import { OrchestrationV2ThreadShell } from "@t3tools/contracts";
import { partitionThreadList } from "./src/state/threadList.ts";
import { presentThreadShell } from "./src/state/models.ts";

const decode = Schema.decodeUnknownSync(Schema.toCodecJson(OrchestrationV2ThreadShell));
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
  const { list } = await import(program);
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
} finally {
  rmSync(dir, { recursive: true, force: true });
}

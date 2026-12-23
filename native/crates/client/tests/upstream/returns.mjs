// Writes expected/returns.json: how the web app's list stands as threads stop working, run from the
// web app's own code (`createInboxReturnTracker` and `partitionThreadList`, with the "Working" shelf
// on) with its clock and its timer in this script's hands. Needs `. scripts/upstream-env.sh`, then
// `node returns.mjs`.
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { withPackages } from "./web.mjs";

const NOW = Date.parse("2026-12-23T12:00:00.000Z");
/** A time on the day before, well before anything the stories do. */
const before = (minute) => `2026-12-22T10:${String(minute).padStart(2, "0")}:00.000Z`;
/** A time in the stories, in seconds from their start. */
const at = (seconds) => new Date(NOW + seconds * 1000).toISOString();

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
  latestRunRequestedAt: before(0),
  latestRunCompletedAt: before(0),
  pendingRuntimeRequest: null,
  latestVisibleMessage: null,
  latestUserMessageAt: before(0),
  hasActionableProposedPlan: false,
  itemCount: 1,
  visibleItemCount: 1,
  settledOverride: null,
  settledAt: null,
  createdAt: before(0),
  updatedAt: before(0),
  archivedAt: null,
  deletedAt: null,
  ...rest,
});

const idle = (id, minute, rest = {}) =>
  thread(id, { latestRunRequestedAt: before(minute), latestRunCompletedAt: before(minute), ...rest });
const working = (id, minute, rest = {}) =>
  thread(id, {
    status: "running",
    activeRunId: "r",
    latestRunCompletedAt: null,
    latestRunRequestedAt: before(minute),
    latestUserAuthoredMessageAt: before(minute),
    ...rest,
  });
/** The same thread, its run over at a time of the stories. */
const done = (id, minute, seconds, rest = {}) =>
  working(id, minute, { status: "completed", activeRunId: null, latestRunCompletedAt: at(seconds), ...rest });
const request = (kind, seconds) => ({
  status: "waiting",
  pendingRuntimeRequest: { id: "q", kind, createdAt: at(seconds), responseCapability: { type: "live" } },
});
const child = (id, parent, rest = {}) =>
  working(id, 1, {
    lineage: { parentThreadId: parent, relationshipToParent: "subagent", rootThreadId: parent },
    creationSource: "mcp",
    ...rest,
  });
const tasks = (...list) => ({ pendingBackgroundTasks: list.map((task, index) => ({ taskId: `t${index}`, ...task })) });
// A run over, and work of it still going: it reads as at work (`idle`).
const parked = (id, minute, rest = {}) => idle(id, minute, { ...tasks({ kind: "subagent" }), ...rest });
const placed = (key, seconds) => ({ activeOrderKey: key, activeOrderAt: at(seconds) });

const rest = [idle("idle-old", 10), idle("idle-new", 40)];

// Each step: the time, and the threads of the list from then on (the same as before without them).
const stories = () => [
  {
    name: "what waits for the user rises at once",
    steps: [
      {
        at: 0,
        threads: [
          ...rest,
          working("approval", 2),
          working("question", 3),
          working("plan", 4, { interactionMode: "plan" }),
          working("failed", 5),
          working("guest", 6),
          working("parent", 7),
          child("asker", "parent"),
          working("sign-in", 8),
        ],
      },
      {
        at: 10,
        threads: [
          ...rest,
          working("approval", 2, request("command", 10)),
          working("question", 3),
          working("plan", 4, { interactionMode: "plan" }),
          working("failed", 5),
          working("guest", 6),
          working("parent", 7),
          child("asker", "parent"),
          working("sign-in", 8),
        ],
      },
      {
        at: 20,
        threads: [
          ...rest,
          working("approval", 2),
          working("question", 3, request("user_input", 20)),
          done("plan", 4, 20, { interactionMode: "plan", hasActionableProposedPlan: true }),
          done("failed", 5, 19, { status: "failed", lastError: "It broke." }),
          working("guest", 6, { pendingGuestMessageCount: 1 }),
          working("parent", 7),
          child("asker", "parent", request("command", 20)),
          working("sign-in", 8, tasks({ kind: "command", needsUserAction: true, needsUserActionAt: at(20) })),
        ],
      },
      // Each goes back to work and finishes: the return seen before does not stand in the way.
      {
        at: 30,
        threads: [
          ...rest,
          working("approval", 2),
          working("question", 3),
          working("plan", 4),
          working("failed", 5),
          working("guest", 6),
          working("parent", 7),
          child("asker", "parent"),
          working("sign-in", 8),
        ],
      },
      {
        at: 40,
        threads: [
          ...rest,
          done("approval", 2, 40),
          working("question", 3),
          working("plan", 4),
          working("failed", 5),
          working("guest", 6),
          working("parent", 7),
          child("asker", "parent"),
          working("sign-in", 8),
        ],
      },
      { at: 43 },
    ],
  },
  {
    name: "one that stops is waited for, and may go on",
    steps: [
      { at: 0, threads: [...rest, working("ends", 2), working("goes-on", 3), working("asks-late", 4)] },
      { at: 10, threads: [...rest, done("ends", 2, 10), done("goes-on", 3, 10), done("asks-late", 4, 10)] },
      { at: 11, threads: [...rest, done("ends", 2, 10), working("goes-on", 3), done("asks-late", 4, 10)] },
      {
        at: 11.5,
        threads: [...rest, done("ends", 2, 10), working("goes-on", 3), done("asks-late", 4, 10, request("command", 11))],
      },
      { at: 12 },
      { at: 13 },
      // And once more, over before the wait would be.
      { at: 20, threads: [...rest, done("ends", 2, 10), done("goes-on", 3, 20), idle("asks-late", 4)] },
      { at: 30 },
    ],
  },
  {
    name: "what is not waited for",
    steps: [
      {
        at: 0,
        threads: [
          ...rest,
          working("long-ago", 2),
          working("pinned", 3),
          working("settled", 4),
          working("snoozed", 5),
          working("moved", 6),
          working("archived", 7),
          working("stopped", 8),
        ],
      },
      {
        at: 100,
        threads: [
          ...rest,
          done("long-ago", 2, 30),
          done("pinned", 3, 100, { pinnedAt: at(100), pinOrderKey: "m" }),
          done("settled", 4, 100, { settledOverride: "settled", settledAt: at(100) }),
          done("snoozed", 5, 100, { snoozedAt: at(100), snoozedUntil: at(3600) }),
          done("moved", 6, 100, placed("y", 100)),
          done("stopped", 8, 100, { status: "interrupted" }),
        ],
      },
      { at: 103 },
      // Back from where the user had put them: they are where the server's dates say.
      {
        at: 110,
        threads: [
          ...rest,
          done("long-ago", 2, 30),
          done("pinned", 3, 100),
          done("settled", 4, 100),
          done("snoozed", 5, 100),
          done("moved", 6, 100, placed("y", 100)),
          idle("archived", 7),
          done("stopped", 8, 100, { status: "interrupted" }),
        ],
      },
    ],
  },
  {
    name: "work left in the background comes back without a new end",
    steps: [
      { at: 0, threads: [...rest, parked("held", 2), parked("waits", 3)] },
      {
        at: 200,
        threads: [
          ...rest,
          idle("held", 2),
          parked("waits", 3, tasks({ kind: "command", awaited: true, needsUserAction: true, needsUserActionAt: at(200) })),
        ],
      },
      { at: 203 },
    ],
  },
  {
    name: "a later move of the user's stands above the return",
    steps: [
      { at: 0, threads: [...rest, working("returns", 2)] },
      { at: 10, threads: [...rest, working("returns", 2, request("command", 10))] },
      // Placed under the newest of the rest, though it has returned since that one.
      { at: 20, threads: [...rest, working("returns", 2, { ...request("command", 10), ...placed("y", 20) })] },
    ],
  },
  {
    name: "a placed thread that returns is above its place",
    steps: [
      { at: 0, threads: [...rest, working("placed", 2, placed("y", 0))] },
      { at: 10, threads: [...rest, working("placed", 2, { ...request("command", 10), ...placed("y", 0) })] },
    ],
  },
  {
    name: "one that left the list and came back is new to it",
    steps: [
      { at: 0, threads: [...rest, working("goes", 2)] },
      { at: 10, threads: [...rest, working("goes", 2, request("command", 10))] },
      { at: 20, threads: rest },
      { at: 30, threads: [...rest, working("goes", 2, request("command", 10))] },
    ],
  },
  {
    // What the list is after a restart of the app: nothing was seen to return.
    name: "after a restart",
    steps: [{ at: 50, threads: [...rest, working("approval", 2, request("command", 10))] }],
  },
];

await withPackages(async (dir) => {
  const program = join(dir, "packages/client-runtime/program.mjs");
  writeFileSync(
    program,
    `
import * as Schema from "effect/Schema";
import { OrchestrationV2ThreadShell } from "@t3tools/contracts";
import { createInboxReturnTracker } from "./src/state/threadInbox.ts";
import { partitionThreadList } from "./src/state/threadList.ts";
import { pendingSubagentRequestsByThread } from "./src/state/threadShell.ts";
import { presentThreadShell } from "./src/state/models.ts";

const decode = Schema.decodeUnknownSync(Schema.toCodecJson(OrchestrationV2ThreadShell));
export const present = (wire) => {
  const threads = wire.map((one) => decode(one));
  const requests = pendingSubagentRequestsByThread(threads);
  return threads.map((one) => presentThreadShell("env", one, requests.get(one.id) ?? null));
};
export { createInboxReturnTracker, partitionThreadList };
`,
  );
  const { present, createInboxReturnTracker, partitionThreadList } = await import(program);

  const run = (story) => {
    let clock = NOW;
    let timer = null;
    const real = { now: Date.now, set: globalThis.setTimeout, clear: globalThis.clearTimeout };
    Date.now = () => clock;
    globalThis.setTimeout = (task, delay) => (timer = { task, at: clock + delay });
    globalThis.clearTimeout = (one) => {
      if (one === timer) timer = null;
    };
    try {
      const tracker = createInboxReturnTracker();
      let wire = [];
      let threads = [];
      const list = () => {
        const observed = tracker.observe(threads);
        const partition = partitionThreadList({
          threads,
          now: new Date(clock).toISOString(),
          scopedProjectKeys: null,
          workingShelfEnabled: true,
          isWorking: observed.isWorking,
          inboxReturnAt: observed.returnedAt,
        });
        const ids = (section) => section.map((one) => one.id);
        return {
          pinned: ids(partition.pinnedThreads),
          active: ids(partition.activeThreads),
          working: ids(partition.workingThreads),
          snoozed: ids(partition.snoozedThreads),
          settled: ids(partition.settledThreads),
        };
      };
      return story.steps.map((step) => {
        const until = NOW + step.at * 1000;
        // The timer draws the list again when it fires.
        while (timer !== null && timer.at <= until) {
          const due = timer;
          timer = null;
          clock = due.at;
          due.task();
          list();
        }
        clock = until;
        if (step.threads) {
          wire = step.threads;
          threads = present(wire);
        }
        return {
          at: new Date(until).toISOString(),
          ...(step.threads ? { threads: wire } : {}),
          expected: list(),
        };
      });
    } finally {
      Date.now = real.now;
      globalThis.setTimeout = real.set;
      globalThis.clearTimeout = real.clear;
    }
  };

  const answers = stories().map((story) => ({ name: story.name, steps: run(story) }));
  writeFileSync(new URL("expected/returns.json", import.meta.url), `${JSON.stringify(answers, null, 1)}\n`);
  for (const story of answers) {
    console.log(story.name);
    for (const step of story.steps) {
      const { active, working } = step.expected;
      console.log(" ", step.at.slice(11, 21), "active", active.join(" "), "| working", working.join(" "));
    }
  }
});

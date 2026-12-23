// Writes expected/alerts.json: what the web app's notification coordinator tells of made-up lists
// of threads as they change, run from its own code (the gate, the status, the roll-up of what
// subagents ask, the snooze). Needs `. scripts/upstream-env.sh`, then `node alerts.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], { encoding: "utf8" });

const pick = (source, names) =>
  names
    .map((name) => {
      const found =
        source.match(new RegExp(`^(?:export )?function ${name}\\b[\\s\\S]*?\\n}\\n`, "m")) ??
        source.match(new RegExp(`^(?:export )?const ${name}\\b[\\s\\S]*?;\\n(?=\\n|$)`, "m"));
      if (!found) throw new Error(`upstream has no ${name}`);
      return found[0].replace(/^export /, "");
    })
    .join("\n");

// The code, from its files.
const state = "packages/client-runtime/src/state";
const work = read("packages/shared/src/orchestrationV2PendingBackgroundWork.ts");
const contracts = read("packages/contracts/src/orchestrationV2.ts");
const coordinator = read("apps/web/src/components/ThreadNotificationCoordinator.tsx");
const observation = coordinator.match(
  /let status = resolveThreadListStatus\(thread\);[\s\S]*?const completedAt = [^\n]*;\n/,
)[0];
const options = coordinator.match(/entry\.gate\.observe\(state\.thread\.id, prior, state, (\{[\s\S]*?\n {6}\})\);/)[1];

const program = `
const DateTime = { formatIso: (at) => at, toEpochMillis: (at) => Date.parse(at) };
const threadPullRequestsOf = () => [];
const isThreadPullRequestDismissed = () => false;
const formatSubagentDisplayTitle = (title) => title;
const EMPTY_SUBAGENT_REQUESTS = new Map();
// One server, always connected.
const resolveThreadConnectionStatus = () => null;
${pick(contracts, ["isListedThreadLineage", "isProviderNativeSubagentThread"])}
${pick(work, [
  "backgroundWorkHoldsCompletion",
  "backgroundWorkNeedsUserAction",
  "backgroundWorkKindHoldsCompletion",
  "PULL_REQUEST_WATCH_TASK_ID",
  "isPullRequestWatchTask",
  "monitorHoldsWakeCompletion",
])}
${pick(read(`${state}/models.ts`), [
  "iso",
  "nullableIso",
  "terminalRunStatus",
  "shellRuntime",
  "presentThreadShell",
])}
${pick(read(`${state}/threadShell.ts`), [
  "isChildRunLive",
  "requestOf",
  "waitsOnUser",
  "subagentRequest",
  "REQUEST_RANK",
  "stronger",
  "atOrAfter",
  "wakeIsPending",
  "rolledUpRequest",
  "sideChatRequest",
  "pendingSubagentRequestsByThread",
])}
${pick(read(`${state}/threadSettled.ts`), [
  "pendingQuestionAt",
  "threadRaisedHandWhileSnoozed",
  "failureEdgeAt",
  "effectiveSnoozed",
])}
${pick(read(`${state}/threadStatus.ts`), [
  "waitsOnlyOnUserAction",
  "resolveThreadRequest",
  "resolveThreadListStatus",
])}
${pick(read("apps/web/src/components/backgroundThreadAnnouncement.ts"), ["resolveBackgroundThreadRequest"])}
${read("apps/web/src/components/ThreadNotificationCoordinator.logic.ts")
  .replace(/^import[\s\S]*?;\n/gm, "")
  .replace(/^export /gm, "")}

export { createThreadNotificationGate, isListedThreadLineage, pendingSubagentRequestsByThread };
export const observe = (rawThread, subagentRequest) => {
  const thread = presentThreadShell("here", rawThread, subagentRequest);
  ${observation}
  return {
    raw: rawThread,
    thread,
    status,
    attention,
    requestId,
    settled,
    completedAt: settled ? completedAt : null,
    backgroundWake: rawThread.latestRunBackgroundWake === true,
  };
};
export const optionsOf = (state, now) => {
  const environmentId = "here";
  const inProjectScope = () => true;
  return ${options};
};
`;

// Time, which the gate's grace and the snooze read.
let now = Date.parse("2026-03-01T10:30:00.000Z");
let timers = [];
globalThis.setTimeout = (run, wait) => {
  const timer = { run, at: now + wait };
  timers.push(timer);
  return timer;
};
globalThis.clearTimeout = (timer) => {
  timers = timers.filter((one) => one !== timer);
};
Date.now = () => now;

const title = (kind, status) =>
  kind === "completion"
    ? "Thread completed"
    : ({
        approval: "Approval needed",
        limited: "Usage limit reached",
        failed: "Thread failed",
        request: "Guest request",
      }[status] ?? "Input needed");

// Lists of threads as they change.
let seed = 1;
const random = () => {
  seed = (seed + 0x6d2b79f5) | 0;
  let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
};
const one = (...values) => values[Math.floor(random() * values.length)];
const often = (usual, ...rare) => (random() < 0.85 ? usual : one(...rare));
const time = () => one("2026-03-01T10:00:00Z", "2026-03-01T10:10:00Z", "2026-03-01T10:20:00Z", "2026-03-01T10:29:00Z");

const task = () => {
  const value = { taskId: one("t1", "pull-request-watch:1"), kind: one("subagent", "background_task", "command", "monitor") };
  if (random() < 0.3) value.awaited = true;
  if (random() < 0.25) {
    value.needsUserAction = true;
    value.needsUserActionAt = time();
  }
  return value;
};
const request = () => {
  const value = { id: one("q1", "q2", "q3"), kind: one("command", "user_input", "user_input", "auth_refresh", "file_change"), createdAt: time() };
  if (random() < 0.15) value.userOnly = true;
  return value;
};

// What can change about a thread, as the server would: each entry writes a few fields together.
const ending = (t) => {
  t.status = one("completed", "completed", "completed", "completed", "failed", "interrupted", "cancelled", "rolled_back", "idle");
  t.latestRunId = often(t.latestRunId ?? "r1", null, "r2");
  t.latestRunCompletedAt = time();
  t.activityRunStatus = often(null, "running", "queued");
  t.pendingRuntimeRequest = often(null, t.pendingRuntimeRequest);
};
const CHANGES = [
  ending,
  ending,
  (t) => {
    t.status = one("queued", "preparing", "starting", "running", "running", "waiting");
    t.latestRunId = one("r1", "r2", "r3");
    t.latestRunRequestedAt = time();
    t.latestRunCompletedAt = null;
    t.activityRunStatus = often(t.status, null, "running", "waiting");
    t.latestRunStopRequested = false;
    t.latestRunBackgroundWake = random() < 0.2;
  },
  (t) => {
    t.pendingRuntimeRequest = one(null, request(), request(), request());
  },
  (t) => {
    t.pendingBackgroundTasks = one([], [], [task()], [task()], [task(), task()]);
  },
  (t) => {
    t.pendingGuestMessageCount = one(0, 1);
  },
  (t) => {
    t.lastErrorClass = one(null, "usage_limit", "other");
  },
  (t) => {
    t.blockedOnThreadWait = random() < 0.5;
  },
  (t) => {
    t.latestRunStopRequested = random() < 0.4;
    t.latestRunQuiet = random() < 0.4;
  },
  (t) => {
    t.latestRunBackgroundWake = random() < 0.6;
  },
  (t) => {
    t.snoozedUntil = one(null, "2026-03-01T10:15:00Z", "2026-03-02T10:00:00Z", "2026-03-01T10:30:04Z");
    t.snoozedAt = one(null, time());
  },
  (t) => {
    t.activityRunStatus = one(null, "running", "waiting", "queued", "preparing");
    if (random() < 0.2) delete t.activityRunStatus;
  },
];

const thread = (id, lineage, creationSource) => {
  const value = {
    id,
    projectId: "p",
    title: id,
    status: "running",
    latestRunId: "r1",
    latestRunCompletedAt: null,
    latestRunRequestedAt: time(),
    activityRunStatus: "running",
    pendingRuntimeRequest: null,
    pendingBackgroundTasks: [],
    lineage: { parentThreadId: null, relationshipToParent: null, ...lineage },
    creationSource,
    updatedAt: time(),
    createdAt: "2026-03-01T09:00:00Z",
    archivedAt: null,
  };
  return value;
};

const family = () => {
  const threads = [thread("a", {}, "user")];
  const shape = one("alone", "subagent", "subagent", "side", "native", "grandchild", "two", "fork");
  const sub = { parentThreadId: "a", relationshipToParent: "subagent" };
  if (shape === "subagent") threads.push(thread("b", sub, "agent"));
  if (shape === "native") threads.push(thread("b", sub, "provider"));
  if (shape === "side") threads.push(thread("b", { parentThreadId: "a", sideChat: true }, "user"));
  if (shape === "fork") threads.push(thread("b", { parentThreadId: "a", relationshipToParent: "fork" }, "user"));
  if (shape === "two") threads.push(thread("b", {}, "user"));
  if (shape === "grandchild") {
    threads.push(thread("b", sub, "agent"));
    threads.push(thread("c", { parentThreadId: "b", relationshipToParent: "subagent" }, "agent"));
  }
  return threads;
};

const dir = mkdtempSync(join(tmpdir(), "alerts-"));
try {
  writeFileSync(join(dir, "upstream.ts"), program);
  const upstream = await import(join(dir, "upstream.ts"));

  const run = () => {
    now = Date.parse("2026-03-01T10:30:00.000Z");
    timers = [];
    let told = [];
    let previous = new Map();
    let reconnecting = false;
    const gate = upstream.createThreadNotificationGate((id, kind) => {
      told.push(`${id}: ${title(kind, previous.get(id).status)}`);
    });
    // `observeThreads`, for one server.
    const list = (threads) => {
      // `pendingSubagentRequestsAtom`: a user-only mark reads as a question.
      const requests = new Map(
        [...upstream.pendingSubagentRequestsByThread(threads)].map(([id, request]) => [
          id,
          request === "user_only_input" ? "user_input" : request,
        ]),
      );
      const next = new Map();
      const changed = [];
      for (const raw of threads) {
        if (!upstream.isListedThreadLineage(raw.lineage)) continue;
        const prior = previous.get(raw.id);
        const subagentRequest = requests.get(raw.id) ?? null;
        if (!reconnecting && prior?.json === JSON.stringify(raw) && prior.subagentRequest === subagentRequest) {
          next.set(raw.id, prior);
          continue;
        }
        const state = { ...upstream.observe(raw, subagentRequest), subagentRequest, json: JSON.stringify(raw) };
        next.set(raw.id, state);
        changed.push([prior, state]);
      }
      reconnecting = false;
      previous = next;
      gate.retain(new Set(next.keys()));
      for (const [prior, state] of changed) gate.observe(state.thread.id, prior, state, upstream.optionsOf(state, now));
    };

    const threads = family();
    const steps = [];
    const written = new Map();
    const count = 4 + Math.floor(random() * 10);
    for (let index = 0; index < count; index += 1) {
      const kind = random();
      told = [];
      let step;
      if (index > 0 && kind < 0.07) {
        step = { pause: true };
        reconnecting = true;
        gate.pause();
      } else if (index > 0 && kind < 0.22) {
        const wait = one(1000, 5000, 6000);
        step = { wait };
        now += wait;
        for (const timer of timers.filter((one) => one.at <= now)) {
          globalThis.clearTimeout(timer);
          timer.run();
        }
      } else {
        if (index > 0) {
          const changes = one(1, 1, 1, 2, 3);
          for (let change = 0; change < changes; change += 1) one(...CHANGES)(one(...threads));
        }
        const shown = random() < 0.04 ? threads.slice(0, 1) : threads;
        const set = {};
        for (const value of shown) {
          const json = JSON.stringify(value);
          if (written.get(value.id) !== json) set[value.id] = JSON.parse(json);
          written.set(value.id, json);
        }
        step = { ids: shown.map((value) => value.id), set };
        list(structuredClone(shown));
      }
      steps.push({ ...step, told: told.sort() });
    }
    return steps;
  };

  const cases = Array.from({ length: 1500 }, run);
  // Every case that tells something is worth keeping; of the silent ones a few are enough.
  let silent = 0;
  const kept = cases.filter((steps) => steps.some((step) => step.told.length) || (silent += 1) <= 40).slice(0, 160);
  const expected = join(import.meta.dirname, "expected");
  mkdirSync(expected, { recursive: true });
  writeFileSync(join(expected, "alerts.json"), `[\n${kept.map((one) => JSON.stringify(one)).join(",\n")}\n]\n`);
  const titles = kept.flat().flatMap((step) => step.told.map((words) => words.split(": ")[1]));
  console.log(kept.length, "cases,", titles.length, "told:", Object.fromEntries(
    [...new Set(titles)].map((name) => [name, titles.filter((one) => one === name).length]),
  ));
} finally {
  rmSync(dir, { recursive: true, force: true });
}

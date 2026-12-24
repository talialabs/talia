// Writes expected/turn_fold.json: the rows the web app makes of made-up threads with "Fold each
// turn's work" on (`deriveMessagesTimelineRows` with `turnWorkFold`), closed and with every turn's
// fold pressed once, run from its own code. Needs `. scripts/upstream-env.sh`, then
// `node turn_fold.mjs`.
import { execFileSync } from "node:child_process";
import { existsSync, readdirSync, symlinkSync, mkdirSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";
import { WEB, withPackages } from "./web.mjs";

const upstream = process.env.TALIA_UPSTREAM;
const esbuildAt = readdirSync(join(upstream, "node_modules/.pnpm")).find((name) => name.startsWith("esbuild@"));
const esbuild = createRequire(import.meta.url)(
  join(upstream, "node_modules/.pnpm", esbuildAt, "node_modules/esbuild"),
);

const at = (seconds) => new Date(Date.UTC(2026, 11, 21, 9, 0, 0) + seconds * 1000).toISOString();

// --- the made-up threads -------------------------------------------------------------------------

const item = (type, id, run, second, rest = {}) => ({
  id,
  threadId: "t",
  type,
  runId: run,
  nodeId: null,
  ordinal: second,
  status: "completed",
  title: null,
  startedAt: at(second),
  completedAt: at(second + 2),
  updatedAt: at(second + 2),
  ...rest,
});
const user = (id, run, second, intent = "turn_start") =>
  item("user_message", id, run, second, {
    messageId: id,
    text: "Please look at the garden plan.",
    inputIntent: intent,
    createdBy: "user",
    creationSource: "web",
    attachments: [],
    completedAt: at(second),
    updatedAt: at(second),
  });
const said = (id, run, second, text = "The beds are laid out.") =>
  item("assistant_message", id, run, second, { messageId: id, text, streaming: false });
const thought = (id, run, second) => item("reasoning", id, run, second, { text: "Which bed first?", streaming: false });
const command = (id, run, second, rest = {}) =>
  item("command_execution", id, run, second, { input: "ls beds", output: "north south", exitCode: 0, ...rest });
const preparation = (id, run, second, status = "completed") =>
  command(id, run, second, { input: "Preparing workspace", output: "", status, completedAt: at(second) });
const edit = (id, run, second) =>
  item("file_change", id, run, second, { fileName: "plan.md", additions: 4, deletions: 1, changes: [] });
const tool = (id, run, second, toolName) =>
  item("dynamic_tool", id, run, second, { toolName, input: {}, output: "ok" });
// A call that failed has words to send too, and is a step all the same.
const sent = (id, run, second, rest = {}) =>
  item("dynamic_tool", id, run, second, {
    toolName: "mcp__t3-code__send_to_user",
    input: { message: "The seeds are in the shed." },
    output: { sentMessage: "The seeds are in the shed." },
    ...rest,
  });
const stopped = (id, run, second) =>
  item("run_interrupt_result", id, run, second, { message: "Stopped", status: "interrupted" });
const error = (id, run, second, failure) =>
  item("error", id, run, second, { status: "failed", failure, parentItemId: null });
const notice = (id, run, second, level = "warning") =>
  item("system_notice", id, run, second, { message: "The cache is cold.", level });
const compaction = (id, run, second) => item("compaction", id, run, second, {});
const subagent = (id, run, second, status) =>
  item("subagent", id, run, second, {
    status,
    subagentId: id,
    childThreadId: `child-${id}`,
    providerTurnId: "p1",
    prompt: "Count the seeds.",
    result: status === "completed" ? "Twelve." : null,
    ...(status === "completed" ? {} : { completedAt: null }),
  });
const wake = (id, run, second) =>
  item("notification", id, run, second, {
    source: { kind: "command", itemIds: [] },
    outcome: "completed",
    summary: "The watering script finished",
    detail: null,
  });

const attempt = (id, runId, attemptOrdinal, rootNodeId, status, from, to) => ({
  id,
  runId,
  attemptOrdinal,
  rootNodeId,
  status,
  startedAt: at(from),
  completedAt: at(to),
});
const run = (id, ordinal, from, to, status = "completed") => ({
  id,
  ordinal,
  status,
  userMessageId: null,
  requestedAt: at(from),
  startedAt: at(from),
  completedAt: to === null ? null : at(to),
});

const LONG =
  "The north bed gets the tomatoes and the south bed gets the beans, because the north bed keeps " +
  "its warmth longer into the evening and the beans do not mind the shade of the old wall.";

const CASES = [
  {
    name: "finished",
    runs: [run("r1", 1, 0, 40), run("r2", 2, 100, 175)],
    items: [
      user("u1", "r1", 0),
      thought("th1", "r1", 3),
      command("c1", "r1", 6),
      said("n1", "r1", 10, "Let me check the other bed."),
      command("c2", "r1", 14),
      edit("e1", "r1", 20),
      said("a1", "r1", 30),
      user("u2", "r2", 100),
      command("c3", "r2", 104),
      said("a2", "r2", 170),
    ],
  },
  {
    name: "a bare answer",
    runs: [run("r1", 1, 0, 6)],
    items: [user("u1", "r1", 0), said("a1", "r1", 4)],
  },
  {
    name: "stopped",
    runs: [run("r1", 1, 0, 80, "interrupted")],
    items: [user("u1", "r1", 0), command("c1", "r1", 4), said("n1", "r1", 9), command("c2", "r1", 30), stopped("s1", "r1", 75)],
  },
  {
    name: "stopped before another turn",
    runs: [run("r1", 1, 0, 80, "interrupted"), run("r2", 2, 100, 120)],
    items: [user("u1", "r1", 0), command("c1", "r1", 4), stopped("s1", "r1", 75), user("u2", "r2", 100), said("a2", "r2", 110)],
  },
  {
    name: "failed",
    runs: [run("r1", 1, 0, 50, "failed")],
    items: [
      user("u1", "r1", 0),
      said("n1", "r1", 3),
      command("c1", "r1", 8, { exitCode: 1, status: "failed" }),
      notice("w1", "r1", 20),
      error("x1", "r1", 40, { class: "provider_error", message: "The provider closed the connection." }),
    ],
  },
  {
    // While the thread stands there the web app leaves the limit's own rows out (`removed`,
    // `deriveUsageLimitNoticeRows`) and names the run.
    name: "usage limit",
    runs: [run("r1", 1, 0, 50, "failed")],
    usageLimitRunId: "r1",
    removed: ["x1"],
    items: [
      user("u1", "r1", 0),
      command("c1", "r1", 8),
      error("x1", "r1", 40, { class: "usage_limit", message: "Out of tokens.", resetAt: at(7200) }),
    ],
  },
  {
    name: "usage limit, then another turn",
    runs: [run("r1", 1, 0, 50, "failed"), run("r2", 2, 100, 160)],
    items: [
      user("u1", "r1", 0),
      command("c1", "r1", 8),
      error("x1", "r1", 40, { class: "usage_limit", message: "Out of tokens.", resetAt: at(7200) }),
      user("u2", "r2", 100),
      command("c2", "r2", 110),
      said("a2", "r2", 150),
    ],
  },
  {
    name: "steered twice",
    runs: [run("r1", 1, 0, 200)],
    items: [
      user("u1", "r1", 0),
      command("c1", "r1", 4),
      said("n1", "r1", 9, LONG),
      user("u2", "r1", 20, "steer"),
      command("c2", "r1", 25),
      said("n2", "r1", 40, "Let me look at the wall."),
      command("c3", "r1", 45),
      user("u3", "r1", 60, "steer"),
      command("c4", "r1", 65),
      said("a1", "r1", 190),
    ],
  },
  {
    name: "a sign-off after the answer",
    runs: [run("r1", 1, 0, 100)],
    items: [
      user("u1", "r1", 0),
      command("c1", "r1", 4),
      said("n1", "r1", 9, LONG.repeat(2)),
      tool("d1", "r1", 20, "mcp__t3__watch_pull_request"),
      said("a1", "r1", 90, "Done."),
    ],
  },
  {
    name: "a compaction",
    runs: [run("r1", 1, 0, 100)],
    items: [
      user("u1", "r1", 0),
      command("c1", "r1", 4),
      compaction("k1", "r1", 20),
      command("c2", "r1", 30),
      compaction("k2", "r1", 40),
      said("a1", "r1", 90),
    ],
  },
  {
    name: "a subagent at work",
    runs: [run("r1", 1, 0, 100)],
    items: [
      user("u1", "r1", 0),
      command("c1", "r1", 4),
      subagent("g1", "r1", 8, "running"),
      command("c2", "r1", 30),
      said("a1", "r1", 90),
    ],
  },
  {
    name: "subagents that are done",
    runs: [run("r1", 1, 0, 100)],
    items: [
      user("u1", "r1", 0),
      subagent("g1", "r1", 8, "completed"),
      subagent("g2", "r1", 9, "completed"),
      said("a1", "r1", 90),
    ],
  },
  {
    name: "woken",
    runs: [run("r1", 1, 0, 40), run("r2", 2, 100, 160)],
    items: [
      user("u1", "r1", 0),
      command("c1", "r1", 4),
      said("a1", "r1", 30),
      wake("z1", "r2", 100),
      command("c2", "r2", 110),
      said("a2", "r2", 150),
    ],
  },
  {
    name: "woken in the middle",
    runs: [run("r1", 1, 0, 100)],
    items: [
      user("u1", "r1", 0),
      command("c1", "r1", 4),
      wake("z1", "r1", 30),
      command("c2", "r1", 40),
      said("a1", "r1", 90),
    ],
  },
  {
    name: "a replaced attempt",
    runs: [run("r1", 1, 0, 100)],
    attempts: [attempt("a1", "r1", 1, "n1", "superseded", 0, 30), attempt("a2", "r1", 2, "n2", "completed", 30, 100)],
    items: [
      user("u1", "r1", 0),
      command("c1", "r1", 4, { nodeId: "n1" }),
      { ...said("n1", "r1", 9, LONG), nodeId: "n1", completedAt: at(40), updatedAt: at(40) },
      user("u2", "r1", 30, "steer"),
      command("c2", "r1", 45, { nodeId: "n2" }),
      { ...said("a9", "r1", 90), nodeId: "n2" },
    ],
  },
  {
    name: "a replaced attempt that had answered",
    runs: [run("r1", 1, 0, 100)],
    attempts: [attempt("a1", "r1", 1, "n1", "superseded", 0, 30), attempt("a2", "r1", 2, "n2", "completed", 30, 100)],
    items: [
      user("u1", "r1", 0),
      command("c1", "r1", 4, { nodeId: "n1" }),
      { ...said("n1", "r1", 9, LONG), nodeId: "n1", phase: "final_answer" },
      user("u2", "r1", 30, "steer"),
      command("c2", "r1", 45, { nodeId: "n2" }),
      { ...said("a9", "r1", 90), nodeId: "n2" },
    ],
  },
  ...[
    ["woken by its subagent", { kind: "subagent", childThreadId: "child-s1" }, "completed"],
    ["woken by a delegated task", { kind: "delegated_task", taskIds: ["s1"], childThreadId: "child-s1" }, "completed"],
    ["a delegated task's progress", { kind: "delegated_task", taskIds: ["s1"], childThreadId: "child-s1" }, "updated"],
    ["woken by a task launched elsewhere", { kind: "delegated_task", taskIds: ["s9"], childThreadId: "child-s9" }, "completed"],
  ].map(([name, source, outcome]) => ({
    name,
    runs: [run("r1", 1, 0, 40), run("r2", 2, 300, 360)],
    items: [
      user("u1", "r1", 0),
      subagent("s1", "r1", 4, "completed"),
      said("a1", "r1", 30, LONG),
      { ...wake("z1", "r2", 300), source, outcome },
      command("c2", "r2", 310),
      said("a2", "r2", 350),
    ],
  })),
  // The preparation of a run's workspace is in every turn and has no row, whatever became of it.
  {
    name: "a prepared workspace and a bare answer",
    runs: [run("r1", 1, 0, 6)],
    items: [user("u1", "r1", 0), preparation("p1", "r1", 1), said("a1", "r1", 4)],
  },
  {
    name: "a prepared workspace before work",
    runs: [run("r1", 1, 0, 40)],
    items: [user("u1", "r1", 0), preparation("p1", "r1", 1), command("c1", "r1", 6), said("a1", "r1", 30)],
  },
  {
    name: "failed after a prepared workspace",
    runs: [run("r1", 1, 0, 50, "failed")],
    items: [
      user("u1", "r1", 0),
      preparation("p1", "r1", 1),
      error("x1", "r1", 40, { class: "provider_error", message: "The provider closed the connection." }),
    ],
  },
  {
    name: "stopped after a prepared workspace",
    runs: [run("r1", 1, 0, 80, "interrupted"), run("r2", 2, 100, 120)],
    items: [
      user("u1", "r1", 0),
      preparation("p1", "r1", 1),
      stopped("s1", "r1", 75),
      user("u2", "r2", 100),
      preparation("p2", "r2", 101),
      said("a2", "r2", 110),
    ],
  },
  {
    name: "a stop that took the preparation back",
    runs: [run("r1", 1, 0, 80, "interrupted")],
    items: [
      user("u1", "r1", 0),
      preparation("p1", "r1", 1, "interrupted"),
      { ...item("run_interrupt_request", "q1", "r1", 2), message: "Stop", status: "cancelled" },
      { ...stopped("s1", "r1", 3), status: "cancelled" },
      { ...error("x1", "r1", 4, { class: "provider_error", code: "workspace_preparation_failed", message: "Cancelled." }), status: "cancelled" },
    ],
  },
  {
    name: "a preparation that failed",
    runs: [run("r1", 1, 0, 30, "failed")],
    items: [
      user("u1", "r1", 0),
      preparation("p1", "r1", 1, "failed"),
      error("x1", "r1", 20, { class: "provider_error", code: "workspace_preparation_failed", message: "No room on the disk." }),
    ],
  },
  {
    name: "narration before a word sent in, and a reply sent aside",
    runs: [run("r1", 1, 0, 100)],
    items: [
      user("u1", "r1", 0),
      command("c1", "r1", 4),
      { ...said("n1", "r1", 9, LONG), phase: "commentary" },
      user("u2", "r1", 20, "steer"),
      { ...said("n2", "r1", 30, "The south bed is done."), delivery: "async" },
      command("c2", "r1", 45),
      said("a1", "r1", 90),
    ],
  },
  {
    name: "messages sent to the user",
    runs: [run("r1", 1, 0, 100)],
    items: [
      user("u1", "r1", 0),
      command("c1", "r1", 4),
      sent("m1", "r1", 10),
      command("c2", "r1", 20),
      sent("m2", "r1", 30, { status: "failed" }),
      sent("m3", "r1", 40, { output: { sentMessage: "The seeds are in the shed.", isError: true } }),
      sent("m4", "r1", 50),
      command("c3", "r1", 60),
      said("a1", "r1", 90),
    ],
  },
  {
    name: "a message sent to the user and no answer",
    runs: [run("r1", 1, 0, 40), run("r2", 2, 100, 120)],
    items: [
      user("u1", "r1", 0),
      command("c1", "r1", 4),
      sent("m1", "r1", 30),
      user("u2", "r2", 100),
      sent("m2", "r2", 110),
    ],
  },
  {
    name: "a message sent to the user by a replaced attempt",
    runs: [run("r1", 1, 0, 100)],
    attempts: [attempt("a1", "r1", 1, "n1", "superseded", 0, 30), attempt("a2", "r1", 2, "n2", "completed", 30, 100)],
    items: [
      user("u1", "r1", 0),
      command("c1", "r1", 4, { nodeId: "n1" }),
      sent("m1", "r1", 9, { nodeId: "n1" }),
      user("u2", "r1", 30, "steer"),
      command("c2", "r1", 45, { nodeId: "n2" }),
      { ...said("a9", "r1", 90), nodeId: "n2" },
    ],
  },
  {
    name: "a replaced attempt that answered and then sent a message to the user",
    runs: [run("r1", 1, 0, 100)],
    attempts: [attempt("a1", "r1", 1, "n1", "superseded", 0, 30), attempt("a2", "r1", 2, "n2", "completed", 30, 100)],
    items: [
      user("u1", "r1", 0),
      command("c1", "r1", 4, { nodeId: "n1" }),
      { ...said("a8", "r1", 7), nodeId: "n1" },
      sent("m1", "r1", 9, { nodeId: "n1" }),
      user("u2", "r1", 30, "steer"),
      command("c2", "r1", 45, { nodeId: "n2" }),
      { ...said("a9", "r1", 90), nodeId: "n2" },
    ],
  },
];

// Running turns, of which only what the "Working" line tells as wrong is compared.
const tests = (id, second, rest) => command(id, "r1", second, { input: "cargo test", ...rest });
const RUNNING = [
  ["tests that failed", [tests("c1", 4, { status: "failed", exitCode: 101, failedTestCount: 3 })]],
  ["tests that failed and then passed", [tests("c1", 4, { status: "failed", exitCode: 101 }), tests("c2", 9)]],
  ["one test that failed", [tests("c1", 4, { status: "failed", exitCode: 101, failedTestCount: 1 }), command("c2", "r1", 9)]],
  [
    "a provider that tries again",
    [
      tests("c1", 4, { status: "failed", exitCode: 101 }),
      item("error", "x1", "r1", 9, {
        status: "running",
        failure: { class: "provider", message: "The stream dropped." },
        retry: { attempt: 2, maxAttempts: 5 },
        parentItemId: null,
      }),
    ],
  ],
  ["a workspace being prepared", [preparation("p1", "r1", 1, "running")]],
  ["a prepared workspace and work", [preparation("p1", "r1", 1), tests("c1", 4, { status: "failed", exitCode: 101 })]],
].map(([name, items]) => ({
  name,
  running: true,
  runs: [run("r1", 1, 0, null, "running")],
  items: [user("u1", "r1", 0), ...items],
}));

// --- the web app's rows --------------------------------------------------------------------------

await withPackages(async (dir) => {
  execFileSync("tar", ["-x", "-C", dir], {
    input: execFileSync("git", ["-C", upstream, "archive", WEB, "apps/web/src"], { maxBuffer: 1 << 29 }),
  });
  const installed = join(upstream, "apps/web/node_modules");
  const modules = join(dir, "apps/web/node_modules");
  mkdirSync(modules, { recursive: true });
  for (const name of readdirSync(installed)) {
    if (name !== "@t3tools") symlinkSync(join(installed, name), join(modules, name));
  }
  if (!existsSync(join(modules, "@t3tools"))) symlinkSync(join(dir, "node_modules/@t3tools"), join(modules, "@t3tools"));
  const entry = join(dir, "apps/web/entry.ts");
  writeFileSync(
    entry,
    `export { deriveTimelineEntriesFromVisibleTurnItems } from "./src/session-logic";
export { deriveMessagesTimelineRows, applyWorkingWindow } from "./src/components/chat/MessagesTimeline.logic";
export * as DateTime from "effect/DateTime";
export { initializeGT } from "gt-react";
`,
  );
  const out = join(dir, "apps/web/bundle.mjs");
  // Drawing code the logic files pull in without using it here.
  const stubbed = {
    name: "stubs",
    setup(build) {
      build.onResolve({ filter: /^@pierre\// }, (args) => ({ path: args.path, namespace: "stub" }));
      build.onLoad({ filter: /.*/, namespace: "stub" }, () => ({
        contents: "module.exports = new Proxy({}, { get: () => () => ({}) });",
      }));
    },
  };
  await esbuild.build({
    plugins: [stubbed],
    entryPoints: [entry],
    bundle: true,
    format: "esm",
    platform: "node",
    outfile: out,
    alias: { "~": join(dir, "apps/web/src") },
    jsx: "automatic",
    loader: { ".css": "empty", ".svg": "text", ".png": "empty", ".wasm": "empty" },
    define: { "import.meta.env": "{}" },
    banner: { js: 'import { createRequire } from "node:module"; const require = createRequire(import.meta.url);' },
    logLevel: "error",
  });
  const { deriveTimelineEntriesFromVisibleTurnItems, deriveMessagesTimelineRows, applyWorkingWindow, DateTime, initializeGT } = await import(out);
  // The labels are the source words, as for a person who reads English.
  initializeGT({ defaultLocale: "en", locales: ["en"] });

  const time = (value) => (value == null ? null : DateTime.makeUnsafe(value));
  const rowsOf = (testCase, pressed, see) => {
    const items = testCase.items.filter((one) => !testCase.removed?.includes(one.id));
    const visibleTurnItems = items.map((one, index) => ({
      visibility: "local",
      sourceThreadId: "t",
      sourceItemId: one.id,
      position: index,
      item: {
        ...one,
        startedAt: time(one.startedAt),
        completedAt: time(one.completedAt),
        updatedAt: time(one.updatedAt),
      },
    }));
    const timelineEntries = deriveTimelineEntriesFromVisibleTurnItems({
      visibleTurnItems,
      optimisticMessages: [],
      attempts: (testCase.attempts ?? []).map((one) => ({
        ...one,
        startedAt: time(one.startedAt),
        completedAt: time(one.completedAt),
      })),
    });
    const last = testCase.runs.at(-1);
    const input = {
      timelineEntries,
      latestRun: {
        runId: last.id,
        status: last.status,
        startedAt: last.startedAt,
        completedAt: last.completedAt,
      },
      isWorking: testCase.running === true,
      turnDiffSummaries: [],
      supportsConversationRollback: false,
      toolCallVisibility: "showAll",
      turnWorkFold: true,
      usageLimitRunId: testCase.usageLimitRunId ?? null,
      expandedRunIds: new Set(pressed ? testCase.runs.map((one) => one.id) : []),
      expandedAttemptIds: new Set(pressed ? (testCase.attempts ?? []).map((one) => one.id) : []),
      expandedWorkGroupIds: new Set(testCase.items.map((one) => `work-group:${one.id}`)),
    };
    const rows = deriveMessagesTimelineRows(input);
    see?.(applyWorkingWindow(rows, input, null));
    return rows.flatMap((row) => {
      switch (row.kind) {
        case "turn-fold":
          return [
            {
              fold: row.runId,
              label: row.label,
              ending: row.ending,
              open: row.expanded,
              foldable: row.foldable,
              woken: row.wake !== undefined,
              said: row.failureMessage ?? row.noticeMessage,
              diff: row.diff ? [row.diff.additions, row.diff.deletions] : null,
            },
          ];
        case "attempt-fold":
          return [{ attempt: row.attemptId, label: row.label, open: row.expanded }];
        case "message":
          return [row.message.id];
        case "work":
          return row.groupedEntries.map((one) => one.id);
        case "work-toggle":
        case "assistant-meta":
        case "working":
          return [];
        default:
          // Subagents that came together share a row there; here each has its own.
          return row.subagents ? row.subagents.map((one) => one.item.id) : [row.id];
      }
    });
  };

  // `TimelineWorkGroupRows`' chips, in its order.
  const troubleOf = (testCase) => {
    let window;
    rowsOf(testCase, false, (rows) => (window = rows.find((row) => row.kind === "working")?.window));
    if (window.retryAttempt !== null) return "Reconnecting";
    if (window.failedTests === null) return null;
    const { count } = window.failedTests;
    return count === null ? "Tests failed" : count === 1 ? "1 test failed" : `${count} tests failed`;
  };
  const cases = CASES.map((testCase) => ({
    name: testCase.name,
    runs: testCase.runs,
    attempts: testCase.attempts ?? [],
    items: testCase.items,
    rows: rowsOf(testCase, false),
    pressed: rowsOf(testCase, true),
  })).concat(RUNNING.map((testCase) => ({ ...testCase, attempts: [], trouble: troubleOf(testCase) })));
  writeFileSync(join(import.meta.dirname, "expected/turn_fold.json"), `${JSON.stringify(cases, null, 1)}\n`);
});

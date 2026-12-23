// Writes expected/limit_rows.json: which rows of a made-up thread the redesigned web app leaves out
// while the thread stands at a usage limit (its own `deriveUsageLimitNoticeRows` and
// `withoutUsageLimitNoticeRows`, with the rules of the thread's runtime that they ask).
// Needs `. scripts/upstream-env.sh`, then `node limit_rows.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const source = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], {
    encoding: "utf8",
  });

// One top-level declaration: a function to its closing brace in the first column, anything else to
// the first line that ends the statement.
const declaration = (text, start) => {
  const lines = text.split("\n");
  const from = lines.findIndex((line) => {
    const bare = line.replace(/^export /, "");
    return bare.startsWith(start) && /^[^A-Za-z0-9_]|^$/.test(bare.slice(start.length));
  });
  if (from < 0) throw new Error(`no ${start}`);
  let to = from;
  if (start.startsWith("function")) while (lines[to] !== "}") to += 1;
  else while (!lines[to].endsWith(";")) to += 1;
  return lines.slice(from, to + 1).join("\n");
};

const shared = source("packages/shared/src/orchestrationV2ThreadError.ts");
const execution = source("packages/client-runtime/src/state/threadExecution.ts");

// What the rules read of dates, and what they ask that says nothing here: no work goes on behind a
// turn in these threads.
const stubs = `
const DateTime = { toEpochMillis: (at) => Date.parse(at), formatIso: (at) => at };
const derivePendingBackgroundWork = () => [];
const backgroundWorkHoldsCompletion = () => false;
const orchestrationV2RunWorkStartedAt = (run) => run.startedAt;
const threadErrorSource = () => null;
`;

const code = [
  stubs,
  ...[
    "function latestRootProviderFailure",
    "function latestRootProviderFailureItem",
    "function threadErrorSummary",
    "function latestExecutedRun",
    "function runRanAfter",
    "function usageLimitBlockedRun",
    "function usageLimitRunPresentedAsLatest",
    "function latestUnheldRun",
    "function outlivedBeforeStart",
  ].map((start) => declaration(shared, start)),
  ...[
    "const ACTIVITY_RUN_STATUSES",
    "const INTERRUPTIBLE_RUN_STATUSES",
    "function latestMatchingRun",
    "function presentedUsageLimitRun",
    "function presentedLatestRun",
    "function deriveThreadStructureRuntime",
    "const PROVIDER_LIMIT_NOTICE",
    "function deriveUsageLimitNoticeRows",
    "function withoutUsageLimitNoticeRows",
  ].map((start) => declaration(execution, start)),
].join("\n\n");

const script = stripTypeScriptTypes(code.replace(/^export /gm, ""), { mode: "strip" });
const upstream = new Function(
  `${script}\nreturn { deriveUsageLimitNoticeRows, withoutUsageLimitNoticeRows };`,
)();

const at = (minute) => `2026-12-23T10:${String(minute).padStart(2, "0")}:00.000Z`;
const WORDS = "Claude API rate limit reached. Try again later.";

const run = (id, ordinal, status, more = {}) => ({
  id,
  ordinal,
  status,
  rootNodeId: `node-${id}`,
  requestedAt: at(ordinal),
  startedAt: at(ordinal),
  completedAt: ["failed", "completed", "cancelled", "interrupted"].includes(status)
    ? at(ordinal + 1)
    : null,
  ...more,
});

let ordinal = 0;
const item = (id, type, more = {}) => ({
  id,
  type,
  runId: "one",
  nodeId: "node-one",
  providerTurnId: "turn",
  parentItemId: null,
  ordinal: (ordinal += 1),
  status: "completed",
  updatedAt: at(2),
  ...more,
});
const user = (id, more = {}) => item(id, "user_message", { text: "limit:", ...more });
const said = (id, text, more = {}) => item(id, "assistant_message", { text, ...more });
const notice = (id, native = `usage-limit:turn:${id}`, more = {}, driver = "claudeAgent") =>
  item(id, "system_notice", {
    // Each in words of its own: the app tells two alike in one line.
    message: `Claude usage limit reached. This turn is paused (${id}).`,
    level: "warning",
    nativeItemRef: { driver, nativeId: native },
    ...more,
  });
const error = (id, more = {}, failure = {}) =>
  item(id, "error", {
    status: "failed",
    failure: { class: "usage_limit", message: WORDS, ...failure },
    ...more,
  });
const command = (id) =>
  item(id, "command_execution", { input: "ls", output: "notes.txt", exitCode: 0 });

const thread = (turnItems, runs = [run("one", 1, "failed")], sessions = []) => ({
  thread: { id: "t", providerInstanceId: "claude", activeProviderThreadId: null, pullRequests: [] },
  runs,
  turnItems,
  providerThreads: [],
  providerSessions: sessions,
});
const session = (id, instance, lastError) => ({
  id,
  providerInstanceId: instance,
  driver: "claudeAgent",
  status: "ready",
  lastError,
});

const turn = () => [
  user("asked"),
  command("looked"),
  notice("paused"),
  said("own", "You've hit your 5-hour limit · resets 7:10am (Europe/Berlin)"),
  error("refused"),
];

const own = (text) => [user("asked"), said("own", text), error("refused")];

const after = (status, more) => [run("one", 1, "failed"), run("two", 2, status, more)];

const cases = {
  "a turn the limit ended": thread(turn()),
  "the agent's own words of it, with a curly apostrophe": thread(
    own("You’re out of extra usage · resets 11pm"),
  ),
  "the older words of it": thread(own("claude ai usage limit reached.")),
  "a weekly limit": thread(own("  You've hit your weekly limit\n")),
  "words that only speak of a limit": thread(own("You've hit your limit, so I stopped here.")),
  "something else said after the words of it": thread([
    user("asked"),
    said("first", "You've hit your limit"),
    said("then", "Here is what I had."),
    error("refused"),
  ]),
  "the next turn has run": thread(turn(), after("completed")),
  "the next turn runs": thread(turn(), after("running")),
  "a message that waits, held": thread(turn(), after("queued", { queueHeld: true, startedAt: null })),
  "a message that waits": thread(turn(), after("queued", { startedAt: null })),
  "a message taken back before it ran": thread(turn(), after("cancelled", { startedAt: null })),
  "a message that was stopped while it ran": thread(turn(), after("cancelled")),
  "the session failed since, with other words": thread(
    turn(),
    undefined,
    [session("s", "claude", "The agent quit.")],
  ),
  "the session says the same": thread(turn(), undefined, [session("s", "claude", WORDS)]),
  "another agent's session failed": thread(turn(), undefined, [
    session("s", "codex", "The agent quit."),
  ]),
  "a subagent met the limit, the turn went well": thread(
    [user("asked"), error("refused", { nodeId: "node-child" }), said("done", "Done.")],
    [run("one", 1, "completed")],
  ),
  "a later error that is no limit": thread([
    user("asked"),
    notice("paused"),
    error("refused"),
    error("broke", { updatedAt: at(3) }, { class: "provider_error", message: "Broke." }),
  ]),
  "two refusals, the later by its time": thread([
    user("asked"),
    notice("old", "usage-limit:before:1", { providerTurnId: "before" }),
    error("latest", { updatedAt: at(5) }),
    error("earlier", { providerTurnId: "before", updatedAt: at(4) }),
    notice("paused"),
  ]),
  "notices that are not the pause of this turn": thread([
    user("asked"),
    notice("other-turn", "usage-limit:before:1"),
    notice("part", undefined, { parentItemId: "looked" }),
    notice("child", undefined, { nodeId: "node-child" }),
    notice("plain", "warning:turn:1"),
    notice("codex", undefined, {}, "codex"),
    command("looked"),
    error("refused"),
  ]),
  "a failure that is no usage limit": thread([
    user("asked"),
    notice("paused"),
    error("refused", {}, { class: "provider_error" }),
  ]),
};

const expected = Object.entries(cases).map(([name, projection]) => {
  const rows = projection.turnItems.map((one) => ({
    position: one.ordinal,
    visibility: "local",
    sourceThreadId: "t",
    sourceItemId: one.id,
    item: one,
  }));
  const left = upstream.withoutUsageLimitNoticeRows(
    rows,
    upstream.deriveUsageLimitNoticeRows(projection),
  );
  const shown = new Set(left.map((row) => row.item.id));
  const hidden = projection.turnItems.filter((one) => !shown.has(one.id)).map((one) => one.id);
  return { name, projection: { ...projection, visibleTurnItems: rows }, hidden };
});

mkdirSync(new URL("./expected/", import.meta.url), { recursive: true });
writeFileSync(
  new URL("./expected/limit_rows.json", import.meta.url),
  `${JSON.stringify(expected, null, 1)}\n`,
);
console.log(expected.map((one) => `${one.name}: ${one.hidden.join(" ") || "-"}`).join("\n"));

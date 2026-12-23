// Writes expected/subagents-panel.json: the rows the redesigned web app's panel "Subagents" makes
// of made-up records and threads (its own `deriveThreadSubagentsOverview`, stop target, title,
// preview and footer). No workflows or linked environments, which have a test of their own in `thread/panel.rs`.
// Needs `. scripts/upstream-env.sh`, then `node subagents_panel.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const source = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], {
    encoding: "utf8",
  });

// One top-level declaration: from its line to the first closing sign in the first column.
const declaration = (text, start) => {
  const lines = text.split("\n");
  const from = lines.findIndex((line) => line.replace(/^export /, "").startsWith(start));
  if (from < 0) throw new Error(`no ${start}`);
  if (lines[from].endsWith(";")) return lines[from];
  let to = from + 1;
  while (!/^[}\]](?!.*[{[(]$)/.test(lines[to])) to += 1;
  return lines.slice(from, to + 1).join("\n");
};

const state = "packages/client-runtime/src/state/";
const overview = source(`${state}threadSubagents.ts`);
const runtime = source(`${state}subagentRuntime.ts`);
const display = source(`${state}subagentDisplay.ts`);
const panel = source("apps/web/src/components/chat/ThreadSubagentsPanel.tsx");

const code = [
  "const DateTime = { toEpochMillis: (time) => time };",
  "const copySorted = (all, by) => [...all].sort(by);",
  "const resolveActiveThreadRun = () => null;",
  "const deriveWorkflowGroups = () => [];",
  "const projectedSubagentsToRuntime = () => [];",
  "const mSource = (word) => word;",
  // The footer's words, with their count put in.
  "const msg = (words, ...values) => words.reduce((all, word, at) => all + Object.values(values[at - 1])[0] + word);",
  declaration(source("packages/contracts/src/orchestrationV2.ts"), "function isOrchestrationV2WorkActive"),
  declaration(source("packages/client-runtime/src/sideThread.ts"), "function sideThreadKindOf"),
  declaration(source(`${state}threadRelationships.ts`), "function selectLatestSubagentsByChildThread"),
  declaration(runtime, "const TERMINAL_STATUSES"),
  declaration(runtime, "function isTerminalSubagentStatus"),
  declaration(runtime, "function isActiveSubagentStatus"),
  overview.replace(/^import[\s\S]*?;$/gm, ""),
  ...[
    "const SUBAGENT_STATUS_COUNTS",
    "function summarizeSubagentStatuses",
    "function formatSubagentDisplayTitle",
    "function subagentDetailPreview",
    "const CHILD_TASK_ENDED",
    "function markdownText",
    "function subagentCardDetail",
  ].map((start) => declaration(display, start)),
  // Its cuts at 80 and 280 are not reached by these texts.
  "const trimCutPrefix = (prefix) => prefix; const graphemeCutIndex = (_, end) => end;",
  declaration(runtime, "function promptTitle"),
  ...["function nonEmptyTitle", "function formatCompactPreview"].map((start) =>
    declaration(panel, start),
  ),
  "export { deriveThreadSubagentsOverview, summarizeSubagentStatuses, formatSubagentDisplayTitle, subagentDetailPreview, promptTitle, nonEmptyTitle, formatCompactPreview };",
].join("\n");
const plain = stripTypeScriptTypes(code).replace(/^export (?!\{)/gm, "");
const web = await import(`data:text/javascript,${encodeURIComponent(plain)}`);

// A seeded generator, so that a run says the same as the last one.
let seed = 7;
const roll = (bound) => {
  seed = (seed * 48271) % 2147483647;
  return seed % bound;
};
const one = (all) => all[roll(all.length)];
const often = (value, other, times = 3) => (roll(times + 1) === 0 ? other : value);

const BASE = Date.parse("2026-12-01T10:00:00.000Z");
const moment = () => BASE + roll(40) * 1000;
const iso = (time) => (time === null ? null : new Date(time).toISOString());
const CURRENT = "t0";
const THREADS = ["t1", "t2", "t3", "t4"];
const NODES = ["n1", "n2", "n3", "n4", "n5"];
const TEXTS = [
  null,
  "",
  "Trimmed the wick",
  "**Trimmed** the `wick`\n\n- and the _lamp_",
  "# Report\n\nSee [the log](./log.md) and [half](http://x",
  "Requested model opus; the provider reported running sonnet 5.5. Filled the lamp.",
  "Child task ended with status completed.",
  "***",
];
const TITLES = [null, "", "  ", "Count the oil", "Subagent: Trim the wick", "/root/lamp_keeper/oil_count"];
const PROMPTS = [
  "",
  "Count the jars of oil in the cellar",
  "Walk along the whole sea wall, note every crack wider than a finger, and say which ones let water in",
];

const record = (id, used) => {
  const child = one([null, ...THREADS]);
  const origin = child === null ? "provider_native" : one(["app_owned", "provider_native"]);
  const started = often(moment(), null);
  return {
    id,
    threadId: CURRENT,
    childThreadId: child,
    origin,
    driver: one(["claudeAgent", "codex"]),
    runId: origin === "app_owned" ? one(["r1", "r2"]) : one([null, "r1", "r2"]),
    parentNodeId: one([null, ...used]),
    nativeTaskRef: one([null, { strength: "strong", nativeId: "task" }, { strength: "weak", nativeId: null }]),
    status: one(["pending", "running", "waiting", "completed", "failed", "cancelled", "interrupted", "idle"]),
    title: one(TITLES),
    prompt: one(PROMPTS),
    result: one(TEXTS),
    progress: one(TEXTS),
    startedAt: started,
    completedAt: often(null, moment(), 1),
    updatedAt: moment(),
    parked: one([undefined, undefined, true]),
  };
};

// A thread some record stands for was started here; another hangs under this one or an earlier one,
// so that no thread is under two, and the threads make no ring.
const shell = (id, ofRecord) => {
  const activity = one([null, null, "running", "waiting", "preparing"]);
  return {
    id,
    title: one(TITLES) ?? "",
    lineage: {
      parentThreadId: ofRecord
        ? CURRENT
        : one([CURRENT, CURRENT, ...THREADS.slice(0, THREADS.indexOf(id))]),
      relationshipToParent: "subagent",
    },
    creationSource: one(["mcp", "mcp", "provider"]),
    status: one(["idle", "completed", "failed", "queued", "interrupted"]),
    activityRunStatus: activity,
    activityRunStartedAt: activity === null ? null : moment(),
    createdAt: moment(),
    updatedAt: moment(),
    latestRunRequestedAt: often(null, moment()),
    latestRunStartedAt: often(null, moment()),
    latestRunCompletedAt: often(null, moment(), 1),
    latestVisibleMessage: one([null, { role: "user", text: "Go on" }, { role: "assistant", text: one(TEXTS) ?? "" }]),
  };
};

const cases = [];
for (let index = 0; index < 400; index += 1) {
  const ids = NODES.slice(0, roll(5));
  const subagents = ids.map((id, at) => record(id, ids.slice(0, at)));
  const shells = THREADS.filter(() => roll(3) > 0).map((id) =>
    shell(
      id,
      subagents.some((each) => each.childThreadId === id),
    ),
  );
  const rolledBack = roll(4) === 0 ? ["r2"] : [];
  const runs = ["r1", "r2"].map((id, ordinal) => ({
    id,
    ordinal,
    status: rolledBack.includes(id) ? "rolled_back" : "completed",
    startedAt: BASE + ordinal,
  }));
  const made = web.deriveThreadSubagentsOverview({
    currentThreadId: CURRENT,
    projection: { runs, subagents },
    shells,
    childShellsComplete: true,
  });
  const rows = made.rows.map((row) => {
    const { subagent, childShell } = row;
    const title = web.formatSubagentDisplayTitle(
      web.nonEmptyTitle(childShell?.title) ??
        web.nonEmptyTitle(subagent?.title) ??
        (subagent && subagent.prompt.trim().length > 0 ? web.promptTitle(subagent.prompt) : null) ??
        "Subagent",
    );
    const stop = row.stopTarget;
    return {
      key: row.key,
      depth: row.depth,
      thread: row.childThreadId,
      title,
      status: row.status,
      active: row.active,
      children: row.childCount,
      stop: stop === null ? null : `${stop.kind}:${stop.input.subagentId ?? stop.input.threadId}`,
      started: row.startedAt,
      completed: row.completedAt,
      updated: row.updatedAt,
      preview: web.formatCompactPreview(
        (subagent ? web.subagentDetailPreview(subagent) : null) ??
          (childShell?.latestVisibleMessage?.role === "assistant"
            ? childShell.latestVisibleMessage.text
            : null),
      ),
    };
  });
  cases.push({
    records: subagents.map((each) => ({
      ...each,
      startedAt: iso(each.startedAt),
      completedAt: iso(each.completedAt),
      updatedAt: iso(each.updatedAt),
    })),
    rolledBack,
    threads: shells.map((each) => ({
      id: each.id,
      parent: each.lineage.parentThreadId,
      title: each.title,
      status: each.activityRunStatus ?? each.status,
      created: each.createdAt,
      updated: each.updatedAt,
      since: each.activityRunStartedAt,
      requested: each.latestRunRequestedAt,
      ran: each.latestRunStartedAt,
      completed: each.latestRunCompletedAt,
      said: each.latestVisibleMessage?.role === "assistant" ? each.latestVisibleMessage.text : null,
      provider: each.creationSource === "provider",
    })),
    rows,
    summary: web.summarizeSubagentStatuses(made.statuses),
    total: made.totalCount,
  });
}
mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(
  new URL("expected/subagents-panel.json", import.meta.url),
  `[\n${cases.map((each) => JSON.stringify(each)).join(",\n")}\n]\n`,
);

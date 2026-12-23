// Writes expected/subagents-panel.json: the rows the redesigned web app's panel "Subagents" makes
// of made-up records and threads (its own `deriveThreadSubagentsOverview`, stop target, title,
// preview and footer). expected/subagents-workflows.json: the same with workflows, their phases and
// agents and what hangs under an agent's thread. expected/subagents-linked.json: the same with
// tasks whose thread is on a linked environment, and what a connected one says of that thread.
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
const lineage = source("apps/web/src/components/chat/ThreadLineageWorkflowRow.tsx");
const elapsed = source("apps/web/src/components/chat/AgentElapsed.tsx");
const icons = source("apps/web/src/components/chat/ThreadRelationshipIcon.tsx");

const code = [
  "const DateTime = { toEpochMillis: (time) => time, makeUnsafe: (time) => time, formatIso: (time) => new Date(time).toISOString() };",
  "const groupBy = (all, key) => { const groups = {}; for (const each of all) (groups[key(each)] ??= []).push(each); return groups; };",
  "const copySorted = (all, by) => [...all].sort(by);",
  "const resolveActiveThreadRun = () => null;",
  "const mSource = (word) => word;",
  // The footer's words, with their count put in.
  // Also with a context, where the words come as they are.
  "const msg = (words, ...values) => Array.isArray(words) ? words.reduce((all, word, at) => all + Object.values(values[at - 1])[0] + word) : msg;",
  declaration(source("packages/contracts/src/orchestrationV2.ts"), "function isOrchestrationV2WorkActive"),
  declaration(source("packages/client-runtime/src/sideThread.ts"), "function sideThreadKindOf"),
  declaration(source(`${state}threadRelationships.ts`), "function selectLatestSubagentsByChildThread"),
  declaration(runtime, "const TERMINAL_STATUSES"),
  declaration(runtime, "function isTerminalSubagentStatus"),
  declaration(runtime, "function isActiveSubagentStatus"),
  ...[
    "function workflowUsage",
    "function isoFromEpochMillis",
    "function workflowMembersToRuntime",
    "function projectedSubagentsToRuntime",
    "function deriveWorkflowGroups",
  ].map((start) => declaration(runtime, start)),
  declaration(source("packages/shared/src/orchestrationTiming.ts"), "function deriveSubagentElapsedMs"),
  declaration(elapsed, "function formatCompactElapsedSeconds"),
  declaration(elapsed, "function formatElapsedSeconds"),
  declaration(lineage, "function phaseElapsed"),
  declaration(lineage, "function phaseStatusLabel"),
  declaration(icons, "function threadRelationshipStatusLabel"),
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
  "export { deriveThreadSubagentsOverview, summarizeSubagentStatuses, formatSubagentDisplayTitle, subagentDetailPreview, promptTitle, nonEmptyTitle, formatCompactPreview, subagentCardDetail, deriveSubagentElapsedMs, formatCompactElapsedSeconds, formatElapsedSeconds, phaseElapsed, phaseStatusLabel, threadRelationshipStatusLabel, isTerminalSubagentStatus };",
].join("\n");
// The web app's own loop of `useReopenedRemoteTasks`, taken out of the atom it is in.
const entities = source("apps/web/src/state/entities.ts");
const loop = entities.slice(
  entities.indexOf("    for (const task of tasks.toReversed()) {"),
  entities.indexOf("    const next = reopened.size === 0"),
);
const reopenedCode = `
function reopenedTasks(tasks, shellOf) {
  const reopened = new Set();
  const seen = new Set();
  const get = (value) => value;
  const environmentThreadShells = { quietThreadShellAtom: shellOf };
  const threadKey = (child) => child.environmentId + ":" + child.threadId;
  const delegatedChildIsWorking = (source) => source.working;
${loop}
  return reopened;
}
export { reopenedTasks };`;
const plain = stripTypeScriptTypes(`${code}\n${reopenedCode}`).replace(/^export (?!\{)/gm, "");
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

// What a workflow's row and its agents say of their time, at a fixed moment.
const NOW = BASE + 400_000;
const words = (word) => word;
const took = (timing, format) => {
  const millis = web.deriveSubagentElapsedMs(timing, NOW);
  return millis === null ? null : format(millis / 1000, words);
};
const agentRow = (member) => ({
  label: member.title,
  said: web.threadRelationshipStatusLabel(member.status, words),
  cached: member.cached === true,
  thread: member.childThreadId,
  // The row's few letters, and the card's.
  took: took(member, web.formatCompactElapsedSeconds),
  long: took(member, web.formatElapsedSeconds),
  detail: web.subagentCardDetail(
    web.isTerminalSubagentStatus(member.status)
      ? (member.error ?? member.result ?? member.progress)
      : member.progress,
  ),
});

const rowsOf = (made, all, elsewhere = {}) =>
  all.map((row) => {
    const { subagent, childShell, workflowGroup } = row;
    const remote = subagent?.remoteChild;
    // `RemoteSubagentRow` names a row by the thread there or the task.
    const title = web.formatSubagentDisplayTitle(
      remote
        ? (web.nonEmptyTitle(elsewhere[`${remote.environmentId}:${remote.threadId}`]?.title) ??
            web.nonEmptyTitle(subagent.title) ??
            "Subagent")
        : (web.nonEmptyTitle(workflowGroup?.workflow.workflowName) ??
            web.nonEmptyTitle(childShell?.title) ??
            web.nonEmptyTitle(subagent?.title) ??
            (subagent && subagent.prompt.trim().length > 0
              ? web.promptTitle(subagent.prompt)
              : null) ??
            "Subagent"),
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
      ...(workflowGroup === null ? {} : { plan: planOf(made, row) }),
    };
  });

const planOf = (made, row) => {
  const group = row.workflowGroup;
  const members = [...group.phases.flatMap((phase) => phase.members), ...group.unphasedMembers];
  const under = {};
  for (const member of members) {
    const below = made.workflowMemberDescendants.get(member.childThreadId);
    if (below !== undefined) under[member.childThreadId] = rowsOf(made, below);
  }
  return {
    busy: row.subtreeActive,
    phases: group.phases
      .filter((phase) => phase.members.length > 0)
      .map((phase) => ({
        title: phase.title,
        settled: phase.settledCount,
        running: phase.state === "running",
        word: web.phaseStatusLabel(phase),
        took: took(web.phaseElapsed(phase), web.formatCompactElapsedSeconds),
        long: took(web.phaseElapsed(phase), web.formatElapsedSeconds),
        members: phase.members.map(agentRow),
      })),
    unphased: group.unphasedMembers.map(agentRow),
    under,
  };
};

const AGENT_THREADS = ["a1", "a2", "a3"];
const agent = (index) => {
  const state = one(["queued", "running", "completed", "completed", "failed"]);
  const startedAt = state === "queued" ? undefined : often(moment(), undefined);
  const phaseIndex = one([0, 0, 1, 1, 2, undefined]);
  const title = one(["Read", "Judge", undefined]);
  const said = () => one(TEXTS.filter((text) => text));
  return {
    index,
    label: one(["read the sources", "judge the change", "count the oil"]),
    state,
    ...(state === "failed" && roll(2) === 0 ? { stopped: true } : {}),
    ...(state === "completed" && roll(5) === 0 ? { cached: true } : {}),
    ...(roll(3) > 0 ? { childThreadId: AGENT_THREADS[index] } : {}),
    ...(phaseIndex === undefined ? {} : { phaseIndex }),
    ...(phaseIndex === undefined || title === undefined ? {} : { phaseTitle: title }),
    ...(startedAt === undefined ? {} : { startedAt }),
    ...(roll(2) === 0 ? { completedAt: moment() + 70_000 * roll(3) } : {}),
    ...(roll(2) === 0 ? { durationMs: roll(100) * 1000 } : {}),
    ...(roll(3) > 0 ? { prompt: said() } : {}),
    ...(roll(3) > 0 ? { result: said() } : {}),
  };
};
const plan = () => ({
  ...(roll(3) > 0 ? { name: "signal-review" } : {}),
  phases: one([
    [],
    [{ index: 0, title: "Read" }],
    [{ index: 1, title: "Weigh" }, { index: 3, title: "Ship" }],
  ]),
  agents: Array.from({ length: roll(4) }, (_, index) => agent(index)),
});

// The web app's rows of these records and threads, with what both were.
const rowsFrom = (subagents, shells, elsewhere = {}) => {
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
    reopenedRemoteTaskIds: web.reopenedTasks(subagents, (child) => {
      const there = elsewhere[`${child.environmentId}:${child.threadId}`];
      return there && { connectionPhase: "connected", source: there };
    }),
  });
  const rows = rowsOf(made, made.rows, elsewhere);
  return {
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
    ...(Object.keys(elsewhere).length > 0 ? { elsewhere } : {}),
    summary: web.summarizeSubagentStatuses(made.statuses),
    total: made.totalCount,
  };
};

const shellsFor = (subagents) =>
  THREADS.filter(() => roll(3) > 0).map((id) =>
    shell(
      id,
      subagents.some((each) => each.childThreadId === id),
    ),
  );

const cases = [];
for (let index = 0; index < 400; index += 1) {
  const ids = NODES.slice(0, roll(5));
  const subagents = ids.map((id, at) => record(id, ids.slice(0, at)));
  cases.push(rowsFrom(subagents, shellsFor(subagents)));
}
// A workflow or two, with threads of their agents and threads under those.
const workflows = [];
for (let index = 0; index < 200; index += 1) {
  const ids = NODES.slice(0, 1 + roll(3));
  const subagents = ids.map((id, at) => {
    const plain = record(id, ids.slice(0, at));
    return at === 0 || roll(4) === 0 ? { ...plain, workflow: plan() } : plain;
  });
  const shells = shellsFor(subagents);
  for (const [at, id] of AGENT_THREADS.entries()) {
    if (roll(4) === 0) continue;
    shells.push(shell(id, true));
    if (roll(3) > 0) continue;
    const under = shell(`under-${at}`, false);
    shells.push({ ...under, lineage: { ...under.lineage, parentThreadId: id } });
  }
  workflows.push(rowsFrom(subagents, shells));
}
// Tasks that went to linked environments, several of them to one thread.
const ENVIRONMENTS = ["east", "west"];
const remoteRecord = (id, used) => ({
  ...record(id, used),
  childThreadId: null,
  origin: "app_owned",
  runId: one(["r1", "r2"]),
  remoteChild: {
    environmentId: one(ENVIRONMENTS),
    threadId: one(["t1", "t2"]),
    label: "Reef",
  },
});
const linked = [];
for (let index = 0; index < 200; index += 1) {
  const ids = NODES.slice(0, 1 + roll(5));
  const subagents = ids.map((id, at) =>
    roll(3) > 0 ? remoteRecord(id, ids.slice(0, at)) : record(id, ids.slice(0, at)),
  );
  const elsewhere = {};
  for (const environment of ENVIRONMENTS) {
    for (const thread of ["t1", "t2"]) {
      if (roll(2) === 0) continue;
      elsewhere[`${environment}:${thread}`] = { title: one(TITLES), working: roll(2) === 0 };
    }
  }
  linked.push(rowsFrom(subagents, shellsFor(subagents), elsewhere));
}
mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
const lines = (all) => `[\n${all.map((each) => JSON.stringify(each)).join(",\n")}\n]\n`;
writeFileSync(new URL("expected/subagents-panel.json", import.meta.url), lines(cases));
writeFileSync(new URL("expected/subagents-workflows.json", import.meta.url), lines(workflows));
writeFileSync(new URL("expected/subagents-linked.json", import.meta.url), lines(linked));

// Writes ../../src/tool_sentences.json (the web app's sentences for calls of the server's own tools,
// which the client reads at compile time) and expected/tool_sentences.json (what the web app's own
// code answers to many calls). Every sentence is asked of that code; none is written here.
// Needs `. scripts/upstream-env.sh`, then `node tool_sentences.mjs`.
import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const here = (path) => fileURLToPath(new URL(path, import.meta.url));
const NAMES = "packages/shared/src/t3McpToolPresentation.ts";
const SENTENCES = "packages/client-runtime/src/work-log/t3ToolSentences.ts";
const SUMMARY = "packages/client-runtime/src/t3ToolSummary.ts";
const LOG = "packages/client-runtime/src/work-log/presentation.ts";
const CLIENTS = "packages/client-runtime/src/sourceControlClients.ts";
const SOURCES = "packages/client-runtime/src/work-log/toolPresentation.ts";
const ACTIVITY = "packages/shared/src/toolActivity.ts";
const OUTPUT = "packages/shared/src/toolOutput.ts";
const TIMELINE = "apps/web/src/components/chat/MessagesTimeline.logic.ts";

execFileSync("git", ["-C", upstream, "diff", "--quiet", "HEAD", WEB, "--", NAMES, SENTENCES, SUMMARY]);
const source = (path) => readFileSync(join(upstream, path), "utf8");
const atWeb = (path) => execFileSync("git", ["-C", upstream, "show", `${WEB}:${path}`], { encoding: "utf8" });
const declared = (text, name) => {
  const found = text.match(new RegExp(`^(export )?function ${name}\\b[\\s\\S]*?^}`, "m"));
  if (!found) throw new Error(`no function ${name}`);
  return found[0];
};
// presentation.ts has additions at that commit; the functions asked here are the same in both.
for (const name of [
  "workEntryToolName", "workEntryToolInput", "workEntryToolOutput", "t3ToolStatusKey",
  "resolveT3McpToolPresentation", "resolveWorkEntryToolPresentation", "summaryActionPriority",
  "summarizeToolGroup", "toolGroupSummaryKind", "t3ToolSummaryCall", "liveActivityToolStatus",
  "workEntryIndicatesToolFailureFromOutput", "joinClauses",
]) {
  if (declared(source(LOG), name) !== declared(atWeb(LOG), name)) throw new Error(`${name} differs`);
}
for (const [file, name] of [
  [SOURCES, "extractToolActivityPresentation"], [SOURCES, "activitySource"],
  [ACTIVITY, "dynamicToolTitle"], [ACTIVITY, "classifyToolActivity"], [OUTPUT, "compactDynamicToolOutput"],
  [LOG, "computeToolGroupAction"], [LOG, "normalizeCompactToolLabel"],
]) {
  if (declared(source(file), name) !== declared(atWeb(file), name)) throw new Error(`${name} differs`);
}
const plain = (text) => stripTypeScriptTypes(text.replace(/^export /, ""));
// The web app's own mapping of an item's status.
const lifecycle = new Function(
  `${plain(declared(atWeb("apps/web/src/session-logic.ts"), "projectedWorkEntryStatus"))}
  return projectedWorkEntryStatus;`,
)();
const priorityOf = new Function(`${plain(declared(source(LOG), "summaryActionPriority"))}
  return summaryActionPriority;`)();

const load = (path) => import(pathToFileURL(join(upstream, path)));
const { initializeGT } = await load("packages/client-runtime/node_modules/gt-i18n/dist/index.mjs");
initializeGT({ defaultLocale: "en-US", locales: ["en-US"] });
const names = await load(NAMES);
const log = await load(LOG);
const summary = await load(SUMMARY);
const { sourceControlClients } = await load(CLIENTS);

const { extractToolActivityPresentation } = await load(SOURCES);
const { dynamicToolTitle } = await load(ACTIVITY);
const { compactDynamicToolOutput } = await load(OUTPUT);
// The web app's own row label and its leaving out of a delegation's row, out of its timeline.
const fromTimeline = (name, deps) => new Function(...Object.keys(deps),
  `${plain(declared(atWeb(TIMELINE), name))}\nreturn ${name};`)(...Object.values(deps));
const displayLabel = fromTimeline("workEntryDisplayLabel", {
  mSource: undefined, dynamicToolTitle,
  resolveWorkEntryToolPresentation: log.resolveWorkEntryToolPresentation,
  commandlessCommandLabel: log.commandlessCommandLabel, liveActivityToolStatus: log.liveActivityToolStatus,
  toolGroupAction: log.toolGroupAction, normalizeCompactToolLabel: log.normalizeCompactToolLabel,
});
const withoutDelegationRows = fromTimeline("withoutSubagentDelegationRows", {
  compactDynamicToolOutput, resolveT3McpToolDefinition: names.resolveT3McpToolDefinition,
  workEntryDisplayIndicatesToolFailure: log.workEntryDisplayIndicatesToolFailure,
});

const TOOLS = [...names.T3_MCP_TOOL_NAMES];
const entry = ({ name, title, status = "completed", declined = false, input = {}, output, toolSource, run = "r" }) => {
  const item = {
    type: "dynamic_tool", status, toolName: name ?? null, title: title ?? null, input, output, runId: run,
    ...(toolSource ? { toolSource } : {}),
    ...(declined ? { toolNonExecutionKind: "declined" } : {}),
  };
  const heading = title ?? name ?? "Tool";
  return {
    id: "e", createdAt: "", itemType: "dynamic_tool", tone: "tool", structuredPayload: item,
    label: heading, toolTitle: heading, toolData: { input, output },
    toolLifecycleStatus: lifecycle(item), ...extractToolActivityPresentation(item),
  };
};

// ---- the table ----

const STATUSES = {
  inProgress: { status: "running" }, completed: { status: "completed" }, failed: { status: "failed" },
  declined: { status: "cancelled", declined: true }, stopped: { status: "cancelled" },
  other: { status: "idle" },
};
const NUMBERED = ["link-pr", "unlink-pr", "watch-pr", "unwatch-pr"];
const UNNAMED = sourceControlClients.get(undefined).changeRequest.shortLabel;
const described = (name, input) => {
  const definition = names.resolveT3McpToolDefinition(name, input);
  const row = {};
  const numbered = {};
  for (const [key, how] of Object.entries(STATUSES)) {
    const said = (extra) => {
      // A queued merge or a found pull request says something else; that is a group's sentence.
      const call = entry({ name: `mcp__t3-code__${name}`, ...how, input: { ...input, ...extra } });
      return log.resolveWorkEntryToolPresentation(call).displayName;
    };
    row[key] = said({});
    if (NUMBERED.includes(definition.summaryAction)) {
      const words = said({ number: 424242 });
      if (!words.includes(`${UNNAMED} #424242`)) throw new Error(`no number in "${words}"`);
      numbered[key] = words.replace(`${UNNAMED} #424242`, "{forge} #{number}");
    }
  }
  return {
    action: definition.summaryAction, icon: definition.icon, row,
    ...(Object.keys(numbered).length ? { numbered } : {}),
  };
};
const tools = Object.fromEntries(TOOLS.map((name) => [name, described(name, {})]));
tools["pull_request_list?query"] = described("pull_request_list", { query: "lamp" });
tools["t3_mcp_server_update?remove"] = described("t3_mcp_server_update", { server: null });

const actionTools = {};
const candidates = new Set(TOOLS.flatMap((name) => {
  const parts = name.split("_");
  return parts.map((_, at) => parts.slice(at).join("_"));
}).concat("status"));
for (const holder of ["preview_act", "t3_queue", "t3_pending_request", "t3_thread_transfer"]) {
  const own = names.resolveT3McpToolDefinition(holder);
  for (const action of [...candidates].sort()) {
    const found = names.resolveT3McpToolDefinition(holder, { action });
    if (found === own) continue;
    const name = TOOLS.find((one) => names.resolveT3McpToolDefinition(one) === found);
    (actionTools[holder] ??= {})[action] = name;
  }
}
const aliases = [...source(NAMES).match(/T3_MCP_SERVER_ALIASES = new Set\(\[([\s\S]*?)\]\)/)[1]
  .matchAll(/"([^"]+)"/g)].map((match) => match[1]);
if (!aliases.every(names.isT3McpServerName)) throw new Error("aliases");

const actions = [...new Set([
  ...Object.values(tools).map((tool) => tool.action), "schedule-update", "thread-configure",
])].sort();
const priority = Object.fromEntries(actions.map((action) => [action, priorityOf(action)]));

// Group sentences: one case for each branch and each plural form, its numbers put back as {0}, {1}.
let serial = 0;
const ids = () => {
  const id = `x${serial++}`;
  return Object.fromEntries([
    "taskId", "subagentId", "scheduledTaskId", "queuedRunId", "requestId", "worktreePath",
    "projectId", "cwd", "environmentId", "attachmentId", "threadId", "messageId", "name",
  ].map((key) => [key, `${key}-${id}`]));
};
const call = (input, output, done = true) => ({ input, output, outcome: done ? "completed" : "failed" });
const many = (count, make) => Array.from({ length: count }, (_, at) => make(at));
const groups = {};
const ONE = 1;
const forms = (arity) =>
  arity === 0 ? [[]] : forms(arity - 1).flatMap((rest) => [ONE, 0].map((n) => [...rest, n]));
// The numbers that stand for "more than one", by their place.
const BIG = [7, 5];
const record = (action, variant, arity, make) => {
  for (const form of forms(arity)) {
    const numbers = form.map((n, at) => n || BIG[at]);
    const calls = make(numbers);
    if (!calls) continue;
    let words = summary.summarizeT3ToolCalls(action, calls).label;
    numbers.forEach((number, at) => {
      if (number === 1) return;
      if (!new RegExp(`\\b${number}\\b`).test(words)) throw new Error(`${action} ${variant}: ${words}`);
      words = words.replace(new RegExp(`\\b${number}\\b`, "g"), `{${at}}`);
    });
    const key = `${variant}:${form.map((n) => (n ? "1" : "n")).join("")}`;
    (groups[action] ??= {})[key] = words;
  }
};
for (const action of actions) {
  for (const [variant, done] of [["done", true], ["tried", false]]) {
    const counted = (input, output) => ([n]) => many(n, () => call(input(), output(), done));
    switch (action) {
      case "thread-read":
      case "thread-wait":
        record(action, variant, 1, counted(ids, () => ({})));
        record(action, `${variant}.unknown`, 1, counted(() => ({}), () => ({})));
        break;
      case "thread-send": {
        record(action, variant, 1, ([n]) => many(n, () => call({}, { messageId: ids().messageId }, done)));
        record(action, `${variant}.same`, 1, ([n]) => (n === 1 ? null : many(n, () => call(ids(), {}, done))));
        record(action, `${variant}.to`, 2, ([messages, threads]) => {
          if (messages === threads && messages > 1) return null;
          return many(Math.max(messages, threads), (at) =>
            call({ threadId: `t${at % threads}` }, { messageId: `m${at % messages}` }, done));
        });
        break;
      }
      case "attachment-send": {
        const files = (count) => many(count, () => "file");
        // One message to several threads: its files count once.
        record(action, `${variant}.to`, 2, ([attachments, threads]) =>
          many(threads, (at) =>
            call({ threadId: `t${at}`, attachments: files(attachments) }, { messageId: "m" }, done)));
        record(action, `${variant}.times`, 2, ([count, threads]) =>
          threads > count ? null
            : many(count, (at) => call({ threadId: `t${at % threads}` }, {}, done)));
        record(action, variant, 1, ([attachments]) => [call({ attachments: files(attachments) }, {}, done)]);
        record(action, `${variant}.unknown`, 1, counted(() => ({}), () => ({})));
        break;
      }
      case "link-pr":
      case "unlink-pr": {
        const key = action === "link-pr" ? "linkedCount" : "unlinkedCount";
        record(action, variant, 1, ([n]) => [call({}, { [key]: n }, done)]);
        record(action, `${variant}.some`, 0, () => [call({}, {}, done)]);
        break;
      }
      case "write-pr-guides": {
        const guides = (ok, bad) => ({
          guides: [...many(ok, () => ({ outcome: "started" })), ...many(bad, () => ({ outcome: "failed" }))],
        });
        record(action, variant, 1, counted(() => ({}), () => ({})));
        record(action, `${variant}.started`, 1, ([n]) => [call({}, guides(n, 0), done)]);
        record(action, `${variant}.none`, 1, ([n]) => [call({}, guides(0, n), done)]);
        record(action, `${variant}.mixed`, 2, ([ok, bad]) => [call({}, guides(ok, bad), done)]);
        break;
      }
      case "create-pr":
        record(action, variant, 1, counted(() => ({}), () => ({})));
        if (!done) break;
        record(action, "found", 1, counted(() => ({}), () => ({ created: false })));
        record(action, "both", 2, ([opened, found]) => [
          ...many(opened, () => call({}, {})), ...many(found, () => call({}, { created: false })),
        ]);
        break;
      case "merge-pr":
        record(action, variant, 1, counted(() => ({}), () => ({ state: "merged" })));
        if (!done) break;
        record(action, "queued", 1, counted(() => ({ auto: true }), () => ({})));
        record(action, "both", 2, ([merged, queued]) => [
          ...many(merged, () => call({}, {})), ...many(queued, () => call({}, { state: "open" })),
        ]);
        break;
      case "ci-rerun": {
        const checks = (ok, bad) => ({
          checks: [...many(ok, () => ({ rerun: true })), ...many(bad, () => ({ rerun: false }))],
        });
        record(action, variant, 1, counted(() => ({}), () => ({})));
        if (!done) break;
        record(action, "nothing", 0, () => [call({}, checks(0, 0))]);
        record(action, "rerun", 1, ([n]) => [call({}, checks(n, 0))]);
        record(action, "refused", 1, ([n]) => [call({}, checks(0, n))]);
        record(action, "both", 2, ([ok, bad]) => [call({}, checks(ok, bad))]);
        break;
      }
      default:
        record(action, variant, 1, counted(ids, () => ({})));
    }
  }
}
// "Created 3 threads" or, where the answers do not say which, "Requested thread creation 3 times".
delete groups["thread-create"];
record("thread-create", "known", 1, ([n]) => many(n, () => call({}, { threadId: ids().threadId })));
record("thread-create", "requested", 1, ([n]) => many(n, () => call({}, {}, false)));

const forges = Object.fromEntries(
  ["github", "gitlab", "forgejo", "bitbucket", "azure-devops", "gitcafe", "tanstack-source", "cursor-origin"]
    .map((kind) => [kind, sourceControlClients.get(kind).changeRequest.shortLabel]),
);
forges[""] = sourceControlClients.get(undefined).changeRequest.shortLabel;

// One entry of a list or a map to a line, so that a change reads as one.
const lines = (value, depth = 0) => {
  if (depth >= 2 || value === null || typeof value !== "object") return JSON.stringify(value);
  const list = Array.isArray(value);
  const inner = Object.entries(value).map(([key, one]) =>
    `${list ? "" : `${JSON.stringify(key)}:`}${lines(one, depth + 1)}`);
  return `${list ? "[" : "{"}\n${inner.join(",\n")}\n${list ? "]" : "}"}`;
};
writeFileSync(here("../../src/tool_sentences.json"),
  `${lines({ aliases, tools, actionTools, priority, groups, forges })}\n`);

// ---- the answers ----

const rows = [];
const ask = (given) => {
  const one = entry(given);
  const said = log.resolveWorkEntryToolPresentation(one);
  rows.push({
    ...given,
    want: said === null ? null : {
      words: said.displayName, icon: said.icon, failed: log.workEntryDisplayIndicatesToolFailure(one),
    },
  });
};
const HOWS = Object.values(STATUSES).concat({ status: "pending" }, { status: "waiting" }, { status: "interrupted" });
for (const name of TOOLS) {
  for (const how of Object.values(STATUSES)) ask({ name: `mcp__t3-code__${name}`, ...how });
}
for (const name of ["schedule_task", "link_pull_request", "t3_thread_read", "preview_open"]) {
  for (const spelled of [
    `mcp__t3-code__${name}`, `mcp__t3_code__${name}`, `mcp__t3code__${name}`, `mcp__T3-Code__${name}`,
    `mcp__t3-code-direct__${name}`, `mcp__t3_code_direct__${name}`, `t3-code.${name}`, `t3_code:${name}`,
    `t3code/${name}`, `t3-code · ${name}`, `t3-code-direct.${name}`, `mcp_t3-code_${name}`,
    `mcp__t3 code__${name}`, `t3 code ${name}`, `t3code__${name}`, `t3-code_${name}`, `t3-code-x_${name}`,
    `mcp__t3-code__${name} completed`, `t3-code.${name}  Complete `, `${name}`, `${name} completed`,
    `mcp__other__${name}`, `other.${name}`, `mcp__t3-code__${name}__more`, `x_${name}`,
    name.toUpperCase(), ` ${name}`,
  ]) {
    ask({ name: spelled });
    ask({ name: spelled, status: "running" });
  }
  // A call without a name of its own goes by its title.
  ask({ title: `mcp__t3-code__${name}` });
  ask({ name: "", title: `t3-code.${name}`, status: "failed" });
  ask({ name: "Tool", title: `mcp__t3-code__${name}` });
}
const SITES = [
  "https://github.com/h/lamp/pull/12", "https://gitlab.com/h/lamp/-/merge_requests/3",
  "https://codeberg.org/h/lamp/pulls/4", "https://bitbucket.org/h/lamp/pull-requests/5",
  "https://dev.azure.com/h/p/_git/lamp/pullrequest/6", "https://git.cafe/h/lamp/pull/7",
  "https://github.com/h/lamp/issues/8", "not an address", "",
];
for (const name of ["link_pull_request", "unlink_pull_request", "watch_pull_request",
  "unwatch_pull_request", "list_thread_pull_requests", "pull_request_read", "link_pull_requests",
  "unlink_pull_requests"]) {
  for (const how of HOWS) {
    ask({ name: `mcp__t3-code__${name}`, ...how, input: { number: 12 } });
    ask({ name: `mcp__t3-code__${name}`, ...how, input: { url: SITES[0] } });
  }
  for (const url of SITES) ask({ name: `t3-code.${name}`, input: { url, number: 9 } });
  for (const number of [0, -1, 1.5, "3", null, 9007199254740993, 3.0]) {
    ask({ name: `t3-code.${name}`, input: { number } });
  }
}
for (const [holder, known] of Object.entries(actionTools)) {
  for (const action of [...Object.keys(known), "nonsense", 3, null]) {
    ask({ name: `mcp__t3-code__${holder}`, input: { action } });
    ask({ name: `mcp__t3-code__${holder}`, status: "running", input: { action } });
  }
}
for (const input of [{ query: "lamp" }, { query: "  " }, { args: { query: "x" } }, { query: null, args: { query: "x" } },
  { query: 3 }, "lamp", null, []]) {
  ask({ name: "mcp__t3-code__pull_request_list", input });
}
for (const input of [{ server: null }, { server: "x" }, {}, "x", null]) {
  ask({ name: "mcp__t3-code__t3_mcp_server_update", input });
}
const OUTPUTS = [
  undefined, null, "", "plain words", "{\"isError\":true}", { isError: true }, { is_error: true },
  { error: "no" }, { error: null }, { _tag: "ScheduleError" }, { _tag: "SomeFailure" }, { _tag: "Fine" },
  { content: [{ type: "text", text: "{\"error\":{\"code\":1}}" }] },
  { content: [{ type: "text", text: "ok" }], isError: true },
  { structuredContent: { isError: true }, content: "x" }, { structuredContent: null, content: { error: 1 } },
  [{ type: "content", content: { type: "text", text: "{\"is_error\":true}" } }],
  [{ type: "text", text: { text: "{\"_tag\":\"XError\"}" } }],
  { content: { content: { content: { content: { content: { isError: true } } } } } },
];
for (const output of OUTPUTS) {
  ask({ name: "mcp__t3-code__schedule_task", output });
  ask({ name: "mcp__t3-code__link_pull_request", output, input: { number: 2 } });
  ask({ name: "mcp__other__schedule_task", output });
}
for (const input of ["words", null, [], 4, { truncated: true, summary: "x" }, { url: 3, number: {} }]) {
  ask({ name: "mcp__t3-code__link_pull_request", input });
}
const CONTRADICTED = [
  ["pull_request_create", {}, { created: false }], ["pull_request_create", {}, { created: true }],
  ["pull_request_merge", { auto: true }, {}], ["pull_request_merge", {}, {}],
  ["pull_request_merge", { auto: true }, { state: "merged" }], ["pull_request_merge", {}, { state: "open" }],
  ["pull_request_merge", { toolName: "x", args: { auto: true } }, {}],
  ["write_pull_request_guides", {}, { guides: [{ outcome: "failed" }] }],
  ["write_pull_request_guides", {}, { guides: [{ outcome: "failed" }, { outcome: "started" }] }],
  ["write_pull_request_guides", {}, { guides: [{ outcome: "started" }] }],
  ["ci_rerun", {}, { checks: [] }], ["ci_rerun", {}, { checks: [{ rerun: true }] }],
  ["ci_rerun", {}, { checks: [{ rerun: false }, { rerun: true }] }], ["ci_rerun", {}, {}],
  ["ci_rerun", {}, "{\"checks\":[{\"rerun\":false}]}"],
];
for (const [name, input, output] of CONTRADICTED) {
  for (const status of ["completed", "running", "failed"]) {
    ask({ name: `mcp__t3-code__${name}`, status, input, output });
  }
}

// Several calls in one line.
const grouped = [];
const together = (calls) => {
  const entries = calls.map(entry);
  const said = log.summarizeToolGroup(entries);
  grouped.push({ calls, want: { words: said.summary, failed: said.hasFailure, kind: log.toolGroupSummaryKind(entries) } });
};
const t3 = (name, more = {}) => ({ name: `mcp__t3-code__${name}`, ...more });
for (const name of TOOLS) {
  together([t3(name), t3(name)]);
  together([t3(name, { status: "failed" }), t3(name, { status: "running" })]);
  together([t3(name, { input: { threadId: "a", taskId: "a", scheduledTaskId: "a", name: "a", number: 1 } }),
    t3(name, { input: { threadId: "a", taskId: "a", scheduledTaskId: "a", name: "a", number: 2 } }),
    t3(name, { status: "failed" })]);
}
const send = (threadId, messageId, more = {}) => t3("t3_thread_send", { input: { threadId }, output: { messageId }, ...more });
together([send("a", "1"), send("b", "2")]);
together([send("a", "1"), send("a", "2")]);
together([send("a", "1"), send("b", "1")]);
together([send("a", "1"), send("a", "1")]);
together([send(undefined, "1"), send("a", "2")]);
together([send("a", "1", { status: "failed" }), send("b", "2", { status: "failed" })]);
const files = (threadId, messageId, attachments) =>
  t3("t3_thread_send_attachments", { input: { threadId, attachments }, output: { messageId } });
together([files("a", "1", ["x", "y"]), files("b", "2", ["x"])]);
together([files("a", "1", ["x"]), files("a", "1", ["x"])]);
together([files("a", "1", []), files("b", "2", [])]);
together([files(undefined, "1", ["x"]), files(undefined, "2", ["x"])]);
together([files(undefined, "1", undefined), files(undefined, "2", undefined)]);
for (const [name, input, output] of CONTRADICTED) {
  together([t3(name, { input, output }), t3(name, { input, output })]);
  together([t3(name, { input, output }), t3(name)]);
}
const linked = (output, input = {}) => t3("link_pull_requests", { input, output });
together([linked({ linkedCount: 3 }), t3("link_pull_request", { input: { number: 1 } })]);
together([linked({}), linked({ linkedCount: 3 })]);
together([linked({}, { url: null }), linked({ linkedCount: 0 })]);
together([t3("unlink_pull_requests", { output: { unlinkedCount: 0 } }), t3("unlink_pull_requests")]);
together([t3("t3_thread_configure", { input: { modelSelection: {} } }), t3("t3_thread_configure")]);
together([t3("schedule_task", { input: { scheduledTaskId: "s" } }), t3("schedule_task")]);
together([t3("create_threads", { output: { threads: [{ threadId: "a" }, { threadId: "b" }, { status: "rolled_back" }] } }),
  t3("t3_thread_start", { output: { threadId: "b" } })]);
// What changes things is told first, the rest counted.
together([t3("t3_thread_read"), t3("schedule_task"), t3("tool_search"), t3("task_status")]);
together([t3("preview_open"), t3("preview_act", { input: { action: "click" } }), t3("device_open"), t3("device_list")]);
together([t3("link_pull_request"), t3("unlink_pull_request"), t3("watch_pull_request")]);
together([t3("tool_search"), t3("delegate_task", { output: { taskId: "a" } }), t3("send_to_user"), t3("pull_request_read")]);
together([t3("pull_request_read"), t3("pull_request_read", { output: { isError: true } })]);
together([t3("t3_queue", { input: { action: "list" } }), t3("t3_queue", { input: { action: "cancel" } })]);
together([t3("pull_request_list", { input: { query: "x" } }), t3("pull_request_list")]);

// ---- tools of other servers ----

const from = (server, name = server, kind = "integration") => ({ key: `mcp:${server}`, name, kind });
const HARBOUR = from("harbour", "Harbour");
const TIDES = from("tides");
const BUOYS = from("buoys");
const tide = (more = {}) => ({
  name: "mcp__harbour__schedule_task", title: "schedule task", toolSource: HARBOUR, ...more,
});
const OTHERS = [
  tide(), tide({ status: "running" }), tide({ status: "failed" }), tide({ status: "cancelled" }),
  tide({ title: "Tide table completed" }), tide({ title: null }), tide({ toolSource: undefined }),
  tide({ toolSource: undefined, title: null }), { name: "harbour.tides", title: "Tides", toolSource: HARBOUR },
  { name: "mcp__tides__read_file", title: "read file", toolSource: TIDES, input: { path: "a.rs" } },
  { name: "mcp__tides__grep", title: "grep", toolSource: TIDES, input: { pattern: "x" } },
];
const others = OTHERS.map((given) => ({ ...given, want: displayLabel(entry(given), "/w", undefined) }));
const before = grouped.length;
const tides = { name: "mcp__tides__high", title: "high", toolSource: TIDES };
const buoys = { name: "mcp__buoys__list", title: "list", toolSource: BUOYS };
together([tide(), tide()]);
together([tide(), tides]);
together([tide(), tides, buoys]);
together([tide(), tide({ toolSource: from("harbour", "Harbour 2") })]);
together([tide({ status: "failed" }), t3("schedule_task"), t3("tool_search")]);
together([tide(), t3("schedule_task"), t3("t3_thread_read")]);
together([tide(), t3("link_pull_request")]);
together([tide(), tides, t3("schedule_task"), t3("delegate_task"), t3("t3_thread_read")]);
together([tide({ toolSource: from("desk", "Desk", "computer") }), tides]);
const otherGroups = grouped.splice(before);

// ---- the row of a delegation beside the card of its child ----

const child = (id, run = "r", origin = "app_owned") => ({ agent: { id, run, origin } });
const delegated = (taskId, more = {}) =>
  t3("delegate_task", { output: taskId === undefined ? {} : { taskId }, ...more });
const DELEGATIONS = [
  [delegated("a"), child("a")], [child("a"), delegated("a")], [delegated("a", { status: "running" }), child("a")],
  [delegated("a", { status: "pending" }), child("a")], [delegated("a", { status: "failed" }), child("a")],
  [delegated("a", { status: "cancelled" }), child("a")], [delegated("a")], [delegated("a"), child("b")],
  [delegated("a", { run: "other" }), child("a")], [delegated("a"), child("a", "r", "provider_native")],
  [delegated(undefined), child("a")], [delegated("a", { output: { taskId: "a", isError: true } }), child("a")],
  [delegated("a", { name: "t3-code.delegate_task" }), delegated("b"), child("a"), t3("task_status", { output: { taskId: "a" } })],
  [{ name: "mcp__other__delegate_task", output: { taskId: "a" } }, child("a")],
];
const delegations = DELEGATIONS.map((given) => {
  const entries = given.map((one, at) => one.agent
    ? { kind: "event", at, projectedItem: { item: { type: "subagent", origin: one.agent.origin, runId: one.agent.run, subagentId: one.agent.id } } }
    : { kind: "work", at, entry: entry(one) });
  const kept = withoutDelegationRows(entries).map((one) => one.at);
  return { given, hidden: given.map((_, at) => at).filter((at) => !kept.includes(at)) };
});

writeFileSync(here("expected/tool_sentences.json"),
  `${lines({ rows, groups: grouped, others, otherGroups, delegations })}\n`);
console.log(`${TOOLS.length} tools, ${actions.length} actions, ${rows.length} rows, ${grouped.length} groups`);
console.log(others.map((one) => one.want), otherGroups.map((one) => one.want), delegations.map((one) => one.hidden.join()));

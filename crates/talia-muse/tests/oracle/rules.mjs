// Writes tests/fixtures/rules.json: what upstream's own functions answer to
// these inputs.
import { writeFileSync } from "node:fs";
import { muse } from "./upstream.mjs";

const catalog = await muse("modelCatalog.ts");
const presentation = await muse("itemPresentation.ts");
const protocol = await muse("protocol.ts");
const limits = await muse("usageLimits.ts");
const { parseMuseVersion } = await muse("maintenance.ts");

const efforts = [
  {},
  { variants: ["low", "medium", "high"], defaultReasoningEffort: "medium" },
  { variants: ["none", "minimal", "xhigh", "max", "ultra"], defaultReasoningEffort: "absent" },
  { variants: ["turbo"] },
  { variants: [] },
  { variants: "unknown", defaultReasoningEffort: "low" },
  {
    variants: ["low", "high"],
    reasoningEffortVariants: [{ tier: "high", description: "Longest" }, { tier: "low", description: "" }],
  },
];
const capabilities = efforts.map((effort) => ({ input: effort, output: catalog.museModelCapabilities(effort) }));
const selected = [undefined, "low", "high", " high ", "ultra", "nothing", ""];
const effort = capabilities.flatMap(({ output }) =>
  selected.map((value) => ({
    input: [output, value ?? null],
    output: catalog.resolveMuseReasoningEffort(output, value) ?? null,
  })),
);

const items = [];
const statuses = ["inProgress", "completed", "failed", "cancelled", "odd"];
const outcomes = [undefined, "", "compacted", "failed"];
for (const status of statuses) {
  for (const outcome of outcomes) {
    items.push({ itemId: "a", kind: "compaction", revision: 1, status, ...(outcome === undefined ? {} : { outcome }) });
    items.push({ itemId: "a", kind: "toolCall", revision: 1, status, ...(outcome === undefined ? {} : { outcome }) });
  }
}
const call = (fields) => ({ itemId: "a", kind: "toolCall", revision: 1, status: "completed", ...fields });
items.push(
  call({ tool: "shell", args: '{"command":"ls","description":" list "}', visibleOutput: "a\nb", exitCode: 0 }),
  call({ tool: "Bash", args: '{"cmd":"ls","description":"  "}' }),
  call({ tool: "exec_command", args: "{half", commandText: "ls -a" }),
  call({ tool: "exec_command", args: "not json" }),
  { itemId: "a", kind: "userShell", revision: 1, status: "failed", commandText: "false", exitCode: 1 },
  call({ tool: "shell", status: "failed", failureReason: "no such thing", visibleOutput: "out" }),
  call({ tool: "edit_file", args: '{"file_path":" a.txt ","old_string":"1","new_string":"2"}' }),
  call({ tool: "write", args: '{"path":"a","content":"c"}' }),
  call({ tool: "apply_patch", args: '{"filePath":"a","patch":"@@"}' }),
  call({ tool: "edit_file", args: '{"file_path":"  "}', text: "t" }),
  call({ tool: "web_search", args: '{"query":" parity "}', visibleOutput: '{"results":[{"url":" https://e.com ","title":"T","snippet":"S"},{"url":""}]}' }),
  call({ tool: "web_search", args: '{"query":"q"}', visibleOutput: '{"results":[{"url":1}]}' }),
  call({ tool: "web_fetch", args: '{"url":"https://user:pw@e.com:8443/p?x=1#f","urls":["http://E.com/A?b","ftp://x/y","nonsense",2]}', visibleOutput: "page" }),
  call({ tool: "web_search", args: '{"query":"q"}', status: "failed" }),
  call({ tool: "browse", args: "[]" }),
  call({ tool: "lookup", args: '{"b":1,"a":[true,null]}', result: { summary: "sum", text: "long" } }),
  call({ tool: "lookup", args: "plain", summary: ["a", "b"] }),
  call({ finalSummary: "final" }),
  call({ tool: "lookup", fallbackText: "fall", objective: "obj" }),
  call({ tool: "lookup", status: "cancelled" }),
  { itemId: "a", kind: "subagent", revision: 1, status: "inProgress", objective: "Look", role: "explorer" },
  { itemId: "a", kind: "subagent", revision: 1, status: "completed", role: "explorer" },
  { itemId: "a", kind: "subagent", revision: 1, status: "completed", objective: "" },
  { itemId: "a", kind: "workflow", revision: 1, status: "completed", entryId: "audit" },
  { itemId: "a", kind: "workflow", revision: 1, status: "odd" },
);
const tools = items.map((item) => {
  const status = presentation.museItemStatus(item);
  return {
    input: item,
    output: {
      status,
      command: Boolean(presentation.isMuseCommand(item)),
      presentation: presentation.museToolPresentation(item, status),
    },
  };
});

const choice = (choiceId, decision, scope) => ({ choiceId, label: `${choiceId} label`, decision, scope });
const choiceSets = [
  [],
  [choice("a", "approved", "once"), choice("b", "approvedForSession", "session"), choice("c", "abort", "once")],
  [choice("a", "approvedPolicyAmendment", "session"), choice("b", "approved", "session"), choice("c", "denied", "once")],
  [choice("a", "approvedPolicyAmendment", "localPersistent"), choice("b", "approved", "localPersistent"), choice("c", "approved", "once")],
  [choice("a", "approvedPolicyAmendment", "elsewhere"), choice("b", "deniedPolicyAmendment", "session"), choice("c", "other", "once")],
  [choice("a", "denied", "session"), choice("b", "deniedPolicyAmendment", "once")],
];
const approvals = choiceSets.map((availableChoices) => ({
  input: availableChoices,
  output: {
    choices: [...protocol.museApprovalChoices({ availableChoices })].map(([decision, it]) => [decision, it.choiceId]),
    options: protocol.museApprovalOptions({ availableChoices }),
  },
}));

const versions = [
  "muse 1.4.4-R2",
  "1.4.4-R2.1",
  "muse version 2.0.1 (build 7)",
  "v1.2.3",
  "1.2",
  "",
  "x1.2.3-R4",
  "one 1.2.3 then 4.5.6-R7",
].map((input) => ({ input, output: parseMuseVersion(input) }));

const NOW = Date.parse("2026-01-01T00:00:00Z");
const usage = (window, weekly, windowAt = NOW + 1000, weeklyAt = NOW + 5000) => ({
  observedAtMs: NOW,
  tier: "pro",
  window: { usedPercent: window, windowDurationMins: 300, resetsAtMs: windowAt },
  weekly: { usedPercent: weekly, resetsAtMs: weeklyAt },
});
const messages = [
  undefined,
  "429 quota",
  "429: Usage Limit reached",
  "4290 quota",
  "quota",
  "HTTP 429 too many requests",
  "429 quota, resets at 2027-02-03T04:05:06Z",
  "quota 429. Resets At 2027-02-03T04:05:06.5+02:00.",
  "429 quota resets at 2020-01-01T00:00:00Z",
  "429 quota resets at 2027-13-99T04:05:06Z",
];
const resets = [];
for (const read of [undefined, usage(100, 100), usage(101, 50), usage(99, 100), usage(100, 100, NOW - 1, NOW)]) {
  for (const message of messages) {
    for (const quota of [undefined, NOW + 3000, NOW - 3000]) {
      resets.push({
        input: [read ?? null, NOW, quota ?? null, message ?? null],
        output: limits.museUsageLimitResetAt(read, NOW, {
          ...(quota === undefined ? {} : { quota: { resetsAtMs: quota } }),
          message,
        }),
      });
    }
  }
}
const refusals = messages.map((input) => ({ input: input ?? null, output: limits.isMuseUsageLimitFailure(input) }));

const reports = [
  usage(42.5, 7),
  { ...usage(101, 100), tier: "  max  " },
  { ...usage(0, 250.75, NOW + 1.5), tier: " " },
].map((input) => ({ input, output: limits.museUsageToLimits(input) }));

writeFileSync(
  new URL("../fixtures/rules.json", import.meta.url),
  `${JSON.stringify({ capabilities, effort, tools, approvals, versions, resets, refusals, reports }, null, 1)}\n`,
);

// Writes expected/idle-compaction.json: what the web app's own code says about compacting an idle
// thread, for made-up settings, conversations and messages. Needs `. scripts/upstream-env.sh`, then
// `node idle-compaction.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], { encoding: "utf8" });
const part = (path, from, to) => {
  const text = read(path);
  const start = text.indexOf(from);
  const end = text.indexOf(to, start + from.length);
  if (start < 0 || end < 0) throw new Error(`${from} is not in ${path}`);
  return text.slice(start, end);
};

// Settings, and what each says for the provider "claude".
const own = (idleCompaction) => ({ providerInstances: { claude: { config: { idleCompaction } } } });
const SETTINGS = [
  {},
  { idleCompaction: "off" },
  { idleCompaction: "beforeCacheExpires", compactIdleThreads: true },
  { compactIdleThreads: true },
  { compactIdleThreads: false },
  { compactIdleThreads: "off" },
  { compactIdleThreads: "onReturn" },
  { idleCompaction: "onReturn", ...own("off") },
  { idleCompaction: "off", ...own("default") },
  { idleCompaction: "off", ...own("beforeCacheExpires") },
  { compactIdleThreads: false, ...own("onReturn") },
];

// Conversations, in the shape the server sends.
const at = (minute) => `2026-12-21T10:${String(minute).padStart(2, "0")}:00.000Z`;
const run = (id, status, more = {}) => ({
  id, ordinal: Number(id.slice(1)), status, startedAt: at(0),
  modelSelection: { instanceId: "claude", model: "opus" }, contextHandoffId: null, ...more,
});
const turn = (id, usedTokens, minute, more = {}) => ({
  id, providerThreadId: "p", runAttemptId: "a1", ordinal: 1,
  ...(usedTokens === null ? {} : { tokenUsage: { usedTokens, updatedAt: at(minute) } }),
  ...more,
});
const ttl = (usedTokens, minute, promptCacheTtlMs) => ({
  id: "t-ttl", providerThreadId: "p", runAttemptId: "a1", ordinal: 1,
  tokenUsage: { usedTokens, updatedAt: at(minute), promptCacheTtlMs },
});
const agent = (more = {}) => ({ id: "p", updatedAt: at(3), ...more });
const compaction = (id, afterTokenCount, minute, more = {}) => ({
  id, type: "compaction", runId: "r1", nodeId: "n", ordinal: 5, status: "completed",
  ...(afterTokenCount === null ? {} : { afterTokenCount }),
  completedAt: at(minute), updatedAt: at(minute), providerThreadId: "p", ...more,
});
const question = "This session is 2h 5m old and uses 212,345 tokens. Compact it before continuing?";
const answered = (answers, more = {}) => ({
  id: "q", kind: "user_input", status: "resolved", responseCapability: { type: "none" }, answers, ...more,
});
const thread = (more = {}) => ({
  id: "t", activeProviderThreadId: "p", modelSelection: { instanceId: "claude", model: "opus" }, ...more,
});
const projection = (more = {}) => ({
  thread: thread(), runs: [run("r1", "completed")], attempts: [{ id: "a1", runId: "r1" }],
  providerThreads: [agent()], providerTurns: [turn("u1", 300_000, 5)], runtimeRequests: [],
  contextTransfers: [], turnItems: [], ...more,
});
const forkOf = (more = {}) =>
  projection({
    thread: thread({ activeProviderThreadId: null, forkedFrom: { type: "run", threadId: "s", runId: "rs" } }),
    runs: [], attempts: [], providerThreads: [], providerTurns: [],
    contextTransfers: [
      {
        id: "x", type: "fork", sourceThreadId: "s", targetThreadId: "t", status: "pending",
        sourceProviderInstanceId: "claude", sourcePoint: { runId: "rs" },
        sourceTokenUsage: { usedTokens: 250_000, updatedAt: at(2) }, ...more,
      },
    ],
  });
const PROJECTIONS = {
  plain: projection(),
  small: projection({ providerTurns: [turn("u1", 199_999, 5)] }),
  least: projection({ providerTurns: [turn("u1", 200_000, 5)] }),
  says_how_long: projection({ providerTurns: [ttl(300_000, 5, 300_000)] }),
  newest_report: projection({ providerTurns: [turn("u1", 300_000, 9), turn("u2", 210_000, 5)] }),
  other_agent: projection({ providerTurns: [turn("u1", 300_000, 5), turn("u2", 900_000, 9, { providerThreadId: "old" })] }),
  rewound: projection({
    runs: [run("r1", "completed"), run("r2", "rolled_back")],
    attempts: [{ id: "a1", runId: "r1" }, { id: "a2", runId: "r2" }],
    providerTurns: [turn("u1", 300_000, 5), turn("u2", 900_000, 9, { runAttemptId: "a2" })],
  }),
  compacted_since: projection({ turnItems: [compaction("c", 40_000, 8)] }),
  compacted_before: projection({ turnItems: [compaction("c", 40_000, 4)] }),
  compacted_to_much: projection({ providerTurns: [ttl(900_000, 5, 300_000)], turnItems: [compaction("c", 260_000, 8)] }),
  compacted_without_size: projection({ turnItems: [compaction("c", null, 8)] }),
  compacted_elsewhere: projection({ turnItems: [compaction("c", 40_000, 8, { providerThreadId: "old" })] }),
  agent_says: projection({
    providerTurns: [], providerThreads: [agent({ contextUsage: { usedTokens: 230_000 } })],
  }),
  agent_then_compacted: projection({
    providerTurns: [], providerThreads: [agent({ contextUsage: { usedTokens: 230_000 } })],
    turnItems: [compaction("c", 20_000, 8)],
  }),
  nothing: projection({ providerTurns: [] }),
  forked: forkOf(),
  forked_and_done: forkOf({ status: "completed", resolution: { strategy: "native_fork" } }),
  forked_by_handoff: forkOf({ status: "completed", resolution: { strategy: "handoff" } }),
  forked_to_another_provider: forkOf({ sourceProviderInstanceId: "codex" }),
  never_again: projection({ runtimeRequests: [answered({ [question]: "Don't ask again" })] }),
  compacted_then: projection({ runtimeRequests: [answered({ [question]: "Compact and continue" })] }),
  other_question: projection({ runtimeRequests: [answered({ "Compact it?": "Don't ask again" })] }),
  held: projection({ runs: [run("r1", "completed"), run("r2", "queued", { startedAt: null, queueHeld: true })] }),
  starting_elsewhere: projection({
    runs: [run("r1", "completed"), run("r2", "starting", {
      startedAt: null, contextHandoffId: "h", modelSelection: { instanceId: "codex", model: "gpt" },
    })],
  }),
};

// The providers one can go to from "claude", which ran the last turn.
const provider = (instanceId, driver, groupKey) => ({
  instanceId, driver, ...(groupKey === undefined ? {} : { continuation: { groupKey } }),
});
const PROVIDERS = [
  provider("claude", "claudeAgent", "home"),
  provider("claude_work", "claudeAgent", "home"),
  provider("claude_other", "claudeAgent", "elsewhere"),
  provider("claude_alone", "claudeAgent"),
  provider("codex", "codex", "home"),
];
const CHOSEN = ["claude", "claude_work", "claude_other", "claude_alone", "codex", "gone"];

const message = (text, more = {}) => ({ role: "user", text, ...more });
const MESSAGES = [
  message("/compact", { idleCompaction: "onReturn" }),
  message(" /Compact ", { idleCompaction: "beforeCacheExpires" }),
  message("/compact"),
  message("/compact", { createdBy: "agent", creationSource: "server" }),
  message("/compact", { createdBy: "user", creationSource: "web" }),
  message("/compact now", { idleCompaction: "onReturn" }),
  message("/compact", { idleCompaction: "onReturn", attachments: [{ id: "a" }] }),
];
const TYPED = ["", "hello", "/compact", "/Compact", "/compact keep the plan", "/compact\nand more", "/compacted", " /compact", "compact"];
const QUESTIONS = [
  question,
  "This session is 5m old and uses 212 tokens. Compact it before continuing?",
  "This session is 120m old and uses 1,212,345 tokens. Compact it before continuing?",
  "This session is 2h old and uses 212,345 tokens. Compact it before continuing?",
  "This session is 5m old and uses 212345 tokens. Compact it before continuing?",
  "This session is 5m old and uses 212,345 tokens. Compact it before continuing? ",
];

const dir = mkdtempSync(join(tmpdir(), "idle-compaction-"));
try {
  const put = (name, text) => writeFileSync(join(dir, name), text);
  put("claudeCompaction.ts", read("packages/shared/src/claudeCompaction.ts"));
  const context = "packages/client-runtime/src/state/contextWindow.ts";
  put(
    "context.ts",
    `import {
  CLAUDE_RESUME_COMPACTION_NEVER_ANSWER,
  COMPACTION_SUGGESTION_MIN_TOKENS,
  isClaudeResumeCompactionQuestion,
} from "./claudeCompaction.ts";
const DateTime = { formatIso: (text) => text };
` + part(context, "// Fallback TTL", "export function shouldOfferResumeCompaction"),
  );
  put("handoff.ts", part("packages/client-runtime/src/handoff.ts", "export function resolvePendingHandoff", "export function resolveHandoffEndpoints"));
  const settings = "packages/contracts/src/settings.ts";
  put(
    "settings.ts",
    // The provider's own settings are read by a schema; only this field of it matters here.
    `const Option = { map: (value, f) => f(value), getOrElse: (value, f) => value ?? f() };
const decodeClaudeSettings = (config) => ({ pipe: (map, orElse) => config.idleCompaction ?? "default" });
` +
      part(settings, "type IdleCompactionSettings", "export const ServerSettingsOperation")
        .replace(/const override = decodeClaudeSettings[\s\S]*?\n  \);\n/, 'const override = instance?.config?.idleCompaction ?? "default";\n'),
  );
  const contracts = "packages/contracts/src/orchestrationV2.ts";
  put(
    "messages.ts",
    'const IDLE_COMPACTION_TEXT = "/compact";\n' +
      part(contracts, "export function isCompactionCommandMessage", "const LEADING_COMMAND") +
      part(contracts, "export function idleCompactionOf", "export const OrchestrationV2RunStatus"),
  );

  const web = {
    ...(await import(join(dir, "claudeCompaction.ts"))),
    ...(await import(join(dir, "context.ts"))),
    ...(await import(join(dir, "handoff.ts"))),
    ...(await import(join(dir, "settings.ts"))),
    ...(await import(join(dir, "messages.ts"))),
  };

  const offer = (given) => {
    const visible = given.turnItems.map((item) => ({ item }));
    const providerThread = given.providerThreads.find((one) => one.id === given.thread.activeProviderThreadId);
    const live = web.latestProviderTurnTokenUsage(web.keptProviderTurns(given), given, providerThread);
    const window = web.deriveLatestContextWindowSnapshot(visible, live, providerThread);
    const dismissed = web.hasDismissedResumeCompaction(
      given.runtimeRequests
        .filter((request) => request.kind === "user_input" && request.status === "resolved")
        .map((request) => ({ kind: "user-input.resolved", payload: { answers: request.answers } })),
    );
    return {
      usage: window && {
        used: window.usedTokens,
        since: window.updatedAt,
        ttl: live?.promptCacheTtlMs ?? null,
      },
      availableAt: window && web.resumeCompactionAvailableAtMs({
        provider: "claudeAgent",
        usedTokens: window.usedTokens,
        updatedAt: window.updatedAt,
        promptCacheTtlMs: live?.promptCacheTtlMs,
      }),
      dismissed,
      handsOver: CHOSEN.map((instanceId) => [
        instanceId,
        web.resolvePendingHandoff({ runs: given.runs, visibleTurnItems: [{ item: { type: "assistant_message" } }] },
          { instanceId }, PROVIDERS) !== null,
      ]),
    };
  };

  const expected = {
    settings: SETTINGS.map((given) => {
      const all = { providerInstances: {}, ...given };
      return {
        settings: given,
        global: web.globalIdleCompaction(all),
        claude: web.resolveIdleCompaction(all, "claude"),
        reads: web.readsIdleCompactionModes(all),
        patches: ["onReturn", "beforeCacheExpires", "off"].map((mode) => web.idleCompactionPatch(all, mode)),
      };
    }),
    providers: PROVIDERS,
    conversations: Object.entries(PROJECTIONS).map(([name, given]) => ({ name, projection: given, ...offer(given) })),
    messages: MESSAGES.map((given) => ({ message: given, reason: web.idleCompactionOf(given) ?? null })),
    typed: TYPED.map((text) => [text, web.COMPACT_COMMAND_PATTERN.test(text)]),
    questions: QUESTIONS.map((text) => [text, web.isClaudeResumeCompactionQuestion(text)]),
  };
  mkdirSync(new URL("expected", import.meta.url), { recursive: true });
  writeFileSync(new URL("expected/idle-compaction.json", import.meta.url), `${JSON.stringify(expected, null, 1)}\n`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}

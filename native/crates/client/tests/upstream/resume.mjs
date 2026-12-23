// Writes expected/resume.json: whether the web app offers "Resume thread" on made-up threads, and
// for which run (`deriveResumableRunId` and `canResumeThread`, run from upstream's own code). The
// cases are those of upstream's `threadExecution.test.ts` and the ways a run stops short. Needs
// `. scripts/upstream-env.sh`, then `node resume.mjs`.
import { mkdirSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";

const upstream = process.env.TALIA_UPSTREAM;
const esbuildAt = readdirSync(join(upstream, "node_modules/.pnpm")).find((name) => name.startsWith("esbuild@"));
const esbuild = createRequire(import.meta.url)(join(upstream, "node_modules/.pnpm", esbuildAt, "node_modules/esbuild"));

const at = (seconds) => new Date(Date.UTC(2026, 11, 21, 9, 0, 0) + seconds * 1000).toISOString();

// --- the made-up threads -------------------------------------------------------------------------

const run = (id, ordinal, status, more = {}) => ({
  id,
  ordinal,
  status,
  rootNodeId: `root-${id}`,
  providerInstanceId: "claude",
  providerThreadId: null,
  userMessageId: null,
  requestedAt: at(ordinal * 100),
  startedAt: status === "queued" ? null : at(ordinal * 100),
  completedAt: ["completed", "failed", "interrupted", "cancelled"].includes(status) ? at(ordinal * 100 + 50) : null,
  ...more,
});
const failure = (run, classOf, code) => ({
  id: `error-${run}`,
  threadId: "t",
  type: "error",
  runId: run,
  nodeId: `root-${run}`,
  parentItemId: null,
  ordinal: 5,
  status: "failed",
  title: null,
  startedAt: at(140),
  completedAt: at(140),
  updatedAt: at(140),
  failure: { class: classOf, message: "It failed.", code, retryable: null },
});
const attempt = (id, runId, attemptOrdinal, reason = "initial") => ({
  id,
  runId,
  attemptOrdinal,
  reason,
  rootNodeId: `root-${runId}`,
  status: "completed",
  startedAt: at(1),
  completedAt: at(2),
});
const turn = (runAttemptId, more = {}) => ({ id: `turn-${runAttemptId}`, runAttemptId, ...more });
const session = (supportsNativeResume, providerInstanceId = "claude", id = "session") => ({
  id,
  providerInstanceId,
  lastError: null,
  capabilities: { turns: supportsNativeResume === undefined ? {} : { supportsNativeResume } },
});
const agent = { id: "agent", providerSessionId: "session" };
const onAgent = { providerThreadId: "agent" };
const delivered = { attempts: [attempt("a1", "r1", 1)], providerTurns: [turn("a1")] };
const stopped = { runs: [run("r1", 1, "interrupted", onAgent)], providerThreads: [agent], ...delivered };
const request = (status) => ({ id: `q-${status}`, status });
const held = run("r2", 2, "queued", { queueHeld: true });
const waits = (ordinal) => run(`r${ordinal}`, ordinal, "queued", { queueHeld: true });
const cut = run("r1", 1, "cancelled");
const goesOn = (ordinal, status) =>
  run(`r${ordinal}`, ordinal, status, { restartContinuationOfRunId: "r1" });

const CASES = [
  { name: "interrupted", runs: [run("r1", 1, "interrupted")] },
  { name: "completed", runs: [run("r1", 1, "completed")] },
  { name: "running", runs: [run("r1", 1, "running")] },
  { name: "no runs" },
  { name: "delivered, no native resume", ...stopped, providerSessions: [session(false)] },
  { name: "not delivered, no native resume", ...stopped, providerTurns: [], providerSessions: [session(false)] },
  {
    name: "dropped prompt, no native resume",
    ...stopped,
    providerTurns: [turn("a1", { promptDropped: true })],
    providerSessions: [session(false)],
  },
  { name: "native resume", ...stopped, providerSessions: [session(true)] },
  { name: "a session from an older server", ...stopped, providerSessions: [session(undefined)] },
  {
    name: "the instance's last session, no native resume",
    runs: [run("r1", 1, "interrupted")],
    ...delivered,
    providerSessions: [session(true, "claude", "old"), session(false, "claude", "new")],
  },
  {
    name: "another instance's session",
    runs: [run("r1", 1, "interrupted")],
    ...delivered,
    providerSessions: [session(false, "codex")],
  },
  {
    name: "a steering message that was not delivered",
    ...stopped,
    attempts: [attempt("a1", "r1", 1), attempt("a2", "r1", 2, "steering_restart")],
    providerSessions: [session(false)],
  },
  {
    name: "a continuation of a run that was not delivered",
    runs: [
      run("r1", 1, "interrupted", onAgent),
      run("r2", 2, "interrupted", { ...onAgent, manualContinuationOfRunId: "r1" }),
    ],
    providerThreads: [agent],
    providerSessions: [session(false)],
  },
  {
    name: "a continuation of a run that was delivered",
    runs: [
      run("r1", 1, "interrupted", onAgent),
      run("r2", 2, "interrupted", { ...onAgent, manualContinuationOfRunId: "r1" }),
    ],
    providerThreads: [agent],
    providerSessions: [session(false)],
    ...delivered,
  },
  { name: "usage limit", runs: [run("r1", 1, "failed")], turnItems: [failure("r1", "usage_limit", "usageLimitExceeded")] },
  {
    name: "missing workspace",
    runs: [run("r1", 1, "failed")],
    turnItems: [failure("r1", "provider_error", "t3_workspace_missing")],
  },
  { name: "another failure", runs: [run("r1", 1, "failed")], turnItems: [failure("r1", "provider_error", null)] },
  { name: "a request that waits", runs: [run("r1", 1, "interrupted")], runtimeRequests: [request("pending")] },
  { name: "a request that was resolved", runs: [run("r1", 1, "interrupted")], runtimeRequests: [request("resolved")] },
  { name: "a held queue", runs: [run("r1", 1, "interrupted"), held] },
  { name: "a held queue after a finished run", runs: [run("r1", 1, "completed"), held] },
  {
    name: "a held queue after a finished run, a request waits",
    runs: [run("r1", 1, "completed"), held],
    runtimeRequests: [request("pending")],
  },
  {
    name: "a held queue after a stopped run, a request waits",
    runs: [run("r1", 1, "interrupted"), held],
    runtimeRequests: [request("pending")],
  },
  { name: "a queue that is not held", runs: [run("r1", 1, "completed"), run("r2", 2, "queued")] },
  // A server that ends during a turn cancels its run, holds what is queued and starts a run that
  // goes on with the cut one (`ProviderRuntimeRecoveryService`).
  { name: "restarted, one waits, the turn goes on", runs: [cut, waits(2), goesOn(3, "running")] },
  { name: "restarted, one waits, the turn is over", runs: [cut, waits(2), goesOn(3, "completed")] },
  {
    name: "restarted, two wait, the turn is over",
    runs: [cut, waits(2), waits(3), goesOn(4, "completed")],
  },
  {
    name: "restarted, two wait, the turn was stopped then",
    runs: [cut, waits(2), waits(3), goesOn(4, "interrupted")],
  },
  { name: "restarted, two wait, no run goes on", runs: [cut, waits(2), waits(3)] },
  { name: "restarted, nothing waits", runs: [cut, goesOn(2, "completed")] },
];

// --- upstream's answers --------------------------------------------------------------------------

const dir = mkdtempSync(join(tmpdir(), "resume-"));
try {
  const state = join(upstream, "packages/client-runtime/src/state");
  const out = join(dir, "bundle.mjs");
  await esbuild.build({
    stdin: {
      contents:
        `export { canResumeThread, deriveResumableRunId, deriveThreadStructureRuntime } from "./threadExecution.ts";\n` +
        `export * as DateTime from "effect/DateTime";\n`,
      resolveDir: state,
      loader: "ts",
    },
    bundle: true,
    platform: "node",
    format: "esm",
    outfile: out,
    logLevel: "error",
  });
  const web = await import(out);
  // Times as upstream's code takes them.
  const dated = (value, key = "") => {
    if (typeof value === "string" && key.endsWith("At")) return web.DateTime.makeUnsafe(value);
    if (Array.isArray(value)) return value.map((one) => dated(one));
    if (value === null || typeof value !== "object") return value;
    return Object.fromEntries(Object.entries(value).map(([name, one]) => [name, dated(one, name)]));
  };
  const cases = CASES.map(({ name, ...given }) => {
    const projection = {
      runs: [],
      turnItems: [],
      attempts: [],
      providerTurns: [],
      providerThreads: [],
      providerSessions: [],
      runtimeRequests: [],
      ...given,
    };
    const read = dated({ thread: { providerInstanceId: "claude", activeProviderThreadId: null, pullRequests: [] }, ...projection });
    const resumable = web.deriveResumableRunId(read, web.deriveThreadStructureRuntime(read));
    const queueHeld = read.runs.some((one) => one.status === "queued" && one.queueHeld === true);
    const can = web.canResumeThread(read, resumable, queueHeld);
    return { name, projection, resume: can ? { run: resumable, held: queueHeld } : null };
  });
  mkdirSync("expected", { recursive: true });
  writeFileSync("expected/resume.json", `${JSON.stringify(cases, null, 1)}\n`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}

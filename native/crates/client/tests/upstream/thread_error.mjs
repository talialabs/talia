// Writes expected/thread_error.json: which row of the conversation a thread's error came from in
// the redesigned web app, for made-up threads, run from its own code (`deriveThreadStructureRuntime`
// and `threadErrorHasTimelineRow`). Needs `. scripts/upstream-env.sh`, a checkout of that app that
// has the commit below (`TALIA_REDESIGN`, `~/code/refurnish` without), then `node thread_error.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, readdirSync, symlinkSync, writeFileSync, existsSync, mkdtempSync, rmSync } from "node:fs";
import { createRequire } from "node:module";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";

const COMMIT = "121103fdb09f1065995f0f7fc9e53e7369c20656";
const app = process.env.TALIA_REDESIGN ?? join(homedir(), "code/refurnish");
const upstream = process.env.TALIA_UPSTREAM;
const esbuildAt = readdirSync(join(upstream, "node_modules/.pnpm")).find((name) => name.startsWith("esbuild@"));
const esbuild = createRequire(import.meta.url)(
  join(upstream, "node_modules/.pnpm", esbuildAt, "node_modules/esbuild"),
);
const git = (...args) => execFileSync("git", ["-C", app, ...args], { maxBuffer: 1 << 29 });

// --- the made-up threads -------------------------------------------------------------------------

const at = (seconds) => new Date(Date.UTC(2026, 11, 21, 9, 0, 0) + seconds * 1000).toISOString();
const run = (id, ordinal, status, rest = {}) => ({
  id,
  ordinal,
  status,
  rootNodeId: `root:${id}`,
  userMessageId: null,
  requestedAt: at(ordinal * 100),
  startedAt: at(ordinal * 100),
  completedAt: ["completed", "failed", "interrupted", "cancelled"].includes(status) ? at(ordinal * 100 + 40) : null,
  ...rest,
});
const error = (id, runId, second, message, rest = {}) => ({
  id,
  type: "error",
  threadId: "t",
  runId,
  nodeId: `root:${runId}`,
  ordinal: second,
  status: "failed",
  title: null,
  parentItemId: null,
  startedAt: at(second),
  completedAt: at(second),
  updatedAt: at(second),
  failure: { class: "provider", message },
  ...rest,
});

const SAID = "stream disconnected before completion";
const OTHER = "the sandbox could not be started";
const JSON_ERROR = '{"error":{"message":"Overloaded"}}';

const CASES = [
  { name: "the failed run's own row", runs: [run("r1", 1, "failed")], items: [error("e1", "r1", 5, SAID)], session: null },
  { name: "the session says the same words", runs: [run("r1", 1, "failed")], items: [error("e1", "r1", 5, SAID)], session: SAID },
  { name: "the session says other words", runs: [run("r1", 1, "failed")], items: [error("e1", "r1", 5, SAID)], session: OTHER },
  { name: "words that differ by one letter", runs: [run("r1", 1, "failed")], items: [error("e1", "r1", 5, SAID)], session: `${SAID}.` },
  { name: "JSON is compared as it came", runs: [run("r1", 1, "failed")], items: [error("e1", "r1", 5, JSON_ERROR)], session: "Overloaded" },
  {
    name: "the latest error of the run",
    runs: [run("r1", 1, "failed")],
    items: [error("e1", "r1", 5, OTHER), error("e2", "r1", 9, SAID)],
    session: null,
  },
  {
    name: "an earlier error of the run does not count",
    runs: [run("r1", 1, "failed")],
    items: [error("e1", "r1", 5, OTHER), error("e2", "r1", 9, SAID)],
    session: OTHER,
  },
  {
    name: "a retry that is over is no failed row",
    runs: [run("r1", 1, "failed")],
    items: [error("e1", "r1", 5, SAID, { status: "completed" })],
    session: SAID,
  },
  { name: "a failed run without an error row", runs: [run("r1", 1, "failed")], items: [], session: SAID },
  {
    name: "the same words of an older turn do not count",
    runs: [run("r1", 1, "failed"), run("r2", 2, "failed")],
    items: [error("e1", "r1", 105, SAID)],
    session: SAID,
  },
  {
    name: "the session's error of the run that ended last",
    runs: [run("r1", 1, "failed"), run("r2", 2, "running")],
    items: [error("e1", "r1", 105, SAID)],
    session: SAID,
  },
  {
    name: "a later completed run ended since",
    runs: [run("r1", 1, "failed"), run("r2", 2, "completed")],
    items: [error("e1", "r1", 105, SAID)],
    session: SAID,
  },
  {
    name: "a held message does not end the failed run's turn",
    runs: [run("r1", 1, "failed"), run("r2", 2, "queued", { queueHeld: true, startedAt: null })],
    items: [error("e1", "r1", 105, SAID)],
    session: null,
  },
];

// --- run them ------------------------------------------------------------------------------------

const dir = mkdtempSync(join(tmpdir(), "redesign-"));
try {
  execFileSync("tar", ["-x", "-C", dir], { input: git("archive", COMMIT, "packages") });
  mkdirSync(join(dir, "node_modules/@t3tools"), { recursive: true });
  for (const name of readdirSync(join(dir, "packages"))) {
    symlinkSync(join(dir, "packages", name), join(dir, "node_modules/@t3tools", name));
    if (name === "client-runtime") symlinkSync(join(upstream, "apps/web/node_modules/gt-react"), join(dir, "node_modules/gt-react"));
    const installed = join(upstream, "packages", name, "node_modules");
    if (!existsSync(installed)) continue;
    mkdirSync(join(dir, "packages", name, "node_modules"), { recursive: true });
    for (const dependency of readdirSync(installed)) {
      if (dependency !== "@t3tools") symlinkSync(join(installed, dependency), join(dir, "packages", name, "node_modules", dependency));
    }
  }
  // The one rule of the view, cut out of its file: the rest of it needs a browser.
  const logic = git("show", `${COMMIT}:apps/web/src/components/ChatView.logic.ts`).toString();
  const rule = logic.match(/^export function threadErrorHasTimelineRow\([\s\S]*?^}$/m)[0];
  writeFileSync(join(dir, "packages/client-runtime/rule.ts"), rule);
  writeFileSync(
    join(dir, "packages/client-runtime/entry.ts"),
    `export { deriveThreadStructureRuntime } from "./src/state/threadExecution.ts";
     export { threadErrorHasTimelineRow } from "./rule.ts";
     export * as DateTime from "effect/DateTime";
     export { initializeGT } from "gt-react";`,
  );
  const out = join(dir, "packages/client-runtime/bundle.mjs");
  await esbuild.build({
    entryPoints: [join(dir, "packages/client-runtime/entry.ts")],
    bundle: true,
    format: "esm",
    platform: "node",
    outfile: out,
    banner: { js: 'import { createRequire } from "node:module"; const require = createRequire(import.meta.url);' },
    logLevel: "error",
  });
  const { deriveThreadStructureRuntime, threadErrorHasTimelineRow, DateTime, initializeGT } = await import(out);
  initializeGT({ defaultLocale: "en", locales: ["en"] });
  const time = (value) => (value == null ? null : DateTime.makeUnsafe(value));
  const timed = (one) =>
    Object.fromEntries(
      Object.entries(one).map(([key, value]) => [key, key.endsWith("At") && typeof value === "string" ? time(value) : value]),
    );

  const told = CASES.map(({ name, runs, items, session }) => {
    const projection = {
      thread: { id: "t", providerInstanceId: "p", activeProviderThreadId: null, pullRequests: [] },
      messages: [],
      plans: [],
      runs: runs.map(timed),
      attempts: [],
      nodes: [],
      providerThreads: [],
      providerTurns: [],
      providerSessions: session === null ? [] : [{ providerInstanceId: "p", driver: "codex", lastError: session }],
      turnItems: items.map(timed),
      visibleTurnItems: items.map((item) => ({ item: timed(item) })),
      runtimeRequests: [],
      checkpoints: [],
    };
    const runtime = deriveThreadStructureRuntime(projection);
    const shown = runtime?.lastError ?? null;
    const row =
      shown === null
        ? undefined
        : projection.visibleTurnItems.find(({ item }) =>
            threadErrorHasTimelineRow({ error: shown, source: runtime.lastErrorSource, rows: [{ item }] }),
          );
    return { name, runs, items, error: shown, row: row?.item.id ?? null };
  });
  writeFileSync(new URL("expected/thread_error.json", import.meta.url), `${JSON.stringify(told, null, 1)}\n`);
  console.log(told.map((one) => `${one.row ?? "-"}  ${one.error}  ${one.name}`).join("\n"));
} finally {
  rmSync(dir, { recursive: true, force: true });
}

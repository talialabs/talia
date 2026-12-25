// Writes expected/account.json and expected/hands-over.json: the account refurnish sends a message to for made-up accounts, of a
// thread that has begun (with `own`) and of one that has not: its own `deriveLockedProvider` and
// `resolveComposerProviderSelection`, with the order of `sortProviderInstanceEntries`. And of which
// threads the message field takes no lock, because another program can go on with them:
// `threadSupportsProviderHandoff`.
// Needs `. scripts/upstream-env.sh`, then `node account.mjs`.
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { read } from "./refurnish.mjs";

const logic = read("apps/web/src/components/ChatView.logic.ts");
const instances = read("apps/web/src/providerInstances.ts");
const started = read("apps/web/src/lib/chatThreadActions.ts");
const workflows = read("packages/client-runtime/src/state/threadWorkflows.ts");
const fn = (source, name) => {
  const found = source.match(new RegExp(`^(export )?function ${name}\\b[\\s\\S]*?\\n}\\n`, "m"));
  if (!found) throw new Error(`not in refurnish: ${name}`);
  return found[0].replace(/^export /, "");
};
const selectable = instances.match(/^const isSelectableProviderInstanceEntry [\s\S]*?;\n/m);
if (!selectable) throw new Error("not in refurnish: isSelectableProviderInstanceEntry");
const active = workflows.match(/^const ACTIVE_RUN_STATUSES = [\s\S]*?;\n/m);
if (!active) throw new Error("not in refurnish: ACTIVE_RUN_STATUSES");

const program = [
  `const ProviderDriverKind = { make: (one) => one };
   const ProviderInstanceId = { make: (one) => one };
   const defaultInstanceIdForDriver = (driver) => driver;
   const isProviderDriverKind = (one) => /^[a-zA-Z][a-zA-Z0-9_-]*$/.test(one);
   const resolveProviderInstanceDisplayName = () => "";
   const normalizeProviderAccentColor = () => undefined;
   const NO_PROVIDER_MODEL_SELECTION = { instanceId: "unconfigured", model: "" };`,
  selectable[0],
  ...["isProviderInstanceHealthy", "deriveProviderInstanceEntries", "sortProviderInstanceEntries",
    "resolveSelectableProviderInstanceEntry"].map((name) => fn(instances, name)),
  fn(started, "threadHasStarted"),
  ...["deriveLockedProvider", "resolveComposerProviderSelection"].map((name) => fn(logic, name)),
  active[0],
  ...["resolveActiveThreadRun", "resolveThreadProviderSession", "threadSupportsProviderHandoff"]
    .map((name) => fn(workflows, name)),
  "export { threadSupportsProviderHandoff };",
  `export function taken({ config, wanted, own, driver }) {
     const thread = own === null ? null
       : { latestRun: {}, itemCount: 1, runtime: { providerName: driver, providerInstanceId: own } };
     const lockedProvider = deriveLockedProvider({
       thread, selectedProvider: null, threadProvider: own, providers: config.providers });
     const { selectedProviderEntry } = resolveComposerProviderSelection({
       entries: sortProviderInstanceEntries(deriveProviderInstanceEntries(config.providers)),
       candidateInstanceIds: wanted, lockedProvider, lockedInstanceId: own });
     return selectedProviderEntry?.instanceId ?? null;
   }`,
].join("\n");

const account = (instanceId, driver, groupKey, more = {}) => ({
  instanceId, driver, enabled: true, installed: true, status: "ready", models: [],
  ...(groupKey ? { continuation: { groupKey } } : {}), ...more,
});
const off = { enabled: false };
const away = { availability: "unavailable" };
const broken = { status: "error" };
const late = { status: "warning" };
const backends = (unavailableReason) => ({
  status: "warning",
  subProviders: [{ name: "Near", ...(unavailableReason ? { unavailableReason } : {}) }],
  models: [{ slug: "m", subProvider: "Near" }],
});
const providers = [
  [],
  [account("codex", "codex"), account("claudeAgent", "claudeAgent", "home")],
  [account("spare", "claudeAgent", "home"), account("claudeAgent", "claudeAgent", "home"),
    account("codex", "codex")],
  [account("claudeAgent", "claudeAgent", "home", off), account("spare", "claudeAgent", "home"),
    account("other", "claudeAgent", "elsewhere"), account("codex", "codex")],
  [account("claudeAgent", "claudeAgent", "home", away), account("other", "claudeAgent", "elsewhere")],
  [account("claudeAgent", "claudeAgent", null, broken), account("spare", "claudeAgent", null, late),
    account("other", "claudeAgent")],
  [account("claudeAgent", "claudeAgent", null, broken), account("spare", "claudeAgent", null, late)],
  [account("claudeAgent", "claudeAgent", null, broken), account("codex", "codex", null, off)],
  [account("opencode", "opencode", null, backends("No key")), account("spare", "opencode"),
    account("codex", "codex")],
  [account("opencode", "opencode", null, backends()), account("spare", "opencode")],
  [account("antigravity", "antigravity"), account("google", "antigravity", "g"),
    account("google_two", "antigravity", "g"), account("codex", "codex")],
];
const names = ["gone", "claudeAgent", "spare", "other", "codex", "opencode", "google", "antigravity"];
const wanted = [[], ...names.map((one) => [one]), ["gone", "spare"], ["gone", "gone_too", "codex"],
  ["other", "claudeAgent"]];
const begun = [[null, null], ...names.flatMap((own) =>
  [null, "claudeAgent", "codex", "antigravity"].map((driver) => [own, driver]))];

// What a thread has: its agents, their sessions and its runs.
const agent = (id, more = {}) => ({ id, appThreadId: "lamp", providerInstanceId: "own",
  providerSessionId: null, updatedAt: "", ...more });
const session = (id, able, more = {}) => ({ id, status: "ready", driver: "codex",
  providerInstanceId: "own", ...more,
  capabilities: { sessions: { supportsProviderSwitchingViaHandoff: able } } });
const run = (id, status, providerThreadId = null) => ({ id, status, providerThreadId });
const agents = [[], [agent("a")], [agent("a", { providerSessionId: "s" })],
  [agent("a", { providerInstanceId: "other" })], [agent("a", { appThreadId: "other" })],
  [agent("b", { providerSessionId: "s" }), agent("a", { providerSessionId: "lost" })]];
const sessions = [[], [session("s", true)], [session("s", false)],
  [session("s", true), session("t", false)], [session("t", true, { status: "stopped" })],
  [session("s", false), session("t", true)]];
const runs = [[], [run("r1", "completed", "a")], [run("r1", "running", "a")],
  [run("r1", "waiting"), run("r2", "completed", "a")], [run("r1", "running", "b")]];
const threads = agents.flatMap((providerThreads) => sessions.flatMap((providerSessions) =>
  runs.flatMap((runs) => [null, "a"].flatMap((activeProviderThreadId) =>
    [{}, { historyOrigin: "v1_import" }].map((more) => ({
      thread: { id: "lamp", providerInstanceId: "own", modelSelection: { instanceId: "own" },
        activeProviderThreadId, ...more },
      providerThreads, providerSessions, runs }))))));

const dir = mkdtempSync(join(tmpdir(), "account-"));
try {
  writeFileSync(join(dir, "account.mts"), program);
  const { taken, threadSupportsProviderHandoff } = await import(join(dir, "account.mts"));
  // [the accounts, the wanted ones, the thread's own, its program, the one that is taken]
  const cases = providers.flatMap((all, at) => wanted.flatMap((wanted) =>
    begun.map(([own, driver]) =>
      [at, wanted, own, driver, taken({ config: { providers: all }, wanted, own, driver })])));
  mkdirSync(join(import.meta.dirname, "expected"), { recursive: true });
  const lines = (all) => all.map((one) => JSON.stringify(one)).join(",\n");
  writeFileSync(join(import.meta.dirname, "expected/account.json"),
    `{"accounts": [\n${lines(providers)}\n], "cases": [\n${lines(cases)}\n]}\n`);
  // [the thread, whether another program can go on with it]
  const over = threads.map((one) => [one, threadSupportsProviderHandoff(one)]);
  writeFileSync(join(import.meta.dirname, "expected/hands-over.json"), `[\n${lines(over)}\n]\n`);
} finally {
  rmSync(dir, { recursive: true });
}

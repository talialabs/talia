// Writes expected/pull_refresh.json: what upstream's own code makes of the server's signals that
// pull requests are to be read again, which pull requests they are about, and how it puts the
// checks alone into a detail, for made-up ones. Needs `. scripts/upstream-env.sh`, then
// `node pull_refresh.mjs`.
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const upstream = process.env.TALIA_UPSTREAM;
const from = (path) =>
  import(pathToFileURL(join(upstream, "packages/client-runtime/src", path)).href);
const { EMPTY_PULL_REQUEST_REFRESH_LOG, appendPullRequestRefreshLog } = await from(
  "state/pullRequestRefreshes.ts",
);
const {
  pullRequestRefreshMatchesList,
  pullRequestRefreshMatchesRef,
  pullRequestRefreshMatchesStack,
} = await from("state/pullRequests.ts");
const { pullRequestChecksRefreshIntervalMs, resolvePullRequestDetailChecks } = await from(
  "pullRequestChecks.ts",
);

const lamp = { host: "github.com", repository: "keeper/lamp" };
const horn = { host: "github.com", repository: "keeper/horn" };
const one = (projectId, repository, number) => ({ projectId, ...repository, number });
const scope = { projectId: "p1", reference: one("p1", lamp, 7) };
const event = (revision, more = {}) => ({ revision, streamId: "a", reason: "turn", ...more });
const logs = [
  [0, 1, 2, 2, 4, 5],
  [3, 4],
  [event(1, { scope }), event(2, { scope }), event(2, { scope }), event(4, { scope })],
  [event(7, { scope }), event(8, { scope }), event(8, { scope, streamId: "b" })],
  [event(1), event(2, { streamId: "b", scope }), event(3, { streamId: "b", scope })],
  [event(5, { scope }), event(1, { scope }), event(2, { scope })],
  [event(1, { scope }), event(1, { scope: { projectId: "p2" } })],
].map((signals) => {
  let log = EMPTY_PULL_REQUEST_REFRESH_LOG;
  return signals.map((signal) => {
    const next = appendPullRequestRefreshLog(log, signal);
    const news = next !== log;
    log = next;
    return { signal, news, scope: (news && next.events.at(-1).scope) || null };
  });
});

const scopes = [];
const upper = { host: "GitHub.com", repository: "Keeper/Lamp" };
const azure = { host: "dev.azure.com", repository: "keeper/light/_git/lamp" };
const old = { host: "keeper.visualstudio.com", repository: "light/_git/lamp" };
const abouts = [
  undefined,
  {},
  { projectId: "p1" },
  { projectIds: ["p2", "p3"] },
  { projectIds: [] },
  { projectId: "p1", projectIds: ["p2"] },
  { repositories: [lamp] },
  { repositories: [old], projectIds: ["p9"] },
  { repositories: [horn], projectId: "p9" },
  { reference: one("p1", lamp, 7) },
  { reference: one("p1", { repository: "keeper/lamp" }, 8) },
  { reference: one("p9", horn, 7), projectIds: ["p1"] },
  { reference: one("p9", horn, 7), repositories: [horn, upper] },
  { reference: one("p2", old, 7), projectId: "p2" },
];
for (const target of [
  one("p1", lamp, 7),
  one("p1", { repository: "keeper/lamp" }, 7),
  one("p2", horn, 7),
  one("p1", upper, 8),
  one("p3", azure, 7),
]) {
  for (const about of abouts) {
    const signal = { revision: 1, ...(about && { scope: about }) };
    scopes.push({
      target,
      scope: about ?? null,
      one: pullRequestRefreshMatchesRef(signal, target, target.projectId),
      stack: pullRequestRefreshMatchesStack(signal, target, target.projectId),
    });
  }
}

const lists = [];
for (const input of [
  {},
  { host: "GitHub.com" },
  { host: "dev.azure.com" },
  { projectId: "p1" },
  { projectId: "p2", host: "github.com" },
  { projectIds: ["p1", "p3"] },
  { projectIds: [] },
]) {
  for (const about of abouts) {
    for (const reason of ["turn", "turn-pushed", undefined]) {
      const signal = { revision: 1, ...(reason && { reason }), ...(about && { scope: about }) };
      const again = pullRequestRefreshMatchesList(signal, input);
      lists.push({ input, scope: about ?? null, reason: reason ?? null, again });
    }
  }
}

const check = (name, status) => ({ name, status, url: null, description: null });
const checks = [];
for (const [state, itsState] of [["open", "open"], ["merged", "open"], ["open", "closed"]]) {
  for (const [seen, itsSeen] of [[1000, 2000], [2000, 1000], [2000, 2000], [undefined, 1000]]) {
    for (const [required, itsRequired] of [[undefined, undefined], [1, undefined], [1, 2]]) {
      for (const status of ["success", "action-required"]) {
        for (const later of [true, false]) {
          const detail = {
            title: "Trim the wick",
            state,
            checks: [check("build", "pending")],
            ...(seen && { observedAt: seen }),
            ...(required !== undefined && { workflowApprovalsRequired: required }),
          };
          const alone = {
            state: itsState,
            checks: [check("build", status)],
            observedAt: itsSeen,
            ...(itsRequired !== undefined && { workflowApprovalsRequired: itsRequired }),
          };
          const shown = resolvePullRequestDetailChecks(detail, alone, later);
          const every = pullRequestChecksRefreshIntervalMs(shown.checks);
          checks.push({ detail, checks: alone, later, shown, every });
        }
      }
    }
  }
}

const dir = join(import.meta.dirname, "expected");
mkdirSync(dir, { recursive: true });
writeFileSync(join(dir, "pull_refresh.json"), `${JSON.stringify({ logs, scopes, lists, checks })}\n`);

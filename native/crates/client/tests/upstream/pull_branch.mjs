// Writes expected/pull_branch.json: what the web app's own code makes of made-up pull requests
// that are behind their base or may be merged by the host itself.
// Needs `. scripts/upstream-env.sh`, then `node pull_branch.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], {
    encoding: "utf8",
    maxBuffer: 1 << 28,
  });

// One function cut out of a source file: from its line to the closing one.
const cut = (source, name) => {
  const start = source.search(new RegExp(`^(export )?function ${name}\\b`, "m"));
  if (start < 0) throw new Error(`no ${name}`);
  const rest = source.slice(start);
  const close = rest.match(/^\}$/m);
  return rest.slice(0, close.index + close[0].length).replace(/^export /, "") + "\n";
};
const pick = (path, names) => {
  const source = read(path);
  return names.map((name) => cut(source, name)).join("\n");
};

const DIR = "apps/web/src/components/pullRequest";
const logic = [
  pick("packages/client-runtime/src/pullRequestActions.ts", [
    "allowedPullRequestMergeMethods",
    "allowedPullRequestUpdateMethods",
    "canPerformPullRequestAction",
  ]),
  pick(`${DIR}/pullRequestDetail.logic.ts`, [
    "resolvePullRequestPrimaryControl",
    "resolveBaseFreshness",
    "mergeHeadPin",
  ]),
  pick(`${DIR}/pullRequestPresentation.tsx`, ["pullRequestChecksState"]),
  "export { allowedPullRequestMergeMethods, canPerformPullRequestAction, resolveBaseFreshness,",
  "  resolvePullRequestPrimaryControl, mergeHeadPin, pullRequestChecksState };",
].join("\n");

const folder = mkdtempSync(join(tmpdir(), "pull-branch-"));
writeFileSync(join(folder, "logic.ts"), logic);
const web = await import(join(folder, "logic.ts"));
rmSync(folder, { recursive: true });

const ACTIONS = ["merge", "ready", "update-branch", "enable-auto-merge", "disable-auto-merge"];
const base = {
  state: "open",
  isDraft: false,
  mergeability: "mergeable",
  capabilities: { actions: ACTIONS, mergeMethods: ["squash"], updateMethods: ["merge", "rebase"] },
  viewerPermissions: { actions: ACTIONS, updateMethods: ["merge", "rebase"] },
  mergeCapabilities: { merge: true, squash: true, rebase: true },
  autoMergeEnabled: false,
  baseComparison: "behind",
  behindBy: 3,
  checks: [],
};
const check = (status) => ({ name: status, status });
const variants = [
  {},
  { behindBy: undefined },
  { behindBy: 0 },
  { state: "closed" },
  { isDraft: true },
  { mergeability: "conflicting" },
  { mergeability: "unknown" },
  { baseComparison: "up-to-date" },
  { baseComparison: undefined },
  { viewerPermissions: { actions: ACTIONS, updateMethods: ["rebase"] } },
  { viewerPermissions: { actions: ACTIONS, updateMethods: [] } },
  { viewerPermissions: { actions: ["merge"], updateMethods: ["merge"] } },
  ...["success", "failure", "cancelled", "pending", "action-required", "skipped", "neutral"].map(
    (status) => ({ checks: [check("success"), check(status)] }),
  ),
  { checks: [check("skipped")] },
  { checks: [check("pending")], autoMergeEnabled: true },
  { checks: [check("pending")], autoMergeEnabled: undefined },
  { checks: [check("pending")], isDraft: true },
  { checks: [check("pending")], mergeability: "conflicting" },
  { checks: [check("pending")], mergeCapabilities: { merge: true, squash: false, rebase: true } },
  { checks: [check("pending")], viewerPermissions: { actions: ["merge"], updateMethods: [] } },
];
const details = variants.map((change) => {
  const detail = JSON.parse(JSON.stringify({ ...base, ...change }));
  const can = (action) => web.canPerformPullRequestAction(detail, action);
  const checks = web.pullRequestChecksState(detail.checks);
  const primary = web.resolvePullRequestPrimaryControl({
    state: detail.state,
    isDraft: detail.isDraft,
    mergeability: detail.mergeability,
    checksState: checks,
    autoMergeEnabled: detail.autoMergeEnabled,
    hasMergeMethod: web.allowedPullRequestMergeMethods(detail).length > 0,
    canMerge: can("merge"),
    canMarkReady: can("ready"),
    canEnableAutoMerge: can("enable-auto-merge"),
  });
  return { detail, freshness: web.resolveBaseFreshness(detail), checks, primary };
});
const pins = ["merge", "enable-auto-merge", "disable-auto-merge", "update-branch", "close"].flatMap(
  (action) =>
    ["abc", undefined].map((head) => ({ action, head, pin: web.mergeHeadPin(action, head) })),
);

mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(
  new URL("expected/pull_branch.json", import.meta.url),
  `${JSON.stringify({ details, pins })}\n`,
);
console.log(details.length, pins.length);

// Writes expected/pull_review.json: what the web app's own code offers to do with made-up pull
// requests, how it names the forges, and what it says of a refusal.
// Needs `. scripts/upstream-env.sh`, then `node pull_review.mjs`.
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

// One function or constant cut out of a source file: from its line to the closing one.
const cut = (source, name) => {
  const start = source.search(new RegExp(`^(export )?(function ${name}\\b|const ${name}\\b)`, "m"));
  if (start < 0) throw new Error(`no ${name}`);
  const rest = source.slice(start);
  const whole = rest.startsWith("function") || rest.startsWith("export function");
  const close = rest.match(whole ? /^\}$/m : /^\}.*;?$|^[^\n]*;$/m);
  return rest.slice(0, close.index + close[0].length).replace(/^export /, "") + "\n";
};
const pick = (path, names) => {
  const source = read(path);
  return names.map((name) => cut(source, name)).join("\n");
};

const KINDS = ["github", "gitlab", "forgejo", "azure-devops", "bitbucket"];
const definitions = Object.fromEntries(
  KINDS.map((kind) => {
    const source = read(`packages/source-control-${kind}/src/shared/definition.ts`);
    const label = /^ {2}label: "([^"]+)"/m.exec(source)[1];
    const unreported = /changeRequestActionsWhenUnreported: new Set\(\[([^\]]*)\]/.exec(source);
    const actions = unreported && JSON.parse(`[${unreported[1]}]`);
    return [kind, { label, changeRequestActionsWhenUnreported: actions && new Set(actions) }];
  }),
);
const unknown = /UNKNOWN_SOURCE_CONTROL_CLIENT[\s\S]*?label: "([^"]+)"/.exec(
  read("packages/source-control-core/src/shared/definition.ts"),
)[1];

const clients = [
  `const DEFINITIONS = ${JSON.stringify(
    Object.fromEntries(Object.entries(definitions).map(([k, d]) => [k, d.label])),
  )};`,
  `const UNREPORTED = ${JSON.stringify(
    Object.fromEntries(
      Object.entries(definitions)
        .filter(([, d]) => d.changeRequestActionsWhenUnreported)
        .map(([k, d]) => [k, [...d.changeRequestActionsWhenUnreported]]),
    ),
  )};`,
  "const sourceControlClients = {",
  "  find: (kind) => DEFINITIONS[kind] === undefined ? undefined : {",
  "    changeRequestActionsWhenUnreported: UNREPORTED[kind] && new Set(UNREPORTED[kind]) },",
  "  definitions: Object.values(DEFINITIONS).map((label) => ({ label })),",
  "};",
  "const getSourceControlPresentationForKind = (kind) =>",
  `  ({ providerName: DEFINITIONS[kind] ?? ${JSON.stringify(unknown)} });`,
].join("\n");

const WEBDIR = "apps/web/src/components/pullRequest";
const detail = "apps/web/src/components/pullRequest/pullRequestDetail.logic.ts";
const logic = [
  clients,
  pick("packages/client-runtime/src/pullRequestActions.ts", [
    "allowedPullRequestMergeMethods",
    "allowedPullRequestUpdateMethods",
    "canPerformPullRequestAction",
  ]),
  pick(`${WEBDIR}/pullRequestList.logic.ts`, ["pullRequestHostActions", "pullRequestQuickActions"]),
  pick(`${WEBDIR}/PullRequestListFilters.tsx`, ["pullRequestHostLabel"]),
  pick(detail, ["OPERATION_PREFIX", "HOST_LABELS", "TOOL_NOISE", "FAILURE_DETAIL_MAX_LENGTH", "readableFailure"]),
  "export { pullRequestHostActions, pullRequestQuickActions, pullRequestHostLabel,",
  "  canPerformPullRequestAction, readableFailure };",
].join("\n");

const folder = mkdtempSync(join(tmpdir(), "pull-review-"));
writeFileSync(join(folder, "logic.ts"), logic);
const web = await import(join(folder, "logic.ts"));
rmSync(folder, { recursive: true });

const provider = (host, kind, actions) => ({
  host,
  kind,
  searchesOnHost: true,
  configured: true,
  detail: null,
  ...(actions ? { actions } : {}),
});
const PROVIDERS = [
  [],
  [provider("github.com", "github")],
  [provider("GitHub.com", "github", ["merge", "ready"])],
  [provider("github.com", "github", [])],
  [provider("github.com", "github", ["close", "reopen", "merge", "ready", "draft"])],
  [provider("gitlab.com", "gitlab"), provider("github.com", "github", ["close"])],
  [provider("github.com", "github", ["merge"]), provider("github.com", "github", ["close"])],
  [provider("a.example", "forgejo"), provider("b.example", "forgejo"), provider("x.example", "odd")],
];
const ENTRIES = [
  ["github.com", "github"],
  ["gitlab.com", "gitlab"],
  ["a.example", "forgejo"],
  ["x.example", "odd"],
];
const quick = [];
for (const providers of PROVIDERS) {
  for (const [host, kind] of ENTRIES) {
    const actions = web.pullRequestHostActions(providers)({ host, provider: kind });
    for (const state of ["open", "closed", "merged"]) {
      for (const isDraft of [false, true]) {
        const offered = [...web.pullRequestQuickActions({ state, isDraft }, actions)];
        quick.push({ providers, host, kind, state, isDraft, offered });
      }
    }
  }
}
const labels = PROVIDERS.map((providers) => ({
  providers,
  names: providers.map((one) => web.pullRequestHostLabel(providers, one)),
}));

const ACTIONS = [
  "merge", "ready", "draft", "close", "reopen", "update-branch", "enable-auto-merge",
  "disable-auto-merge", "revert", "delete-branch", "approve-workflows",
];
const base = {
  state: "open",
  isDraft: false,
  mergeability: "mergeable",
  capabilities: {
    actions: ACTIONS,
    mergeMethods: ["merge", "squash"],
    updateMethods: ["merge", "rebase"],
    deleteBranch: true,
  },
  viewerPermissions: { actions: ACTIONS, updateMethods: ["rebase"] },
  mergeCapabilities: { merge: true, squash: true, rebase: false },
  autoMergeEnabled: false,
  baseComparison: "behind",
  workflowApprovalsRequired: 1,
};
const variants = [
  {},
  { state: "closed" },
  { state: "merged" },
  { isDraft: true },
  { mergeability: "conflicting" },
  { mergeability: "unknown" },
  { autoMergeEnabled: true },
  { autoMergeEnabled: undefined },
  { baseComparison: "up-to-date" },
  { baseComparison: undefined },
  { workflowApprovalsRequired: 0 },
  { workflowApprovalsRequired: undefined },
  { mergeCapabilities: { merge: false, squash: false, rebase: true } },
  { viewerPermissions: { actions: ["close"], updateMethods: [] } },
  { capabilities: { ...base.capabilities, actions: ["merge", "reopen"], deleteBranch: false } },
  { state: "closed", capabilities: { ...base.capabilities, deleteBranch: undefined } },
  { viewerPermissions: { actions: ACTIONS, updateMethods: [] } },
];
const allowed = variants.map((change) => {
  const subject = JSON.parse(JSON.stringify({ ...base, ...change }));
  return { detail: subject, may: ACTIONS.filter((a) => web.canPerformPullRequestAction(subject, a)) };
});

const failures = [
  "", "  ", "You are not allowed to do that.",
  "Pull request operation runAction failed: Branch is protected",
  "pull request operation merge_it FAILED:   nope ",
  "Issue operation list failed: no", "Pull request operation  failed: x",
  "Pull request operation run-action failed: x",
  "failed", "Failed.", "command failed", "GitHub CLI command failed.", "gitlab api failed",
  "Azure DevOps command failed", "Forgejo cli failed", "bitbucket failed",
  "github cli command failed: why", "GitHub refused it", "exit with code 1", "Exited with status 128.",
  "exit with code one", "Unknown error.", "unknown errors",
  "Pull request operation runAction failed: GitHub CLI failed",
  "word ".repeat(80), "x".repeat(320), "x".repeat(321), "y".repeat(318) + "😀😀😀",
].map((raw) => ({ raw, said: web.readableFailure(raw, "hint") }));

mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(
  new URL("expected/pull_review.json", import.meta.url),
  `${JSON.stringify({ quick, labels, allowed, failures })}\n`,
);
console.log(quick.length, labels.length, allowed.length, failures.length);

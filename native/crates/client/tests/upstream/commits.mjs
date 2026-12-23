// Writes expected/commits.json: what the redesigned web app's list of git actions offers for a
// checkout, and what it asks before an action on the default branch, from its own code
// (`GitActionsControl.logic.ts`), for made-up checkouts. Needs `. scripts/upstream-env.sh`, then
// `node commits.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], { encoding: "utf8" });

/** `singular` of each provider's definition; the rules look at nothing else of it. */
const NOUNS = { github: "pull request", gitlab: "merge request", unheard: "change request" };

const dir = mkdtempSync(join(tmpdir(), "commits-"));
try {
  const put = (name, text) => writeFileSync(join(dir, name), text);
  const logic = read("apps/web/src/components/GitActionsControl.logic.ts")
    .replaceAll('"gt-react"', '"./gt.ts"')
    .replaceAll('"@t3tools/shared/changedFileKind"', '"./other.ts"')
    .replaceAll('"@t3tools/shared/git"', '"./other.ts"')
    .replaceAll('"./pullRequest/changeRequestTerm"', '"./term.ts"')
    .replaceAll('"@t3tools/client-runtime/source-control-clients"', '"./other.ts"')
    .replaceAll('"@t3tools/client-runtime/state/vcs"', '"./vcs.ts"');
  put("logic.ts", logic);
  put("term.ts", read("apps/web/src/components/pullRequest/changeRequestTerm.ts"));
  put(
    "other.ts",
    "export const summarizeChangedFiles = () => null;\nexport const isTemporaryWorktreeBranch = () => false;\nexport const sourceControlClients = { get: () => ({ changeRequest: {} }) };\n",
  );
  const confirms = read("packages/client-runtime/src/state/gitActions.ts").match(
    /^export function requiresDefaultBranchConfirmation\([\s\S]*?\n}\n/m,
  )[0];
  put(
    "vcs.ts",
    `${confirms}
const NOUNS = ${JSON.stringify(NOUNS)};
export const changeRequestTerminologyFor = (status) => ({
  singular: NOUNS[status?.sourceControlProvider?.kind] ?? "pull request",
});
export const vcsActionLabelText = () => "";
`,
  );
  put(
    "gt.ts",
    `const fill = (strings, ...values) =>
  strings.reduce((text, part, index) => {
    const value = values[index];
    const word = typeof value === "object" && value !== null ? Object.values(value)[0] : value;
    return text + part + (index < values.length ? word : "");
  }, "");
export const msg = (first, ...rest) => {
  if (typeof first === "string") return first;
  if (Array.isArray(first)) return fill(first, ...rest);
  return fill;
};
export const mSource = (message) => message;
export const select = ({ term }, options) => options[term] ?? options.other;
`,
  );
  const web = await import(join(dir, "logic.ts"));

  const words = [];
  const index = (row) => {
    if (!row) return -1;
    const text = JSON.stringify([row[0], row[1]]);
    const at = words.indexOf(text);
    return at < 0 ? words.push(text) - 1 : at;
  };
  const cases = [];
  const BITS = ["changes", "detached", "defaultRef", "origin", "upstream", "ahead", "behind", "open", "busy"];
  for (let bits = 0; bits < 1 << BITS.length; bits += 1) {
    const on = Object.fromEntries(BITS.map((name, at) => [name, (bits & (1 << at)) !== 0]));
    // Past the default branch: unsaid, or nothing.
    for (const pastDefault of [null, 0]) {
      const provider = ["github", "gitlab", "unheard"][bits % 3];
      const status = {
        refName: on.detached ? null : "topic",
        isDefaultRef: on.defaultRef,
        hasPrimaryRemote: on.origin,
        hasWorkingTreeChanges: on.changes,
        hasUpstream: on.upstream,
        aheadCount: on.ahead ? 2 : 0,
        behindCount: on.behind ? 1 : 0,
        ...(pastDefault === null ? {} : { aheadOfDefaultCount: pastDefault }),
        pr: on.open ? { state: "open" } : null,
        sourceControlProvider: { kind: provider },
      };
      const menu = web.buildMenuItems(status, on.busy, on.origin);
      const sync = web.buildSyncMenuItems(status, on.busy, on.origin);
      const item = (id) => {
        const found = menu.find((one) => one.id === id);
        if (!found) return null;
        const why = web.getMenuActionDisabledReason({
          item: found,
          gitStatus: status,
          isBusy: on.busy,
          hasPrimaryRemote: on.origin,
        });
        return [found.label, why];
      };
      const synced = (one) => one && [one.label, one.disabledReason];
      cases.push([
        bits,
        pastDefault ?? -1,
        provider,
        ...[item("commit"), synced(sync.commitPush), item("push"), synced(sync.pull), item("pr"), synced(sync.sync)].map(
          index,
        ),
      ]);
    }
  }

  const questions = [];
  const failures = [];
  for (const action of ["commit", "push", "create_pr", "commit_push", "commit_push_pr"]) {
    for (const [provider, singular] of Object.entries(NOUNS)) {
      failures.push([action, provider, web.gitStackedActionTitle(action, { singular })]);
      if (action === "commit") continue;
      for (const commits of [false, true]) {
        const copy = web.resolveDefaultBranchActionDialogCopy({
          action,
          branchName: "main",
          includesCommit: commits,
          terminology: { singular },
        });
        questions.push([action, provider, commits, copy.title, copy.description, copy.continueLabel]);
      }
    }
  }
  const branches = [];
  for (const action of ["push", "create_pr", "commit_push", "commit_push_pr"]) {
    for (const changes of [false, true]) {
      const why = web.resolveFeatureBranchUnavailableReason({
        action,
        branchName: "main",
        hasWorkingTreeChanges: changes,
      });
      branches.push([action, changes, why]);
    }
  }
  const asks = ["commit", "push", "create_pr", "commit_push", "commit_push_pr"].map((action) => [
    action,
    web.requiresDefaultBranchConfirmation(action, true),
  ]);

  const rows = (list) => list.map((row) => JSON.stringify(row)).join(",\n");
  mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
  writeFileSync(
    new URL("expected/commits.json", import.meta.url),
    `{"words":[\n${words.join(",\n")}\n],"cases":[\n${rows(cases)}\n],"questions":[\n${rows(questions)}\n],"titles":[\n${rows(failures)}\n],"branches":[\n${rows(branches)}\n],"asks":[\n${rows(asks)}\n]}\n`,
  );
} finally {
  rmSync(dir, { recursive: true, force: true });
}

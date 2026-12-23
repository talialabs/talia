// Writes expected/pull_stack.json: what the web app's stack menu touches, offers, asks and sends
// for made-up stacks, from its own code (`PullRequestStackMenu`, `pullRequestStackMergeScope`,
// `mergeHeadPin`). Needs `. scripts/upstream-env.sh`, then `node pull_stack.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], { encoding: "utf8" });
const WEB_DIR = "apps/web/src/components/pullRequest";
const menu = read(`${WEB_DIR}/PullRequestStackMenu.tsx`);

/** The text from `start` to before `end`, which must both be there. */
const cut = (text, start, end) => {
  const from = text.indexOf(start);
  const to = text.indexOf(end, from);
  if (from < 0 || to < 0) throw new Error(`upstream no longer says ${from < 0 ? start : end}`);
  return text.slice(from, to);
};
const plain = (code) => stripTypeScriptTypes(code);

const scope = new Function(
  `${plain(
    cut(
      read("packages/client-runtime/src/pullRequestStack.ts"),
      "export function pullRequestStackMergeScope",
      "/** Saved membership",
    ).replace("export function", "function"),
  )}\nreturn pullRequestStackMergeScope;`,
)();
const mergeHeadPin = new Function(
  `${plain(cut(read(`${WEB_DIR}/pullRequestDetail.logic.ts`), "export function mergeHeadPin", "export function readableFailure").replace("export function", "function"))}\nreturn mergeHeadPin;`,
)();

/** A gt tag that fills in `${{ name: value }}`. */
const gt = (strings, ...values) =>
  strings.reduce((text, part, at) => text + part + (at < values.length ? Object.values(values[at])[0] : ""), "");

const derived = new Function(
  "stack",
  "reference",
  "pending",
  "stale",
  "conflictsWith",
  "notice",
  "gt",
  `${plain(cut(menu, "const top = stack.layers.at(-1);", "const run = async"))}
  return { top, unmerged, position, mergeLayers, selectedLayer, mergeDisabled, rebaseDisabled };`,
);

const input = new Function(
  "reference",
  "target",
  "stack",
  "actionHeads",
  "mergeHeadPin",
  "action",
  "shownHeadSha",
  "merging",
  "mergeMethod",
  `return (${cut(menu, "input: {", "\n    });").replace("input: ", "").replace(/,\s*$/, "")});`,
);

const sentences = new Function(
  "confirmation",
  "reference",
  "stack",
  "mergeMethod",
  "hostLabel",
  "gt",
  `return ${plain(
    `(${cut(menu, 'confirmation === "merge"\n                ? gt`Merge #', "\n            </DialogDescription>").replace(/\}\s*$/, "")})`,
  )};`,
);

const layer = (number, state, extra = {}) => ({
  number,
  title: `Part ${number}`,
  headBranch: `part-${number}`,
  headSha: `${number}`.repeat(40),
  state,
  ...extra,
});
const STACKS = {
  open: [layer(1, "open"), layer(2, "open"), layer(3, "open")],
  "bottom merged": [layer(1, "merged"), layer(2, "open"), layer(3, "open")],
  "draft in the middle": [layer(1, "open"), layer(2, "open", { isDraft: true }), layer(3, "open")],
  "closed at the bottom": [layer(1, "closed"), layer(2, "open"), layer(3, "open")],
  "no head in the middle": [layer(1, "open"), layer(2, "open", { headSha: undefined }), layer(3, "open")],
  "merged on top": [layer(1, "merged"), layer(2, "merged")],
  "one layer": [layer(1, "open")],
};

const cases = [];
for (const layers of Object.values(STACKS)) {
  const stack = JSON.parse(JSON.stringify({ number: 9, base: "main", layers }));
  for (const number of [1, 2, 3]) {
    if (!stack.layers.some((one) => one.number === number)) continue;
    const reference = { projectId: "p1", repository: "keeper/lamp", number, host: "github.com" };
    const d = derived(stack, reference, false, false, null, null, gt);
    for (const action of ["merge", "enable-auto-merge", "update-branch"]) {
      const merging = action !== "update-branch";
      const touched = merging ? d.mergeLayers : d.unmerged;
      const disabled = merging ? d.mergeDisabled : d.rebaseDisabled;
      const target = merging ? d.selectedLayer : d.top;
      const shownHeadSha = d.selectedLayer.headSha;
      const actionHeads = touched.flatMap((one) => (one.headSha ? [{ number: one.number, headSha: one.headSha }] : []));
      cases.push({
        stack,
        number,
        action,
        reference,
        shownHeadSha,
        disabled,
        layers: touched.map((one) => one.number),
        blocker: merging ? scope(stack, number).blocker : null,
        payload: disabled
          ? null
          : input(reference, target, stack, actionHeads, mergeHeadPin, action, shownHeadSha, merging, "squash"),
        description: disabled ? null : sentences(action, reference, stack, "squash", "GitHub", gt),
      });
    }
  }
}
mkdirSync("expected", { recursive: true });
writeFileSync("expected/pull_stack.json", `${JSON.stringify({ cases }, null, 2)}\n`);

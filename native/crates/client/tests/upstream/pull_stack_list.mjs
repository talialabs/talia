// Writes expected/pull_stack_list.json: which rows of made-up pull requests the web app folds into
// a stack, and what the folded row says (`clusterPullRequestStacks`, `PullRequestStackGroup`).
// Needs `. scripts/upstream-env.sh`, then `node pull_stack_list.mjs`.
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
  const start = source.search(new RegExp(`^(export )?(function|const) ${name}\\b`, "m"));
  if (start < 0) throw new Error(`no ${name}`);
  const rest = source.slice(start).replace(/^export /, "");
  const close = rest.match(rest.startsWith("function") ? /^\}$/m : /^[^\n]*;$/m);
  return `${rest.slice(0, close.index + close[0].length)}\n`;
};

const WEBDIR = "apps/web/src/components/pullRequest";
const logic = read(`${WEBDIR}/pullRequestList.logic.ts`);
const group = read(`${WEBDIR}/PullRequestStackGroup.tsx`);
const folder = mkdtempSync(join(tmpdir(), "pull-stacks-"));
writeFileSync(
  join(folder, "logic.ts"),
  [
    cut(logic, "clusterPullRequestStacks"),
    ...["layerRank", "layerDotClass", "CHAIN_LIMIT", "chainLinks"].map((name) => cut(group, name)),
    "export { clusterPullRequestStacks, layerRank, layerDotClass, chainLinks };",
  ].join("\n"),
);
const web = await import(join(folder, "logic.ts"));
rmSync(folder, { recursive: true });

// A small generator with a fixed start, so that a second run writes the same file.
let seed = 63;
const random = (below) => {
  seed = (seed * 48271) % 2147483647;
  return seed % below;
};
const pick = (values) => values[random(values.length)];
const entry = (number, stack, position) => ({
  number,
  host: "github.com",
  repository: pick(["harbour/lighthouse", "harbour/lighthouse", "harbour/keeper"]),
  ...(stack === 0 ? {} : { stack: { number: stack, position, size: 9, base: "main" } }),
  state: pick(["open", "open", "open", "open", "merged", "closed"]),
  isDraft: random(4) === 0,
  checksState: pick(["passing", "failing", "pending", null, null]),
  mergeability: pick(["mergeable", "mergeable", "conflicting", "unknown"]),
  reviewDecision: pick(["approved", "changes-requested", "review-required", null, null]),
  viewerReviewRequested: random(4) === 0,
});

const DOTS = {
  "bg-merged-foreground": "Merged",
  "bg-dim-foreground": "Closed",
  "border-[1.5px] border-dim-foreground bg-card": "Draft",
  "bg-destructive": "Stuck",
  "bg-warning": "Running",
  "bg-success": "Fine",
};

const cases = [];
for (let round = 0; round < 80; round += 1) {
  const positions = new Map();
  const entries = Array.from({ length: 1 + random(12) }, (_, index) => {
    // Some rounds hold one long stack, so that its chain is cut short.
    const stack = round % 2 === 0 ? pick([0, 1, 1, 1, 1, 1, 2]) : random(4);
    const position = (positions.get(stack) ?? 0) + 1;
    positions.set(stack, position);
    return entry(index + 1, stack, position);
  });
  // The list's order is not the stack's.
  entries.sort(() => random(3) - 1);
  const items = web.clusterPullRequestStacks(entries).map((item) => {
    if (item.kind === "row") return { row: item.entry.number };
    const layers = item.entries;
    const worst = layers.reduce((a, b) => (web.layerRank(b) < web.layerRank(a) ? b : a));
    return {
      layers: layers.map((layer) => layer.number),
      ranks: layers.map(web.layerRank),
      dots: layers.map((layer) => DOTS[web.layerDotClass(layer)]),
      worst: layers.indexOf(worst),
      chain: web
        .chainLinks(layers, worst)
        .map((link) =>
          link.entry === null ? { hidden: link.hidden } : { layer: layers.indexOf(link.entry) },
        ),
      allDrafts: layers.every((layer) => layer.state === "open" && layer.isDraft),
      sameRank: layers.every((layer) => web.layerRank(layer) === web.layerRank(worst)),
    };
  });
  cases.push({ entries, items });
}

mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(
  new URL("expected/pull_stack_list.json", import.meta.url),
  `${JSON.stringify(cases, null, 1)}\n`,
);

// Writes expected/layout-template.json: what the web app's `layout/layoutTemplate.ts` makes of the
// edits of the pane layout, over long walks of them, and what each result says of its panes. Needs
// `. scripts/upstream-env.sh`, then `node layout-template.mjs`.
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { source } from "./web.mjs";

const folder = mkdtempSync(join(tmpdir(), "layout-template-"));
const file = join(folder, "layoutTemplate.mts");
// Its imports are of types alone, which Node takes away.
writeFileSync(file, source("apps/web/src/layout/layoutTemplate.ts"));
const web = await import(pathToFileURL(file));
rmSync(folder, { recursive: true, force: true });

// The same walks every time.
let seed = 1;
const next = (below) => {
  seed = (seed * 48271) % 2147483647;
  return seed % below;
};
const pick = (list) => list[next(list.length)];

const KINDS = ["chat", "terminal", "diff", "files", "browser"];
const SHARES = [0, 0.05, 0.1, 0.15, 0.25, 1 / 3, 0.4, 0.5, 0.6, 2 / 3, 0.8, 0.95, 1];
const START = {
  columns: [
    {
      size: 1,
      panes: [
        { kind: "chat", size: 0.64, span: "column" },
        { kind: "terminal", size: 0.36, span: "column" },
      ],
    },
  ],
};

/** A pane that is there, and now and then one that is not. */
function path(template) {
  const column = next(template.columns.length + (next(8) === 0 ? 1 : 0));
  const panes = template.columns[column]?.panes.length ?? 1;
  return { column, pane: next(panes + (next(8) === 0 ? 1 : 0)) };
}

const EDITS = {
  split: (t) => [path(t), pick(["left", "right", "up", "down"]), pick(KINDS), pick([0.4, 0.5])],
  extend: () => [pick(["left", "right", "bottom"]), pick(KINDS)],
  remove: (t) => [path(t)],
  kind: (t) => [path(t), pick(KINDS)],
  span: (t) => [path(t), pick(["column", "full"])],
  divider: (t) => [next(t.columns.length), next(3), pick(SHARES)],
  columns: (t) => [next(t.columns.length), pick(SHARES)],
  share: (t) => [path(t), pick(SHARES)],
};
const APPLY = {
  split: web.splitLayoutTemplatePane,
  extend: web.extendLayoutTemplate,
  remove: web.removeLayoutTemplatePane,
  kind: web.setLayoutTemplatePaneKind,
  span: web.setLayoutTemplatePaneSpan,
  divider: web.resizeLayoutTemplatePaneDivider,
  columns: web.resizeLayoutTemplateColumnDivider,
  share: web.setLayoutTemplatePaneShare,
};
const NAMES = Object.keys(EDITS);

const walks = [];
for (let walk = 0; walk < 20; walk += 1) {
  let template = START;
  const steps = [];
  for (let step = 0; step < 16; step += 1) {
    // Panes are added more often than taken, so that the walks reach large layouts.
    const edit = pick([...NAMES, "split", "extend"]);
    const args = EDITS[edit](template);
    template = APPLY[edit](template, ...args);
    const panes = template.columns.flatMap((column, at) =>
      column.panes.map((_, pane) => ({ column: at, pane })),
    );
    steps.push({
      edit,
      args,
      template,
      shares: web.layoutTemplateCompanionShares(template),
      panes: panes.map((one) => ({
        onlyChat: web.isOnlyLayoutTemplateChat(template, one),
        spans: web.canLayoutTemplatePaneSpan(template, one),
        measure: web.layoutTemplatePaneMeasure(template, one),
      })),
    });
  }
  walks.push(steps);
}

writeFileSync(new URL("expected/layout-template.json", import.meta.url), `${JSON.stringify(walks)}\n`);

// Writes expected/tabs-drag.json: what the redesigned web app's own code (`layoutDrag.ts`,
// `paneTabSelection.ts`) says to a drag over a layout and to clicks with ⌘ and ⇧. Needs
// `. scripts/upstream-env.sh`, then `node tabs-drag.mjs`.
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], { encoding: "utf8" });

const scratch = mkdtempSync(join(tmpdir(), "talia-tabs-drag-"));
const write = (name, text) => writeFileSync(join(scratch, name), text);
write("tabSelection.ts", read("apps/web/src/lib/tabSelection.ts"));
write(
  "layoutModel.ts",
  read("apps/web/src/layout/layoutModel.ts")
    .replace(
      'import { scopedThreadKey } from "@t3tools/client-runtime/environment";',
      "const scopedThreadKey = (ref: any) => `${ref.environmentId}:${ref.threadId}`;",
    )
    // The same ids every time.
    .replace("${prefix}:${random}", "${prefix}:")
    .replace('"../lib/tabSelection"', '"./tabSelection.ts"'),
);
// The functions of layoutDrag.ts that ask nothing of the page or of the stores.
const drag = read("apps/web/src/layout/layoutDrag.ts");
const cut = (start, end) => {
  const from = drag.indexOf(start);
  const to = drag.indexOf(end, from);
  if (from < 0 || to < 0) throw new Error(`not in layoutDrag.ts: ${start}`);
  return drag.slice(from, to + end.length);
};
const functions = [
  "contains",
  "resolveLayoutDropTarget",
  "layoutDropDestination",
  "dragSourceTabIds",
  "isLayoutDropUseful",
  "layoutDragContent",
  "layoutDragSourceTab",
].map((name) => cut(`function ${name}(`, "\n}\n"));
write(
  "drag.ts",
  `import { findLayoutPane, findLayoutTab, findLayoutTabByContent } from "./layoutModel.ts";
import { reorderTabGroup } from "./tabSelection.ts";
const isScrollingWorkspacesEnabled = () => false;
const layoutDragSurfaceOwner = (source) => source.threadRef;
${cut("export const LAYOUT_DROP_CHROME_HEIGHT", ";\n").replace("export ", "")}
${cut("const EXTEND_BAND", ";\n")}
${cut("const EXTEND_OUTSIDE", ";\n")}
${functions.join("\n")}
function aim(point, measured, sourceTabIds) {
  let raw = resolveLayoutDropTarget(point, measured.panes, measured.strip);
${cut('  if (raw?.kind === "into") {', "\n  }\n")}
  return raw;
}
export { aim, dragSourceTabIds, isLayoutDropUseful, layoutDragContent, layoutDropDestination };
`,
);
write(
  "zustand.ts",
  `export const create = () => (init) => {
  let state = init(() => undefined);
  const listeners = [];
  return {
    getState: () => state,
    setState: (next) => {
      const previous = state;
      state = { ...state, ...next };
      for (const listener of listeners) listener(state, previous);
    },
    subscribe: (listener) => listeners.push(listener),
  };
};
`,
);
write(
  "layoutStore.ts",
  `import { create } from "./zustand.ts";
import { createLayoutState, focusLayoutPane } from "./layoutModel.ts";
export const useLayoutStore = create()(() => ({
  layout: createLayoutState(),
  overviewOpen: false,
  focusPane: (id) => useLayoutStore.setState({ layout: focusLayoutPane(useLayoutStore.getState().layout, id) }),
}));
`,
);
write(
  "picked.ts",
  read("apps/web/src/layout/paneTabSelection.ts")
    .replace('"zustand"', '"./zustand.ts"')
    .replace('"../lib/tabSelection"', '"./tabSelection.ts"')
    .replace('import { isMacPlatform } from "../lib/utils";', "const isMacPlatform = () => true;")
    .replace('"./layoutModel"', '"./layoutModel.ts"')
    .replace('"./layoutStore"', '"./layoutStore.ts"'),
);
const m = await import(join(scratch, "layoutModel.ts"));
const d = await import(join(scratch, "drag.ts"));
const { useLayoutStore } = await import(join(scratch, "layoutStore.ts"));
const p = await import(join(scratch, "picked.ts"));

// A small generator with a seed: the same cases every time.
let seed = 7;
const random = () => {
  seed = (seed * 48271) % 2147483647;
  return seed / 2147483647;
};
const below = (n) => Math.floor(random() * n);
const pick = (list) => list[below(list.length)];

const chat = (thread) => ({
  kind: "chat",
  target: { kind: "server", threadRef: { environmentId: "e", threadId: thread } },
});
const contents = [..."abcdefgh"].map(chat);
contents.push(m.createLayoutLauncherContent(null), { kind: "issues" });

const allTabs = (state) => state.workspaces.flatMap((one) => one.columns.flatMap((c) => c.panes.flatMap((p) => p.tabs)));

// A layout of up to three columns and a few panes, as clicks and drops make it.
const someLayout = () => {
  let state = m.createLayoutState();
  for (let count = 1 + below(8); count > 0; count -= 1) {
    const placement = pick(["active-pane", "active-pane", "active-pane", "new-column", "split-down"]);
    state = m.openLayoutTab(state, pick(contents), { placement, position: pick(["end", "after-current"]) });
    if (random() < 0.3) state = m.focusLayoutTab(state, pick(allTabs(state)).id);
  }
  return state;
};
const STRIP = { left: 260, top: 0, right: 1260, bottom: 700 };
const measured = (state) => {
  const workspace = m.selectFocusedWorkspace(state);
  const { slots } = m.selectLayoutPaneSlots(workspace, { width: 1000, whenNoRoom: "always-shrink" });
  const panes = slots.map(({ paneId, rect }) => {
    const left = STRIP.left + rect.left * 1000;
    const top = rect.top * 700;
    const frame = { left: left + 4, top, right: left + rect.width * 1000 - 4, bottom: top + rect.height * 700 - 4 };
    const { tabs } = m.findLayoutPane(state, paneId).pane;
    const at = tabs.map((tab, index) => ({
      id: tab.id,
      rect: { left: frame.left + index * 70, top, right: frame.left + index * 70 + 66, bottom: top + 36 },
    }));
    return { paneId, rect: frame, tabs: at, companion: false };
  });
  return { panes, strip: STRIP };
};
const four = ({ left, top, right, bottom }) => [left, top, right, bottom];
const dropText = (drop) => {
  if (!drop) return "-";
  if (drop.kind === "extend") return drop.edge;
  return drop.kind === "side" ? `${drop.paneId} ${drop.side}` : `${drop.paneId} ${drop.index}`;
};
// Without the ids of panes and columns, which a drop makes new.
const shape = (state) => {
  const workspace = m.selectFocusedWorkspace(state);
  const pane = (one) =>
    `${one.id === workspace.focusedPaneId ? "*" : ""}${one.size.toFixed(6)}(${one.tabs.map((tab) => `${m.layoutTabContentKey(tab.content)}${tab.ghostOf === undefined ? "" : "~"}`).join(" ")})${one.tabs.findIndex((tab) => tab.id === one.activeTabId)}`;
  return workspace.columns.map((one) => `${one.width.toFixed(6)}[${one.panes.map(pane).join(" ")}]`).join(" ");
};

const drags = [];
for (let round = 0; round < 60; round += 1) {
  const state = someLayout();
  const drawn = measured(state);
  const sources = [];
  for (let one = 0; one < 3; one += 1) {
    const { tabs } = pick(drawn.panes.map((pane) => m.findLayoutPane(state, pane.paneId).pane));
    const some = tabs.filter(() => random() < 0.6).map((tab) => tab.id);
    if (some.length > 0) sources.push({ kind: "tab", tabId: some[0], ...(some.length > 1 ? { tabIds: some } : {}) });
  }
  sources.push({ kind: "thread", threadRef: { environmentId: "e", threadId: pick([..."abcxy"]) } });
  sources.push({ kind: "new-tab", content: { kind: "launcher", id: "new", context: null } });
  for (const source of sources) {
    const moving = new Set(source.kind === "tab" ? d.dragSourceTabIds(source) : []);
    const steps = [];
    for (let one = 0; one < 14; one += 1) {
      const pane = pick(drawn.panes).rect;
      const point =
        random() < 0.4
          ? { x: pane.left + below(300), y: pane.top + below(50) }
          : random() < 0.7
            ? { x: pane.left + below(pane.right - pane.left), y: pane.top + below(pane.bottom - pane.top) }
            : { x: 230 + below(1060), y: pick([5, 200, 688, 695, 710, 730]) };
      const drop = d.aim(point, drawn, moving);
      const useful = drop !== null && d.isLayoutDropUseful(state, source, drop);
      let after = "";
      if (useful) {
        const to = d.layoutDropDestination(state, drop);
        const next =
          source.kind !== "tab"
            ? m.placeLayoutContent(state, d.layoutDragContent(source), to)
            : moving.size > 1
              ? m.moveLayoutTabs(state, [...moving], to)
              : m.moveLayoutTab(state, source.tabId, to);
        after = shape(next);
      }
      steps.push([point.x, point.y, dropText(drop), useful, after]);
    }
    const what = source.kind === "tab" ? { tabs: [...moving] } : { content: d.layoutDragContent(source) };
    const panes = drawn.panes.map((one) => [one.paneId, four(one.rect), one.tabs.map((tab) => [tab.id, four(tab.rect)])]);
    drags.push({ layout: state, strip: four(drawn.strip), panes, what, steps });
  }
}

const picks = [];
for (let round = 0; round < 60; round += 1) {
  useLayoutStore.setState({ layout: someLayout() });
  p.clearPaneTabSelection();
  const state = () => useLayoutStore.getState().layout;
  const first = state();
  const steps = [];
  for (let one = 0; one < 16; one += 1) {
    const shown = m.selectFocusedWorkspace(state()).columns.flatMap((column) => column.panes);
    const near = m.selectFocusedPane(state());
    const { id } = pick((random() < 0.8 ? near : pick(shown)).tabs);
    const how = pick(["shift", "shift", "meta", "meta", "meta", "meta", "show", "close"]);
    if (how === "show") useLayoutStore.setState({ layout: m.focusLayoutTab(state(), id) });
    else if (how === "close") {
      if (random() < 0.5) continue;
      useLayoutStore.setState({ layout: m.closeLayoutTab(state(), id) });
    } else {
      const keys = { shiftKey: false, metaKey: false, ctrlKey: false, altKey: false, preventDefault: () => undefined };
      keys[`${how}Key`] = true;
      p.handlePaneTabClick(keys, id);
    }
    steps.push([how, id, p.readSelectedLayoutTabIds().join(" ")]);
  }
  picks.push({ layout: first, steps });
}

const lines = (list) => list.map((one) => JSON.stringify(one)).join(",\n");
writeFileSync(
  new URL("expected/tabs-drag.json", import.meta.url),
  `{"drags": [\n${lines(drags)}\n],\n"picks": [\n${lines(picks)}\n]}\n`,
);
rmSync(scratch, { recursive: true });

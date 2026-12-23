// Writes expected/tabs.json: random walks through the redesigned web app's layout model, from its
// own code: each step with what is open after it. Needs `. scripts/upstream-env.sh`, then
// `node tabs.mjs`.
//
// Ids are random, so they are written as numbers in the order in which they are first seen; the
// test numbers its own the same way.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const WALKS = 40;
const STEPS = 45;
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], { encoding: "utf8" });

const scratch = mkdtempSync(join(tmpdir(), "talia-tabs-"));
writeFileSync(join(scratch, "tabSelection.ts"), read("apps/web/src/lib/tabSelection.ts"));
writeFileSync(
  join(scratch, "layoutModel.ts"),
  read("apps/web/src/layout/layoutModel.ts")
    .replace(
      'import { scopedThreadKey } from "@t3tools/client-runtime/environment";',
      "const scopedThreadKey = (ref: any) => `${ref.environmentId}:${ref.threadId}`;",
    )
    .replace('"../lib/tabSelection"', '"./tabSelection.ts"'),
);
const m = await import(join(scratch, "layoutModel.ts"));

// A small generator with a seed: the same walks every time.
let seed = 1;
const random = () => {
  seed = (seed * 48271) % 2147483647;
  return seed / 2147483647;
};
const below = (n) => Math.floor(random() * n);
const pick = (list) => list[below(list.length)];

const THREADS = ["e/a", "e/b", "e/c", "e/d", "f/a"];
const SURFACES = ["diff", "files", "thread-terminal"];
const MODES = ["always-shrink", "always-shrink", "always-shrink", "shrink-then-scroll", "always-scroll"];

const ref = (text) => {
  const [environmentId, threadId] = text.split("/");
  return { environmentId, threadId };
};
const target = (text) =>
  text.startsWith("d:") ? { kind: "draft", draftId: text.slice(2) } : { kind: "server", threadRef: ref(text) };
const content = (text) => {
  const [kind, one, two] = text.split("|");
  if (kind === "chat") return { kind: "chat", target: target(one) };
  if (kind === "page") return two ? { kind: one, href: two } : { kind: one };
  if (kind === "surface") return { kind: "surface", threadRef: ref(one), surfaceId: two };
  return m.createLayoutLauncherContent(one ? target(one) : null);
};
const someTarget = () => (random() < 0.15 ? pick(["d:x", "d:y"]) : pick(THREADS));
const someContent = () => {
  const roll = random();
  if (roll < 0.55) return `chat|${someTarget()}`;
  if (roll < 0.8) return `surface|${pick(THREADS)}|${pick(SURFACES)}`;
  if (roll < 0.9) return pick(["page|issues", "page|pull-requests", "page|pull-requests|/pull-requests?a=1"]);
  return random() < 0.5 ? "launcher" : `launcher|${someTarget()}`;
};

const walks = [];
for (let walk = 0; walk < WALKS; walk += 1) {
  const names = new Map();
  const ids = [];
  const name = (id) => {
    if (id === null) return "-";
    if (!names.has(id)) {
      names.set(id, ids.length);
      ids.push(id);
    }
    return names.get(id);
  };
  const targetText = (one) => (one.kind === "draft" ? `d:${one.draftId}` : `${one.threadRef.environmentId}/${one.threadRef.threadId}`);
  const contentText = (one) => {
    if (one.kind === "chat") return targetText(one.target);
    if (one.kind === "surface") return `${one.threadRef.environmentId}/${one.threadRef.threadId}!${one.surfaceId}`;
    if (one.kind === "launcher") return `+${name(one.id)}${one.context ? targetText(one.context) : ""}`;
    return one.kind + (one.href ?? "");
  };
  const tabText = (tab) => {
    const ghost = tab.ghostOf === undefined ? "" : tab.ghostOf === null ? "~" : `~${tab.ghostOf.environmentId}/${tab.ghostOf.threadId}`;
    return `${name(tab.id)}=${contentText(tab.content)}${ghost}`;
  };
  const text = (state) => {
    const workspaces = state.workspaces.map((workspace) => {
      const columns = workspace.columns.map((column) => {
        const panes = column.panes.map(
          (pane) => `${name(pane.id)}:${pane.size}(${pane.tabs.map(tabText).join(" ")})${name(pane.activeTabId)}`,
        );
        return `${name(column.id)}:${column.width}[${panes.join(" ")}]`;
      });
      return `${name(workspace.id)}:${workspace.cameraWidth ?? "-"}{${columns.join(" ")}}${name(workspace.focusedPaneId)}`;
    });
    return `${workspaces.join(" ")} ${name(state.focusedWorkspaceId)}`;
  };

  // What can be asked of a state, in one line.
  const answers = (before, state) => {
    const tabs = state.workspaces.flatMap((w) => w.columns).flatMap((c) => c.panes).flatMap((p) => p.tabs);
    const anchor = m.selectLayoutOpenAnchor(state);
    const swaps = m.layoutChatSwaps(before, state).map(
      (swap) => `${targetText(swap.from)}>${targetText(swap.to)}${swap.focusOnly ? "." : ""}`,
    );
    return [
      `anchor ${anchor ? name(anchor.tab.id) : "-"}`,
      `closes ${tabs.filter((tab) => m.canCloseLayoutTab(state, tab.id)).map((tab) => name(tab.id)).join(" ")}`,
      `ghosts ${tabs.filter((tab) => m.isLayoutGhostTabShown(state, tab.id)).map((tab) => name(tab.id)).join(" ")}`,
      `visible ${m.selectVisibleLayoutTabs(state).map((tab) => name(tab.id)).join(" ")}`,
      `gone ${m.closedLayoutTabIds(before, state).map(name).join(" ")}`,
      `swaps ${swaps.join(" ")}`,
    ].join(", ");
  };

  let state = m.createLayoutState();
  let before = state;
  const steps = [[["new"], text(state), answers(state, state)]];
  const parts = () => {
    const columns = state.workspaces.flatMap((workspace) => workspace.columns);
    const panes = columns.flatMap((column) => column.panes);
    return { columns, panes, tabs: panes.flatMap((pane) => pane.tabs) };
  };
  const destination = () => {
    const { panes } = parts();
    const roll = random();
    if (roll < 0.45) return ["pane", name(pick(panes).id), random() < 0.5 ? null : below(5)];
    if (roll < 0.9) return ["split", name(pick(panes).id), pick(["left", "right", "up", "down"]), random() < 0.3];
    return ["column", name(pick(state.workspaces).id), below(4)];
  };
  const asDestination = ([kind, id, one, exact]) => {
    if (kind === "pane") return { kind, paneId: ids[id], ...(one === null ? {} : { index: one }) };
    if (kind === "split") return { kind, paneId: ids[id], side: one, exact };
    if (kind === "column") return { kind, workspaceId: ids[id], index: one };
    return { kind: "after", tabId: ids[id] };
  };
  const kinds = {
    open: () => [someContent(), pick(["active-pane", "new-column", "split-down"]), pick(["after-current", "end"])],
    show: () => [someContent()],
    kept: () => [someContent()],
    child: () => [pick(THREADS), someTarget()],
    replace: () => [name(pick(parts().tabs).id), someContent(), random() < 0.3],
    keep: () => [name(pick(parts().tabs).id)],
    close: () => [name(pick(parts().tabs).id)],
    closeAll: () => [pick(parts().panes).tabs.filter(() => random() < 0.6).map((tab) => name(tab.id))],
    closeThread: () => [pick(THREADS)],
    focusTab: () => [name(pick(parts().tabs).id)],
    focusPane: () => [name(pick(parts().panes).id)],
    adjacent: () => [pick([1, -1])],
    direction: () => [pick(["left", "right", "up", "down"])],
    edge: () => [pick(["first", "last"])],
    moveFocused: () => [pick(["left", "right", "up", "down"])],
    pull: () => [pick(["left", "right"])],
    move: () => [name(pick(parts().tabs).id), destination()],
    moveAll: () => [pick(parts().panes).tabs.filter(() => random() < 0.7).map((tab) => name(tab.id)), destination()],
    place: () => [someContent(), destination()],
    placeTabs: () => [
      [...new Set(Array.from({ length: 1 + below(3) }, () => `surface|${pick(THREADS)}|${pick(SURFACES)}`))].filter(
        (one) => !m.findLayoutTabByContent(state, content(one)),
      ),
      random() < 0.3 ? ["after", name(pick(parts().tabs).id)] : destination(),
      random() < 0.4 ? null : 0,
      random() < 0.5,
    ],
    column: () => [name(pick(parts().columns).id), pick([0.05, 0.3, 0.7, 1.2])],
    drag: () => [name(pick(parts().columns).id), pick([0.1, 0.35, 0.8]), pick(MODES), 1300, pick([1300, 1300, 1111])],
    cycle: () => [name(pick(parts().columns).id)],
    pane: () => [name(pick(parts().panes).id), pick([0.05, 0.3, 0.45, 0.95])],
    share: () => {
      const { tabs } = parts();
      return [name(pick(tabs).id), name(pick(tabs).id), pick(["panel", "terminal"]), pick([0.1, 0.45, 0.6]), pick(MODES), pick([0, 0.3])];
    },
    reload: () => [],
  };
  const run = {
    open: (one, placement, position) => m.openLayoutTab(state, content(one), { placement, position }),
    show: (one) => m.showLayoutContent(state, content(one)),
    kept: (one) => m.openLayoutKeptTab(state, content(one)),
    child: (parent, one) => m.openLayoutGhostChat(state, ref(parent), target(one)) ?? state,
    replace: (tab, one, ghost) => m.replaceLayoutTabContent(state, ids[tab], content(one), ghost ? null : undefined),
    keep: (tab) => m.keepLayoutTab(state, ids[tab]),
    close: (tab) => m.closeLayoutTab(state, ids[tab]),
    closeAll: (tabs) => m.closeLayoutTabs(state, tabs.map((tab) => ids[tab])),
    closeThread: (one) =>
      m.closeLayoutTabsWhere(state, (tab) => {
        const of = tab.content.kind === "surface" ? tab.content.threadRef : tab.content.target?.threadRef;
        return of !== undefined && `${of.environmentId}/${of.threadId}` === one;
      }),
    focusTab: (tab) => m.focusLayoutTab(state, ids[tab]),
    focusPane: (pane) => m.focusLayoutPane(state, ids[pane]),
    adjacent: (delta) => m.focusAdjacentLayoutTab(state, delta),
    direction: (one) => m.focusLayoutDirection(state, one),
    edge: (one) => m.focusLayoutColumnEdge(state, one),
    moveFocused: (one) => m.moveLayoutFocused(state, one),
    pull: (side) => m.pullLayoutPane(state, side),
    move: (tab, to) => m.moveLayoutTab(state, ids[tab], asDestination(to)),
    moveAll: (tabs, to) => m.moveLayoutTabs(state, tabs.map((tab) => ids[tab]), asDestination(to)),
    place: (one, to) => m.placeLayoutContent(state, content(one), asDestination(to)),
    placeTabs: (contents, to, activate, focus) => {
      const tabs = contents.map((one) => m.createLayoutTab(content(one)));
      const active = activate === null || tabs.length === 0 ? null : tabs.at(-1).id;
      return m.placeLayoutTabs(state, tabs, asDestination(to), { activate: active, focus });
    },
    column: (column, width) => m.resizeLayoutColumn(state, ids[column], width),
    drag: (column, width, mode, window, unit) => m.resizeLayoutColumnEdge(state, ids[column], width, mode, window, unit),
    cycle: (column) => m.cycleLayoutColumnWidth(state, ids[column]),
    pane: (pane, size) => m.resizeLayoutPane(state, ids[pane], size),
    share: (surface, chat, kind, share, mode, floor) =>
      m.shareLayoutBeside(state, ids[surface], ids[chat], kind, share, mode, floor),
    reload: () => m.decodePersistedLayoutState(JSON.parse(JSON.stringify(state))),
  };
  const often = ["open", "show", "place", "move", "moveAll", "placeTabs", "close"];
  const mode = pick(MODES);
  while (steps.length < STEPS) {
    const kind = random() < 0.5 ? pick(often) : pick(Object.keys(kinds));
    const step = [kind, ...kinds[kind]()];
    const next = run[kind](...step.slice(1));
    // Up from the topmost pane is the web app's next workspace, which nothing offers here.
    if (kind === "direction" && next.focusedWorkspaceId !== state.focusedWorkspaceId) continue;
    before = state;
    state = next;
    steps.push([step, text(state), answers(before, state)]);
    // What the web app's store does after every change.
    if (random() < 0.7) {
      const window = pick([1300, 1300, 700]);
      const fitted = m.fitLayoutColumns(before, state, mode, window);
      state = m.arrangeLayoutWorkspaces(before, fitted, window);
      const drawn = m.selectLayoutPaneSlots(m.selectFocusedWorkspace(state), { width: window, whenNoRoom: mode });
      const slots = drawn.slots.map((slot) => {
        const { left, top, width, height } = slot.rect;
        const sides = [slot.hasLeft, slot.hasRight, slot.hasAbove, slot.hasBelow].map(Number).join("");
        return `${name(slot.paneId)} ${left} ${top} ${width} ${height} ${sides}`;
      });
      const { tabs } = parts();
      const [one, other] = [pick(tabs), pick(tabs)];
      const shares = ["panel", "terminal"].map((kind) => m.measureLayoutBeside(state, one.id, other.id, kind, mode) ?? "-");
      steps.push([
        ["arrange", window, mode, name(one.id), name(other.id)],
        text(state),
        `${slots.join(", ")}; ${drawn.stripWidth} ${drawn.fits} ${drawn.unitWidth}; ${shares.join(" ")}`,
      ]);
    }
  }
  walks.push(steps);
}

// Saved layouts, good and bad, and what is read from them. Ids by number again.
const tab = (id, content, more = {}) => ({ id, content, ...more });
const saved = (tabs, more = {}, pane = {}, column = {}) => ({
  workspaces: [
    {
      id: "w",
      name: null,
      columns: [{ id: "c", panes: [{ id: "p", tabs, activeTabId: "1", size: 1, ...pane }], width: 1, ...column }],
      focusedPaneId: "p",
      cameraWidth: 1300,
      ...more,
    },
  ],
  focusedWorkspaceId: "w",
});
const chat = { kind: "chat", target: { kind: "server", threadRef: ref("e/a") } };
const SAVED = [
  null,
  {},
  { workspaces: [], focusedWorkspaceId: "w" },
  { workspaces: [] },
  saved([tab("1", chat)]),
  saved([tab("1", chat, { ghostOf: null })]),
  saved([tab("1", chat, { ghostOf: ref("e/b") })]),
  saved([tab("1", chat, { ghostOf: 3 })]),
  saved([tab("1", chat)], { cameraWidth: -1 }),
  saved([tab("1", chat)], { name: 3 }),
  saved([tab("1", chat)], { focusedPaneId: "gone" }),
  saved([tab("1", chat)], {}, { size: 0 }),
  saved([tab("1", chat)], {}, { size: 1.5 }),
  saved([tab("1", chat)], {}, { size: 0.5 }),
  saved([tab("1", chat)], {}, { activeTabId: null }),
  saved([tab("1", chat)], {}, {}, { width: 0 }),
  saved([tab("1", chat)], {}, {}, { width: 2 }),
  saved([]),
  saved([tab("1", { kind: "settings" }), tab("2", { kind: "usage", href: "/usage" })]),
  saved([tab("1", { kind: "settings", href: "/settings/general" })]),
  saved([tab("1", { kind: "settings", href: "/usage" })]),
  saved([tab("1", { kind: "issues", href: "/issues?x=1#y" })]),
  saved([tab("1", { kind: "issues", href: "/issues/3" })]),
  saved([tab("1", { kind: "issues", href: 3 })]),
  saved([tab("1", { kind: "other" })]),
  saved([tab("1", { kind: "chat", target: { kind: "draft", draftId: "x" } })]),
  saved([tab("1", { kind: "chat", target: { kind: "draft" } })]),
  saved([tab("1", chat), tab("2", { kind: "panel", ownerTabId: "1", threadRef: ref("e/a") })]),
  saved([tab("1", chat), tab("2", { kind: "terminal", ownerTabId: "1", threadRef: ref("e/a") })]),
  saved([tab("1", { kind: "terminal", threadRef: ref("e/a") })]),
  saved([tab("1", { kind: "surface", surfaceId: "diff", threadRef: ref("e/a") })]),
  saved([tab("1", { kind: "surface", surfaceId: "diff", threadRef: "e/a" })]),
  saved([tab("1", { kind: "launcher", id: "l", context: null })]),
  saved([tab("1", { kind: "launcher", id: "l" })]),
  saved([tab("1", chat), tab("2", { kind: "launcher", id: "l", context: target("e/a") })]),
  saved([tab("1", chat), tab("2", { kind: "launcher", id: "l", context: target("e/b") })]),
];
const decoded = SAVED.map((value) => {
  // New ids have a colon; they are written without what follows it.
  const text = JSON.stringify(m.decodePersistedLayoutState(value));
  return [value, JSON.parse(text.replace(/"(tab|pane|column|workspace|launcher):[0-9a-z]+"/g, '"$1"'))];
});

mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
const lines = walks.map((steps) => `[\n${steps.map((step) => JSON.stringify(step)).join(",\n")}\n]`);
const cases = decoded.map((one) => JSON.stringify(one)).join(",\n");
writeFileSync(
  new URL("expected/tabs.json", import.meta.url),
  `{"walks": [${lines.join(",\n")}],\n"saved": [\n${cases}\n]}\n`,
);
rmSync(scratch, { recursive: true });

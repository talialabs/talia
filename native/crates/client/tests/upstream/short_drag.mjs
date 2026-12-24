// Writes expected/short_drag.json: where the `refurnish` fork of the web app puts a row or a heading
// dragged over each entry of its list, and what it sends or keeps (`planDrop`, `planGroupDrop`,
// `dragVerb`), on lists made up from fixed seeds. Needs `. scripts/upstream-env.sh`, then
// `node short_drag.mjs`; see `refurnish.mjs` for where the fork is.
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { read, withPackages } from "./refurnish.mjs";

const WORLDS = 100;
const slice = (path, from, to) => {
  const text = read(path);
  const start = text.indexOf(`\n${from}`);
  const end = text.indexOf(`\n${to}`, start);
  if (start < 0 || end < 0) throw new Error(`${path} has changed: ${from}`);
  return text.slice(start, end);
};

/** A list made up from `seed`, in the order in which `Sidebar.tsx` puts its entries. */
const world = (seed) => {
  let state = (seed * 2654435761) % 4294967296;
  const random = (below) => {
    state = (state * 1664525 + 1013904223) % 4294967296;
    return Math.floor((state / 4294967296) * below);
  };
  const chance = (percent) => random(100) < percent;
  const WORDS = seed % 3 === 0 ? ["g", "n", "n", "t"] : ["b", "c", "g", "j", "m", "n", "p", "t", "w", "0c", "0n", "M"];
  const rows = {};
  let count = 0;
  /** `x` cannot be told, `n` has groups switched off. */
  const make = (listed, group) => {
    const thread = `t${count++}`;
    const server = chance(12) ? "x" : group === null && chance(12) ? "n" : "w";
    const settled = listed === "settled";
    const pinned = group === null && listed === "pinned" ? true : listed === "settled" || listed === "working" || listed === "needs" ? false : (group !== null && chance(35)) || (listed === "snoozed" && chance(25));
    rows[`${server}:${thread}`] = { listed, group, pinned, settled, pinKey: pinned && !chance(20) ? WORDS[random(WORDS.length)] : null };
    return `${server}:${thread}`;
  };
  const many = (most, listed, group = null) => Array.from({ length: random(most + 1) }, () => make(listed, group));
  const names = ["g1", "g2", "g3", "g4", "g5"];
  const groups = (most, listed) =>
    Array.from({ length: Math.min(random(most + 1), names.length) }, () => {
      const group = names.splice(random(names.length), 1)[0];
      return { group, listed, members: Array.from({ length: 1 + random(3) }, () => make(listed, group)), closed: chance(25) };
    });
  const pinnedGroups = groups(2, "pinned");
  const pins = many(3, "pinned");
  const activeGroups = groups(2, "active");
  const needs = many(2, "needs");
  const idle = many(3, "active");
  const working = many(1, "working");
  const snoozed = [...groups(1, "snoozed"), ...many(1, "snoozed").map((member) => ({ group: null, members: [member] }))];
  const settled = [...groups(1, "settled"), ...many(2, "settled").map((member) => ({ group: null, members: [member] }))];
  const open = Object.keys(rows)[random(Math.max(count, 1))];
  const pinnedOpen = chance(85);
  const idleOpen = chance(85);
  const marker = (name) => ({ kind: "marker", marker: name });
  const row = (section) => (key) => ({ kind: "thread", key, section });
  const heading = (section) => ({ group, members, closed }) => [
    { kind: "group", key: `heading ${section} ${group}`, section, group, ...(closed ? { collapsed: true } : {}) },
    ...members.map((key) => ({ kind: "thread", key, section, group, ...(closed && key !== open ? { hidden: true } : {}) })),
  ];
  const shelf = (section) => (one) => (one.group === null ? one.members.map(row(section)) : heading(section)(one));
  const visible = (keys, shown) => keys.filter((key) => shown || key === open);
  const items = [
    marker("pinned-header"),
    ...(pinnedOpen ? pinnedGroups.flatMap(heading("pinned")) : []),
    ...visible(pins, pinnedOpen).map(row("pinned")),
    marker("pinned-divider"),
    ...(activeGroups.length > 0 ? [marker("groups-header"), ...activeGroups.flatMap(heading("active"))] : []),
    ...(needs.length > 0 ? [marker("needs-header"), ...needs.map(row("active"))] : []),
    ...(idle.length > 0 ? [marker("idle-header")] : []),
    marker("active-placeholder"),
    ...visible(idle, idleOpen).map(row("active")),
    ...(chance(40) ? [marker("drafts")] : []),
    ...(working.length > 0 ? [marker("working-header"), ...working.map(row("working"))] : []),
    ...(snoozed.length > 0 ? [marker("snoozed-header"), ...snoozed.flatMap(shelf("snoozed"))] : []),
    marker("settled-header"),
    marker("settled-placeholder"),
    ...settled.flatMap(shelf("settled")),
  ];
  // The device can hold the pin of a group that is not there now.
  const kept = [...pinnedGroups.map(({ group }) => group), ...(chance(30) ? ["gone"] : [])];
  return { items, rows, pinned: pins, needs, pinnedGroups: kept, pinnedOpen, idleOpen };
};

await withPackages(async (dir) => {
  const at = (name) => join(dir, "packages/client-runtime", name);
  writeFileSync(
    at("sidebar.ts"),
    `
import { activeOrderKeyAt, planPinnedReorder } from "./src/state/threadSort.ts";
${slice("apps/web/src/components/Sidebar.logic.ts", "const SIDEBAR_MARKER_PREFIX", "export function applySidebarThreadDrop")}
${slice("apps/web/src/components/Sidebar.logic.ts", "export function placePinnedGroupId", "/** Needs you, newest")}
export const planner = (context) => {
  const {
    sidebarListItems, groupOutlines, groupOutlinesByGroup, pinnedKeys, pinnedKeysById, pinnedGroupIds,
    reorderableKeys, threadByKey, sectionByThreadKey, serverConfigs, pinnedExpanded, idleCollapsed,
  } = context;
  const projectFolders = null;
  const activeKeys = [];
  const activeKeysById = new Map();
  const readEnvironmentThreadGroupsEnabled = (environmentId) => environmentId !== "n";
${slice("apps/web/src/components/Sidebar.tsx", "  const dropTarget = (", "  // Joining a group has no verb")}
  const verb = (dragState, thread) => {
    const dragTargetSection = dragState.targetSection;
${slice("apps/web/src/components/Sidebar.tsx", "  const dragVerb = (", "  const dndCollisionDetection")}
    return dragVerb(thread);
  };
  return { planDrop, planGroupDrop, verb };
};
`,
  );
  const { planner, sidebarListItemId } = await import(at("sidebar.ts"));

  const answers = ({ items, rows, pinned, needs, pinnedGroups, pinnedOpen, idleOpen }) => {
    const threadByKey = new Map(
      Object.entries(rows).map(([id, row]) => [
        id,
        {
          id,
          environmentId: id.split(":")[0],
          pinnedAt: row.pinned ? "2026-12-23T12:00:00.000Z" : null,
          settledOverride: row.settled ? "settled" : null,
          group: row.group === null ? null : { id: row.group, name: row.group },
        },
      ]),
    );
    const groupOutlines = new Map();
    const groupOutlinesByGroup = new Map();
    for (const item of items.filter((one) => one.kind === "group")) {
      const outline = { group: { id: item.group, name: item.group }, section: item.section };
      groupOutlines.set(item.key, outline);
      groupOutlinesByGroup.set(item.group, outline);
    }
    const sectionOf = (row) => (row.listed === "needs" ? "active" : row.listed);
    const { planDrop, planGroupDrop, verb } = planner({
      sidebarListItems: items,
      groupOutlines,
      groupOutlinesByGroup,
      pinnedKeys: pinned,
      pinnedKeysById: new Map(Object.entries(rows).map(([id, row]) => [id, row.pinKey])),
      pinnedGroupIds: pinnedGroups,
      reorderableKeys: new Set(Object.keys(rows).filter((id) => !id.startsWith("x:"))),
      threadByKey,
      sectionByThreadKey: new Map(Object.entries(rows).map(([id, row]) => [id, sectionOf(row)])),
      serverConfigs: new Map(["w", "x", "n"].map((id) => [id, {}])),
      pinnedExpanded: pinnedOpen,
      idleCollapsed: !idleOpen,
    });
    // Rows of "Needs you" and of a server that cannot be told are not dragged; those of Working go nowhere here.
    const dragged = items.filter(
      (item) =>
        (item.kind === "thread" && !item.hidden && !needs.includes(item.key) && item.section !== "working" && !item.key.startsWith("x:")) ||
        (item.kind === "group" && (item.section === "pinned" || item.section === "active")),
    );
    const found = [];
    for (const from of dragged) {
      for (const over of items.filter((item) => !item.hidden)) {
        const name = over.kind === "marker" ? over.marker : over.key;
        if (from.kind === "group") {
          const next = planGroupDrop(from.key, sidebarListItemId(over));
          if (next !== null) found.push([from.key, name, next]);
          continue;
        }
        const planned = planDrop(from.key, sidebarListItemId(over));
        if (planned === null) continue;
        const { plan, target, group } = planned;
        const key = from.key;
        const writes = plan.kind === "pin" ? plan.extraAssignments : plan.kind === "none" ? [] : (plan.assignments ?? []);
        const steps = [
          ...(plan.kind === "move-active" && plan.unpin ? [[key, "unpin"]] : []),
          ...(plan.kind === "move-active" && plan.unsettle ? [[key, "unsettle"]] : []),
          ...(plan.kind === "move-active" && plan.unsnooze ? [[key, "unsnooze"]] : []),
          ...(plan.kind === "settle" ? [[key, "settle"]] : []),
          ...(plan.kind === "pin" ? [[key, "pin", plan.orderKey ?? null]] : []),
          ...writes.map((write) => [write.id, "pinned", write.orderKey]),
          ...(group ? [[key, "group", group.to?.id ?? null]] : []),
        ];
        const thread = threadByKey.get(key);
        const word = verb({ activeSection: from.section, targetGroup: target.group, targetSection: target.section }, thread);
        found.push([key, name, target.section, target.group, target.rows, steps, word]);
      }
    }
    return found;
  };

  const worlds = Array.from({ length: WORLDS }, (_, seed) => {
    const made = world(seed + 1);
    return { ...made, expected: answers(made) };
  });
  const text = JSON.stringify({ worlds }).replace(/\{"items":/g, '\n{"items":').replace(/,"(rows|pinned|expected)":/g, ',\n"$1":');
  JSON.parse(text);
  writeFileSync(new URL("expected/short_drag.json", import.meta.url), `${text}\n`);
  const all = worlds.flatMap((one) => one.expected);
  const threads = all.filter((one) => one.length > 3);
  const sent = (kind) => threads.filter((one) => one[5].some((step) => step[1] === kind)).length;
  console.log("drops", threads.length, "headings", all.length - threads.length, ...["unpin", "unsettle", "unsnooze", "settle", "pin", "pinned", "group"].map((kind) => `${kind} ${sent(kind)}`));
});

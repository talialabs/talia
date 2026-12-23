// Writes expected/group_drag.json: where the web app puts a row or a heading dragged over each
// entry of a list with group headings, and what it sends (`planDrop` and `handleThreadDragEnd`
// over `resolveSidebarDropTarget`, `planSidebarGroupMove` and `planSidebarThreadDrop`), on lists
// made up from fixed seeds. Run from the web app's own code. Needs `. scripts/upstream-env.sh`,
// then `node group_drag.mjs`.
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { source, withPackages } from "./web.mjs";

const NOW = "2026-12-23T12:00:00.000Z";
const WORLDS = 300;

const slice = (path, from, to) => {
  const text = source(path);
  const start = text.indexOf(`\n${from}`);
  const end = text.indexOf(`\n${to}`, start);
  if (start < 0 || end < 0) throw new Error(`${path} has changed: ${from}`);
  return text.slice(start, end);
};

/** A list made up from `seed`: pinned and active rows, some in groups, and settled ones. */
const world = (seed) => {
  let state = seed * 2654435761 % 4294967296;
  const random = (below) => {
    state = (state * 1664525 + 1013904223) % 4294967296;
    return Math.floor((state / 4294967296) * below);
  };
  const chance = (percent) => random(100) < percent;
  // Few words, so that ties and rows without a key are common.
  const WORDS = seed % 3 === 0 ? ["g", "n", "n", "t"] : ["b", "c", "g", "j", "m", "n", "p", "t", "w", "y", "0c", "0n", "M"];
  const rows = {};
  let count = 0;
  const groups = ["g1", "g2", "g3", "g4"];
  const make = (listed, group) => {
    const id = `t${count++}`;
    // A thread can be listed as settled without the user having settled it.
    const settled = listed === "settled" && chance(80);
    const pinned = listed === "pinned" ? group === null || chance(70) : listed === "snoozed" && chance(15);
    const key = () => (chance(seed % 2 ? 4 : 30) ? null : WORDS[random(WORDS.length)]);
    rows[id] = {
      listed,
      group,
      pinned,
      settled,
      pinKey: pinned ? key() : null,
      activeKey: listed === "active" ? (chance(96) ? WORDS[random(WORDS.length)] : null) : key(),
      writable: chance(seed % 4 ? 98 : 75),
    };
    return id;
  };
  const free = [...groups];
  const units = (listed, most) => {
    const inGroups = [];
    const loose = [];
    for (let left = random(most + 1); left > 0; left -= 1) {
      if (free.length > 0 && chance(45)) {
        const group = free.splice(random(free.length), 1)[0];
        const members = Array.from({ length: 1 + random(3) }, () => make(listed, group));
        inGroups.push({ group, members, closed: chance(20) });
      } else loose.push({ group: null, members: [make(listed, null)] });
    }
    // Active lists groups first; Pinned keeps each where it stands.
    if (listed === "active") return [...inGroups, ...loose];
    return [...inGroups, ...loose].sort(() => random(3) - 1);
  };
  const parts = { pinned: units("pinned", 3), active: units("active", 4), settled: units("settled", 2), working: units("working", 1), snoozed: units("snoozed", 2) };
  const openThread = `t${random(Math.max(count, 1))}`;
  const itemsOf = (section) =>
    parts[section].flatMap(({ group, members, closed }) => {
      if (group === null) return [{ kind: "thread", key: members[0], section }];
      return [
        { kind: "group", key: `heading ${section} ${group}`, section, group, ...(closed ? { collapsed: true } : {}) },
        ...members.map((key) => ({
          kind: "thread",
          key,
          section,
          group,
          ...(closed && key !== openThread ? { hidden: true } : {}),
        })),
      ];
    });
  const marker = (name) => ({ kind: "marker", marker: name });
  const items = [
    marker("pinned-header"),
    ...itemsOf("pinned"),
    marker("pinned-divider"),
    marker("active-placeholder"),
    ...itemsOf("active"),
    ...(parts.working.length > 0 ? [marker("working-header"), ...itemsOf("working")] : []),
    ...(parts.snoozed.length > 0 ? [marker("snoozed-header"), ...itemsOf("snoozed")] : []),
    marker("settled-header"),
    marker("settled-placeholder"),
    ...itemsOf("settled"),
  ];
  return {
    items,
    rows,
    pinned: parts.pinned.flatMap((unit) => unit.members),
    active: parts.active.flatMap((unit) => unit.members),
  };
};

await withPackages(async (dir) => {
  const at = (name) => join(dir, "packages/client-runtime", name);
  writeFileSync(
    at("sidebar.ts"),
    `
import { activeOrderKeyAt, pinOrderKeyBetween, planPinnedReorder } from "./src/state/threadSort.ts";
${slice("apps/web/src/components/Sidebar.logic.ts", "const SIDEBAR_MARKER_PREFIX", "export function applySidebarThreadDrop")}
export const planner = (context) => {
  const {
    sidebarListItems, groupOutlines, groupOutlinesByGroup, pinnedKeys, activeKeys, pinnedKeysById,
    activeKeysById, reorderableKeys, threadByKey, sectionByThreadKey, serverConfigs,
  } = context;
  const threadShellKey = (thread) => thread.id;
  const readEnvironmentThreadGroupsEnabled = () => true;
${slice("apps/web/src/components/Sidebar.tsx", "  const planDrop = (", "  const dndCollisionDetection")}
  return planDrop;
};
`,
  );
  const { planner } = await import(at("sidebar.ts"));
  Date.now = () => Date.parse(NOW);

  const answers = (made) => {
    const { items, rows, pinned, active } = made;
    const threads = Object.entries(rows).map(([id, row]) => ({
      id,
      environmentId: "env",
      pinnedAt: row.pinned ? NOW : null,
      settledOverride: row.settled ? "settled" : null,
      group: row.group === null ? null : { id: row.group, name: row.group },
    }));
    const threadByKey = new Map(threads.map((one) => [one.id, one]));
    const groupOutlines = new Map();
    const groupOutlinesByGroup = new Map();
    for (const item of items.filter((one) => one.kind === "group")) {
      const members = items.filter((one) => one.kind === "thread" && one.group === item.group);
      const outline = {
        group: { id: item.group, name: item.group },
        members: members.map((one) => threadByKey.get(one.key)),
        section: item.section,
      };
      groupOutlines.set(item.key, outline);
      groupOutlinesByGroup.set(item.group, outline);
    }
    const planDrop = planner({
      sidebarListItems: items,
      groupOutlines,
      groupOutlinesByGroup,
      pinnedKeys: pinned,
      activeKeys: active,
      pinnedKeysById: new Map(Object.entries(rows).map(([id, row]) => [id, row.pinKey])),
      activeKeysById: new Map(Object.entries(rows).map(([id, row]) => [id, row.activeKey])),
      reorderableKeys: new Set(Object.keys(rows).filter((id) => rows[id].writable)),
      threadByKey,
      sectionByThreadKey: new Map(Object.entries(rows).map(([id, row]) => [id, row.listed])),
      serverConfigs: new Map([["env", {}]]),
    });
    // What the list can drag: every row, and the headings of the pinned and the active block.
    const dragged = items.filter(
      (item) => item.kind === "thread" ||
        (item.kind === "group" && (item.section === "pinned" || item.section === "active")));
    const found = [];
    for (const from of dragged) {
      for (const over of items) {
        const id = (item) => (item.kind === "marker" ? `sidebar-marker-${item.marker}` : item.key);
        const planned = planDrop(from.key, id(over));
        if (planned === null) continue;
        const { plan, target, group, thread } = planned;
        const key = from.kind === "group" ? thread.id : from.key;
        const keyWrites = plan.kind === "pin" ? plan.extraAssignments : plan.kind === "none" ? [] : (plan.assignments ?? []);
        const steps = [
          ...(plan.kind === "move-active" && plan.unpin ? [[key, "unpin"]] : []),
          ...(plan.kind === "move-active" && plan.unsettle ? [[key, "unsettle"]] : []),
          ...(plan.kind === "move-active" && plan.unsnooze ? [[key, "unsnooze"]] : []),
          ...(plan.kind === "settle" ? [[key, "settle"]] : []),
          ...(plan.kind === "pin" ? [[key, "pin", plan.orderKey ?? null]] : []),
          ...keyWrites.map((write) => [
            write.id,
            plan.kind === "move-active" ? "active" : threadByKey.get(write.id).pinnedAt === null ? "pin" : "pinned",
            write.orderKey,
          ]),
          ...(group ? [[key, "group", target.group]] : []),
        ];
        found.push([from.key, id(over), target.section, target.group, steps]);
      }
    }
    return found;
  };

  const worlds = Array.from({ length: WORLDS }, (_, seed) => {
    const made = world(seed + 1);
    return { ...made, expected: answers(made) };
  });
  writeFileSync(
    new URL("expected/group_drag.json", import.meta.url),
    `${JSON.stringify({ now: NOW, worlds })}\n`,
  );
  const all = worlds.flatMap((one) => one.expected);
  const sent = (kind) => all.filter(([, , , , steps]) => steps.some((step) => step[1] === kind)).length;
  console.log("drops", all.length, ...["unpin", "unsettle", "unsnooze", "settle", "pin", "pinned", "active", "group"].map((kind) => `${kind} ${sent(kind)}`));
  console.log("headings", all.filter(([from]) => from.startsWith("heading")).length,
    "several keys", all.filter(([, , , , steps]) => steps.length > 1).length);
});

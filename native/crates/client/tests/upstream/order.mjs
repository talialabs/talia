// Writes expected/order.json: what the web app writes when a thread is moved in the Active list
// (`planSidebarThreadDrop` over `deriveSidebarReorderKeys`), for every movable thread to every
// place, what a drop among the pinned threads or from them sends (`drops`), and what its key functions make of some inputs. Run from the web app's own code. Needs
// `. scripts/upstream-env.sh`, then `node order.mjs`.
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { source, withPackages } from "./web.mjs";

const NOW = "2026-12-23T12:00:00.000Z";
const at = (hour, minute) => `2026-12-21T${String(hour).padStart(2, "0")}:${String(minute).padStart(2, "0")}:00.000Z`;

/** A thread as a server's list sends it, returned at 10:`minute`. */
const thread = (id, minute, rest = {}) => ({
  id,
  projectId: "p",
  title: id,
  createdBy: "user",
  creationSource: "web",
  status: "completed",
  providerInstanceId: "claudeAgent",
  modelSelection: { instanceId: "claudeAgent", model: "claude-opus-5-5" },
  runtimeMode: "full-access",
  interactionMode: "default",
  branch: null,
  worktreePath: null,
  lineage: { parentThreadId: null, relationshipToParent: null, rootThreadId: id },
  forkedFrom: null,
  activeProviderThreadId: null,
  latestRunId: "r",
  activeRunId: null,
  latestRunRequestedAt: at(10, minute),
  latestRunCompletedAt: at(10, minute),
  pendingRuntimeRequest: null,
  latestVisibleMessage: null,
  latestUserMessageAt: at(10, minute),
  hasActionableProposedPlan: false,
  itemCount: 1,
  visibleItemCount: 1,
  settledOverride: null,
  settledAt: null,
  createdAt: at(8, 0),
  updatedAt: at(8, 0),
  archivedAt: null,
  deletedAt: null,
  ...rest,
});
// A place the user gave, written after the return.
const placed = (id, key, rest = {}) => thread(id, 1, { activeOrderKey: key, activeOrderAt: at(11, 0), ...rest });
const pinned = (id, rest = {}) => thread(id, 5, { pinnedAt: at(9, 0), pinOrderKey: "n", ...rest });
const settled = (id, rest = {}) => thread(id, 6, { settledOverride: "settled", settledAt: at(9, 0), ...rest });
const snoozed = (id, rest = {}) => thread(id, 7, { snoozedUntil: "2026-12-25T09:00:00.000Z", snoozedAt: at(11, 0), ...rest });
const working = (id, rest = {}) => thread(id, 8, { status: "running", activeRunId: "r", latestRunCompletedAt: null, ...rest });

const WORLDS = [
  {
    name: "one server",
    servers: {
      "env-a": [
        thread("a1", 50), thread("a2", 40), thread("a3", 30), thread("a4", 20),
        pinned("pin"), snoozed("asleep"), settled("done"), working("busy"),
        // Places written once and no longer in use.
        settled("done-placed", { activeOrderKey: "m" }),
      ],
    },
  },
  {
    name: "two servers",
    servers: {
      "env-a": [thread("a1", 50), thread("a3", 30), thread("a5", 10), pinned("pin")],
      "env-b": [thread("b2", 40), thread("b4", 20), snoozed("asleep", { activeOrderKey: "b" })],
    },
  },
  {
    // The same times on both servers, so the same keys.
    name: "ties",
    servers: {
      "env-a": [thread("a1", 50), thread("t", 30), thread("u", 30), thread("z", 10)],
      "env-b": [thread("t", 30), thread("u", 30), thread("y", 40)],
    },
  },
  {
    name: "ties, the second away",
    writable: ["env-a"],
    servers: {
      "env-a": [thread("a1", 50), thread("t", 30), thread("u", 30), thread("z", 10)],
      "env-b": [thread("t", 30), thread("v", 30), thread("y", 40)],
    },
  },
  {
    // Written places, with keys taken by rows that the narrowed list does not show.
    name: "written",
    scope: ["env-a:p", "env-b:p"],
    servers: {
      "env-a": [
        placed("m", "m"), placed("p", "p"), placed("s", "s"), thread("fresh", 45),
        placed("hidden-o", "o", { projectId: "q" }), placed("hidden-r", "r", { projectId: "q" }),
        settled("done-q", { activeOrderKey: "q" }),
      ],
      "env-b": [placed("n", "mn"), placed("top", "0b"), pinned("pin", { activeOrderKey: "on" })],
    },
  },
  {
    // Neighbours with one key, and words that are no keys.
    name: "no room",
    servers: {
      "env-a": [placed("m1", "m"), placed("m2", "m"), placed("m3", "m"), placed("x", "M")],
      "env-b": [placed("m4", "m"), placed("last", "za")],
    },
  },
  {
    name: "no room, the second away",
    writable: ["env-a"],
    servers: {
      "env-a": [placed("m1", "m"), placed("m3", "m"), placed("x", "M")],
      "env-b": [placed("m2", "m"), placed("y", "y")],
    },
  },
];

// Pinned threads, with keys and without.
WORLDS.push(
  {
    name: "pinned",
    servers: {
      "env-a": [
        pinned("p1", { pinOrderKey: "g" }), pinned("p2", { pinOrderKey: "n" }), pinned("p3", { pinOrderKey: "t" }),
        pinned("bare", { pinOrderKey: null, createdAt: at(7, 0) }),
        thread("a1", 50), thread("a2", 40, { activeOrderKey: null }), placed("a3", "m"),
      ],
    },
  },
  {
    name: "pinned, one key twice",
    servers: {
      "env-a": [pinned("p1", { pinOrderKey: "m" }), pinned("p2", { pinOrderKey: "m" }), thread("a1", 50)],
      "env-b": [pinned("p3", { pinOrderKey: "m" }), thread("b2", 40)],
    },
  },
  {
    name: "pinned, the second away",
    writable: ["env-a"],
    servers: {
      "env-a": [pinned("p1", { pinOrderKey: "g" }), pinned("p3", { pinOrderKey: null }), thread("a1", 50)],
      "env-b": [pinned("p2", { pinOrderKey: null, createdAt: at(8, 30) }), thread("b2", 40)],
    },
  },
);

const BETWEEN = [null, "", "b", "c", "m", "mn", "mz", "n", "y", "z", "zz", "zzz", "0b", "0c", "0n", "0zzn",
  "0zzzzzzzzzzn", "M", "a", "ba", "0", "0a", "1"];
const SPREAD = [0, 1, 2, 3, 12, 25, 26, 337, 338, 339];
const IMPLIED = [0, 1, -5, Date.parse(at(10, 0)), Date.parse(NOW), 26 ** 10 - 1, 26 ** 10];

/** The source of `path` from the line that begins with `from` up to the one that begins with `to`. */
const slice = (path, from, to) => {
  const text = source(path);
  const start = text.indexOf(`\n${from}`);
  const end = text.indexOf(`\n${to}`, start);
  if (start < 0 || end < 0) throw new Error(`${path} has changed: ${from}`);
  return text.slice(start, end);
};

await withPackages(async (dir) => {
  const at = (name) => join(dir, "packages/client-runtime", name);
  writeFileSync(
    at("sidebar.ts"),
    `
import { scopeThreadRef, scopedThreadKey } from "@t3tools/client-runtime/environment";
import { activeOrderKeyAt, activeSortKeys, pinOrderKeyBetween, planPinnedReorder } from "./src/state/threadSort.ts";
import { inboxActiveOrder } from "./src/state/threadInbox.ts";
const EMPTY_ORDER_KEYS = new Map();
const EMPTY_REORDERABLE_KEYS = new Set();
export ${slice("apps/web/src/components/Sidebar.tsx", "function threadShellKey(", "}").trim()}
}
export ${slice("apps/web/src/components/Sidebar.tsx", "function deriveSidebarReorderKeys(", "function scrollSidebarToTop(").trim()}
${slice("apps/web/src/components/Sidebar.logic.ts", "function orderKeysWithin(", "export function applySidebarThreadDrop")}
`,
  );
  writeFileSync(
    at("program.mjs"),
    `
import * as Schema from "effect/Schema";
import { OrchestrationV2ThreadShell } from "@t3tools/contracts";
import { partitionThreadList } from "./src/state/threadList.ts";
import { presentThreadShell } from "./src/state/models.ts";
import { activeOrderKeyAt, generateSpreadPinOrderKeys, pinOrderKeyBetween } from "./src/state/threadSort.ts";
import { deriveSidebarReorderKeys, planSidebarThreadDrop, threadShellKey } from "./sidebar.ts";

const decode = Schema.decodeUnknownSync(Schema.toCodecJson(OrchestrationV2ThreadShell));
export const keys = (between, spread, implied) => ({
  between: between.flatMap((a) => between.map((b) => [a, b, pinOrderKeyBetween(a, b)])),
  spread: spread.map((count) => [count, generateSpreadPinOrderKeys(count)]),
  implied: implied.map((ms) => [ms, activeOrderKeyAt(ms)]),
});

export const moves = (world, now) => {
  Date.now = () => Date.parse(now);
  const threads = Object.entries(world.servers).flatMap(([server, wire]) =>
    wire.map((one) => presentThreadShell(server, decode(one))));
  const scopedProjectKeys = world.scope === undefined ? null : new Set(world.scope);
  const partition = partitionThreadList({ threads, now, scopedProjectKeys, workingShelfEnabled: true });
  const threadByKey = new Map(threads.map((one) => [threadShellKey(one), one]));
  const writable = new Set(world.writable ?? Object.keys(world.servers));
  const reorderableKeys = new Set(
    threads.filter((one) => writable.has(one.environmentId)).map(threadShellKey));
  const { pinnedKeysById, activeKeysById } = deriveSidebarReorderKeys({
    enabled: true,
    threads,
    activeThreads: partition.activeThreads,
    visibleThreads: partition.visibleThreads,
    workingShelfEnabled: true,
    inboxReturnAt: () => undefined,
    draggableThreadKeys: reorderableKeys,
    threadByKey,
    operableEnvironments: writable,
  });
  const activeOrder = partition.activeThreads.map(threadShellKey);
  const pinnedOrder = partition.pinnedThreads.map(threadShellKey);
  const name = new Map(threads.map((one) => [threadShellKey(one), one.environmentId + " " + one.id]));
  const sections = [
    ["active", partition.activeThreads], ["pinned", partition.pinnedThreads],
    ["snoozed", partition.snoozedThreads], ["settled", partition.settledThreads],
    ["working", partition.workingThreads],
  ];
  return {
    active: activeOrder.map((key) => name.get(key)),
    moves: sections.flatMap(([section, listed]) =>
      listed.flatMap((moved) => {
        const activeKey = threadShellKey(moved);
        const others = activeOrder.filter((key) => key !== activeKey);
        return Array.from({ length: others.length + 1 }, (_, to) => {
          const order = [...others.slice(0, to), activeKey, ...others.slice(to)];
          const plan = planSidebarThreadDrop({
            activeKey,
            activeSection: section,
            activePinned: section === "pinned",
            activeSettled: section === "settled",
            supportsSettlement: true,
            target: { section: "active", activeOrder: order, pinnedOrder },
            pinnedOrder,
            pinnedKeysById,
            reorderableKeys,
            activeOrder,
            activeKeysById,
          });
          const writes = plan.kind === "move-active"
            ? plan.assignments.map(({ id, orderKey }) => [name.get(id), orderKey])
            : null;
          return [name.get(activeKey), to, writes];
        });
      })),
    // What handleThreadDragEnd sends for a drop among the pinned, or from them.
    drops: sections.slice(0, 2).flatMap(([section, listed]) =>
      listed.flatMap((moved) => {
        const activeKey = threadShellKey(moved);
        const pinnedRest = pinnedOrder.filter((key) => key !== activeKey);
        const activeRest = activeOrder.filter((key) => key !== activeKey);
        const spots = [
          ...Array.from({ length: pinnedRest.length + 1 }, (_, to) => ["pinned", to]),
          ...(section === "pinned" ? Array.from({ length: activeRest.length + 1 }, (_, to) => ["active", to]) : []),
        ];
        return spots.map(([spot, to]) => {
          const rest = spot === "pinned" ? pinnedRest : activeRest;
          const order = [...rest.slice(0, to), activeKey, ...rest.slice(to)];
          const plan = planSidebarThreadDrop({
            activeKey,
            activeSection: section,
            activePinned: section === "pinned",
            activeSettled: false,
            supportsSettlement: true,
            target: {
              section: spot,
              activeOrder: spot === "active" ? order : activeRest,
              pinnedOrder: spot === "pinned" ? order : pinnedRest,
            },
            pinnedOrder,
            pinnedKeysById,
            reorderableKeys,
            activeOrder,
            activeKeysById,
          });
          const step = (told, id, key) => (key === undefined ? [told, name.get(id)] : [told, name.get(id), key]);
          const keyWrites = plan.kind === "pin" ? plan.extraAssignments : plan.kind === "none" ? [] : plan.assignments;
          const steps = [
            ...(plan.kind === "move-active" && plan.unpin ? [step("unpin", activeKey)] : []),
            ...(plan.kind === "pin" ? [step("pin", activeKey, plan.orderKey)] : []),
            ...keyWrites.map(({ id, orderKey }) =>
              step(
                plan.kind === "move-active" ? "active" : threadByKey.get(id).pinnedAt == null ? "pin" : "pinned",
                id,
                orderKey,
              )),
          ];
          return [name.get(activeKey), spot, to, steps.length === 0 ? null : steps];
        });
      })),
  };
};
`,
  );
  const { keys, moves } = await import(at("program.mjs"));
  const answers = {
    now: NOW,
    keys: keys(BETWEEN, SPREAD, IMPLIED),
    worlds: WORLDS.map((world) => ({ ...world, expected: moves(world, NOW) })),
  };
  writeFileSync(new URL("expected/order.json", import.meta.url), `${JSON.stringify(answers)}\n`);
  for (const world of answers.worlds) {
    const drops = world.expected.drops.filter(([, , , steps]) => steps !== null);
    console.log(world.name, "drops", world.expected.drops.length, "sent", drops.length);
    const all = world.expected.moves;
    const written = all.filter(([, , writes]) => writes !== null);
    console.log(world.name, "moves", all.length, "written", written.length,
      "most keys at once", Math.max(0, ...written.map(([, , writes]) => writes.length)));
  }
});

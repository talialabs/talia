// Writes expected/thread_groups.json: where the web app puts the threads of groups in the one list
// of two servers, which headings and rows each part then has, which groups there are to join and
// what becomes of a typed name, run from the web app's own code. Needs
// `. scripts/upstream-env.sh`, then `node thread_groups.mjs`.
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { withPackages } from "./web.mjs";

const NOW = "2026-12-23T12:00:00.000Z";

const at = (hour, minute) => `2026-12-21T${String(hour).padStart(2, "0")}:${String(minute).padStart(2, "0")}:00.000Z`;

/** A thread as a server's list sends it. */
const thread = (id, rest = {}) => ({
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
  latestRunRequestedAt: at(10, 0),
  latestRunCompletedAt: at(10, 0),
  pendingRuntimeRequest: null,
  latestVisibleMessage: null,
  latestUserMessageAt: at(10, 0),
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

const group = (id, name, icon) => ({ group: { id, name, ...(icon ? { icon } : {}) } });
const TEAL = { kind: "lucide", name: "bug", color: "teal" };
const returned = (id, minute, rest = {}) =>
  thread(id, { latestRunRequestedAt: at(10, minute), latestRunCompletedAt: at(10, minute), ...rest });
const working = (id, minute, rest = {}) =>
  thread(id, {
    status: "running",
    activeRunId: "r",
    latestRunCompletedAt: null,
    latestRunRequestedAt: at(10, minute),
    latestUserAuthoredMessageAt: at(10, minute),
    ...rest,
  });
const pinned = (id, key, rest = {}) => thread(id, { pinnedAt: at(9, 0), pinOrderKey: key, ...rest });
const snoozed = (id, until, rest = {}) => thread(id, { snoozedUntil: until, snoozedAt: at(11, 0), ...rest });
const settled = (id, when, rest = {}) =>
  thread(id, { settledOverride: "settled", settledAt: when, ...rest });

const ui = group("g-ui", "UI work");
const api = group("g-api", "api", TEAL);
const pins = group("g-pins", "Kept");
const done = group("g-done", "Done with");
const late = group("g-late", "apart");

const SERVERS = {
  "env-a": [
    pinned("pin-lone", "b"),
    pinned("pin-of-group", "d", pins),
    pinned("pin-after", "f"),
    returned("kept-active", 2, pins),
    working("kept-working", 3, pins),
    returned("loose-new", 50),
    returned("ui-old", 10, ui),
    returned("loose-mid", 30),
    returned("api-mid", 25, group("g-api", "api")),
    working("ui-working", 45, ui),
    working("loose-working", 40),
    snoozed("snooze-loose", "2026-12-24T01:00:00.000Z"),
    snoozed("snooze-ui", "2026-12-25T09:00:00.000Z", ui),
    snoozed("snooze-late", "2026-12-24T09:00:00.000Z", late),
    snoozed("snooze-late-too", "2026-12-24T09:00:00.000Z", late),
    settled("done-loose", at(9, 50)),
    settled("done-first", at(9, 40), done),
    settled("done-between", at(9, 30)),
    settled("done-second", at(9, 20), done),
    settled("done-ui", at(9, 10), ui),
    // The oldest of a group holds its place also when settled: "held" stays low although
    // its other thread has only just returned.
    settled("held-first", at(9, 5), { ...group("g-held", "Held"), createdAt: at(6, 0) }),
    returned("held-new", 58, { ...group("g-held", "Held"), createdAt: at(7, 0) }),
    // The younger was placed by hand, the oldest was not.
    returned("moved-old", 12, { ...group("g-moved", "Moved"), createdAt: at(5, 0) }),
    returned("moved-young", 13, {
      ...group("g-moved", "Moved"),
      createdAt: at(9, 0),
      activeOrderKey: "mmm",
      activeOrderAt: at(10, 30),
    }),
    returned("moved-youngest", 57, { ...group("g-moved", "Moved"), createdAt: at(9, 30) }),
    // The oldest was placed by hand.
    returned("set-young", 59, { ...group("g-set", "Set"), createdAt: at(9, 0) }),
    returned("set-old", 14, {
      ...group("g-set", "Set"),
      createdAt: at(5, 30),
      activeOrderKey: "ccc",
      activeOrderAt: at(10, 30),
    }),
    returned("lone-set", 15, { activeOrderKey: "ggg", activeOrderAt: at(10, 30) }),
    pinned("keyed-late", "h", { ...group("g-keyed", "Keyed"), createdAt: at(8, 30) }),
    pinned("keyed-mid", "g", {}),
    pinned("keyed-early", "c", { ...group("g-keyed", "Keyed"), createdAt: at(8, 10) }),
    thread("free-new", { pinnedAt: at(9, 0), createdAt: at(9, 45) }),
    thread("free-of-group-young", { pinnedAt: at(9, 0), createdAt: at(9, 50), ...group("g-free", "Free") }),
    thread("free-of-group-old", { pinnedAt: at(9, 0), createdAt: at(4, 0), ...group("g-free", "Free") }),
    thread("free-old", { pinnedAt: at(9, 0), createdAt: at(4, 30) }),
  ],
  "env-b": [
    returned("api-far", 55, api),
    returned("far-loose", 5),
    returned("kept-far", 1, pins),
    settled("done-far", at(9, 45), done),
  ],
};

/** Which headings the user turned over, and which thread is open. */
const SEEN = [
  { name: "as it starts", toggled: [], open: null },
  { name: "closed", toggled: ["g-ui", "g-pins", "g-api"], open: "env-a ui-old" },
  { name: "opened shelves", toggled: ["snoozed:g-late", "settled:g-done", "g-late"], open: null },
  { name: "open in a closed shelf", toggled: [], open: "env-a done-second" },
];

const NAMES = ["  Release\t\nwork  ", "", " \u0007 ", "x".repeat(90), `${"y".repeat(79)}\u{1F600}z`, "\uFEFF bom \u00a0"];

await withPackages(async (dir) => {
  const program = join(dir, "packages/client-runtime/program.mjs");
  writeFileSync(
    program,
    `
import * as Schema from "effect/Schema";
import { OrchestrationV2ThreadShell } from "@t3tools/contracts";
import { partitionThreadList } from "./src/state/threadList.ts";
import { layoutThreadGroupSection } from "./src/state/threadListLayout.ts";
import { adjacentGroupMembers, createListedThreadGroupsCache, threadGroupIcons, threadGroupName } from "./src/state/threadGroups.ts";
import { presentThreadShell } from "./src/state/models.ts";

const decode = Schema.decodeUnknownSync(Schema.toCodecJson(OrchestrationV2ThreadShell));
const key = (one) => one.environmentId + " " + one.id;
export const names = (typed) => typed.map((one) => [one, threadGroupName(one)]);
export const answer = (servers, seen, now) => {
  const threads = Object.entries(servers).flatMap(([server, wire]) =>
    wire.map((one) => presentThreadShell(server, decode(one))));
  const groupIcons = threadGroupIcons(threads);
  const laidOut = (workingShelfEnabled) => {
  const partition = partitionThreadList({ threads, now, scopedProjectKeys: null, workingShelfEnabled });
  const parts = {
    pinned: partition.pinnedThreads,
    active: partition.activeThreads,
    working: partition.workingThreads,
    snoozed: partition.snoozedThreads,
    settled: adjacentGroupMembers(partition.settledThreads),
  };
  return {
    parts: Object.fromEntries(Object.entries(parts).map(([part, list]) => [part, list.map(key)])),
    seen: seen.map(({ name, toggled, open }) => ({
      name,
      toggled,
      open,
      lines: Object.fromEntries(Object.entries(parts).map(([part, list]) => {
        const laid = layoutThreadGroupSection({
          groupIcons, threads: list, section: part, startIndex: 0,
          toggledGroupKeys: new Set(toggled),
          selectedThreadKey: open === null ? null : open.replace(" ", ":"),
        });
        const lines = [];
        for (let at = 0; at <= laid.threads.length; at++) {
          for (const { index, heading } of laid.headings) {
            if (index !== at) continue;
            lines.push({ group: heading.group.id, count: heading.count, closed: heading.collapsed, open: heading.active });
          }
          if (at < laid.threads.length) lines.push(key(laid.threads[at]));
        }
        return [part, lines];
      })),
    })),
  };
  };
  return {
    listed: createListedThreadGroupsCache()(threads),
    ...laidOut(true),
    unshelved: laidOut(false),
  };
};
`,
  );
  const { answer, names } = await import(program);
  const answers = { now: NOW, servers: SERVERS, names: names(NAMES), ...answer(SERVERS, SEEN, NOW) };
  writeFileSync(new URL("expected/thread_groups.json", import.meta.url), `${JSON.stringify(answers, null, 1)}\n`);
  console.log(JSON.stringify(answers.parts, null, 1));
  console.log(JSON.stringify(answers.listed));
});

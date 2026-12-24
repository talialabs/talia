// Writes expected/remote.json: what the rows of several servers say of the tasks that one server's
// threads gave another's, as the `refurnish` fork of the web app has it (`createEnvironmentThreadShellAtoms`).
// Needs `. scripts/upstream-env.sh`, then `node remote.mjs`; see `refurnish.mjs` for where the fork is.
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { withPackages } from "./refurnish.mjs";

const program = `
import * as DateTime from "effect/DateTime";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity";
import { OrchestrationV2ThreadShell } from "@t3tools/contracts";
import { PrimaryConnectionTarget } from "./src/connection/model.ts";
import { isThreadWorking } from "./src/state/threadInbox.ts";
import { createEnvironmentThreadShellAtoms } from "./src/state/threadShell.ts";
import { resolveThreadListStatus } from "./src/state/threadStatus.ts";
const decode = Schema.decodeUnknownSync(Schema.toCodecJson(OrchestrationV2ThreadShell));
export const rows = (servers) => {
  const names = Object.keys(servers);
  const catalogValueAtom = Atom.make({
    isReady: true,
    entries: new Map(names.map((id) => [id, {
      target: new PrimaryConnectionTarget({ environmentId: id, label: id, httpBaseUrl: "https://example.test", wsBaseUrl: "wss://example.test" }),
      profile: Option.none(),
      enabled: true,
    }])),
  });
  const snapshotAtom = Atom.family((id) => Atom.make({
    schemaVersion: 1, snapshotSequence: 0, projects: [], archivedThreads: [],
    threads: servers[id].threads.map((one) => decode(one)),
  }));
  const threads = createEnvironmentThreadShellAtoms({
    catalogValueAtom,
    snapshotAtom,
    connectionPhaseAtom: Atom.family((id) => Atom.make(servers[id].phase)),
    shellStateAtom: Atom.family(() => Atom.make({ status: "live", removedAt: new Map() })),
    threadFamilyAtom: () => Atom.make(AsyncResult.initial()),
    hiddenThreadTagsAtom: () => Atom.make(null),
    threadGroupsEnabledAtom: () => Atom.make(true),
  });
  const registry = AtomRegistry.make();
  const found = {};
  for (const environmentId of names) {
    for (const { id } of servers[environmentId].threads) {
      const ref = { environmentId, threadId: id };
      const row = registry.get(threads.threadShellAtom(ref));
      const askedAt = (child) => (child.source.pendingRuntimeRequest ? DateTime.toEpochMillis(child.source.pendingRuntimeRequest.createdAt) : 0);
      const children = registry.get(threads.childThreadInputsAtom(ref));
      const newest = children.length === 0 ? null : children.reduce((latest, child) => (askedAt(child) > askedAt(latest) ? child : latest));
      found[environmentId + " " + id] = {
        asks: row.pendingSubagentRequest ?? null,
        status: resolveThreadListStatus(row),
        works: isThreadWorking(row),
        // Read only where the row asks for one below it.
        newest: row.pendingSubagentRequest == null || newest === null ? null : [newest.environmentId, newest.id, newest.title],
      };
    }
  }
  return found;
};
`;

const NOW = Date.parse("2026-12-23T12:00:00.000Z");
const ago = (minutes) => new Date(NOW - minutes * 60_000).toISOString();
const base = {
  projectId: "p", createdBy: "user", creationSource: "web", status: "completed", providerInstanceId: "claudeAgent",
  modelSelection: { instanceId: "claudeAgent", model: "claude-opus-5-5" }, runtimeMode: "full-access", interactionMode: "default",
  branch: null, worktreePath: null, lineage: { parentThreadId: null, relationshipToParent: null, rootThreadId: "root" },
  forkedFrom: null, activeProviderThreadId: null, latestRunId: "r", activeRunId: null, latestRunRequestedAt: ago(100),
  latestRunStartedAt: ago(99), latestRunCompletedAt: ago(90), pendingRuntimeRequest: null, latestVisibleMessage: null,
  latestUserMessageAt: ago(100), hasActionableProposedPlan: false, itemCount: 1, visibleItemCount: 1, settledOverride: null,
  settledAt: null, createdAt: ago(200), updatedAt: ago(90), lastVisitedAt: ago(1), archivedAt: null, deletedAt: null,
};
const thread = (id, ...rest) => Object.assign({ id, title: `Title of ${id}` }, ...rest);
const runs = { status: "running", activeRunId: "r", latestRunCompletedAt: null };
const request = (kind, asked) => ({
  pendingRuntimeRequest: { id: "q", kind, createdAt: ago(asked), responseCapability: { type: "live" } },
});
const from = (environmentId, threadId) => ({ delegatedFrom: { environmentId, threadId, title: "There" } });
const below = (parent) => ({
  lineage: { parentThreadId: parent, relationshipToParent: "subagent", rootThreadId: parent },
  creationSource: "mcp",
});
const aside = (parent) => ({
  lineage: { parentThreadId: parent, relationshipToParent: null, rootThreadId: parent, sideChat: true },
});
const waits = (rest) => ({ pendingBackgroundTasks: [{ taskId: "t", kind: "command", awaited: true, ...rest }] });
const step = waits({ needsUserAction: true, needsUserActionAt: ago(5) });

const two = (a, b, phase = "connected") => ({ a: { phase: "connected", threads: a }, b: { phase, threads: b } });
const parents = [
  thread("rests"),
  thread("works", runs),
  thread("waits", waits({})),
  // Not seen yet: one that was seen has no word in the list, though its status stays "failed".
  thread("failed", { status: "failed", lastError: "No", lastVisitedAt: ago(95) }),
  thread("guest", { pendingGuestMessageCount: 1 }),
  thread("asks", runs, request("command", 9)),
  thread("question", runs, request("user_input", 9)),
  thread("step", step),
  thread("step-over", { latestRunId: null }),
  thread("settled", { settledOverride: "settled", settledAt: ago(80) }),
];
/** Each parent with a task on the other server that is like this. */
const each = (...task) => parents.map(({ id }) => thread(`of-${id}`, from("a", id), ...task));
const stories = {
  "a task works": two(parents, each(runs)),
  "a task works on a server that is not reached": two(parents, each(runs), "offline"),
  "a task waits for a thread": two(parents, each(runs, { blockedOnThreadWait: true })),
  "a task is over": two(parents, each()),
  "a task waits for its own work": two(parents, each(waits({}))),
  "a task wants an approval": two(parents, each(runs, request("command", 7))),
  "a task has a question": two(parents, each(runs, request("user_input", 7))),
  "a task has a question on a server that is not reached": two(parents, each(runs, request("user_input", 7)), "reconnecting"),
  "a task asked before it was over": two(parents, each(request("command", 7))),
  "a task has a step for the user": two(parents, each(step)),
  "a task wants a sign-in": two(parents, each(runs, request("auth_refresh", 7))),
  "a subagent of a task asks": two(
    [thread("one"), thread("two"), thread("three", runs), thread("four")],
    [
      thread("task", from("a", "one"), runs),
      thread("sub", below("task"), runs, request("command", 8)),
      thread("quiet", from("a", "two"), runs),
      thread("sub-question", below("quiet"), runs, request("user_input", 8)),
      thread("both", from("a", "three"), runs, request("command", 9)),
      thread("sub-later", below("both"), runs, request("user_input", 6)),
      thread("idle", from("a", "four")),
      thread("side", aside("idle"), request("user_input", 4)),
    ],
  ),
  "the parent is a subagent or a side chat": two(
    [
      thread("top"),
      thread("middle", below("top"), runs),
      thread("host"),
      thread("side", aside("host")),
      thread("idle-top"),
      thread("idle-middle", below("idle-top")),
      thread("busy-top", runs),
      thread("idle-under-busy", below("busy-top")),
    ],
    [
      thread("task", from("a", "middle"), runs, request("command", 5)),
      thread("beside", from("a", "side"), runs, request("user_input", 5)),
      thread("question", from("a", "idle-middle"), runs, request("user_input", 5)),
      thread("answered", from("a", "idle-under-busy"), runs, request("user_input", 5)),
    ],
  ),
  "one parent, several tasks and a subagent": two(
    [thread("parent"), thread("local", below("parent"), runs, request("command", 9)), thread("weak", { latestRunRequestedAt: ago(1), latestRunCompletedAt: ago(0) }), thread("weak-local", below("weak"), runs, request("user_input", 9))],
    [
      thread("first", from("a", "parent"), runs, request("user_input", 8)),
      thread("second", from("a", "parent"), runs, request("command", 12)),
      thread("strong", from("a", "weak"), runs, request("command", 12)),
    ],
  ),
  "a task gave its work on, to a third server and back": {
    a: { phase: "connected", threads: [thread("start"), thread("back", from("c", "third"), runs, request("command", 3))] },
    b: { phase: "connected", threads: [thread("second", from("a", "start"))] },
    c: { phase: "connected", threads: [thread("third", from("b", "second"))] },
  },
  "two threads that gave each other work": two(
    [thread("one", from("b", "two"), request("command", 3), runs)],
    [thread("two", from("a", "one"))],
  ),
  "a parent that is not known, and one of the same server": two(
    [thread("here"), thread("task-here", from("a", "here"), runs, request("command", 3))],
    [thread("lost", from("a", "gone"), runs, request("command", 3)), thread("far", from("z", "gone"), runs)],
  ),
};

await withPackages(async (dir) => {
  const file = join(dir, "packages/client-runtime/program.ts");
  writeFileSync(file, program);
  const { rows } = await import(file);
  const whole = ({ phase, threads }) => ({ phase, threads: threads.map((one) => ({ ...base, ...one })) });
  const answers = {
    base,
    stories: Object.entries(stories).map(([name, servers]) => ({
      name,
      servers,
      rows: rows(Object.fromEntries(Object.entries(servers).map(([id, server]) => [id, whole(server)]))),
    })),
  };
  const text = JSON.stringify(answers).replace(/\{"(id|name)":/g, '\n{"$1":').replace(/,"(servers|rows|stories)":/g, ',\n"$1":');
  JSON.parse(text);
  writeFileSync(new URL("expected/remote.json", import.meta.url), `${text}\n`);
  for (const { name, rows } of answers.stories) {
    console.log(`${name}: ${Object.entries(rows).map(([key, row]) => `${key}=${row.status}${row.works ? "*" : ""}${row.asks ? `(${row.asks} ${row.newest?.[1]})` : ""}`).join(", ")}`);
  }
});

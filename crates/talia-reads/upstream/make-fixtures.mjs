// Writes tests/fixtures/*.json: the rows of a database upstream's projection
// store built, and what upstream answered to a list of reads on it.
//
//   . scripts/upstream-env.sh && scripts/heavy node crates/talia-reads/upstream/make-fixtures.mjs
import * as NodeFS from "node:fs";
import * as NodeURL from "node:url";

import { commandReads, edgeFilterReads, stopReads } from "./filters.mjs";
import { FIELDS, run } from "./oracle.mjs";
import {
  edgeEvents,
  edgeOutbox,
  recording,
  recoveryScenario,
  turnStartScenario,
  unreadSteersScenario,
} from "./scenarios.mjs";

const read = (name, rest) => ({ read: name, ...rest });
const records = (threadId, fields, filter) => read("threadRecords", { threadId, fields, filter });

/** The reads every thread of every database is asked. */
function plainReads(threadId) {
  return [
    read("findThread", { threadId }),
    records(threadId, FIELDS),
    records(threadId, []),
    records(threadId, ["messages"]),
    records(threadId, ["messages", "turnItems"]),
    records(threadId, ["runs", "nodes", "providerThreads"]),
    read("nextTurnItemOrdinal", { threadId }),
    read("appOwnedChildren", { threadId }),
    read("hasUnsettledCapture", { threadId }),
    read("messageCount", { threadId }),
    read("liveNestedThreads", { threadId }),
    read("recoveryRecords", { threadId }),
  ];
}

const runsOf = (events, threadId) =>
  events
    .filter((event) => event.type === "run.created" && event.threadId === threadId)
    .map((event) => event.payload.id);

const threadsOf = (events) => [
  ...new Set(events.filter((event) => event.type === "thread.created").map((e) => e.threadId)),
];

function scenario(name, events, outbox, more = () => []) {
  const calls = [
    ...turnStarts(events),
    ...threadsOf(events).flatMap((threadId) => [
      ...plainReads(threadId),
      ...commandReads(threadId, runsOf(events, threadId)),
      ...stopReads(events, threadId),
    ]),
    ...plainReads("thread:none"),
    ...more(),
  ];
  return { name, events, outbox, calls };
}

const edgeReads = () => [
  ...["item:u1", "item:cmd6", "item:notice", "item:notice-detail", "item:notice-blank"].map(
    (itemId) => read("turnItem", { threadId: "thread:main", itemId }),
  ),
  read("turnItem", { threadId: "thread:main", itemId: "item:notice-none" }),
  read("turnItem", { threadId: "thread:other", itemId: "item:u1" }),
  read("turnItem", { threadId: "thread:main", itemId: "item:none" }),
  ...edgeFilterReads(),
  ...[...edgeOutbox.map((effect) => effect.effectId), "effect:none"].flatMap((effectId) => [
    read("effectIsUnsettled", { threadId: "thread:main", effectId }),
    read("commandHasUnsettledEffects", {
      threadId: "thread:main",
      commandId: `command:${effectId}`,
    }),
  ]),
];

/** The turn start of each run of every thread. */
const turnStarts = (events) =>
  threadsOf(events).flatMap((threadId) =>
    runsOf(events, threadId).map((runId) => read("turnStart", { threadId, runId })),
  );

const turnStart = turnStartScenario();
const recovery = recoveryScenario();

/** A read about all threads: once per scenario, from any of them. */
const folderUsers = read("folderUsers", { threadId: "thread:none" });

const scenarios = [
  scenario("edges", edgeEvents(), edgeOutbox, edgeReads),
  ...[
    ["subagent", "claudeAgent/subagent.json"],
    ["queued-turn", "claudeAgent/queued_turn.json"],
    ["rollback", "claudeAgent/thread_rollback.json"],
    ["fork", "kiro/kiro_fork_from_turn.json"],
  ].map(([name, path]) => {
    const events = recording(path);
    // What a thread shows, the history of the thread it was forked from too.
    const shown = () => threadsOf(events).map((threadId) => read("visibleItems", { threadId }));
    return scenario(name, events, [], name === "fork" ? shown : undefined);
  }),
  { name: "turn-start", events: turnStart.events, calls: turnStart.calls },
  { name: "recovery", ...recovery },
  { name: "unread-steers", ...unreadSteersScenario() },
];

const directory = NodeURL.fileURLToPath(new URL("../tests/fixtures/", import.meta.url));
NodeFS.mkdirSync(directory, { recursive: true });
for (const each of scenarios) {
  // The reads of two runs are often the same one.
  const calls = [...new Map([...each.calls, folderUsers].map((call) => [JSON.stringify(call), call])).values()];
  const result = await run({ ...each, calls });
  // One row, one string and one call to a line, so that a change reads as one.
  const lines = (values) => values.map((value) => JSON.stringify(value)).join(",\n");
  const tables = Object.entries(result.tables)
    .map(
      ([table, { columns, rows }]) =>
        `${JSON.stringify(table)}:{"columns":${JSON.stringify(columns)},"rows":[\n${lines(rows)}\n]}`,
    )
    .join(",\n");
  NodeFS.writeFileSync(
    `${directory}${each.name}.json`,
    `{"tables":{\n${tables}\n},\n"strings":[\n${lines(result.strings)}\n],\n"calls":[\n${lines(result.calls)}\n]}\n`,
  );
  console.log(each.name, result.calls.length, "reads");
}

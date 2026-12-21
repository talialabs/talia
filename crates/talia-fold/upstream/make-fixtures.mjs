// Runs the scenarios through upstream's event sink and projection and records
// what it wrote. Regenerate with:
//   . scripts/upstream-env.sh && scripts/heavy node crates/talia-fold/upstream/make-fixtures.mjs
//
// A fixture keeps every row and record once, in `strings`; the states name them
// by index. After each write it has the projection tables that changed (every
// row, byte for byte), the search vocabulary, and upstream's in-memory fold of
// the threads the write touched.
import * as NodeFs from "node:fs";
import * as NodeOs from "node:os";
import * as NodePath from "node:path";
import * as NodeURL from "node:url";

import { dump } from "../../talia-store/upstream/dump.mjs";
import { conversationScenarios } from "./conversation.mjs";
import {
  Effect,
  EventSink,
  ProjectionStore,
  Schema,
  codexSupport,
  contracts,
  run,
  sinkLayer,
} from "./lib.mjs";
import { restScenarios } from "./rest.mjs";

const decodeEvent = Schema.decodeUnknownSync(contracts.OrchestrationV2DomainEventJson);
const encodeEvent = Schema.encodeSync(contracts.OrchestrationV2DomainEventJson);
const encodeProjection = Schema.encodeSync(contracts.OrchestrationV2ThreadProjectionJson);
const capabilities = Schema.encodeSync(contracts.OrchestrationV2ProviderCapabilities)(
  codexSupport.CodexProviderCapabilities,
);

const PROJECTION = /^(orchestration_v2_|pending_settle_scripts)/;

const record = async ({ name, writes }, directory) => {
  const file = NodePath.join(directory, `${name}.sqlite`);
  const strings = [];
  const indexes = new Map();
  const ref = (text) => {
    if (!indexes.has(text)) indexes.set(text, strings.push(text) - 1);
    return indexes.get(text);
  };
  const recorded = [];
  const previous = new Map();
  const projections = new Map();

  const program = Effect.gen(function* () {
    const sink = yield* EventSink.EventSinkV2;
    for (const [number, write] of writes.entries()) {
      const events = write.events.map((event) => {
        try {
          return decodeEvent(event);
        } catch (error) {
          throw new Error(`${name} write ${number} ${event.type}: ${error.message}`);
        }
      });
      const committed = yield* sink.write({
        commandId: `command:${number}`,
        events,
        ...(write.moveTurnItemToEnd ? { moveTurnItemToEnd: write.moveTurnItemToEnd } : {}),
      });
      if (committed.length !== events.length) {
        throw new Error(`${name} write ${number}: ${committed.length} events committed`);
      }

      const state = dump(file);
      const tables = {};
      const names = new Set([...Object.keys(state.tables), ...previous.keys()]);
      for (const table of [...names].filter((table) => PROJECTION.test(table)).sort()) {
        const rows = state.tables[table] ?? [];
        const text = rows.join("\n");
        if ((previous.get(table) ?? "") === text) continue;
        previous.set(table, text);
        tables[table] = rows.map(ref);
      }
      const search = Object.fromEntries(
        Object.entries(state.search).map(([index, words]) => [index, ref(words.join("\n"))]),
      );

      const touched = new Set();
      for (const { event } of committed) {
        const current = projections.get(event.threadId);
        if (current === undefined && event.type !== "thread.created") continue;
        projections.set(
          event.threadId,
          ProjectionStore.applyToProjection(
            current ?? ProjectionStore.emptyProjection(event),
            event,
          ),
        );
        touched.add(event.threadId);
      }
      const records = {};
      for (const threadId of touched) {
        const { thread, updatedAt, visibleTurnItems, ...lists } = encodeProjection(
          projections.get(threadId),
        );
        records[threadId] = { thread: ref(JSON.stringify(thread)) };
        for (const [list, values] of Object.entries(lists)) {
          if (values.length > 0) {
            records[threadId][list] = values.map((value) => ref(JSON.stringify(value)));
          }
        }
      }

      recorded.push({
        events: events.map((event) => encodeEvent(event)),
        ...(write.moveTurnItemToEnd ? { moveTurnItemToEnd: write.moveTurnItemToEnd } : {}),
        sequences: committed.map((stored) => stored.sequence),
        ordinals: committed.flatMap(({ event }) =>
          event.type === "turn-item.updated" ? [event.payload.ordinal] : [],
        ),
        tables,
        search,
        records,
      });
    }
  });
  await run(program, sinkLayer(file));
  return { writes: recorded, strings };
};

const here = NodePath.dirname(NodeURL.fileURLToPath(import.meta.url));
const output = NodePath.join(here, "../tests/fixtures");
const directory = NodeFs.mkdtempSync(NodePath.join(NodeOs.tmpdir(), "talia-fold-"));
try {
  NodeFs.mkdirSync(output, { recursive: true });
  for (const scenario of [...conversationScenarios(capabilities), ...restScenarios()]) {
    const fixture = await record(scenario, directory);
    NodeFs.writeFileSync(
      NodePath.join(output, `${scenario.name}.json`),
      `${JSON.stringify(fixture)}\n`,
    );
    console.log(`${scenario.name}: ${fixture.writes.length} writes`);
  }
} finally {
  NodeFs.rmSync(directory, { recursive: true, force: true });
}

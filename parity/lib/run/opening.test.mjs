// What may be left out where a session is opened, and that nothing else is, as
// scenario 67 compares its two sides.
import assert from "node:assert/strict";
import { test } from "node:test";

import scenario from "../../scenarios/67-muse-failures.mjs";
import { asCompared } from "./ascompared.mjs";
import { judge } from "./verdict.mjs";

const AT = "2026-01-01T00:00:00.000Z";
const LATER = "2026-01-01T00:00:01.000Z";
const thread = (status, updatedAt = AT) => ({ id: "provider-thread:a", appThreadId: "thread", status, lastRunOrdinal: 1, updatedAt });

const stored = (type, payload, of = { run_id: "run:1", node_id: "node:1" }) => ({ type, payload, of });
const start = (n) => [
  stored("run.created", { id: `run:${n}`, threadId: "thread", status: "starting" }),
  stored("provider-session.attached", { id: "session", threadId: "thread" }, {}),
  stored("provider-thread.updated", thread("active"), {}),
  stored("run.updated", { id: `run:${n}`, threadId: "thread", status: "running" }),
  stored("node.updated", { id: `node:${n}`, status: "running" }),
];
const end = (n) => [
  stored("provider-turn.updated", { id: `turn:${n}`, status: "running" }),
  stored("provider-turn.updated", { id: `turn:${n}`, status: "failed" }),
  stored("provider-thread.updated", thread("idle", LATER), {}),
  stored("run.updated", { id: `run:${n}`, threadId: "thread", status: "failed" }),
];
const report = stored("provider-thread.updated", thread("idle", LATER), {});
const usual = [...start(1), ...end(1)];
const heard = [...start(1), report, ...end(1)];

// The records of a side that stored these events and told a client of each.
function side(events) {
  const rows = events.map(({ type, payload, of }) => ({ event_type: type, command_id: "send", stream_version: 1, ...of, payload_json: payload }));
  const types = [...new Set(events.map(({ type }) => type))].sort();
  const items = events.map(({ type, payload, of }, index) => ({ kind: "event", sequence: index + 1, event: { type, runId: of.run_id, payload } }));
  const records = [
    { label: "thread", kind: "stream", rows: [], value: { items } },
    { label: "db orchestration_v2_projection_metadata", kind: "db", rows: [], value: [{ last_sequence: events.length }] },
    { label: "event order", kind: "db", rows: [], value: events.map(({ type }, index) => `${index + 1} ${type}`) },
    ...types.map((type) => ({ label: `event ${type}`, kind: "event", rows: [], value: rows.filter((row) => row.event_type === type) })),
  ];
  return { records, port: 1, dir: "/sandbox", startMs: Date.parse(AT) - 1000, endMs: Date.parse(LATER) + 1000, head: "head" };
}

const red = (upstream, target) =>
  judge(asCompared(side(upstream), scenario), asCompared(side(target), scenario), [])
    .filter(({ status }) => status !== "pass")
    .map(({ label }) => label);

test("the report of an opened session is left out, whichever side stored it", () => {
  assert.deepEqual(red(usual, usual), []);
  assert.deepEqual(red(heard, usual), []);
  assert.deepEqual(red(usual, heard), []);
  assert.deepEqual(red([...heard, ...start(2), ...end(2)], [...usual, ...start(2), report, ...end(2)]), []);
});

test("what is no such report is a difference", () => {
  const instead = (payload) => [...start(1), { ...report, payload }, ...end(1)];
  assert.notDeepEqual(red(usual, instead(thread("active", LATER))), [], "another status");
  assert.notDeepEqual(red(usual, instead({ ...thread("idle", LATER), lastRunOrdinal: 2 })), [], "it says something else too");
  assert.notDeepEqual(red(usual, [...start(1), report, report, ...end(1)]), [], "a second one");
  assert.notDeepEqual(red(usual, [start(1)[0], report, ...start(1).slice(1), ...end(1)]), [], "before the run is running");
  const kept = (events) => events.filter(({ type }) => type !== "provider-session.attached");
  assert.notDeepEqual(red(kept(usual), kept(heard)), [], "no session was opened");
});

test("faults elsewhere in the scenario are seen, beside such a report too", () => {
  const completed = (events) =>
    events.flatMap((event) => (event.type === "run.updated" && event.payload.status === "failed" ? [{ ...event, payload: { ...event.payload, status: "completed" } }, event] : [event]));
  const twice = (events) => events.flatMap((event) => [event, event]);
  for (const target of [usual, heard]) {
    assert.notDeepEqual(red(heard, completed(target)), [], "a failed run is first told as completed");
    assert.notDeepEqual(red(heard, twice(target)), [], "every event twice");
    for (const gone of ["run_id", "node_id", "command_id"]) {
      const without = target.map((event) => ({ ...event, of: { ...event.of, [gone]: undefined } }));
      assert.notDeepEqual(red(heard, without), [], `events without their ${gone}`);
    }
  }
});

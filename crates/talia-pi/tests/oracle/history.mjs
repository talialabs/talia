// Writes tests/fixtures/history.json: what upstream's own functions make of Pi
// session trees, and of where a rollback cuts them. The trees are drawn from a
// seeded generator, so a run writes the same file.
import * as fs from "node:fs";
import { bare, crate, exposing, load } from "./upstream.mjs";

const file = "packages/provider-pi/src/server/adapter.ts";
exposing(file, [
  "piSessionListing",
  "walkPiBranch",
  "piForkBoundary",
  "piUncapturedForkEntry",
  "piRetainedCheckpoint",
  "piSameHistory",
]);
const pi = await load(file);
const { DateTime } = await bare("effect");

let seed = 11;
const roll = (sides) => {
  seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
  return Math.floor((seed / 2 ** 32) * sides);
};
const pick = (list) => list[roll(list.length)];
const at = (second) => `2026-01-01T00:00:${String(second).padStart(2, "0")}.000Z`;

/** Entries in the order they were written, each after an earlier one. */
function tree() {
  const entries = [];
  const count = roll(8);
  let second = roll(10);
  for (let index = 0; index < count; index += 1) {
    second += roll(8);
    const parent = index === 0 || roll(12) === 0 ? null : entries[index - 1 - (roll(4) === 0 ? roll(index) : 0)].id;
    const kind = pick(["user", "user", "assistant", "assistant", "label"]);
    entries.push({
      id: `e${index}`,
      parentId: parent,
      ...(kind === "label" ? { type: "label" } : { type: "message", message: { role: kind } }),
      ...(roll(15) === 0 ? {} : { timestamp: at(Math.min(second, 59)) }),
    });
  }
  const data = { entries, leafId: count === 0 || roll(10) === 0 ? null : pick(entries.slice(-3)).id };
  if (count > 1 && roll(20) === 0) data.entries.push(entries[0]);
  if (roll(20) === 0) delete data.leafId;
  if (count > 0 && roll(20) === 0) delete entries[roll(count)].parentId;
  return data;
}

const anyId = (data) => (roll(8) === 0 ? "gone" : (pick(data.entries)?.id ?? "gone"));
const ref = (nativeId, strength = "strong") => ({ driver: "pi", nativeId, strength });

function turns(data) {
  let second = roll(15);
  return Array.from({ length: 1 + roll(4) }, (_, index) => {
    const startedAt = roll(8) === 0 ? null : at(Math.min(second, 59));
    second += roll(15);
    const completedAt = roll(8) === 0 ? null : at(Math.min(second, 59));
    const native = pick(["entry", "entry", "weak", "none", "nameless"]);
    const thread = pick(["a", "a", "b", "null", "absent"]);
    return {
      id: `turn-${index + 1}`,
      providerThreadId: "thread",
      nodeId: `node-${index + 1}`,
      runAttemptId: null,
      nativeTurnRef:
        native === "entry"
          ? ref(anyId(data))
          : native === "weak"
            ? ref("made-up", "weak")
            : native === "nameless"
              ? ref(null)
              : null,
      ...(thread === "absent" ? {} : { nativeThreadRef: thread === "null" ? null : ref(`/s/${thread}.jsonl`) }),
      ordinal: index + 1,
      status: "completed",
      startedAt,
      completedAt,
    };
  });
}

const time = (text) => (text === null ? null : DateTime.makeUnsafe(text));
const read = (turn) => ({ ...turn, startedAt: time(turn.startedAt), completedAt: time(turn.completedAt) });

const cases = [];
for (let index = 0; index < 300; index += 1) {
  const data = tree();
  const listing = pi.piSessionListing(data);
  const one = { data, listed: listing !== null };
  if (listing !== null) {
    const stop = roll(3) === 0 ? null : anyId(data);
    const from = roll(3) === 0 ? anyId(data) : listing.leafId;
    const walk = pi.walkPiBranch(listing.entries, from, stop);
    one.walk = { from, stop, result: walk === null ? null : { users: walk.userEntryIds, reachedStop: walk.reachedStop } };

    const target = anyId(data);
    const completed = roll(5) === 0 ? undefined : Date.parse(at(roll(50)));
    one.retained = {
      target,
      completed: completed ?? null,
      result: pi.piRetainedCheckpoint(listing, target, completed) ?? null,
    };

    // The same tree after a fork: labels moved to the leaf, or a shorter path.
    const other = structuredClone(data);
    if (roll(2) === 0) other.entries.push({ id: "l", parentId: other.leafId, type: "label" });
    const otherListing = pi.piSessionListing(other);
    if (otherListing !== null) {
      const head = roll(2) === 0 ? listing.leafId : anyId(data);
      const otherHead = roll(2) === 0 && other.entries.at(-1)?.id === "l" ? "l" : head;
      one.same = { other, head, otherHead, result: pi.piSameHistory(listing, head, otherListing, otherHead) };
    }

    const recorded = turns(data);
    const chosen = roll(recorded.length + 1) - 1;
    const sessionFile = roll(3) === 0 ? "/s/a.jsonl" : undefined;
    const created = at(roll(20));
    const boundary = pi.piForkBoundary({
      target:
        chosen < 0 ? { type: "thread_start" } : { type: "provider_turn", providerTurn: read(recorded[chosen]) },
      providerThreadTurns: recorded.map(read),
      sessionFile,
    });
    one.boundary = {
      turns: recorded,
      target: chosen < 0 ? null : chosen,
      file: sessionFile ?? null,
      created,
      type: boundary.type,
      ordinal: boundary.type === "nothing" ? null : boundary.turn.ordinal,
      entry: boundary.type === "entry" ? boundary.entryId : null,
      found:
        boundary.type === "uncaptured"
          ? (pi.piUncapturedForkEntry(listing, boundary, DateTime.makeUnsafe(created)) ?? null)
          : null,
    };
  }
  cases.push(one);
}

fs.writeFileSync(`${crate}tests/fixtures/history.json`, `${JSON.stringify(cases)}\n`);

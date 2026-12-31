// A Stop that ends an agent's process has two writers for the end of the tool
// call it cuts off: the agent's adapter, and the release of the session, which
// ends what it still finds open. Which is stored first is chance, so upstream
// writes that end once, or a second time as the release's copy: of the turn
// item alone, or of it and its node. A scenario where that happens names the
// turn item types in `endedTwice`, with the reason. The copy is then left out,
// and the events after it are counted without it.
import { isDeepStrictEqual } from "node:util";

import { payloadOf, withoutEvents } from "./without.mjs";

// What the release copies: the open thing, with only its end filled in.
const beyondTheEnd = ({ status: _status, completedAt: _completedAt, updatedAt: _updatedAt, ...rest }) => rest;

/** Where in `events` the release's copy of an end of `id` is, or -1. */
function copyOf(events, id) {
  let open;
  const ends = [];
  for (const [index, event] of events.entries()) {
    const payload = payloadOf(event);
    if (payload.id !== id) continue;
    if (payload.completedAt === null) open = payload;
    else if (payload.status === "interrupted") ends.push([index, payload]);
  }
  if (!open || ends.length < 2) return -1;
  const copy = ends.findLast(([, end]) => isDeepStrictEqual(beyondTheEnd(end), beyondTheEnd(open)));
  return copy ? copy[0] : -1;
}

/** Each release's copy, as `[event type, index among those of the type]`. */
function copies(records, types) {
  const events = (type) => records.find((record) => record.label === `event ${type}`)?.value ?? [];
  const items = events("turn-item.updated");
  const cut = new Map(items.map(payloadOf).filter((item) => types.has(item.type)).map((item) => [item.id, item.nodeId]));
  return [...cut].flatMap(([itemId, nodeId]) => {
    const item = copyOf(items, itemId);
    if (item < 0) return [];
    const node = copyOf(events("node.updated"), nodeId);
    return [["turn-item.updated", item], ...(node < 0 ? [] : [["node.updated", node]])];
  });
}

/** A side as if the release had written no copy. */
export const withoutSecondEnds = (side, endedTwice) => withoutEvents(side, copies(side.records, new Set(Object.keys(endedTwice))));

// A Stop that ends an agent's process has two writers for the end of the tool
// call it cuts off: the agent's adapter, and the release of the session, which
// ends what it still finds open. Which is stored first is chance, so upstream
// writes that end once, or a second time as the release's copy: of the turn
// item alone, or of it and its node. A scenario where that happens names the
// turn item types in `endedTwice`, with the reason. The copy is then left out,
// and the events after it are counted without it.
import { isDeepStrictEqual } from "node:util";

const payloadOf = (event) => (typeof event.payload_json === "string" ? JSON.parse(event.payload_json) : event.payload_json);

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
export function withoutSecondEnds(side, endedTwice) {
  const found = copies(side.records, new Set(Object.keys(endedTwice)));
  if (found.length === 0) return side;
  const order = side.records.find((record) => record.label === "event order").value.map((line) => line.split(" "));
  const gone = new Set(found.map(([type, index]) => Number(order.filter((line) => line[1] === type)[index][0])));
  const at = (sequence) => sequence - [...gone].filter((one) => one <= sequence).length;
  const counted = (value, key) => (typeof value?.[key] === "number" ? { ...value, [key]: at(value[key]) } : value);

  const records = side.records.map((record) => {
    const { kind, label, value } = record;
    if (label === "event order") {
      const kept = order.filter(([sequence]) => !gone.has(Number(sequence)));
      return { ...record, value: kept.map(([sequence, type]) => `${at(Number(sequence))} ${type}`) };
    }
    if (kind === "event") {
      const type = label.replace(/^event /, "");
      const out = new Set(found.filter(([of]) => of === type).map(([, index]) => index));
      return out.size === 0 ? record : { ...record, value: value.filter((_, index) => !out.has(index)) };
    }
    if (kind === "stream" && Array.isArray(value.items)) {
      const items = value.items.filter((item) => !(item?.kind === "event" && gone.has(item.sequence)));
      return { ...record, value: { ...value, items: items.map((item) => counted(counted(item, "sequence"), "snapshotSequence")) } };
    }
    if (kind === "rpc" && value?.exit?.value) {
      return { ...record, value: { ...value, exit: { ...value.exit, value: counted(value.exit.value, "sequence") } } };
    }
    if (kind === "db" && Array.isArray(value)) {
      return { ...record, value: value.map((row) => counted(counted(row, "last_sequence"), "result_sequence")) };
    }
    return record;
  });
  return { ...side, records };
}

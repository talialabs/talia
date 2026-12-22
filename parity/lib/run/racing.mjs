// Events that two writers store at the same time, each in its own order. A
// scenario names the types whose place among the others says nothing:
//
//   racing: { "provider-session.updated": "why" }
//
// Everything about such an event is still compared, and its order among those
// of its type in one thread, but not where it stands between the others. So the
// numbers that count events are left out for the whole scenario.
const LEFT_OUT = "<racing>";

const last = (items, races) => [...items.filter((item) => !races(item)), ...items.filter(races)];

// An event's own number in a stream, and a snapshot's number of the events before it.
const uncounted = (item) =>
  ["sequence", "snapshotSequence"].reduce((out, key) => (out && key in out ? { ...out, [key]: LEFT_OUT } : out), item);

function settled(record, types) {
  const { value } = record;
  if (record.kind === "stream") {
    const items = last(value.items, (item) => item?.kind === "event" && types.has(item.event.type));
    return { ...record, value: { ...value, items: items.map(uncounted) } };
  }
  if (record.label === "event order") {
    const names = value.map((line) => line.split(" ")[1]);
    return { ...record, value: last(names, (name) => types.has(name)) };
  }
  if (record.kind === "event") {
    const events = value.map((event) => ({ ...event, stream_version: LEFT_OUT }));
    return { ...record, value: events, unordered: types.has(record.label.replace(/^event /, "")) };
  }
  if (record.label === "db orchestration_v2_command_receipts" || record.label === "db orchestration_command_receipts") {
    if (!Array.isArray(value)) return record;
    return { ...record, value: value.map((receipt) => ({ ...receipt, result_sequence: LEFT_OUT })) };
  }
  return record;
}

// Whether a text and the turn item that mirrors it reach a client as one delta
// or as two depends on whether the server read both events in one go. Always
// compared as two, with their times always there.
function apart(item) {
  if (item?.kind !== "text-delta") return [item];
  const { mirrorItemId, mirrorUpdatedAt, ...delta } = item;
  delta.updatedAt ??= delta.occurredAt;
  if (!mirrorItemId) return [delta];
  const mirror = { ...delta, target: "turn-item", id: mirrorItemId, updatedAt: mirrorUpdatedAt ?? delta.updatedAt };
  return [{ ...delta, sequence: delta.sequence - 1 }, mirror];
}

const unbatched = (record) =>
  record.kind === "stream" && Array.isArray(record.value.items)
    ? { ...record, value: { ...record.value, items: record.value.items.flatMap(apart) } }
    : record;

/** The records of a side as they are compared. */
export function withoutRaces(side, racing) {
  const records = side.records.map(unbatched);
  if (!racing) return { ...side, records };
  const types = new Set(Object.keys(racing));
  return { ...side, records: records.map((record) => settled(record, types)) };
}

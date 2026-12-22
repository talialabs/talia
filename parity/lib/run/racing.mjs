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

function settled(record, types) {
  const { value } = record;
  if (record.kind === "stream") {
    const items = last(value.items, (item) => item?.kind === "event" && types.has(item.event.type));
    return { ...record, value: { ...value, items: items.map((item) => ("sequence" in item ? { ...item, sequence: LEFT_OUT } : item)) } };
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

/** The records of a side as they are compared. */
export function withoutRaces(side, racing) {
  if (!racing) return side;
  const types = new Set(Object.keys(racing));
  return { ...side, records: side.records.map((record) => settled(record, types)) };
}

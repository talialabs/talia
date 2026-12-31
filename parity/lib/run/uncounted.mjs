// For a scenario whose number of events is not upstream's own to say: its
// writer keeps one of two snapshots of a thing that wait for it together
// (`ProviderCommitBatch`), so how many it stores depends on how busy the machine
// is. Such a scenario says why in `uncounted`, and then the state at the end and
// the kinds of events are compared, not their number:
//
//   - the tables, without the numbers that count events,
//   - of a stream, the last thing told of each thing it told of,
//   - of the stored events, which types there are.
//
// So a wrong state in between, an event stored twice and one that lost its run
// are not seen. For one event more or less, leave out that event (`opening.mjs`,
// `twice.mjs`) and not the count.
const LEFT_OUT = "<uncounted>";

const unnumbered = (value) => {
  if (Array.isArray(value)) return value.map(unnumbered);
  if (value === null || typeof value !== "object") return value;
  return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, /sequence$/i.test(key) ? LEFT_OUT : unnumbered(item)]));
};

// In the order in which the things were first told of, which the writer keeps.
const latest = (items) => {
  const told = new Map();
  for (const [index, item] of items.entries()) {
    if (item?.kind !== "event") told.set(index, item);
    else {
      const { type, payload } = item.event;
      told.set(`${type} ${payload?.id ?? JSON.stringify(payload)}`, { kind: "event", event: { type, payload } });
    }
  }
  return [...told.values()];
};

const distinct = (names) => [...new Set(names)].sort();

function reduced(record) {
  const { label, kind, value } = record;
  if (label === "event order") return { ...record, value: distinct(value.map((line) => line.split(" ")[1])) };
  if (kind === "event") return { ...record, value: distinct(value.map((event) => event.event_type)), unordered: false };
  if (kind === "stream" && Array.isArray(value.items)) return { ...record, value: unnumbered({ ...value, items: latest(value.items) }) };
  return { ...record, value: unnumbered(value) };
}

/** The records of a side as they are compared. */
export const uncounted = (side) => ({ ...side, records: side.records.map(reduced) });

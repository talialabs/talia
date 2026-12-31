// Leaving single events out of the records of a side: wherever they are told of,
// and the events after them are counted without them.
export const payloadOf = (event) => (typeof event.payload_json === "string" ? JSON.parse(event.payload_json) : event.payload_json);

/** A side as if the events of `found`, each `[event type, index among those of the type]`, had not been stored. */
export function withoutEvents(side, found) {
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

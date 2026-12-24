// A tool call that is lost with its agent's process is ended by whoever comes
// first: the release of the session ends its turn item and its node, the run
// only the turn item, and then nobody ends the node any more. A scenario where
// that happens says why in `racingNodeEnds`, and whether the node of an
// interrupted call was ended is then not compared:
//
//   racingNodeEnds: "why"
//
// Everything else of the node is, and that there is no third outcome. The end
// is an event of its own, so such a scenario is compared `uncounted` too.
const LEFT_OUT = "<racing>";

const ends = (status) => status === "running" || status === "interrupted";

function neutral(value) {
  if (Array.isArray(value)) return value.map(neutral);
  if (value === null || typeof value !== "object") return value;
  const out = Object.fromEntries(Object.entries(value).map(([key, item]) => [key, neutral(item)]));
  if (out.kind !== "tool_call" || !ends(out.status)) return out;
  // As an event and in a snapshot, and as a row of the table.
  for (const key of ["status", "completedAt", "completed_at"]) if (key in out) out[key] = LEFT_OUT;
  return out;
}

/** The records of a side without the ends of its interrupted tool calls' nodes. */
export function withoutNodeEnds(side, racingNodeEnds) {
  return racingNodeEnds ? { ...side, records: side.records.map(neutral) } : side;
}

// Muse's adapter reports the thread `idle` when it opened a session for it.
// The run listens to the session only once it runs, and nobody else stores what
// the adapter says: as a rule the report is lost, on a busy machine it comes
// late enough to be stored. A scenario where that happens says why in
// `toldAsOpened`. In each run that opened a session that one report is then left
// out, and the events after it are counted without it, if
//
//   - it stands after the run was told `running` and before its first turn,
//   - it says of the thread what was said last, but for its status and the time.
//
// Any other event there, and a second report, is a difference.
import { isDeepStrictEqual } from "node:util";

import { payloadOf, withoutEvents } from "./without.mjs";

const beyondTheStatus = ({ status: _status, updatedAt: _updatedAt, ...rest }) => rest;

/** Each such report, as `[event type, index among those of the type]`. */
function reports(records) {
  const order = records.find((record) => record.label === "event order")?.value ?? [];
  const seen = new Map();
  const threads = new Map();
  const found = [];
  let run;
  for (const line of order) {
    const type = line.split(" ")[1];
    const index = seen.get(type) ?? 0;
    seen.set(type, index + 1);
    const event = records.find((record) => record.label === `event ${type}`).value[index];
    const payload = payloadOf(event);
    if (type === "run.created") run = { thread: payload.threadId, opened: false, running: false };
    else if (type === "provider-session.attached" && run) run.opened = true;
    else if (type === "run.updated" && run?.opened && payload.status === "running") run.running = true;
    else if (type === "provider-turn.updated") run = undefined;
    else if (type === "provider-thread.updated") {
      const before = threads.get(payload.id);
      const again = before && isDeepStrictEqual(beyondTheStatus(before), beyondTheStatus(payload));
      if (run?.running && payload.appThreadId === run.thread && payload.status === "idle" && again) {
        found.push([type, index]);
        run = undefined;
      } else threads.set(payload.id, payload);
    }
  }
  return found;
}

/** A side as if no run had heard its session open. */
export const withoutOpenings = (side, toldAsOpened) => (toldAsOpened ? withoutEvents(side, reports(side.records)) : side);

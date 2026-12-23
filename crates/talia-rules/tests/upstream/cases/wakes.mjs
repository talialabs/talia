// Whether a delegated task will still wake a thread: every field the answer
// reads, in the states that change it.
import { chance, many, pick } from "../harness.mjs";
import { sessionManager as m } from "../modules.mjs";
import { decodeRecords, emptyThread, runJson, subagentJson } from "../scenarios.mjs";

const deliveries = ["pending", "claimed", "acknowledged", "delivered", "disposed"];

export default async (g) => {
  for (let count = 0; count < 150; count++) {
    const runs = many(1, 4, (index) => ({
      ...runJson(index),
      ...(chance(0.5)
        ? {
            delegatedCompletion: {
              disposition: pick(["open", "open", "stopped", "disposed"]),
              nextGeneration: 1,
              delivery: null,
            },
          }
        : {}),
    }));
    const json = {
      ...emptyThread(),
      runs,
      subagents: many(1, 3, (index) =>
        subagentJson(index, {
          ...(chance(0.8) ? { runId: pick(runs).id } : {}),
          ...(chance(0.5) ? { status: pick(["pending", "running", "waiting"]) } : {}),
          origin: pick(["app_owned", "app_owned", "app_owned", "provider_native"]),
          ...(chance(0.6)
            ? { completionDelivery: { state: pick(deliveries), observedByRunId: null } }
            : {}),
        })),
    };
    if (chance(0.1)) json.thread.deletedAt = "2026-01-01T03:00:00.000Z";
    const r = decodeRecords(json);
    g.add("delegated_task_will_wake", g.thread(json), {}, m.delegatedTaskWillWake(r));
  }
};

// For the scenarios with `parity/fake-devin`.
import { turnEnds } from "./flows.mjs";

export const DEVIN = {
  driver: "acpRegistry",
  enabled: true,
  config: { source: "registry", agentId: "devin", commandPath: "devin" },
};

/** The run completed, and its checkpoint is taken: a message sent while that is taken is queued by
 *  one server and starts a run on the other, on a busy machine. */
export async function runCompletes(t, thread, run) {
  await turnEnds(thread, "completed", run);
  const taken = (item) =>
    item.kind === "event" &&
    item.event.type === "checkpoint.captured" &&
    item.event.runId?.endsWith(`:ordinal:${run}`);
  await thread.waitFor(taken, `the checkpoint of run ${run}`);
  await t.settle();
}

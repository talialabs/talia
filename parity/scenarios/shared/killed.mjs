// For scenarios that kill the scripted agent's own process.
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { createProject, createThread, eventOf, synchronized, threadPayload, turnEnds } from "./flows.mjs";

/** Kills the process that wrote the last line `took` accepts into the agent's log. */
export function killed(t, log, took) {
  const { pid } = readFileSync(join(dirname(t.project), log), "utf8")
    .split("\n")
    .filter(Boolean)
    .map((line) => JSON.parse(line))
    .findLast(took);
  process.kill(pid, "SIGKILL");
}

/** A thread that is compared as it stands, not by the events on the way there. */
export async function settledThread(t) {
  const threadId = await createThread(t, await createProject(t));
  const watch = (label, more) => t.subscribe(label, "orchestration.subscribeThread", threadPayload(threadId), more);
  const thread = await watch("watch", { recorded: false });
  return {
    threadId,
    thread,
    /** Until a run has ended and its checkpoint, which is taken after it, is stored. */
    async ends(status, ordinal) {
      await turnEnds(thread, status, ordinal);
      const taken = (item) => eventOf("checkpoint.captured")(item) && item.event.runId?.endsWith(`:ordinal:${ordinal}`);
      await thread.waitFor(taken, `the checkpoint of run ${ordinal}`);
    },
    async stands(label) {
      await t.settle(2000);
      const now = await watch(label);
      await now.waitFor(synchronized, "synchronized");
      await now.close();
    },
  };
}

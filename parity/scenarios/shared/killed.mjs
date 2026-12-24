// For scenarios that kill the scripted agent's own process.
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { createProject, createThread, synchronized, threadPayload, turnEnds } from "./flows.mjs";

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
    ends: (status, ordinal) => turnEnds(thread, status, ordinal),
    async stands(label) {
      await t.settle(2000);
      const now = await watch(label);
      await now.waitFor(synchronized, "synchronized");
      await now.close();
    },
  };
}

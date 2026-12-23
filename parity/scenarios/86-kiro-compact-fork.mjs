// `/compact` of a Kiro thread, which is Kiro's own request and here fails the
// second time, and forks of it: at an earlier turn, which Kiro is told by the
// id it gave that turn's prompt, and at the newest.
import { openThread, sendMessage, turnEnds, watchThread } from "./shared/flows.mjs";

export default {
  title: "compacting and forking Kiro",
  priority: 2,
  // As in 41-codex-fork.
  racing: { "provider-session.updated": "written by the session that opens again while the run's start stores its own events" },
  agent: "kiro",
  model: { instanceId: "kiro", model: "default" },
  settings: {
    providerInstances: { kiro: { driver: "kiro", enabled: true, config: { binaryPath: "kiro" } } },
  },
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    const say = async (stream, id, name, text, run, status = "completed") => {
      await sendMessage(t, id, name, text);
      const ended = await turnEnds(stream, status, run);
      await t.settle();
      return ended;
    };
    const first = await say(thread, threadId, "one", "one", 1);
    const second = await say(thread, threadId, "two", "two", 2);
    await say(thread, threadId, "compact", "/compact", 3);
    await say(thread, threadId, "after", "three", 4);
    await say(thread, threadId, "compact-again", "/compact", 5, "failed");

    for (const [name, run] of [
      ["earlier", first],
      ["later", second],
    ]) {
      const fork = t.id(name);
      await t.dispatch(`fork ${name}`, {
        type: "thread.fork",
        commandId: t.id(`fork-${name}`),
        createdBy: "user",
        creationSource: "web",
        sourceThreadId: threadId,
        targetThreadId: fork,
        sourcePoint: { type: "run", runId: run.id },
      });
      const stream = await watchThread(t, fork, `the ${name} fork`);
      await say(stream, fork, `in-${name}`, `in the ${name} fork`, 1);
      await stream.close();
    }

    await thread.close();
    await t.call("thread projection", "orchestration.getThreadProjection", { threadId });
  },
};

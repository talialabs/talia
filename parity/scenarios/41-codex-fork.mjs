// A copy of a Codex conversation up to its first answer, and one of all of it.
import { eventOf, openThread, sendMessage, turnEnds, watchThread } from "./shared/flows.mjs";

export default {
  title: "forks of a codex thread",
  priority: 2,
  codex: true,
  racing: { "provider-session.updated": "written by the session that opens again while the run's start stores its own events" },
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    const say = async (stream, id, name, text, ordinal) => {
      const captured = stream.waitFor(eventOf("checkpoint.captured"), "a checkpoint");
      await sendMessage(t, id, name, text);
      const run = await turnEnds(stream, "completed", ordinal);
      await captured;
      await t.settle();
      return run;
    };
    const first = await say(thread, threadId, "plum", "The password is PLUM", 1);
    const second = await say(thread, threadId, "fig", "The password is FIG", 2);
    for (const [name, run] of [
      ["early", first],
      ["late", second],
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
      await say(stream, fork, `recall-${name}`, "PARITY RECALL", run.ordinal + 1);
      await stream.close();
    }
    await say(thread, threadId, "recall", "PARITY RECALL", 3);
    await thread.close();
  },
};

// What goes wrong in a thread of Muse Code: the model fails after one try again,
// the quota is used up, Muse dies in the middle of an answer. The thread goes on
// after each, and after the server was restarted.
import { openThread, sendMessage, turnIsKept, watchThread } from "./shared/flows.mjs";
import { asked, MUSE } from "./shared/muse.mjs";

export default {
  title: "muse when it fails",
  priority: 3,
  ...MUSE,
  // Against itself upstream differed in 12 of 80 runs on a busy machine, by this one event.
  toldAsOpened: "after the crash and after the restart Muse's session is opened anew, and whether the run listens by then is chance",
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    const turn = async (name, text, ordinal, status = "completed") => {
      await sendMessage(t, threadId, name, text);
      await turnIsKept(thread, status, ordinal);
      await t.settle();
    };

    await turn("first", "PARITY hello", 1);
    await turn("fail", "PARITY FAIL now", 2, "failed");
    await turn("limit", "PARITY LIMIT now", 3, "failed");
    await turn("crash", "PARITY CRASH now", 4, "failed");
    await turn("again", "PARITY hello again", 5);
    await thread.close();

    await t.restart();
    await t.connect("reconnect");
    const after = await watchThread(t, threadId, "thread after restart");
    await sendMessage(t, threadId, "after", "PARITY RECALL");
    await turnIsKept(after, "completed", 6);
    await t.settle();
    await after.close();
    t.record("what muse was asked", asked(t));
  },
};

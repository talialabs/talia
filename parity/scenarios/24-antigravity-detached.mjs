// A restart under Antigravity with a subagent that goes on by itself. The
// session is resumed to carry the cut-off turn on, and what `agy` may have taken
// up by itself is cancelled first, but not while its records show a subagent at
// work: a cancel would end that one too. What `agy` was sent is compared.
import { antigravity } from "./shared/antigravity.mjs";
import { openThread, sendMessage, turnEnds, watchThread } from "./shared/flows.mjs";

/** The prompts that have asked to carry on. */
const carryOns = (t) => t.claudeLog().filter((entry) => entry.prompt?.includes("Continue where you left off")).length;

/** A turn that does not end by itself, cut off by a restart and carried on. */
async function cutOff(t, threadId, thread, { name, text, restart, run }) {
  await sendMessage(t, threadId, name, text);
  await t.claudeReceived((entry) => entry.prompt?.includes(text), `the prompt of ${name}`);
  await t.settle(2000);
  await thread.close();
  await t.restart();
  await t.connect(`reconnect ${restart}`);
  const again = await watchThread(t, threadId, `thread after restart ${restart}`);
  await t.claudeReceived(() => carryOns(t) >= restart, "the prompt that carries on");
  await turnEnds(again, "completed", run);
  await t.settle(2000);
  return again;
}

export default {
  ...antigravity,
  settings: { ...antigravity.settings, continueThreadsAfterServerUpdate: true },
  title: "a detached antigravity subagent through a restart",
  priority: 2,
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t);
    // At work at the restart: no `session/cancel` before the carrying on.
    const first = await cutOff(t, threadId, thread, { name: "detach", text: "PARITY DETACH please", restart: 1, run: 2 });
    // It has reported now, so the next restart cancels as ever.
    const second = await cutOff(t, threadId, first, { name: "hold", text: "PARITY HOLD please", restart: 2, run: 4 });
    await second.close();
  },
};

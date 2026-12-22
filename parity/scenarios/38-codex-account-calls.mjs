// What the web app asks of a Codex account beside signing in: to use up a reset
// of its limits that it has banked, and to send the logs of a thread to OpenAI.
import { writeFileSync } from "node:fs";
import { dirname, join } from "node:path";

import { openThread, sendMessage, turnEnds } from "./shared/flows.mjs";

export default {
  title: "resets and feedback of Codex",
  priority: 3,
  codex: true,
  async run(t) {
    writeFileSync(join(dirname(t.project), "home", ".parity-resets"), "nothingToReset\nalreadyRedeemed\n");
    await t.connect();
    await t.call("add accounts", "server.updateSettings", {
      patch: {
        providerInstances: {
          codex_off: { driver: "codex", enabled: false, config: {} },
          codex_managed: { driver: "codex", enabled: true, config: { setupMode: "managed" } },
        },
      },
    });
    await t.settle(3000);
    const reset = (label, instanceId, more = {}) =>
      t.call(label, "provider.consumeResetCredit", { instanceId, ...more });
    await reset("nothing is used up yet", "codex");
    await reset("a reset that was used", "codex");
    await reset("no reset is left", "codex");
    await reset("a reset of an account that is off", "codex_off");
    await reset("a reset of an account that the server keeps", "codex_managed");
    await reset("a reset of nobody", "nobody");
    await reset("a reset of Claude", "claudeAgent", { creditId: "none" });
    await t.call("a reset of a hub that is not there", "provider.consumeResetCredit", {
      sourceId: "hub", accountId: "one", creditId: "two",
    });

    const { threadId, thread } = await openThread(t);
    const send = (label, of, more = {}) => t.call(label, "provider.uploadFeedback", { threadId: of, ...more });
    await send("feedback before a message", threadId);
    await sendMessage(t, threadId, "first", "PARITY hello");
    await turnEnds(thread, "completed", 1);
    await t.settle();
    await send("feedback", threadId, { reason: "it stopped" });
    await send("feedback without a reason", threadId);
    await thread.close();
    t.record(
      "what codex was asked",
      t.codexLog().filter(({ method }) => /Credit|feedback/.test(method ?? "")).map(({ method, params }) => ({
        method, params: { ...params, ...(params.idempotencyKey ? { idempotencyKey: typeof params.idempotencyKey } : {}) },
      })),
    );
  },
};

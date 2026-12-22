// A thread of Muse Code: a streamed answer, a command with its output, the other
// kinds of items, an approval, a question, a message taken into a running turn, a
// Stop and a picture with a message. Also what Muse was asked to do all along.
// What goes wrong, and the thread after a restart of the server, is in 67.
import { eventOf, openThread, sendMessage, turnEnds } from "./shared/flows.mjs";
import { asked, MUSE } from "./shared/muse.mjs";

const card = (type, seen) => (item) =>
  item.kind === "event" &&
  item.event.type === "turn-item.updated" &&
  item.event.payload.type === type &&
  item.event.payload.status === "waiting" &&
  !seen.has(item.event.payload.requestId);

const PNG = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhWpQGQAAAABJRU5ErkJggg==";

export default {
  title: "turns against muse",
  priority: 2,
  ...MUSE,
  async run(t) {
    await t.connect();
    const { threadId, thread } = await openThread(t, { runtimeMode: "approval-required" });
    const said = async (words) => {
      await thread.waitFor((item) => JSON.stringify(item).includes(words), words);
      await t.settle();
    };
    const turn = async (name, text, ordinal, status = "completed") => {
      await sendMessage(t, threadId, name, text);
      await turnEnds(thread, status, ordinal);
      await t.settle();
    };
    const seen = new Set();
    const request = async (name, type) => {
      const found = await thread.waitFor(card(type, seen), `the request of ${name}`);
      seen.add(found.event.payload.requestId);
      await t.settle();
      return found.event.payload;
    };
    const respond = (name, requestId, more) =>
      t.dispatch(name, { type: "runtime-request.respond", commandId: t.id(name), threadId, requestId, ...more });

    await turn("first", "PARITY hello", 1);
    await turn("run", "PARITY RUN a command", 2);
    await turn("items", "PARITY ITEMS", 3);

    for (const [index, decision] of ["accept", "decline"].entries()) {
      await sendMessage(t, threadId, decision, `PARITY ASK, to ${decision}`);
      const { requestId } = await request(decision, "approval_request");
      await respond(`${decision} the command`, requestId, { decision });
      await turnEnds(thread, "completed", 4 + index);
      await t.settle();
    }

    await sendMessage(t, threadId, "question", "PARITY QUESTION for you");
    const question = await request("the question", "user_input_request");
    await respond("answer the question", question.requestId, { answers: { [question.questions[0].id]: "Blue" } });
    await turnEnds(thread, "completed", 6);
    await t.settle();

    await sendMessage(t, threadId, "steered", "PARITY STEER me");
    await said("Waiting for a second word.");
    await sendMessage(t, threadId, "steer", "and be quick");
    await turnEnds(thread, "completed", 7);
    await t.settle();

    await sendMessage(t, threadId, "hold", "PARITY HOLD please");
    const created = await thread.waitFor(
      (item) => eventOf("run.created")(item) && item.event.payload.ordinal === 8,
      "the eighth run",
    );
    await said("Holding until interrupted.");
    await t.dispatch("interrupt", {
      type: "run.interrupt",
      commandId: t.id("interrupt"),
      threadId,
      runId: created.event.payload.id,
    });
    await turnEnds(thread, "interrupted", 8);
    await t.settle();

    const kept = await t.call("keep a picture", "assets.persistChatAttachments", {
      threadId,
      messageId: t.id("message-look"),
      attachments: [
        {
          type: "image",
          name: "dot.png",
          mimeType: "image/png",
          sizeBytes: Buffer.from(PNG, "base64").length,
          dataUrl: `data:image/png;base64,${PNG}`,
        },
      ],
    });
    await sendMessage(t, threadId, "look", "PARITY look at this", { attachments: kept.exit.value.attachments });
    await turnEnds(thread, "completed", 9);
    await t.settle();
    await thread.close();
    t.record("what muse was asked", asked(t));
  },
};

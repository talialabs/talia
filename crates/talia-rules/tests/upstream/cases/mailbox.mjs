// Messages the server or other agents send.
import { chance, contracts, decode, encode, many, pick } from "../harness.mjs";
import { mailbox } from "../modules.mjs";
import {
  decodeRecords,
  emptyThread,
  messageIds,
  messageJson,
  notification,
  providerTurnJson,
  runIds,
  runJson,
  turnItemJson,
  attemptIds,
} from "../scenarios.mjs";

const long = "Please look at the failing build and tell me what went wrong. ".repeat(4);
const texts = [
  "hello", "", long, `${long} 😀`, "/compact", "  /review", "$deploy now", "$5 is fine", "€a:b", "¥_x",
  "a /slash later", `/${long}`, "é".repeat(150), "😀".repeat(75), "x".repeat(150), "x".repeat(175),
];
const sender = () => ({
  createdBy: pick(["user", "agent", "agent", "agent"]),
  creationSource: pick(["web", "mcp", "server", "provider"]),
  ...(chance(0.15) ? { scheduledTaskId: pick(["schedule-1", 'a"b\\c']) } : {}),
  ...(chance(0.5) ? { senderThreadId: pick(["thread-2", "t \"quoted\""]) } : {}),
  ...(chance(0.15) ? { linkedSender: { environmentId: "env-2", threadId: "thread-9", title: "Other" } } : {}),
});
const context = () =>
  chance(0.2)
    ? {
        context: {
          version: 1,
          records: chance(0.5)
            ? []
            : [{ version: 1, kind: "file", contextId: "c-1", label: "a.txt", attachmentId: "attachment-1", name: "a.txt", mimeType: "text/plain", sizeBytes: 1 }],
        },
      }
    : {};

export default (g, scenarios) => {
  for (let count = 0; count <= 4; count++) {
    const taskIds = Array.from({ length: count }, (_, i) => (i === 1 ? 'node "2"' : `node-${i + 1}`));
    g.add("delegated_completion_text", null, { taskIds }, mailbox.delegatedCompletionText(taskIds));
  }
  for (let count = 0; count < 500; count++) {
    const from = sender();
    const text = pick(texts);
    const json = messageJson(0, { ...from, text });
    g.add("with_message_sender_note", null, { message: json },
      contracts.withMessageSenderNote(decode("OrchestrationV2ConversationMessage", json), text));
  }
  for (let count = 0; count < 600; count++) {
    const from = sender();
    const opensThread = chance(0.2);
    const item = chance(0.4);
    let json;
    if (item) {
      delete from.notification;
      json = {
        ...turnItemJson(0),
        type: "user_message",
        messageId: pick(messageIds),
        inputIntent: "steer",
        text: pick(texts),
        attachments: [],
        ...context(),
        ...from,
      };
      // Keys of the other item types that turnItemJson may have added.
      for (const key of ["failure", "driver", "subagentId", "origin", "providerInstanceId", "childThreadId", "prompt", "result", "toolName", "input", "monitor", "streaming", "scheduledTaskId"]) {
        if (!(key in from)) delete json[key];
      }
    } else {
      json = messageJson(0, {
        ...from,
        text: pick(texts),
        ...context(),
        ...(chance(0.1) ? { delegatedCompletion: { parentRunId: "run-1", generation: 1, taskIds: ["node-1"] } } : {}),
      });
    }
    const schema = item ? "OrchestrationV2TurnItem" : "OrchestrationV2ConversationMessage";
    const message = decode(schema, json);
    const out = mailbox.withMessageReferences(message, { prefersMessageReferences: true }, opensThread);
    g.add("message_reference", null, { message: json, item, opensThread }, out === message ? null : out.text);
  }
  const each = (name, make) => g.each(scenarios, name, make);
  each("is_launch_completion", (r) => [{}, r.messages.map(mailbox.isLaunchCompletion)]);
  each("is_launch_notice_item", (r) => [{}, r.turnItems.map(mailbox.isLaunchNoticeItem)]);
  each("is_unread_steer", (r) => [{}, r.turnItems.map(mailbox.isUnreadSteer)]);
  each("is_buffered_provider_notification", (r) => [{}, r.messages.map(mailbox.isBufferedProviderNotification)]);
  // Notification rows and launch notices, which random threads do not have.
  for (let count = 0; count < 120; count++) {
    const items = many(1, 4, (index) => {
      const base = turnItemJson(index);
      for (const key of ["failure", "driver", "subagentId", "origin", "providerInstanceId", "childThreadId", "prompt", "result", "toolName", "input", "monitor", "streaming", "scheduledTaskId", "messageId", "inputIntent", "text", "attachments", "createdBy", "creationSource"]) delete base[key];
      return { ...base, type: "notification", ...notification(), status: pick(["pending", "completed"]) };
    });
    const messages = many(1, 4, (index) =>
      messageJson(index, {
        notification: notification(),
        createdBy: pick(["agent", "user"]),
        creationSource: pick(["server", "provider"]),
      }));
    const json = { ...emptyThread(), turnItems: items, messages };
    const r = decodeRecords(json);
    const index = g.thread(json);
    g.add("is_launch_completion", index, {}, r.messages.map(mailbox.isLaunchCompletion));
    g.add("is_launch_notice_item", index, {}, r.turnItems.map(mailbox.isLaunchNoticeItem));
    g.add("is_unread_steer", index, {}, r.turnItems.map(mailbox.isUnreadSteer));
    g.add("is_buffered_provider_notification", index, {}, r.messages.map(mailbox.isBufferedProviderNotification));
  }
  for (let count = 0; count < 200; count++) {
    const runs = many(1, 3, (index) => runJson(index, {
      activeAttemptId: pick([...attemptIds.slice(0, 2), null]),
      ...(chance(0.6) ? { status: pick(["running", "waiting"]) } : {}),
    }));
    const messages = many(1, 4, (index) =>
      messageJson(index, {
        runId: pick([...runIds.slice(0, runs.length), null]),
        delegatedCompletion: chance(0.85) ? { parentRunId: "run-1", generation: 1, taskIds: ["node-1"] } : undefined,
      }));
    const json = JSON.parse(JSON.stringify({
      ...emptyThread(),
      runs,
      messages,
      providerTurns: many(0, 4, (index) => providerTurnJson(index, { runAttemptId: pick(attemptIds.slice(0, 2)) })),
    }));
    const r = decodeRecords(json);
    g.add("is_undelivered_mailbox_steer", g.thread(json), {},
      [...messageIds].map((messageId) => mailbox.isUndeliveredMailboxSteer(r, messageId)));
  }
};

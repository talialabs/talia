// How messages that nobody wrote show in the timeline.
import { chance, decode, encode, many, pick } from "../harness.mjs";
import { notifications as n } from "../modules.mjs";
import { messageJson, notification, subagentJson } from "../scenarios.mjs";

const item = {
  id: "item-1", threadId: "thread-1", runId: "run-9", nodeId: "node-9", providerThreadId: null,
  providerTurnId: null, nativeItemRef: null, parentItemId: null, ordinal: 100, status: "completed",
  title: null, startedAt: "2026-01-01T03:00:00.000Z", completedAt: null, updatedAt: "2026-01-01T03:00:00.000Z",
  createdBy: "agent", creationSource: "server", type: "user_message", messageId: "msg-0",
  inputIntent: "queued_turn", text: "Text", attachments: [],
};
const titles = [null, "  ", "Look around", "First\nsecond", "é".repeat(79) + "ab", "x".repeat(78) + "😀b", "y".repeat(80)];
const statuses = ["completed", "completed", "completed", "failed", "cancelled", "interrupted", "running"];

export default async (g) => {
  for (let count = 0; count < 120; count++) {
    const tasks = many(1, 5, (index) => ({
      ...subagentJson(index), id: `node-${index}`, runId: pick(["run-1", "run-1", "run-2"]),
      origin: chance(0.9) ? "app_owned" : "provider_native",
      title: pick(titles), prompt: pick(["Do it\nnow", " \n "]), status: pick(statuses),
      childThreadId: chance(0.7) ? `thread-child-${index}` : null,
    }));
    const taskIds = tasks.filter(() => chance(0.6)).map((task) => task.id);
    if (chance(0.1)) taskIds.push("node-gone");
    const message = messageJson(0, {
      ...(chance(0.2) ? { notification: notification() } : {}),
      ...(chance(0.8) ? { delegatedCompletion: { parentRunId: "run-1", generation: 1, taskIds } } : {}),
    });
    const shown = n.notificationTurnItem(
      decode("OrchestrationV2TurnItem", item),
      decode("OrchestrationV2ConversationMessage", message),
      tasks.map((task) => decode("OrchestrationV2Subagent", task)),
    );
    g.add("notification_turn_item", null, { item, message, tasks }, encode("OrchestrationV2TurnItem", shown));
  }
};

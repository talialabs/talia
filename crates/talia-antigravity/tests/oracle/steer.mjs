// Writes tests/fixtures/steer.json: what upstream's boundary answers to runs of
// steers, updates, permission requests and questions.
import * as fs from "node:fs";
import * as path from "node:path";
import { crate, load } from "./upstream.mjs";

const Protocol = await load("apps/server/src/provider/acp/AntigravityProtocol.ts");

const ROOT = "11111111-1111-4111-8111-111111111111";
const CHILD = "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee";

// A fixed sequence of numbers, so that the runs are the same on every machine.
let seed = 7;
const next = (below) => {
  seed = (Math.imul(seed, 1103515245) + 12345) >>> 0;
  return (seed >>> 16) % below;
};
const flag = () => next(2) === 1;
const pick = (values) => values[next(values.length)];

const KINDS = [
  "agent_message_chunk",
  "agent_thought_chunk",
  "tool_call",
  "tool_call_update",
  "usage_update",
  "usage_update",
  "plan",
];

const operation = () => {
  switch (pick(["queued", "queued", "queued", "update", "update", "update", "update", "permission", "question", "resumed"])) {
    case "queued":
      return { op: "queued", promptSettled: flag(), pendingSteers: flag(), answered: flag() };
    case "update":
      return {
        op: "update",
        kind: pick(KINDS),
        isOutput: next(4) !== 0,
        pendingSteers: flag(),
        replyComplete: flag(),
        knownCall: next(4) === 0,
      };
    case "permission":
      return {
        op: "permission",
        child: next(4) === 0,
        pendingSteers: flag(),
        replyComplete: flag(),
        knownCall: flag(),
      };
    case "question":
      return { op: "question", pendingSteers: flag(), replyComplete: flag() };
    default:
      return { op: "resumed" };
  }
};

const answer = (boundary, it) => {
  const state = {
    hasPendingSteers: it.pendingSteers,
    hasCompletedPreSteerReply: it.replyComplete,
    isKnownToolCall: it.knownCall,
  };
  switch (it.op) {
    case "queued":
      return boundary.onSteerQueued({
        previousPromptSettled: it.promptSettled,
        hasPendingSteers: it.pendingSteers,
        hasAssistantReply: it.answered,
      });
    case "update":
      return boundary.onSessionUpdate({
        ...state,
        ingestsOutput: it.isOutput,
        notification: { sessionId: ROOT, update: { sessionUpdate: it.kind, toolCallId: "c1" } },
      });
    case "permission":
      return boundary.onPermissionRequest({
        ...state,
        request: {
          sessionId: ROOT,
          toolCall: { toolCallId: it.child ? `${CHILD}:c1` : "c1" },
          options: [],
        },
      });
    case "question":
      return boundary.onUserInputRequest(state);
    default:
      boundary.onReplyResumed();
      return "none";
  }
};

const runs = Array.from({ length: 160 }, () => {
  const boundary = Protocol.createAntigravityPromptSteerBoundary();
  return Array.from({ length: 4 + next(12) }, () => {
    const it = operation();
    return { ...it, answer: answer(boundary, it) };
  });
});

fs.writeFileSync(path.join(crate, "tests/fixtures/steer.json"), `${JSON.stringify({ root: ROOT, child: CHILD, runs })}\n`);

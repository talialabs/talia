// `runtime-request.respond`, `thread.user-input.dismiss` and
// `runtime-request.delivery.fail`.
import {
  approval,
  byMessage,
  capability,
  interrupt,
  question,
  respond,
  running,
  sessionGone,
  threadId,
  threadSet,
} from "./threads.mjs";

const asked = [...running, ...approval(), { advance: 1000 }];
const questioned = [...running, ...question(), { advance: 1000 }];
/** A question answered with a message, its turn over. */
const later = [
  ...running,
  ...question(),
  byMessage,
  { emit: ["turnCompleted", threadId] },
  { work: true },
  { advance: 1000 },
];
const during = [...running, ...question(), byMessage, { advance: 1000 }];

const approve = (extra = {}) =>
  respond({ requestId: "request:approval", decision: "accept", ...extra });
const person = { createdBy: "user", creationSource: "web" };
const answers = (value, extra = {}) => respond({ answers: value, ...person, ...extra });
const all = { color: "red", sizes: ["Small", "Large"], note: "Thanks" };

const image = {
  type: "image",
  id: "attachment-1",
  name: "shot.png",
  mimeType: "image/png",
  sizeBytes: 3,
};

const dismiss = (requestId = "request:question") => ({
  type: "thread.user-input.dismiss",
  commandId: "command:dismiss",
  threadId,
  requestId,
});

const deliveryFailed = (requestId) => ({
  type: "runtime-request.delivery.fail",
  commandId: "command:failed",
  threadId,
  requestId,
});

const supportsFeedback = approval("request:approval", { request: { supportsFeedback: true } });
const projectScope = approval("request:approval", {
  item: {
    options: [
      { decision: "accept", label: "Allow" },
      { decision: "acceptAlways", label: "Always allow", scope: "project" },
    ],
  },
});

export default [
  { name: "respond-accept", prepare: asked, command: approve() },
  {
    name: "respond-accept-session",
    prepare: asked,
    command: approve({ decision: "acceptForSession" }),
  },
  { name: "respond-accept-always", prepare: asked, command: approve({ decision: "acceptAlways" }) },
  { name: "respond-decline", prepare: asked, command: approve({ decision: "decline" }) },
  { name: "respond-cancel", prepare: asked, command: approve({ decision: "cancel" }) },
  {
    name: "respond-feedback",
    prepare: [...running, ...supportsFeedback],
    command: approve({ decision: "decline", feedback: "Use pnpm" }),
  },
  {
    name: "respond-feedback-unsupported",
    prepare: asked,
    command: approve({ decision: "decline", feedback: "Use pnpm" }),
  },
  {
    name: "respond-feedback-accept",
    prepare: [...running, ...supportsFeedback],
    command: approve({ feedback: "Use pnpm" }),
  },
  {
    name: "respond-feedback-blank",
    prepare: [...running, ...supportsFeedback],
    command: approve({ decision: "decline", feedback: "  " }),
  },
  { name: "respond-missing", prepare: asked, command: approve({ requestId: "request:none" }) },
  {
    name: "respond-twice",
    prepare: [...asked, { dispatch: approve({ commandId: "command:first" }) }],
    command: approve(),
  },
  {
    name: "respond-after-stop",
    prepare: [...asked, sessionGone, { dispatch: interrupt() }],
    command: approve(),
  },
  {
    name: "respond-not-resumable",
    prepare: [...asked, capability({ type: "not_resumable", reason: "The server restarted." })],
    command: approve(),
  },
  {
    name: "respond-session-gone",
    prepare: [...asked, capability({ type: "live", providerSessionId: "provider-session:gone" })],
    command: approve(),
  },
  {
    name: "respond-above-mode-limit",
    prepare: [...asked, threadSet("runtimeMode", "approval-required")],
    limit: { runtimeMode: "approval-required", interactionMode: "default" },
    command: approve(),
  },
  { name: "respond-project-approval", prepare: [...running, ...projectScope], command: approve({ decision: "acceptAlways" }) },
  { name: "respond-question", prepare: questioned, command: answers(all) },
  { name: "respond-question-silent", prepare: questioned, command: respond({ answers: all }) },
  {
    name: "respond-question-wrapped",
    prepare: questioned,
    command: answers({ color: { answers: ["red"] }, sizes: [] }),
  },
  {
    name: "respond-question-unknown-key",
    prepare: questioned,
    command: answers({ colour: "red" }),
  },
  { name: "respond-question-bad-type", prepare: questioned, command: answers({ color: 3 }) },
  {
    name: "respond-question-attachment",
    prepare: questioned,
    command: answers(all, { attachmentsByQuestionId: { note: [image] } }),
  },
  {
    name: "respond-question-snoozed",
    prepare: [...questioned, threadSet("snoozedUntil", "2030-01-01T00:00:00.000Z")],
    command: answers(all),
  },
  {
    name: "respond-question-cancel",
    prepare: questioned,
    command: respond({ decision: "cancel", ...person }),
  },
  { name: "respond-message", prepare: later, command: answers(all) },
  { name: "respond-message-running", prepare: during, command: answers(all) },
  { name: "respond-message-server", prepare: later, command: respond({ answers: all }) },
  { name: "respond-message-optional", prepare: later, command: answers({ color: "blue" }) },
  {
    name: "respond-message-none-selected",
    prepare: later,
    command: answers({ color: "green", sizes: [] }),
  },
  { name: "respond-message-missing", prepare: later, command: answers({ note: "Hi" }) },
  { name: "respond-message-untrimmed", prepare: later, command: answers({ color: " red " }) },
  { name: "respond-message-blank", prepare: later, command: answers({ color: "  " }) },
  {
    name: "respond-message-moved",
    prepare: [
      ...later,
      threadSet("handoff", {
        state: "departed",
        handoffId: "handoff:1",
        environmentId: "environment:other",
        label: "Laptop",
        threadId: "thread:there",
      }),
    ],
    command: answers(all),
  },
  {
    name: "respond-message-bad-extra",
    prepare: later,
    command: answers({ color: "red", other: "" }),
  },
  {
    name: "respond-message-nothing",
    prepare: [
      ...running,
      ...question("request:question", [
        { id: "note", header: "Note", question: "Anything else?", options: [], required: false },
      ]),
      byMessage,
      { emit: ["turnCompleted", threadId] },
      { work: true },
    ],
    command: answers({}),
  },
  {
    name: "respond-message-attachment",
    prepare: later,
    command: answers({ color: "" }, { attachmentsByQuestionId: { color: [image] } }),
  },
  {
    name: "respond-message-cancel",
    prepare: later,
    command: respond({ decision: "cancel", ...person }),
  },
  {
    name: "respond-message-model",
    prepare: later,
    command: answers(all, {
      modelSelection: { instanceId: "claudeAgent", model: "claude-sonnet-5-5" },
    }),
  },
  { name: "dismiss-message", prepare: later, command: dismiss() },
  { name: "dismiss-live", prepare: questioned, command: dismiss() },
  { name: "dismiss-approval", prepare: asked, command: dismiss("request:approval") },
  { name: "dismiss-missing", prepare: asked, command: dismiss("request:none") },
  {
    name: "delivery-failed",
    prepare: [...asked, { dispatch: approve() }, { advance: 1000 }],
    command: deliveryFailed("request:approval"),
  },
  { name: "delivery-failed-missing", prepare: asked, command: deliveryFailed("request:none") },
  {
    name: "delivery-failed-deleted",
    prepare: [
      ...asked,
      { dispatch: { type: "thread.delete", commandId: "command:delete", threadId } },
    ],
    command: deliveryFailed("request:approval"),
  },
];

// What the commands on a queued message are compared on.
import {
  agent, auto, codex, context, finished, followUp, image, other, outbox, queue,
  restarts, run, running, send, sonnet, stop, thread, threadId, turns, twoProviders,
} from "./cases.mjs";
// A parent whose task ended while it worked on something else: its wake is queued.
import * as tasks from "../../../talia-cmd-delegation/tests/upstream/threads.mjs";

const wait = { advance: 5 };
const promote = (queued, target = 1, over = {}) => ({
  type: "queued-message.promote-to-steer",
  commandId: "command:promote",
  threadId,
  queuedRunId: run(queued),
  targetRunId: run(target),
  ...over,
});
const cancel = (n) => ({
  type: "queued-run.cancel",
  commandId: "command:cancel",
  threadId,
  runId: run(n),
});
/** Run 1 works, and `queued` waits behind it. */
const behind = (...queued) => [...thread, ...running(1), ...queued, wait];
const says = (text) => send(2, { ...queue, text });
const unattended = { unattended: true };
const scheduled = { scheduledTaskId: "scheduled-task:1", creationSource: "server" };
const compacting = [
  ...thread,
  ...finished(1),
  ...running(2, { text: "/compact" }),
  send(3, queue),
];

/** Claude cannot pause a goal, so such a message is refused before it waits. */
const pausesGoal = (n) => ({
  sql: `UPDATE orchestration_v2_projection_messages
    SET payload_json = json_set(payload_json, '$.text', '/goal pause') WHERE message_id = 'message:${n}'`,
});

const promoted = [
  { name: "promote", prepare: behind(send(2, queue)), command: promote(2) },
  {
    name: "promote-one-of-three",
    prepare: behind(send(2, queue), send(3, { ...queue, ...agent, attachments: [image], context }), send(4, queue)),
    command: promote(3),
  },
  {
    name: "promote-acknowledged",
    providers: { claudeAgent: { reportsSteerAcceptance: true } },
    prepare: behind(send(2, queue)),
    command: promote(2),
  },
  {
    name: "promote-changed-model",
    prepare: behind(send(2, { ...queue, modelSelection: sonnet })),
    command: promote(2),
  },
  {
    name: "promote-model-changed-meanwhile",
    prepare: behind(send(2, queue), other("thread.model-selection.set", { modelSelection: sonnet })),
    command: promote(2),
  },
  {
    name: "promote-other-provider",
    providers: twoProviders,
    prepare: behind(send(2, { ...queue, modelSelection: codex })),
    command: promote(2),
  },
  {
    name: "promote-restart",
    providers: turns(restarts),
    prepare: behind(send(2, queue)),
    command: promote(2),
  },
  // A message that came back keeps its card.
  {
    name: "promote-declined",
    prepare: behind(send(2, auto), { dispatch: followUp(2, 1, { steerFollowUpAfterRunOrdinal: 1 }) }),
    command: promote(2),
  },
  { name: "promote-starting", prepare: [...thread, send(1), send(2, queue)], command: promote(2) },
  {
    name: "promote-starting-limited",
    prepare: [
      ...thread,
      other("thread.runtime-mode.set", { runtimeMode: "auto" }),
      send(1),
      send(2, queue),
    ],
    limit: { runtimeMode: "auto", interactionMode: "default" },
    command: promote(2),
  },
  {
    name: "promote-starting-unsupported",
    providers: turns({ ...restarts, supportsSteeringByInterruptRestart: false }),
    prepare: [...thread, send(1), send(2, queue)],
    command: promote(2),
  },
  {
    name: "promote-starting-goal",
    providers: { claudeAgent: { driver: "cursor" } },
    prepare: [...thread, send(1), says("/goal Ship")],
    command: promote(2),
  },
  { name: "promote-while-compacting", prepare: [...compacting, send(4, queue), wait], tables: outbox, command: promote(4, 2) },
  {
    name: "promote-while-compacting-stopped",
    prepare: [...compacting, send(4, queue), other("run.interrupt", { runId: run(2) }), wait],
    command: promote(4, 2),
  },
  {
    name: "promote-while-compacting-goal",
    prepare: [...compacting, pausesGoal(3)],
    command: promote(3, 2),
  },
  { name: "promote-fresh", prepare: behind(send(2, { ...queue, freshContext: true })), command: promote(2) },
  {
    name: "promote-wants-result",
    prepare: behind(
      send(2, { ...queue, outputSchema: { type: "object", properties: { ok: { type: "boolean" } } } }),
    ),
    command: promote(2),
  },
  { name: "promote-command", prepare: behind(says("/context")), command: promote(2) },
  {
    name: "promote-command-behind",
    prepare: behind(send(2, queue), send(3, { ...queue, text: "/context" }), send(4, queue)),
    command: promote(3),
  },
  {
    name: "promote-own-turn",
    providers: { claudeAgent: { needsOwnTurn: true } },
    prepare: behind(send(2, queue)),
    command: promote(2),
  },
  {
    name: "promote-own-turn-behind",
    providers: { claudeAgent: { needsOwnTurn: true } },
    prepare: behind(send(2, queue), send(3, queue)),
    command: promote(3),
  },
  { name: "promote-goal", prepare: behind(says("/goal Ship"), send(3, queue)), tables: outbox, command: promote(2) },
  { name: "promote-goal-status", prepare: behind(send(3, queue), says("/goal")), command: promote(3) },
  {
    name: "promote-goal-pause",
    prepare: behind(send(2, queue), pausesGoal(2)),
    command: promote(2),
  },
  { name: "promote-stopping", prepare: behind(send(2, queue), stop()), command: promote(2) },
  { name: "promote-goal-stopping", prepare: behind(says("/goal Ship"), stop()), command: promote(2) },
  { name: "promote-unknown-target", prepare: behind(send(2, queue)), command: promote(2, 7) },
  { name: "promote-ended-target", prepare: [...thread, ...finished(1), ...running(2), send(3, queue)], command: promote(3, 1) },
  { name: "promote-not-queued", prepare: behind(send(2, queue)), command: promote(1) },
  { name: "promote-deleted-thread", prepare: behind(send(2, queue), other("thread.delete")), command: promote(2) },
  {
    name: "promote-scheduled",
    prepare: behind(send(2, { ...queue, ...scheduled })),
    command: promote(2, 1, unattended),
  },
  {
    name: "promote-scheduled-other-model",
    prepare: behind(send(2, { ...queue, ...scheduled, modelSelection: sonnet })),
    command: promote(2, 1, unattended),
  },
  { name: "promote-scheduled-command", prepare: behind(says("/context")), command: promote(2, 1, unattended) },
  {
    name: "promote-scheduled-own-turn",
    providers: { claudeAgent: { needsOwnTurn: true } },
    prepare: behind(send(2, queue)),
    command: promote(2, 1, unattended),
  },
];

const guest = `UPDATE orchestration_v2_projection_messages SET payload_json = json_set(payload_json,
  '$.context', json('{"version":1,"records":[],"guest":{"guestMessageId":"guest-message:1","shareId":"share:1","name":"Ada","text":"Hi"}}'))
  WHERE json_extract(payload_json, '$.id') = 'message:2'`;
const share = (status) => `UPDATE orchestration_v2_projection_threads SET payload_json = json_set(payload_json,
  '$.guestShare', json('{"id":"share:1","host":"Host","createdAt":"1970-01-01T00:00:00.000Z",
    "expiresAt":"1970-01-02T00:00:00.000Z","guestName":"Ada","messages":[{"id":"guest-message:1",
    "text":"Hi","status":"${status}","submittedAt":"1970-01-01T00:00:00.000Z"}]}'))`;

const cancelled = [
  { name: "cancel", prepare: behind(send(2, queue)), command: cancel(2) },
  { name: "cancel-one-of-three", prepare: behind(send(2, queue), send(3, queue), send(4, queue)), command: cancel(3) },
  {
    name: "cancel-declined",
    prepare: behind(send(2, auto), { dispatch: followUp(2, 1, { steerFollowUpAfterRunOrdinal: 1 }) }),
    command: cancel(2),
  },
  { name: "cancel-running", prepare: behind(send(2, queue)), command: cancel(1) },
  { name: "cancel-unknown", prepare: behind(), command: cancel(7) },
  { name: "cancel-guest", prepare: [...behind(send(2, queue)), { sql: guest }, { sql: share("sent") }], command: cancel(2) },
  { name: "cancel-guest-waiting", prepare: [...behind(send(2, queue)), { sql: guest }, { sql: share("pending") }], command: cancel(2) },
];

const taskDone = (name) => tasks.finish(tasks.child(name), `Did ${name}`);
const parentBusy = [
  ...tasks.finish(tasks.parent, "Waiting for the task"),
  { dispatch: tasks.message(2) },
  { work: true },
  { emit: ["turnRunning", tasks.parent] },
];
const wake = tasks.run(tasks.parent, 3);
const ofWake = (command) => ({ ...command, threadId: tasks.parent });
const wakes = [
  {
    name: "promote-wake",
    providers: tasks.providers,
    prepare: [...tasks.running, ...tasks.delegate("a"), ...parentBusy, ...taskDone("a"), wait],
    command: ofWake({ ...promote(3), queuedRunId: wake, targetRunId: tasks.run(tasks.parent, 2) }),
  },
  {
    name: "cancel-wake",
    providers: tasks.providers,
    prepare: [...tasks.running, ...tasks.delegate("a"), ...parentBusy, ...taskDone("a"), wait],
    command: ofWake({ ...cancel(3), runId: wake }),
  },
  // The other task still owes its result.
  {
    name: "cancel-wake-of-one",
    providers: tasks.providers,
    prepare: [
      ...tasks.running,
      ...tasks.delegate("a"),
      ...tasks.delegate("b"),
      ...parentBusy,
      ...taskDone("a"),
      wait,
    ],
    command: ofWake({ ...cancel(3), runId: wake }),
  },
];

const reorder = (n, before) => ({
  type: "queued-run.reorder",
  commandId: "command:reorder",
  threadId,
  runId: run(n),
  beforeRunId: before === null ? null : run(before),
});
const four = behind(send(2, queue), send(3, queue), send(4, queue), send(5, queue));
const reordered = [
  { name: "reorder-to-front", prepare: four, command: reorder(4, 2) },
  { name: "reorder-to-end", prepare: four, command: reorder(2, null) },
  { name: "reorder-between", prepare: four, command: reorder(2, 5) },
  { name: "reorder-same-place", prepare: four, command: reorder(2, 3) },
  { name: "reorder-not-queued", prepare: four, command: reorder(1, 3) },
  { name: "reorder-before-running", prepare: four, command: reorder(3, 1) },
  { name: "reorder-before-itself", prepare: four, command: reorder(3, 3) },
];

const edit = (n, over = {}) => ({
  type: "queued-run.edit",
  commandId: "command:edit",
  threadId,
  runId: run(n),
  text: "Better",
  ...over,
});
const file = { type: "file", id: "attachment-2", name: "a.txt", mimeType: "text/plain", sizeBytes: 5 };
const withFiles = send(2, { ...queue, attachments: [image, file], context });
const guestContext = {
  version: 1,
  records: [],
  guest: { guestMessageId: "guest-message:1", name: "Ada", text: "Hi", shareId: "share:1" },
};
const edited = [
  { name: "edit", prepare: behind(send(2, queue)), command: edit(2) },
  { name: "edit-keeps-files", prepare: behind(withFiles), command: edit(2) },
  { name: "edit-drops-file", prepare: behind(withFiles), command: edit(2, { attachments: [file] }) },
  {
    name: "edit-context",
    prepare: behind(send(2, queue)),
    command: edit(2, { context: { ...context, guest: guestContext.guest } }),
  },
  { name: "edit-model", prepare: behind(send(2, queue)), command: edit(2, { modelSelection: sonnet }) },
  {
    name: "edit-asked-to-command",
    prepare: behind(send(2, { ...queue, outputSchema: { type: "object" } })),
    command: edit(2, { text: "/compact" }),
  },
  {
    name: "edit-asked",
    prepare: behind(send(2, { ...queue, outputSchema: { type: "object" } })),
    command: edit(2),
  },
  {
    name: "edit-provider",
    providers: twoProviders,
    prepare: behind(send(2, queue)),
    command: edit(2, { modelSelection: codex }),
  },
  {
    name: "edit-declined",
    prepare: behind(send(2, auto), { dispatch: followUp(2, 1, { steerFollowUpAfterRunOrdinal: 1 }) }),
    command: edit(2, { context }),
  },
  {
    name: "edit-parked",
    prepare: [...thread, send(1), send(2, { dispatchMode: { type: "steer_active", targetRunId: run(1) } })],
    command: edit(2),
  },
  {
    name: "edit-parked-command",
    prepare: [...thread, send(1), send(2, { dispatchMode: { type: "steer_active", targetRunId: run(1) } })],
    command: edit(2, { text: "/context" }),
  },
  {
    name: "edit-parked-limited",
    prepare: [
      ...thread,
      other("thread.runtime-mode.set", { runtimeMode: "auto" }),
      send(1),
      send(2, { dispatchMode: { type: "steer_active", targetRunId: run(1) } }),
    ],
    limit: { runtimeMode: "auto", interactionMode: "default" },
    command: edit(2),
  },
  { name: "edit-goal-pause", prepare: behind(send(2, queue)), command: edit(2, { text: "/goal pause" }) },
  {
    name: "edit-wants-result",
    prepare: behind(
      send(2, { ...queue, outputSchema: { type: "object", properties: { ok: { type: "boolean" } } } }),
    ),
    command: edit(2, { text: "/compact" }),
  },
  {
    name: "edit-wants-result-command",
    prepare: behind(
      send(2, { ...queue, outputSchema: { type: "object", properties: { ok: { type: "boolean" } } } }),
    ),
    command: edit(2, { text: "/context" }),
  },
  { name: "edit-empty", prepare: behind(send(2, queue)), command: edit(2, { text: " \n" }) },
  { name: "edit-running", prepare: behind(send(2, queue)), command: edit(1) },
  { name: "edit-guest", prepare: [...behind(send(2, queue)), { sql: guest }], command: edit(2) },
];
const automatic = [
  {
    name: "edit-wake",
    providers: tasks.providers,
    prepare: [...tasks.running, ...tasks.delegate("a"), ...parentBusy, ...taskDone("a"), wait],
    command: ofWake({ ...edit(3), runId: wake }),
  },
  {
    name: "reorder-wake",
    providers: tasks.providers,
    prepare: [...tasks.running, ...tasks.delegate("a"), ...parentBusy, ...taskDone("a"), wait],
    command: ofWake({ ...reorder(3, null), runId: wake }),
  },
  {
    name: "reorder-before-wake",
    providers: tasks.providers,
    prepare: [
      ...tasks.running,
      ...tasks.delegate("a"),
      ...parentBusy,
      ...taskDone("a"),
      { dispatch: tasks.message(4, queue) },
      { dispatch: tasks.message(5, queue) },
      wait,
    ],
    command: ofWake({ ...reorder(3), runId: tasks.run(tasks.parent, 5), beforeRunId: wake }),
  },
  // The wake keeps its place in front.
  {
    name: "reorder-behind-wake",
    providers: tasks.providers,
    prepare: [
      ...tasks.running,
      ...tasks.delegate("a"),
      ...parentBusy,
      { dispatch: tasks.message(4, queue) },
      { dispatch: tasks.message(5, queue) },
      ...taskDone("a"),
      wait,
    ],
    command: ofWake({ ...reorder(3), runId: tasks.run(tasks.parent, 4), beforeRunId: tasks.run(tasks.parent, 3) }),
  },
];

const resume = { type: "queue.resume", commandId: "command:resume", threadId };
const startRun = (n) => ({ type: "queued-run.start", commandId: "command:start", threadId, runId: run(n) });
const held = (...queued) => [
  ...thread,
  ...running(1),
  ...queued,
  other("run.interrupt", { runId: run(1), holdQueue: true }),
  { emit: ["turnInterrupted", threadId] },
  { work: true },
  { advance: 1000 },
];
const heldThree = held(send(2, queue), send(3, queue), send(4, queue));
const failedTurn = (failure) => [
  ...thread,
  ...running(1),
  send(2, queue),
  { emit: ["turnFailed", threadId, { message: "It broke.", ...failure }] },
  { work: true },
  { advance: 1000 },
];
const limited = { class: "usage_limit", resetInMs: 3_600_000 };
const failedSetup = [
  ...thread,
  send(1, { dispatchMode: { type: "defer_start", workspaceStrategy: { type: "worktree", baseRef: "main" } } }),
  other("run.interrupt", { runId: run(1) }),
  { advance: 1000 },
  send(2, queue),
];
const resumed = [
  { name: "resume", prepare: heldThree, command: resume },
  { name: "resume-empty", prepare: [...thread, ...finished(1)], command: resume },
  {
    name: "resume-while-running",
    prepare: [...thread, ...running(1), send(2, queue), other("run.interrupt", { runId: run(1), holdQueue: true })],
    command: resume,
  },
  { name: "resume-after-failure", prepare: failedTurn({ class: "provider_error" }), command: resume },
  { name: "resume-usage-limit", prepare: failedTurn(limited), command: resume },
  { name: "resume-failed-setup", prepare: failedSetup, command: resume },
  { name: "resume-deleted", prepare: [...heldThree, other("thread.delete")], command: resume },
  { name: "start-now", prepare: heldThree, command: startRun(3) },
  { name: "start-now-first", prepare: heldThree, command: startRun(2) },
  { name: "start-now-usage-limit", prepare: failedTurn(limited), command: startRun(2) },
  { name: "start-now-while-running", prepare: behind(send(2, queue)), command: startRun(2) },
  { name: "start-now-ended", prepare: heldThree, command: startRun(1) },
];

export default [
  ...promoted, ...cancelled, ...wakes, ...reordered, ...edited, ...automatic, ...resumed,
];

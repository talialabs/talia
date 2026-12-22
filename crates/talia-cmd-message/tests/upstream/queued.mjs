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

export default [...promoted, ...cancelled, ...wakes];

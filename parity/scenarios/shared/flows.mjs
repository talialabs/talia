// The payloads the web app sends, and the steps most scenarios start with.

/** What `state/shell.ts` subscribes with. */
export const SHELL = {
  compactShell: true,
  compactIds: true,
  acceptShellDeltas: true,
  requestCompletionMarker: true,
};

/** What `state/threads.ts` subscribes with. */
export const threadPayload = (threadId) => ({
  threadId,
  requestCompletionMarker: true,
  acceptDedupedBodies: true,
  acceptTextDeltas: true,
  acceptCompactItemBodies: true,
});

export const synchronized = (item) => item.kind === "synchronized";

export async function createProject(t, name = "project", fields = {}) {
  const projectId = t.id(name);
  await t.mutateProject(`create ${name}`, {
    type: "project.create",
    commandId: t.id(`create-${name}`),
    projectId,
    title: "Parity project",
    workspaceRoot: t.project,
    ...fields,
  });
  return projectId;
}

export async function createThread(t, projectId, { name = "thread", runtimeMode = "full-access", model = t.model } = {}) {
  const threadId = t.id(name);
  await t.dispatch(`create ${name}`, {
    type: "thread.create",
    commandId: t.id(`create-${name}`),
    createdBy: "user",
    creationSource: "web",
    threadId,
    projectId,
    title: "Parity thread",
    modelSelection: model,
    runtimeMode,
    interactionMode: "default",
    branch: null,
    worktreePath: null,
  });
  return threadId;
}

/** A thread subscription that has delivered everything there was. */
export async function watchThread(t, threadId, label = "thread") {
  const thread = await t.subscribe(label, "orchestration.subscribeThread", threadPayload(threadId));
  await thread.waitFor(synchronized, "synchronized");
  return thread;
}

/** A project, a thread in it and a subscription to the thread. */
export async function openThread(t, options) {
  const projectId = await createProject(t);
  const threadId = await createThread(t, projectId, options);
  return { projectId, threadId, thread: await watchThread(t, threadId) };
}

export async function sendMessage(t, threadId, name, text, more = {}) {
  await t.dispatch(`send ${name}`, {
    type: "message.dispatch",
    commandId: t.id(`send-${name}`),
    createdBy: "user",
    creationSource: "web",
    threadId,
    messageId: t.id(`message-${name}`),
    text,
    attachments: [],
    ...(more.explicitQueue ? {} : { deliveryIntent: "auto" }),
    dispatchMode: { type: "start_immediately" },
    ...more,
  });
}

/** The domain event of a thread stream item, if it is one of `type`. */
export const eventOf = (type) => (item) => item.kind === "event" && item.event.type === type;

export const runIs =
  (status, ordinal) =>
  (item) =>
    item.kind === "event" &&
    item.event.type === "run.updated" &&
    item.event.payload.status === status &&
    (ordinal === undefined || item.event.payload.ordinal === ordinal);

/** The run's end and the checkpoint taken after it. */
export async function turnEnds(thread, status = "completed", ordinal = 1) {
  const item = await thread.waitFor(runIs(status, ordinal), `run ${ordinal} to be ${status}`);
  return item.event.payload;
}

/** The run's end, and its checkpoint, which a busy machine takes seconds for. */
export async function turnIsKept(thread, status = "completed", ordinal = 1) {
  const kept = (item) => runIs(status, ordinal)(item) && item.event.payload.checkpointId;
  const item = await thread.waitFor(kept, `run ${ordinal} to be ${status}, with its checkpoint`);
  return item.event.payload;
}

/**
 * A subagent's thread that is done settles on its own: at once if the look that its
 * last event asks for comes after the end of its task was stored, else with the look
 * of every minute. Which one is chance. A changed setting asks for that look now, so
 * the thread is settled either way.
 */
export async function subagentsSettle(t) {
  await t.call("look for what is done", "server.updateSettings", { patch: { sidebarAutoSettleAfterDays: 5 } });
  await t.settle();
}

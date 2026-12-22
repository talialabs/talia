// The cases of `TaliaRemoteTasks.test.ts`: `node task-cases.mjs delegate|follow`.
const parent = {
  id: "thread:parent",
  projectId: "project:delegation",
  title: "Parent",
  providerInstanceId: "claudeAgent",
  modelSelection: { instanceId: "claudeAgent", model: "claude-opus-5-5" },
  runtimeMode: "full-access",
  interactionMode: "default",
  archivedAt: null,
  deletedAt: null,
};
const run = {
  id: "run:thread:thread%3Aparent:ordinal:1",
  ordinal: 1,
  status: "running",
  providerInstanceId: "claudeAgent",
  rootNodeId: "node:run:9AH0NddrnidAh_7mYmbIjR",
  userMessageId: "message:1",
};
const link = { label: "Laptop", access: "full-access" };
const error = (code, message) => ({ error: { code, message } });
const offline = error("orchestration_error", "It may be offline.");

const project = (id, title, key) => ({
  id,
  title,
  repositoryIdentity: key ? { canonicalKey: key } : null,
});
const repository = "github.com/owner/thing";
const listed = (projects, nextCursor = null) => ({ ok: { projects, nextCursor } });
const one = listed([project("project:other", "Other"), project("project:there", "Thing", repository)]);
const launched = {
  ok: {
    threadId: "thread:there",
    runId: "run:there",
    modelSelection: { instanceId: "claudeAgent", model: "claude-opus-5-5" },
  },
};
const provider = (providerInstanceId, driverKind, canRunChildTask = true) => ({
  providerInstanceId,
  driverKind,
  canRunChildTask,
});
const there = "environment-there";
const delegate = (name, input = {}, extra = {}) => {
  const { target, ...rest } = input;
  return {
    name,
    parent,
    runs: [run],
    link,
    repository,
    answers: [one, launched],
    ...extra,
    asks: {
      kind: "delegate",
      input: { task: "Do it", ...rest, target: { environmentId: there, ...target } },
    },
  };
};
const lower = { ...parent, runtimeMode: "auto-accept-edits", interactionMode: "plan" };
const modes = [
  { id: "agent-mode", label: "Mode", type: "select", role: "mode", options: [{ id: "wild", label: "Wild" }] },
  { id: "effort", label: "Effort", type: "select", options: [{ id: "high", label: "High" }] },
];
const options = [
  { id: "agent-mode", value: "wild" },
  { id: "effort", value: "high" },
  { id: "_t3/session-mode", value: "x" },
];
const withOptions = {
  ...parent,
  modelSelection: { ...parent.modelSelection, options },
};
const providers = [
  {
    instanceId: "claudeAgent",
    models: [{ capabilities: { optionDescriptors: modes } }, { capabilities: null }],
  },
];
const capabilities = (...rows) => ({ ok: { providers: rows } });
const named = { projectId: "project:named" };

const delegates = [
  delegate("plain"),
  delegate("retry-key", { clientRequestId: "key/1", title: "Look", role: "reviewer" }),
  delegate("role-general", { role: "general", target: named }, { answers: [launched] }),
  delegate("wait-mode", { mode: "wait", target: named }, { answers: [launched] }),
  delegate("no-run-there", { target: named }, {
    answers: [{ ok: { ...launched.ok, runId: null } }],
  }),
  delegate("no-link-row", { target: named }, { answers: [launched], link: null }),
  delegate("other-session", {}, { caller: "codex" }),
  delegate("parent-ended", {}, { runs: [{ ...run, status: "completed" }] }),
  delegate("model", { target: { ...named, model: "claude-haiku-5" } }, { answers: [launched] }),
  delegate("other-instance", { target: { ...named, providerInstanceId: "codex" } }, { answers: [] }),
  delegate("other-instance-model", {
    target: { ...named, providerInstanceId: "codex", model: "gpt-6", options: [{ id: "effort", value: "high" }] },
  }, { answers: [launched] }),
  delegate("driver-own", { target: { ...named, driverKind: "claude" } }, {
    answers: [capabilities(provider("other", "claude"), provider("claudeAgent", "claude")), launched],
  }),
  delegate("driver-first", { target: { ...named, driverKind: "codex", model: "gpt-6" } }, {
    answers: [
      capabilities(provider("claudeAgent", "claude"), provider("off", "codex", false), provider("codex-2", "codex")),
      launched,
    ],
  }),
  delegate("driver-none", { target: { ...named, driverKind: "codex", model: "gpt-6" } }, {
    answers: [capabilities(provider("off", "codex", false))],
  }),
  delegate("driver-mismatch", { target: { ...named, driverKind: "codex", providerInstanceId: "claudeAgent" } }, {
    answers: [capabilities(provider("claudeAgent", "claude"))],
  }),
  delegate("driver-unknown-instance", { target: { ...named, driverKind: "codex", providerInstanceId: "new", model: "m" } }, {
    answers: [capabilities(), launched],
  }),
  delegate("driver-offline", { target: { driverKind: "codex" } }, { answers: [offline] }),
  delegate("options-full", { target: named }, { parent: withOptions, providers, answers: [launched] }),
  delegate("options-narrow-link", { target: named }, {
    parent: withOptions, providers, answers: [launched], link: { ...link, access: "auto" },
  }),
  delegate("options-lower-parent", { target: named }, {
    parent: { ...withOptions, runtimeMode: "auto" }, providers, answers: [launched],
  }),
  delegate("modes-lower", { runtimeMode: "approval-required", interactionMode: "plan", target: named }, { answers: [launched] }),
  delegate("modes-inherit", { runtimeMode: "inherit", interactionMode: "inherit", target: named }, { answers: [launched], parent: lower }),
  delegate("modes-raise-runtime", { runtimeMode: "full-access", target: named }, { answers: [], parent: lower }),
  delegate("modes-raise-interaction", { interactionMode: "default", target: named }, { answers: [], parent: lower }),
  delegate("project-no-repository", {}, { repository: null, answers: [] }),
  delegate("project-none", {}, { answers: [listed([project("p", "P")])] }),
  delegate("project-pages", {}, {
    answers: [listed([project("p", "P")], 100), listed([project("q", "Q", repository)]), launched],
  }),
  delegate("project-several", {}, {
    answers: [listed([project("p", "P", repository)], 100), listed([project("q", "Q", repository)])],
  }),
  delegate("worktree", { isolation: "worktree", target: named }, { answers: [launched] }),
  delegate("worktree-older", { isolation: "worktree", target: named }, {
    answers: [error("invalid_request", 'Missing key at ["workspaceStrategy"]["baseRef"]')],
  }),
  delegate("shared-older", { target: named }, { answers: [error("invalid_request", "a baseRef")] }),
  delegate("launch-refused", { target: named }, { answers: [error("capability_denied", "No.")] }),
  delegate("not-recorded", { clientRequestId: "key", target: named }, {
    answers: [launched, { ok: {} }],
    refuse: { "delegated_task.remote.request": 1 },
  }),
];

const child = (extra = {}) => ({
  environmentId: there,
  threadId: "thread:there",
  label: "Laptop",
  title: "There",
  runId: "run:there",
  ...extra,
});
const task = (extra = {}) => ({
  id: "node:task/1",
  threadId: "thread:parent",
  title: "The task",
  status: "running",
  result: null,
  runId: run.id,
  driver: "remote",
  providerInstanceId: "claudeAgent",
  model: "claude-opus-5-5",
  remoteChild: child(),
  startedAt: "2026-01-01T00:00:10.000Z",
  completedAt: null,
  open: true,
  ...extra,
});
const follow = (name, answers, extra = {}) => ({
  name,
  parent,
  runs: [run],
  tasks: [task()],
  link,
  waitsByRun: true,
  starts: true,
  answers,
  ...extra,
});
const waited = (status = "completed", extra = {}) => ({
  ok: { threadId: "thread:there", runId: "run:there", status, timedOut: false, ...extra },
});
const goesOn = (status = "running", extra = {}) => waited(status, { timedOut: true, ...extra });
const text = (itemId, text, extra = {}) => ({ itemId, type: "assistant_message", runId: "run:there", text, ...extra });
const page = (items, extra = {}) => ({
  ok: {
    thread: { itemCount: items.length, activeRunId: null },
    recentRuns: [{ runId: "run:there", status: "completed", model: "claude-opus-5-5", executedModel: null }],
    items,
    hasMore: false,
    nextPosition: null,
    ...extra,
  },
});
const reply = page([text("1", "Working"), text("2", "Done"), text("3", "Later", { runId: "run:other" })]);
const stop = { ok: {} };
const finish = (extra = {}) => ({
  type: "delegated_task.remote.complete",
  taskId: "node:task/1",
  status: "cancelled",
  result: "Cancelled.",
  ...extra,
});
const asks = (kind, extra = {}) => ({ starts: false, asks: { kind, ...extra } });
const runs = (rows, activeRunId = null) => page([], { thread: { itemCount: 0, activeRunId }, recentRuns: rows });
const asking = (...ids) => goesOn("waiting", { pendingQuestionRequestIds: ids });
const wake = (id) => ({
  ...run,
  id: `run:wake:${id}`,
  ordinal: 2,
  status: "queued",
  userMessageId: `message:remote-question:node%3Atask%2F1:${id}`,
});
const send = (sent, extra = {}, input = { message: "And this" }) => ({
  starts: false,
  tasks: [task({ status: "completed", result: "Did it", open: false })],
  asks: {
    kind: "followUp",
    environmentId: there,
    input,
    sent: { threadId: "thread:there", messageId: "message:9", runId: "run:next", delivery: "started", ...sent },
  },
  ...extra,
});
const second = task({ id: "node:task:2", open: false, remoteChild: child({ runId: "run:two" }) });
const resultRun = (runId, status = "completed") => ({ resultRun: { runId, status } });

const follows = [
  follow("done", [waited(), reply]),
  follow("goes-on-then-done", [goesOn(), waited("running"), waited(), reply]),
  follow("failed", [waited("failed"), page([
    text("1", "Working"),
    { ...text("2", "It broke"), type: "error" },
    { ...text("3", "Not mine"), type: "error", runId: "run:other" },
  ])]),
  follow("failed-no-error", [waited("failed"), reply]),
  follow("interrupted", [waited("interrupted"), reply]),
  follow("rolled-back", [waited("rolled_back"), page([])]),
  follow("no-reply", [waited(), page([])]),
  follow("other-model", [waited(), page([text("1", "Done")], {
    recentRuns: [{ runId: "run:there", status: "completed", model: "claude-opus-5-5", executedModel: "claude-haiku-5" }],
  })]),
  follow("same-model-level", [waited(), page([text("1", "Done")], {
    recentRuns: [{ runId: "run:there", status: "completed", model: "gpt-6", executedModel: "gpt-6-high" }],
  })]),
  follow("pages", [
    waited("cancelled"),
    page([text("1", "One")], { hasMore: true, nextPosition: 100, thread: { itemCount: 350 } }),
    page([text("2", "Two")], { hasMore: true, nextPosition: 200, thread: { itemCount: 350 } }),
    page([], { thread: { itemCount: 350 } }),
  ]),
  follow("end-probed", [
    waited(),
    page([text("1", "One")], { hasMore: true, nextPosition: 100, thread: { itemCount: 350 } }),
    page([text("2", "Last")], { thread: { itemCount: 350 } }),
  ]),
  follow("end-probed-in-vain", [
    waited(),
    page([text("1", "One")], { hasMore: true, nextPosition: 100, thread: { itemCount: 350 } }),
    page([], { thread: { itemCount: 350 } }),
    page([], { thread: { itemCount: 350 } }),
  ]),
  follow("failed-pages", [
    waited("failed"),
    page([], { hasMore: true, nextPosition: 99, thread: { itemCount: 350 } }),
    page([{ ...text("2", "I"), type: "error", textTruncated: true, nextTextOffset: 1 }], {
      hasMore: true, nextPosition: 199, thread: { itemCount: 350 },
    }),
    page([], { hasMore: true, nextPosition: 299, thread: { itemCount: 350 } }),
    page([], { thread: { itemCount: 350 } }),
    page([{ itemId: "2", text: "t bro", textTruncated: true, nextTextOffset: 6 }]),
    page([{ itemId: "2", text: "ke" }]),
  ]),
  follow("no-run-there", [waited(null, { runId: null }), page([text("1", "Any", { runId: "run:any" })])], {
    tasks: [task({ remoteChild: child({ runId: undefined }) })],
  }),
  follow("no-run-no-reply", [waited(null, { runId: null }), page([])], {
    tasks: [task({ remoteChild: child({ runId: undefined }) })],
  }),
  follow("result-run", [waited("completed", resultRun("run:wake")), page([text("1", "Mine"), text("2", "After", { runId: "run:wake" })])]),
  follow("result-run-same", [waited("completed", resultRun("run:there", "failed")), page([])]),
  follow("result-run-shared", [waited("completed", resultRun("run:two")), reply], {
    tasks: [task(), second], waitsByRun: false,
  }),
  follow("result-run-shared-by-run", [waited("completed", resultRun("run:two")), page([text("1", "Both", { runId: "run:two" })])], {
    tasks: [task(), second],
  }),
  follow("result-run-earlier-task", [waited("completed", resultRun("run:two")), page([text("1", "Both", { runId: "run:two" })])], {
    tasks: [task(), { ...second, status: "completed", result: "x", completedAt: "2026-01-01T00:00:05.000Z" }],
    waitsByRun: false,
  }),
  follow("shared-answer", [waited("completed", resultRun("run:two"))], {
    tasks: [task(), {
      ...second, status: "completed", result: "The one answer", executedModel: "claude-haiku-5",
      remoteResultRunId: "run:two", completedAt: "2026-01-01T00:00:20.000Z",
    }],
  }),
  follow("offline-then-done", [offline, waited(), offline, waited(), reply]),
  follow("revoked", [error("capability_denied", "The link was revoked.")]),
  follow("thread-gone", [error("thread_not_found", "No thread.")], {
    tasks: [task({ remoteChild: child({ stopCount: 2 }) })],
  }),
  follow("run-gone", [error("run_not_found", "No run.")]),
  follow("unlinked", [error("invalid_request", "Not linked.")], { link: null }),
  follow("bad-request-while-linked", [error("invalid_request", "Odd."), waited(), reply]),
  follow("complete-refused", [waited(), reply, waited(), reply], {
    refuse: { "delegated_task.remote.complete": 1 },
  }),
  follow("defects", [{ dies: true }, { dies: true }, { dies: true }]),
  follow("defects-between", [{ dies: true }, { dies: true }, offline, { dies: true }, waited(), reply]),
  follow("cancelled-while-waiting", [{ hangs: true, meanwhile: [finish()] }, runs([{ runId: "run:there", status: "running" }]), stop]),
  follow("cancelled-while-reading", [waited(), { ...reply, meanwhile: [finish()] }, runs([]), stop]),
  follow("queued", [goesOn("queued"), goesOn("running"), waited(), reply], { tasks: [task({ status: "pending" })] }),
  follow("queued-start-refused", [goesOn("running"), goesOn("running"), waited(), reply], {
    tasks: [task({ status: "pending" })], refuse: { "delegated_task.remote.start": 1 },
  }),
  follow("owes-stop", [runs([{ runId: "run:there", status: "running" }]), stop], {
    tasks: [task({ status: "completed", result: "Did it", remoteChild: child({ stoppedThere: false, stopCount: 1 }) })],
  }),
  follow("owes-stop-queued", [runs([{ runId: "run:there", status: "queued" }]), stop], {
    tasks: [task({ status: "cancelled", result: "Cancelled." })],
  }),
  follow("owes-stop-unlisted", [runs([], "run:other"), stop], {
    tasks: [task({ status: "interrupted", result: "Stopped" })],
  }),
  follow("owes-stop-unlisted-active", [runs([], "run:there"), stop], {
    tasks: [task({ status: "interrupted", result: "Stopped" })],
  }),
  follow("owes-stop-no-run", [stop], {
    tasks: [task({ status: "cancelled", result: "Cancelled.", remoteChild: child({ runId: undefined }) })],
  }),
  follow("owes-stop-refused", [error("runtime_mode_escalation_denied", "Above.")], {
    tasks: [task({ status: "cancelled", result: "Cancelled." })],
  }),
  follow("owes-stop-offline", [offline, runs([]), stop], {
    tasks: [task({ status: "cancelled", result: "Cancelled." })],
  }),
  follow("owes-nothing", [], {
    tasks: [task({ status: "cancelled", result: "Cancelled.", remoteChild: child({ stoppedThere: true }) })],
  }),
  follow("question", [asking("ask:2", "ask:1"), asking("ask:2", "ask:1"), asking("ask:1"), waited(), reply]),
  follow("question-answered-queued", [asking("ask:1"), waited(), reply], { runs: [run, wake("ask:1")] }),
  follow("question-after-restart", [asking(), waited(), reply], { runs: [run, wake("ask:1")] }),
  follow("question-parent-archived", [asking("ask:1"), waited(), reply], {
    parent: { ...parent, archivedAt: "2026-01-01T00:00:00.000Z" },
  }),
  follow("question-of-nobody", [asking("ask:1"), waited(), reply], { tasks: [task({ runId: null })] }),
  follow("question-while-queued", [goesOn("waiting", { pendingQuestionRequestIds: ["ask:1"] }), waited(), reply], {
    tasks: [task({ status: "pending" })],
  }),

  follow("cancel", [runs([{ runId: "run:there", status: "running" }]), stop], asks("cancel", { input: {} })),
  follow("cancel-reason", [runs([{ runId: "run:there", status: "queued" }]), stop], asks("cancel", {
    input: { reason: "Not needed", clientRequestId: "key" },
  })),
  follow("cancel-offline", [offline], asks("cancel", { input: { reason: "No" } })),
  follow("cancel-not-recorded", [runs([]), stop], {
    ...asks("cancel", { input: {} }), refuse: { "delegated_task.remote.complete": 1 },
  }),
  follow("cancel-finished", [stop], {
    ...asks("cancel", { input: {} }),
    tasks: [task({ status: "completed", result: "Did it", remoteChild: child({ stopCount: 3 }) })],
  }),
  follow("cancel-finished-offline", [offline], {
    ...asks("cancel", { input: {} }), tasks: [task({ status: "cancelled", result: "Cancelled." })],
  }),
  follow("status", [runs([{ runId: "run:there", status: "starting" }])], asks("status")),
  follow("status-unknown", [runs([])], asks("status")),
  follow("status-offline", [offline], asks("status")),
  follow("status-no-run", [], { ...asks("status"), tasks: [task({ remoteChild: child({ runId: undefined }) })] }),

  follow("follow-up", [], send({})),
  follow("follow-up-queued", [], send({ delivery: "queued" })),
  follow("follow-up-steer", [], send({ delivery: "steered" })),
  follow("follow-up-other-thread", [], send({ threadId: "thread:else" })),
  follow("follow-up-running-task", [], send({}, { tasks: [task({ open: false })] })),
  follow("follow-up-no-model", [], send({}, { tasks: [task({ result: "x", model: null, open: false })] })),
  follow("follow-up-no-title", [], send({}, { tasks: [task({ result: "x", title: null, open: false })] })),
  follow("follow-up-ended-parent", [], send({}, {
    runs: [{ ...run, status: "completed", startedAt: "2026-01-01T00:00:00.000Z" }],
  })),
  follow("follow-up-not-recorded", [], send({}, { refuse: { "delegated_task.remote.request": 1 } })),
  follow("follow-up-not-recorded-key", [], send(
    {}, { refuse: { "delegated_task.remote.request": 1 } }, { message: "And this", clientRequestId: "key" },
  )),
];

const cases = { delegate: delegates, follow: follows }[process.argv[2]];
process.stdout.write(JSON.stringify({ cases }));

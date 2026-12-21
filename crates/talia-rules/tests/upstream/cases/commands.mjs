// Follow-ups and effects of commands, delegated task helpers and error texts.
import { DateTime, Effect, below, chance, decode, effect, encode, many, pick } from "../harness.mjs";
import { orchestrator as o, subagents as s, userErrors as e } from "../modules.mjs";
import {
  decodeRecords,
  emptyThread,
  messageIds,
  messageJson,
  messageText,
  modelSelection,
  nodeIds,
  notification,
  runIds,
  runJson,
  subagentJson,
  times,
} from "../scenarios.mjs";

const id = (record) => record?.id ?? null;
const at = "2026-01-01T03:00:00.000Z";

const threadOfTasks = () => {
  const runs = many(1, 5, (index) => runJson(index, {
    ...(chance(0.5) ? { status: "completed" } : {}),
    ...(chance(0.3) ? { delegatedTaskId: pick(["node-1", "node-2"]) } : {}),
  }));
  return {
    ...emptyThread(),
    runs,
    subagents: many(0, 3, (index) => subagentJson(index, {
      ...(chance(0.15) ? { title: "  a \n\t long   title " } : {}),
      ...(chance(0.1) ? { result: "é".repeat(5000 + below(4000)) } : {}),
    })),
    messages: runs.map((run, index) =>
      messageJson(index, {
        runId: run.id,
        id: run.userMessageId,
        ...(chance(0.5) ? { notification: notification() } : {}),
      })),
  };
};

const commandJson = () => ({
  type: "message.dispatch",
  commandId: "command-1",
  threadId: "thread-1",
  messageId: "msg-1",
  text: messageText(),
  attachments: chance(0.1) ? [{ type: "image", id: "attachment-1", name: "a.png", mimeType: "image/png", sizeBytes: 1 }] : [],
  dispatchMode: { type: "start_immediately" },
  createdBy: pick(["user", "agent", "agent"]),
  creationSource: pick(["web", "mcp", "server", "provider"]),
  ...(chance(0.1) ? { scheduledTaskId: "schedule-1" } : {}),
  ...(chance(0.1) ? { restartContinuationOfRunId: "run-1" } : {}),
  ...(chance(0.15) ? { usageLimitContinuationOfRunId: "run-1" } : {}),
  ...(chance(0.3) ? { notification: notification() } : {}),
});

export default async (g) => {
  for (let count = 0; count < 200; count++) {
    const json = threadOfTasks();
    const r = decodeRecords(json);
    const index = g.thread(json);
    const taskIds = many(1, 3, () => pick(nodeIds));
    g.add("delegated_completion_wake_detail", index, { taskIds }, o.delegatedCompletionWakeDetail(taskIds, r.subagents));
    g.add("has_running_delegated_tasks", index, {}, o.hasRunningDelegatedTasks(r.subagents));
    g.add("cancelled_app_owned_task", index, { now: at },
      r.subagents.map((task) =>
        encode("OrchestrationV2Subagent", o.cancelledAppOwnedTask(task, DateTime.makeUnsafe(at)))));
    g.add("monitor_update_run_ids", index, {}, r.runs.map((run) => s.monitorUpdateRunIds(r.messages, r.runs).has(run.id)));
    g.add("cancel_covers_run", index, {},
      [undefined, ...r.runs].map((cancelled) => r.runs.map((run) => o.cancelCoversRun(r, cancelled?.id, run))));
    g.add("ran_since", index, {}, r.runs.map((run) => r.runs.map((floor) => o.ranSince(run, floor))));
    const floor = chance(0.85) ? pick(r.runs) : undefined;
    const reports = r.runs.filter(() => chance(0.3));
    const args = { floor: floor?.id ?? null, reports: reports.map(id) };
    g.add("report_runs_read", index, args,
      r.runs.map((run) => o.reportRunsRead({ ...r, runsFloor: floor }, run, reports)));

    const trigger = {
      createdBy: pick(["user", "agent", "agent", "agent"]),
      creationSource: pick(["web", "mcp", "mcp", "mcp"]),
      ...(chance(0.7) ? { senderThreadId: pick(["thread-2", "thread-3", "thread-4"]) } : {}),
      ...(chance(0.1) ? { notification: {} } : {}),
      ...(chance(0.1) ? { delegatedCompletion: {} } : {}),
      ...(chance(0.1) ? { restartContinuationOfRunId: "run-1" } : {}),
    };
    for (const delivery of ["immediate", "automatic-queue", "explicit-queue"]) {
      const out = o.wakeWorkStartedAt(r, trigger, delivery).workStartedAt;
      g.add("wake_work_started_at", index, { trigger, delivery },
        out === undefined ? null : encode("OrchestrationV2Run", { ...r.runs[0], workStartedAt: out }).workStartedAt);
    }

    const checkpoints = [{ id: "checkpoint-1", runId: chance(0.8) ? pick(runIds) : null }];
    for (const point of [
      { type: "latest_stable" },
      { type: "run", runId: pick(runIds) },
      { type: "checkpoint", checkpointId: pick(["checkpoint-1", "checkpoint-2"]) },
    ]) {
      g.add("run_for_source_point", index, { point, run: checkpoints[0].runId },
        id(o.runForSourcePoint({ runs: r.runs, checkpoints }, point)));
    }
  }
  for (let count = 0; count < 300; count++) {
    const json = commandJson();
    g.add("may_start_subagent_followup", null, { command: json },
      o.mayStartSubagentFollowup(decode("OrchestrationV2Command", json)));
  }
  for (let count = 0; count < 40; count++) {
    const command = {
      type: "thread.metadata.update",
      commandId: "command-1",
      threadId: "thread-1",
      ...(chance(0.8)
        ? { continuation: chance(0.5) ? { messageId: "msg-1", text: "carry on" } : { messageId: "msg-2", resumeRunId: "run-2" } }
        : {}),
    };
    const out = o.metadataUpdateContinuation(decode("OrchestrationV2Command", command));
    g.add("metadata_update_continuation", null, { command },
      out === undefined ? null : encode("OrchestrationV2Command", out));
  }
  for (let count = 0; count < 60; count++) {
    const command = {
      type: "thread.create",
      createdBy: pick(["user", "agent"]),
      creationSource: pick(["web", "mcp"]),
      commandId: "command-1",
      threadId: "thread-1",
      projectId: "project-1",
      title: "A thread",
      modelSelection: modelSelection(),
      runtimeMode: "full-access",
      interactionMode: "default",
      branch: null,
      worktreePath: null,
      ...(chance(0.85)
        ? {
            initialMessage: {
              messageId: pick(messageIds),
              text: messageText(),
              attachments: [],
              ...(chance(0.3) ? { titleSeed: "Seed" } : {}),
              ...(chance(0.3) ? { senderThreadId: "thread-2" } : {}),
              ...(chance(0.2) ? { scheduledTaskId: "schedule-1" } : {}),
              ...(chance(0.4) ? { workspaceStrategy: { type: "worktree", baseRef: "main", runSetupScript: true } } : {}),
            },
          }
        : {}),
    };
    const out = o.threadCreateInitialMessage(decode("OrchestrationV2Command", command));
    g.add("thread_create_initial_message", null, { command },
      out === undefined ? null : encode("OrchestrationV2Command", out));
  }
  const decodeAnswers = (value) => {
    try {
      return Effect.runSync(o.decodeUserInputAnswers(value));
    } catch {
      return null;
    }
  };
  const answer = () => pick(["yes", ["a", "b"], [], { answers: ["a"] }, { answers: [], extra: 1 }, { answers: "a" }, 1, null, [1], {}]);
  for (let count = 0; count < 80; count++) {
    const value = chance(0.92)
      ? Object.fromEntries(many(0, 3, (index) => [`q${index}`, chance(0.75) ? pick(["yes", ["a"], { answers: ["b"] }]) : answer()]))
      : pick(["text", [], null, 3]);
    g.add("decode_user_input_answers", null, { value }, decodeAnswers(value));
  }
  for (const kind of [{ type: "initial", messageId: "msg-1" }, { type: "regenerate" }]) {
    g.add("thread_title_generation_effect", null, { kind },
      o.pendingThreadTitleGenerationEffect("command-1", "thread-1", kind));
  }
  for (const reason of [null, "Stopped by the user"]) {
    g.add("delegated_tasks_stop_effect", null, { reason },
      o.delegatedTasksStopEffect({ commandId: "command-1", threadId: "thread-1", ...(reason === null ? {} : { reason }) }));
  }
  {
    const item = {
      id: "item-1", threadId: "thread-1", runId: "run-1", nodeId: null, providerThreadId: null, providerTurnId: null,
      nativeItemRef: null, parentItemId: null, ordinal: 1, status: "failed", title: null, startedAt: times[0],
      completedAt: times[1], updatedAt: times[1], type: "command_execution", input: "Preparing workspace",
      output: "boom", exitCode: 1, outputIndicatesFailure: true,
    };
    g.add("without_preparation_result", null, { item },
      encode("OrchestrationV2TurnItem", o.withoutPreparationResult(decode("OrchestrationV2TurnItem", item))));
  }
  g.add("constants", null, {}, [
    o.WORKSPACE_PREPARATION_INPUT,
    o.QUEUED_TURN_START_GRACE_MS,
    o.QUEUED_TURN_STEER_WINDOW_MS,
    o.RUNTIME_REQUEST_DELIVERY_FAILED_MESSAGE,
    o.DELEGATED_CHILD_RUN_WINDOW,
    o.FRESH_CONTEXT_DETACH_REASON,
  ]);
  const Schedule = await effect("Schedule");
  const Duration = await effect("Duration");
  const step = await Effect.runPromise(Schedule.toStep(o.parentTaskSyncRetry));
  const delays = [];
  for (let now = 0; delays.length < 200; ) {
    const next = await Effect.runPromise(step(now, undefined).pipe(Effect.option));
    if (next._tag === "None") break;
    const millis = Duration.toMillis(next.value[1]);
    delays.push(millis);
    now += millis;
  }
  g.add("parent_task_sync_retry", null, {}, delays);

  // Error texts.
  const SqlError = await effect("sql/SqlError");
  for (const errcode of [null, 0, 1, 5, 6, 8, 10, 11, 13, 14, 26, 261, 2067, 3338, -5]) {
    const error = new SqlError.SqlError({
      reason: new SqlError.UnknownError({ cause: errcode === null ? {} : { errcode } }),
    });
    g.add("database_error_message", null, { errcode }, e.userFacingDatabaseErrorMessage(error));
  }
  const instanceIds = [
    "claudeAgent", "codex", "cursor", "grok", "antigravity", "fx", "kiro", "muse", "acpRegistry", "pi", "opencode",
    "claude-2", "myAgent", "AGENT", "Agent", " spacedagent ", "éagent", "x", "agentx", "😀Agent",
  ];
  for (const instance of instanceIds) {
    g.add("provider_display_name", null, { instance }, e.providerDisplayName(instance));
    for (const capability of [
      "queued_messages", "active_steering", "interrupt_restart_steering", "interrupt", "native_fork", "fork_from_turn",
      "rollback", "rollback_snapshot", "context_handoff", "strong_terminal_status", "other",
    ]) {
      g.add("capability_rejection_message", null, { instance, capability },
        e.policyRejectionMessage({
          _tag: "CommandPolicyCapabilityUnsupportedError",
          providerInstanceId: instance,
          capability,
        }) ?? null);
    }
  }
  const messages = [
    "Failed to dispatch orchestration V2 command", "Failed to dispatch orchestration command x",
    "Provider adapter failed while dispatching orchestration command y", "boom", " boom ", "", "  ", "disk on fire",
    "no such thread",
  ];
  for (let count = 0; count < 120; count++) {
    const chain = many(0, 5, () => pick(messages));
    const cause = chain.reduceRight((inner, message) => ({ message, cause: inner }), undefined);
    g.add("dispatch_error_message", null, { chain }, e.userFacingDispatchErrorMessage(cause) ?? null);
  }
};

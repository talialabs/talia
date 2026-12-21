import { Effect, below, chance, decode, pick } from "../harness.mjs";
import { policy } from "../modules.mjs";
import {
  THREAD, attemptIds, capabilities, decodeRecords, emptyThread, messageJson, messageText, modelSelection,
  providerThreadJson, providerTurnJson, runIds, runJson, sessionJson, threadJson,
} from "../scenarios.mjs";

/** A thread with one active run, its provider thread, session and turn mostly in place. */
function steering() {
  const empty = emptyThread();
  const target = runJson(1, {
    status: pick(["running", "running", "running", "starting", "waiting", "completed"]),
    providerThreadId: "pt-1",
    activeAttemptId: "attempt-1",
    modelSelection: { instanceId: "claudeAgent", model: "model-a" },
  });
  const runs = [...(chance(0.5) ? [runJson(0)] : []), target];
  if (chance(0.3)) runs.push(runJson(2, { status: "queued", ...(chance(0.4) ? { queueHeld: true } : {}) }));
  return {
    ...empty,
    thread: threadJson(),
    runs,
    messages: runs.map((run) =>
      messageJson(runIds.indexOf(run.id), chance(0.8) ? { text: "hello", attachments: [] } : {}),
    ),
    providerThreads: [providerThreadJson(0, { providerSessionId: chance(0.9) ? "ps-1" : null })],
    providerSessions: [sessionJson(0)],
    providerTurns: chance(0.85)
      ? [providerTurnJson(0, { runAttemptId: pick(["attempt-1", "attempt-1", attemptIds[1]]), status: pick(["running", "running", "completed"]) })]
      : [],
    runtimeRequests: chance(0.1)
      ? [{ id: "request-1", nodeId: "node-1", providerTurnId: null, nativeRequestRef: null, kind: "command", status: "pending", responseCapability: { type: "live", providerSessionId: "ps-1" }, createdAt: runs[0].requestedAt, resolvedAt: null }]
      : [],
  };
}

const modes = () =>
  pick([
    { type: "start_immediately" },
    { type: "queue_after_active" },
    { type: "steer_active", targetRunId: pick(["run-2", "run-2", "run-1", "run-9"]) },
    { type: "restart_active", targetRunId: "run-2" },
  ]);

const commandId = "command-1";
const providerInstanceId = "claudeAgent";

export default (g) => {
  const run = (effect) => Effect.runSyncExit(effect);
  const outcome = (effect) => {
    const exit = run(effect);
    if (exit._tag === "Success") return { ok: exit.value ?? null };
    const error = exit.cause.reasons[0].error;
    return { capability: error.capability, message: error.message };
  };

  for (let index = 0; index < 200; index++) {
    const json = steering();
    const thread = g.thread(json);
    const records = decodeRecords(json);
    const intent = pick([undefined, "auto", "auto", "steer", "restart"]);
    const attachments = chance(0.1) ? [{ type: "image", id: "attachment-1", name: "a.png", mimeType: "image/png", sizeBytes: 1 }] : [];
    const text = messageText();
    const mode = modes();
    const args = { mode, intent: intent ?? null, text, attachments };
    g.add("resolve_message_dispatch", thread, args, policy.resolveMessageDispatch(records, { dispatchMode: mode, deliveryIntent: intent, text, attachments }));
    g.add("resolve_message_dispatch_intent", thread, args, policy.resolveMessageDispatchIntent(records, mode, intent));
    const selection = chance(0.8) ? { instanceId: "claudeAgent", model: "model-a" } : modelSelection();
    const hasAttachments = chance(0.3);
    g.add(
      "unattended_steer_allowed",
      thread,
      { targetRunId: "run-2", modelSelection: selection, hasAttachments },
      policy.unattendedSteerAllowed(records, "run-2", decode("ModelSelection", selection), hasAttachments),
    );
  }

  for (let index = 0; index < 250; index++) {
    const caps = below(capabilities.length);
    const capability = decode("OrchestrationV2ProviderCapabilities", capabilities[caps]);
    const input = { commandId, threadId: THREAD, providerInstanceId, capabilities: capability };
    const add = (fn, args, out) => g.add(fn, null, { capabilities: caps, ...args }, out);
    const forceRestart = chance(0.5);
    const fromSpecificTurn = chance(0.5);
    add("ensure_queued_messages", {}, outcome(policy.ensureQueuedMessages(input)));
    add("decide_steering_execution", { forceRestart }, outcome(policy.decideSteeringExecution({ ...input, forceRestart })));
    add("ensure_interrupt", {}, outcome(policy.ensureInterrupt(input)));
    add("ensure_native_fork", { fromSpecificTurn }, outcome(policy.ensureNativeFork({ ...input, fromSpecificTurn })));
    add("ensure_rollback", {}, outcome(policy.ensureRollback(input)));
    const strategy = pick(["fork_delta_context", "delta_context", "full_thread_summary"]);
    add("ensure_context_handoff", { strategy }, outcome(policy.ensureContextHandoff({ ...input, strategy })));
    const source = {
      sameProvider: chance(0.8),
      hasStrongNativeSource: chance(0.8),
      hasNativeTurnBoundary: chance(0.5),
      sourceRunStatus: pick(["completed", "completed", "waiting", "failed", "running"]),
      fromSpecificTurn,
      sourceBusy: chance(0.4),
    };
    add("decide_fork_execution", source, outcome(policy.decideForkExecution({ ...input, ...source })));
    add("can_fork_busy_source_natively", { hasNativeTurnBoundary: source.hasNativeTurnBoundary }, policy.canForkBusySourceNatively(capability, source.hasNativeTurnBoundary));
    add("provider_switch_waits_for_turn", {}, policy.providerSwitchWaitsForTurn(capability.turns));
  }

  for (const type of ["set", "resume", "clear", "pause", "show"]) {
    for (const goalStatus of [null, "active", "paused", "complete"]) {
      g.add("goal_command_stops_active_run", null, { type, goalStatus }, policy.goalCommandStopsActiveRun({ type, objective: "x" }, goalStatus));
    }
  }
};

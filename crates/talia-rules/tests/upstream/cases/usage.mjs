// Provider failures, usage limits and whether an instance is enabled.
import { DateTime, below, chance, contracts, decode, encode, many, pick } from "../harness.mjs";
import { errors, orchestrator as o } from "../modules.mjs";
import {
  decodeRecords,
  emptyThread,
  instances,
  runIds,
  runJson,
  sessionJson,
  time,
  times,
  turnItemJson,
} from "../scenarios.mjs";

const id = (record) => record?.id ?? null;
const resetAt = () =>
  pick([...times, "2030-01-01T00:00:00Z", "2026-01-01T00:05:00+01:00", "soon", "", null]);
const failure = () => ({
  class: pick(["usage_limit", "usage_limit", "provider_error"]),
  message: pick(["usage limit", "boom"]),
  code: pick([null, "rate_limited"]),
  retryable: pick([null, true]),
  ...(chance(0.7) ? { resetAt: resetAt() } : {}),
});

/** A thread where some of the latest runs stopped on a usage limit. */
function limitedThread() {
  const runs = many(1, 5, (index) =>
    runJson(index, {
      ...(chance(0.7) ? { status: "failed", rootNodeId: "node-1" } : {}),
      ...(index > 0 && chance(0.6) ? { usageLimitContinuationOfRunId: runIds[index - 1] } : {}),
    }),
  );
  const turnItems = many(0, 7, (index) => {
    const run = pick(runs);
    return {
      id: `item-${index + 1}`,
      threadId: "thread-1",
      runId: run.id,
      nodeId: chance(0.85) ? run.rootNodeId : "node-2",
      providerThreadId: null,
      providerTurnId: null,
      nativeItemRef: null,
      parentItemId: null,
      ordinal: 1 + below(3),
      status: chance(0.85) ? "failed" : "completed",
      title: null,
      startedAt: null,
      completedAt: null,
      updatedAt: time(),
      type: "error",
      failure: failure(),
    };
  });
  return {
    ...emptyThread(),
    runs,
    turnItems,
    providerSessions: many(0, 2, (index) => sessionJson(index)),
  };
}

const settingsJson = () => ({
  providerInstances: Object.fromEntries(
    instances.filter(() => chance(0.6)).map((instance) => [
      instance,
      {
        driver: pick(["claudeAgent", "codex", "grok", "cursor", "pi"]),
        ...(chance(0.5) ? { enabled: chance(0.5) } : {}),
        ...(chance(0.5) ? { config: pick([{}, { enabled: true }, { enabled: false }, { enabled: "no" }, 3]) } : {}),
      },
    ]),
  ),
  projectSettingsOverrides: chance(0.5)
    ? {
        "project-1": chance(0.8)
          ? {
              providerInstances: Object.fromEntries(
                instances.filter(() => chance(0.4)).map((i) => [i, { enabled: chance(0.5) }]),
              ),
            }
          : {},
      }
    : {},
});

export default (g) => {
  for (let count = 0; count < 100; count++) {
    const json = limitedThread();
    const r = decodeRecords(json);
    const index = g.thread(json);
    const sessionError = pick([null, null, "usage limit", "other"]);
    const each = (value) => r.runs.map(value);
    g.add("latest_root_provider_failure_item", index, {},
      [undefined, ...r.runs].map((run) => id(errors.latestRootProviderFailureItem(run, r.turnItems))));
    g.add("thread_error_summary", index, { sessionError }, each((run) =>
      errors.threadErrorSummary(errors.latestRootProviderFailure(run, r.turnItems), sessionError)));
    g.add("usage_limit_blocked_run", index, { sessionError },
      id(errors.usageLimitBlockedRun(r.runs, r.turnItems, sessionError)));
    g.add("usage_limit_run_presented_as_latest", index, { sessionError },
      id(errors.usageLimitRunPresentedAsLatest(r.runs, r.turnItems, sessionError)));
    g.add("latest_unheld_run", index, {}, id(errors.latestUnheldRun(r.runs)));
    g.add("usage_limit_continuation_chain", index, {},
      each((run) => errors.usageLimitContinuationChain(run, r.runs).map(id)));
    g.add("usage_limit_recovery_reset_at", index, {},
      [undefined, ...r.runs].map((run) => errors.usageLimitRecoveryResetAt(run, r.runs, r.turnItems)));
    for (const instance of instances) {
      for (const now of [null, times[0], times[2]]) {
        g.add("usage_limit_holds_queue", index, { instance, now },
          o.usageLimitHoldsQueue(r, instance, now === null ? undefined : DateTime.makeUnsafe(now)));
      }
    }
  }
  for (const at of times) {
    for (let refusals = 0; refusals < 5; refusals++) {
      g.add("refused_continuation_retry_at", null, { at, refusals },
        errors.refusedContinuationRetryAt(DateTime.makeUnsafe(at), refusals));
    }
  }
  for (let count = 0; count < 300; count++) {
    const json = settingsJson();
    const settings = decode("ServerSettings", json);
    const instance = pick(instances);
    const project = pick([null, "project-1", "project-2"]);
    g.add("resolve_project_provider_instance_enabled", null, { settings: json, project, instance },
      contracts.resolveProjectProviderInstanceEnabled(settings, project, instance));
    g.add("instance_disabled_for_project", null,
      { settings: json, project: project ?? "project-1", instance },
      o.instanceDisabledForProject(settings, project ?? "project-1", instance));
  }
  for (const driver of ["claudeAgent", "codex", "grok", "cursor", "fx", "kiro", "muse", "pi", "opencode", "antigravity"]) {
    for (const enabled of [null, true, false]) {
      for (const config of [null, {}, { enabled: true }, { enabled: false }, { enabled: 1 }, []]) {
        g.add("resolve_provider_instance_enabled", null, { driver, enabled, config },
          contracts.resolveProviderInstanceEnabled({
            driver,
            ...(enabled === null ? {} : { enabled }),
            ...(config === null ? {} : { config }),
          }));
      }
    }
  }
};

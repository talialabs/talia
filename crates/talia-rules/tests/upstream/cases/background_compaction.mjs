// Compaction in the background: when one is prepared, what drops it and when a
// turn takes it. The inputs are drawn from small pools, so that both answers
// come often.
import { below, chance, many, pick, upstream } from "../harness.mjs";
import {
  attemptJson,
  capabilities,
  maybe,
  modelSelection,
  opt,
  providerThreadJson,
  providerThreadIds,
  providerTurnJson,
  runJson,
  sessionIds,
  sessionJson,
  threadJson,
  turnItemJson,
} from "../scenarios.mjs";

const b = await upstream("apps/server/src/orchestration-v2/BackgroundCompaction.ts");

const THREAD = "thread-1";
const natives = ["native-1", "native-2"];
// Two selections that differ only sometimes.
const selections = () => [modelSelection(), modelSelection()];

const usage = () => ({
  usedTokens: pick([1000, 90_000, 129_999, 130_000, 150_000, 199_999, 200_000]),
  ...opt("inputTokens", () => pick([900, 120_000]), 0.3),
  ...opt("autoCompactThreshold", () => pick([160_000, 200_000]), 0.6),
  updatedAt: pick(["2026-01-01T00:00:00.000Z", "2026-01-01T00:00:01.000Z", "2026-01-02T00:00:00.000Z"]),
});

const source = (selection) => ({
  appThreadId: chance(0.9) ? THREAD : "thread-2",
  providerThreadId: pick(providerThreadIds.slice(0, 2)),
  providerSessionId: pick(sessionIds),
  providerInstanceId: pick(["codex", "claudeAgent"]),
  sourceNativeThreadId: pick(natives),
  modelSelection: selection,
  requiresUnpinnedHead: chance(0.5),
  usedTokensAtCut: pick([50_000, 100_000, 150_000]),
});

const providerThread = () =>
  providerThreadJson(below(2), {
    providerSessionId: maybe(() => pick(sessionIds), 0.9),
    nativeThreadRef: maybe(
      () => ({ driver: "claudeAgent", nativeId: pick(natives), strength: "strong" }),
      0.9,
    ),
    ...(chance(0.25)
      ? { nativeConversationHeadRef: { driver: "claudeAgent", nativeId: "head-1", strength: "strong" } }
      : {}),
  });

const events = {
  "provider-thread.updated": () => providerThread(),
  "turn-item.updated": () =>
    turnItemJson(0, { providerThreadId: pick([...providerThreadIds.slice(0, 2), null]) }),
  "run.created": (selection) =>
    runJson(0, {
      providerThreadId: pick([...providerThreadIds.slice(0, 2), null]),
      ...(chance(0.6) ? { modelSelection: selection } : {}),
    }),
  "run.updated": () => runJson(0, { providerThreadId: pick(providerThreadIds.slice(0, 2)) }),
  "thread.model-selection-updated": (selection) =>
    threadJson(chance(0.6) ? { modelSelection: selection } : {}),
  "provider-session.detached": () => ({
    providerSessionId: pick(sessionIds),
    detachedAt: "2026-01-01T00:00:00.000Z",
    reason: "Done.",
  }),
  "provider-session.updated": () => {
    const session = sessionJson(below(2));
    return { ...session, capabilities: capabilities[session.capabilities] };
  },
  "thread.archived": () => threadJson(),
  "thread.deleted": () => threadJson(),
  "thread.provider-switched": () => threadJson(),
  "thread.settled": () => threadJson(),
};

export default async (g) => {
  for (let count = 0; count < 120; count++) {
    const value = maybe(usage, 0.9);
    const sessionThreshold = pick([undefined, 160_000, 200_000]);
    const retained = pick([0, 0, 40_000]);
    g.add(
      "should_prepare_background_compaction",
      null,
      { usage: value, sessionThreshold: sessionThreshold ?? null, retained },
      b.shouldPrepareBackgroundCompaction(value ?? undefined, sessionThreshold, retained),
    );
  }

  for (let count = 0; count < 600; count++) {
    const [first, second] = selections();
    const made = source(first);
    const starting = chance(0.25);
    const start = { appThreadId: made.appThreadId, providerThreadId: made.providerThreadId };
    const type = pick(Object.keys(events));
    const event = {
      type,
      threadId: chance(0.8) ? made.appThreadId : "thread-3",
      payload: events[type](chance(0.5) ? first : second),
    };
    g.add(
      "invalidates_background_compaction",
      null,
      { start, source: starting ? null : made, event },
      b.invalidatesBackgroundCompaction(starting ? start : made, event),
    );
  }

  for (let count = 0; count < 200; count++) {
    const [first, second] = selections();
    const thread = providerThread();
    const made = {
      ...source(first),
      ...(chance(0.8)
        ? {
            providerThreadId: thread.id,
            providerSessionId: thread.providerSessionId ?? "ps-1",
            sourceNativeThreadId: thread.nativeThreadRef?.nativeId ?? "native-1",
          }
        : {}),
    };
    const run = runJson(0, {
      providerInstanceId: chance(0.8) ? made.providerInstanceId : "claudeAgent",
      modelSelection: chance(0.8) ? first : second,
    });
    g.add(
      "background_compaction_matches",
      null,
      { source: made, providerThread: thread, run },
      b.backgroundCompactionMatches(made, { providerThread: thread, run }),
    );
  }

  for (let count = 0; count < 300; count++) {
    const runs = many(1, 5, (index) =>
      runJson(index, { ordinal: index + 1, ...(chance(0.7) ? { status: "completed" } : {}) }));
    const attempts = many(1, 4, (index) => attemptJson(index, { runId: pick(runs).id }));
    const providerTurns = many(1, 4, (index) =>
      providerTurnJson(index, {
        providerThreadId: pick(["pt-1", "pt-1", "pt-2"]),
        runAttemptId: pick([...attempts.map((attempt) => attempt.id), null]),
        ...(chance(0.8) ? { tokenUsage: usage() } : {}),
      }));
    const turnItems = many(0, 3, (index) =>
      turnItemJson(index, {
        runId: pick([...runs.map((run) => run.id), null]),
        providerThreadId: pick(["pt-1", "pt-2"]),
      }));
    const args = { runs, attempts, providerTurns, turnItems, providerThreadId: "pt-1", before: pick([2, 4, 9]) };
    g.add(
      "provider_thread_usage_by_run",
      null,
      args,
      b.providerThreadUsageByRun(args, "pt-1", args.before),
    );
  }

  for (let count = 0; count < 400; count++) {
    const compaction = {
      usedTokensAtCut: pick([50_000, 100_000, 150_000]),
      prepared: {
        ...opt("afterTokenCount", () => pick([20_000, 90_000, 159_000]), 0.8),
        ...opt("tokensAtCut", () => pick([60_000, 140_000]), 0.6),
      },
    };
    const usageByRun = many(0, 3, usage);
    const latest = usageByRun.at(-1);
    g.add(
      "background_compaction_token_counts",
      null,
      { compaction, latest: latest ?? null },
      b.backgroundCompactionTokenCounts(compaction, latest) ?? null,
    );
    const message = pick(["compaction", "other_slash", "normal", "normal"]);
    const sessionThreshold = pick([undefined, 160_000, 200_000]);
    g.add(
      "background_compaction_apply_reason",
      null,
      { compaction, message, usageByRun, sessionThreshold: sessionThreshold ?? null },
      b.backgroundCompactionApplyReason({ compaction, message, usageByRun, sessionThreshold }),
    );
  }
};

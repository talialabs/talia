import { chance, contracts } from "../harness.mjs";
import { orchestrator as o, policy } from "../modules.mjs";
import { attemptIds, decodeRecords, emptyThread, providerThreadJson } from "../scenarios.mjs";

const id = (record) => record?.id ?? null;
const ids = (records) => records.map((record) => record.id);

export default (g, scenarios) => {
  const each = (name, make) => g.each(scenarios, name, make);
  each("provider_thread_for_run", (r) => [{}, r.runs.map((run) => id(o.providerThreadForRun(r, run)))]);
  each("provider_turn_for_run", (r) => [{}, r.runs.map((run) => id(o.providerTurnForRun(r, run)))]);
  each("latest_provider_turn_for_attempt", (r) => [
    {},
    [null, ...attemptIds].map((attempt) =>
      id(contracts.latestProviderTurnForAttempt(r.providerTurns, attempt)),
    ),
  ]);
  each("provider_turn_capabilities", (r) => [
    {},
    r.runs.map((run) => policy.providerTurnCapabilities(r, run) ?? null),
  ]);
  each("is_delivered_provider_turn", (r) => [
    {},
    ids(r.providerTurns.filter(contracts.isDeliveredProviderTurn)),
  ]);
  each("sessions_released_by_fresh_context", (r) => [
    {},
    [undefined, ...r.providerThreads].map((thread) =>
      ids(o.sessionsReleasedByFreshContext(r, thread)),
    ),
  ]);
  each("unique_sessions", (r) => [
    {},
    o
      .uniqueSessions([...r.providerSessions, ...r.providerSessions.toReversed()])
      .map((session) => [session.id, session.status]),
  ]);
  each("is_queued_provider_thread_placeholder", (r) => [
    {},
    ids(r.providerThreads.filter(contracts.isQueuedProviderThreadPlaceholder)),
  ]);
  each("is_listed_thread_lineage", (r) => [{}, contracts.isListedThreadLineage(r.thread.lineage)]);
  // A placeholder needs four things at once, which random threads rarely have.
  for (let index = 0; index < 40; index++) {
    const json = {
      ...emptyThread(),
      providerThreads: [
        providerThreadJson(0, {
          status: chance(0.8) ? "not_loaded" : "idle",
          firstRunOrdinal: chance(0.8) ? null : 1,
          nativeThreadRef: chance(0.8) ? null : { driver: "codex", nativeId: null, strength: "weak" },
          providerSessionId: chance(0.8) ? null : "ps-1",
        }),
      ],
    };
    const records = decodeRecords(json);
    g.add(
      "is_queued_provider_thread_placeholder",
      g.thread(json),
      {},
      ids(records.providerThreads.filter(contracts.isQueuedProviderThreadPlaceholder)),
    );
  }
  for (const status of ["idle", "pending", "running", "waiting", "completed", "failed"]) {
    g.add("is_work_active", null, { status }, contracts.isOrchestrationV2WorkActive(status));
  }
};

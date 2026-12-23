// The filtered reads: the ones a command makes, asked of every thread, and
// one for each filter on the records of the made-up database.
import { FIELDS } from "./oracle.mjs";

const records = (threadId, fields, filter) => ({
  read: "threadRecords",
  threadId,
  fields,
  filter,
});

/** `readCommandProjection` (`Orchestrator.ts:2140-2210`). */
const commandFields = [
  "runs",
  "attempts",
  "nodes",
  "subagents",
  "providerSessions",
  "providerThreads",
  "providerTurns",
  "runtimeRequests",
  "messages",
  "turnItems",
  "checkpointScopes",
  "contextTransfers",
];

const command = (recentCommandRuns, over) => ({
  turnItemTypes: ["user_message", "error"],
  messageRoles: ["user"],
  omitSettledLeafNodes: true,
  omitSettledSubagents: true,
  omitSettledSubagentRecords: true,
  contextTransferStatuses: ["pending"],
  ...(recentCommandRuns === undefined ? {} : { recentCommandRuns }),
  ...over,
});

/** The reads every thread of every database is asked. */
export function commandReads(threadId, runIds) {
  const keep = runIds.slice(0, 1);
  return [
    records(threadId, commandFields, command(undefined)),
    records(threadId, commandFields, command({ keepRunIds: [] })),
    records(threadId, commandFields, command({ keepRunIds: keep, omitOlderCompletedRuns: true })),
    records(threadId, commandFields, command({ keepRunIds: [], omitOlderCompletedRuns: "dispatch" })),
    records(threadId, FIELDS, { recentCommandRuns: { keepRunIds: [] } }),
    records(threadId, FIELDS, { omitSettledLeafNodes: true }),
    records(threadId, FIELDS, { omitSettledLeafNodes: true, omitSettledSubagentRecords: true }),
    records(threadId, FIELDS, { omitSettledSubagents: true, omitSettledSubagentRecords: true }),
    records(threadId, FIELDS, { archiveWorkOnly: true }),
    records(threadId, FIELDS, { stopRunIds: [] }),
    records(threadId, FIELDS, { stopRunIds: keep }),
    records(threadId, ["runs"], { runStatuses: ["running", "waiting", "queued"] }),
    records(threadId, ["runs"], { runStatuses: ["running"], includeLatestRun: true }),
    records(threadId, ["runs"], { runStatuses: ["queued"], includeLatestExecutedRun: true }),
  ];
}

const MAIN = "thread:main";
const OTHER = "thread:other";

/** One read for each filter, on the made-up threads. */
export function edgeFilterReads() {
  const main = (fields, filter) => records(MAIN, fields, filter);
  const items = (filter) => main(["turnItems", "messages"], filter);
  return [
    main(["runs"], { runIds: ["run:6", "run:1", "run:none"] }),
    main(["runs", "attempts", "providerTurns"], { runIds: [] }),
    main(["runs"], { runStatuses: [] }),
    main(["runs"], { runStatuses: [], includeLatestRun: true }),
    main(["runs"], { includeLatestRun: true }),
    main(["runs"], { runStatuses: ["completed", "cancelled"] }),
    main(["runs"], { runStatuses: ["completed"], runIds: ["run:1", "run:4"] }),
    main(["runs"], { runForMessageId: "msg:u4" }),
    main(["runs"], { runForMessageId: "msg:none" }),
    main(["runs"], { runForMessageId: "msg:u4", runStatuses: ["failed"] }),
    records(OTHER, ["runs"], { runIds: ["run:1"] }),
    main(["attempts"], { attemptIds: ["att:6a", "att:1", "att:h1"] }),
    main(["attempts"], { attemptIds: [] }),
    main(["providerTurns"], { providerTurnIds: ["turn:6b", "turn:free", "turn:h1"] }),
    main(["providerTurns"], { providerTurnAttemptIds: ["att:6b", "att:2"] }),
    main(["providerTurns"], { providerTurnThreadIds: ["pt:1"] }),
    main(["providerTurns"], { providerTurnThreadIds: ["pt:2", "pt:owned"] }),
    main(["providerTurns"], { providerTurnThreadIds: ["pt:1"], latestProviderTurnOnly: true }),
    main(["providerTurns"], { latestProviderTurnOnly: true }),
    main(["providerTurns"], { providerTurnThreadIds: ["pt:1"], latestProviderTurnUsageOnly: true }),
    main(["providerTurns"], { providerTurnThreadIds: ["pt:2"], latestProviderTurnUsageOnly: true }),
    main(["providerTurns"], { providerTurnThreadIds: [], latestProviderTurnUsageOnly: true }),
    main(["providerTurns"], { latestProviderTurnUsageOnly: true }),
    main(["providerTurns"], { providerTurnIds: [] }),
    main(["providerThreads"], { providerThreadIds: ["pt:sub", "pt:other", "pt:1"] }),
    main(["providerThreads"], { providerThreadIds: ["pt:shared"], omitSettledSubagentRecords: true }),
    main(["providerThreads"], { providerThreadIds: [] }),
    main(["checkpoints"], { checkpointIds: ["cp:2", "cp:0"] }),
    main(["checkpoints"], { checkpointIds: [] }),
    main(["messages"], { messageIds: ["msg:u7", "msg:a1", "msg:loose-a", "msg:u1"] }),
    main(["messages"], { messageRunIds: ["run:1", "run:7"] }),
    main(["messages"], { messageRoles: ["user"] }),
    main(["messages"], { recentMessageLimit: 2 }),
    main(["messages"], { messageRoles: ["assistant"], recentMessageLimit: 1 }),
    main(["messages"], { recentMessageLimit: 0 }),
    main(["messages"], { messageRoles: ["assistant"] }),
    main(["messages"], { messageRoles: ["user", "assistant"] }),
    main(["messages"], { messageRoles: [] }),
    items({ messageRoles: ["user"], turnItemTypes: ["user_message"] }),
    items({ turnItemTypes: ["assistant_message"] }),
    items({ turnItemTypes: ["user_message", "assistant_message"] }),
    items({ turnItemTypes: [] }),
    items({ turnItemTypes: ["error", "notification"] }),
    items({ turnItemStatuses: ["running", "pending"] }),
    items({ turnItemRunId: "run:6" }),
    items({ turnItemRunId: "run:6", turnItemTypes: ["command_execution"] }),
    items({ turnItemRunIds: ["run:1", "run:4"] }),
    items({ turnItemRunIds: ["run:1", null] }),
    items({ turnItemRunIds: [null] }),
    items({ turnItemRunIds: [] }),
    items({ turnItemNodeIds: ["node:live-leaf", "node:approval", "node:old-leaf"] }),
    items({ turnItemRequestIds: ["request:pending", "request:none"] }),
    items({ archiveWorkOnly: true }),
    main(["subagents"], { subagentIds: ["sub:again", "sub:settled"] }),
    main(["subagents"], { subagentRunIds: ["run:6"] }),
    main(["subagents"], { subagentChildThreadIds: ["thread:child1", "thread:child3"] }),
    main(["subagents"], { subagentChildThreadIds: [] }),
    main(["runs"], { delegatedDeliveriesOnly: true }),
    main(["runs"], { delegatedDeliveriesOnly: true, runIds: ["run:1", "run:5"] }),
    main(["subagents"], { subagentStatuses: ["completed"] }),
    main(["subagents"], { omitSettledSubagents: true }),
    main(["subagents"], { omitSettledSubagents: { except: ["sub:settled"] } }),
    main(["subagents"], { omitSettledSubagents: { except: [] } }),
    main(["subagents"], { subagentIds: [] }),
    main(["nodes"], { nodeIds: ["node:plain", "node:r1", "node:none"] }),
    main(["nodes"], { nodeIds: [] }),
    main(["nodes"], { nodeRunId: "run:6" }),
    main(["nodes"], { nodeRunId: "run:1", omitSettledLeafNodes: true }),
    main(["nodes"], { nodeRunId: "run:6", omitSettledLeafNodes: true }),
    main(["nodes"], { nodeIds: ["node:old-leaf", "node:r1"], omitSettledLeafNodes: true }),
    main(["runtimeRequests"], { runtimeRequestStatuses: ["pending"] }),
    main(["runtimeRequests"], { runtimeRequestStatuses: [] }),
    main(["contextTransfers"], { contextTransferStatuses: ["pending", "consumed"] }),
    records(OTHER, ["contextTransfers"], { contextTransferStatuses: ["pending"] }),
    main(["contextTransfers"], { contextTransferStatuses: [] }),
    main(FIELDS, { recentCommandRuns: { keepRunIds: ["run:2"], keepMessageId: "msg:u4" } }),
    main(FIELDS, { recentCommandRuns: { keepRunIds: [] }, runIds: ["run:1"] }),
    main(["messages", "turnItems"], { recentCommandRuns: { keepRunIds: [] } }),
    main(FIELDS, { recentCommandRuns: { keepRunIds: [] }, turnItemTypes: ["user_message"] }),
    records("thread:history", FIELDS, {
      recentCommandRuns: { keepRunIds: [], keepMessageId: "msg:h2", omitOlderCompletedRuns: true },
    }),
  ];
}

/**
 * The reads Stop makes (`interruptRun`, `Orchestrator.ts`), for each run of a
 * thread.
 */
export function stopReads(events, threadId) {
  const runs = new Map(
    events
      .filter((event) => event.type.startsWith("run.") && event.threadId === threadId)
      .filter((event) => event.type === "run.created" || event.type === "run.updated")
      .map((event) => [event.payload.id, event.payload]),
  );
  const active = ["pending", "running", "waiting"];
  return [...runs.values()].flatMap((run) => {
    const attempts = run.activeAttemptId === null ? [] : [run.activeAttemptId];
    return [
      records(threadId, ["turnItems"], {
        turnItemTypes: ["command_execution", "dynamic_tool", "subagent", "assistant_message", "reasoning"],
        turnItemStatuses: active,
      }),
      records(
        threadId,
        ["runs", "providerThreads", "attempts", "subagents", "runtimeRequests"],
        { stopRunIds: [run.id], runtimeRequestStatuses: ["pending"] },
      ),
      records(threadId, ["nodes"], { nodeIds: run.rootNodeId === null ? [] : [run.rootNodeId] }),
      records(threadId, ["providerTurns"], { providerTurnAttemptIds: attempts }),
      records(threadId, ["providerTurns"], {
        providerTurnThreadIds: run.providerThreadId === null ? [] : [run.providerThreadId],
        latestProviderTurnOnly: true,
      }),
      records(threadId, ["nodes", "messages"], {
        nodeRunId: run.id,
        messageRunIds: [run.id],
        omitSettledLeafNodes: true,
      }),
      records(threadId, ["messages"], { messageIds: [run.userMessageId] }),
      records(threadId, ["turnItems"], {
        turnItemTypes: ["link_request"],
        turnItemStatuses: ["waiting"],
        messageRoles: [],
      }),
      records(threadId, ["turnItems"], {
        turnItemTypes: ["secret_request"],
        turnItemRunId: run.id,
        turnItemStatuses: ["waiting"],
      }),
      records(threadId, ["turnItems"], {
        turnItemTypes: ["approval_request", "user_input_request"],
        turnItemRunIds: [run.id],
        turnItemStatuses: ["waiting"],
      }),
      records(threadId, ["turnItems"], {
        turnItemTypes: ["run_interrupt_request"],
        turnItemStatuses: ["completed"],
        turnItemRunIds: [run.id],
      }),
      records(threadId, ["turnItems"], {
        turnItemRunIds: [null],
        turnItemStatuses: active,
      }),
    ];
  });
}

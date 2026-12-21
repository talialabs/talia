// Runs upstream's IdAllocator.derive and prints the expectations of
// tests/derive.rs. Regenerate:
//   . scripts/upstream-env.sh
//   node crates/talia-model/tests/upstream/derive.mjs > crates/talia-model/tests/derive.json
const root = process.env.TALIA_UPSTREAM;
const { derive, deriveReimportedProviderThread } = await import(
  `${root}/packages/provider-core/src/server/IdAllocator.ts`
);
const commandId = "command:a b/ü";
const threadId = "thread:1:é";
const runId = derive.run({ threadId, ordinal: 3 });
const driver = "claudeAgent";
const native = { driver, providerInstanceId: "claude-2", nativeThreadId: "n:1" };
const attemptId = derive.runAttempt({ runId, attemptOrdinal: 2 });
const item = { driver, nativeItemId: "toolu_1:x" };
console.log(
  JSON.stringify(
    {
      providerSession: derive.providerSession({ providerInstanceId: "claude-2" }),
      delegatedTaskNode: derive.delegatedTaskNode({ commandId }),
      delegatedTaskThread: derive.delegatedTaskThread({ commandId }),
      delegatedTaskMessage: derive.delegatedTaskMessage({ commandId }),
      delegatedTaskTurnItem: derive.delegatedTaskTurnItem({ commandId }),
      createdThreadTurnItem: derive.createdThreadTurnItem({ commandId }),
      threadFromProviderThread: derive.threadFromProviderThread(native),
      threadWithoutInstance: derive.threadFromProviderThread({ driver, nativeThreadId: "n:1" }),
      subagentThread: derive.subagentThread(native),
      run: runId,
      runAttempt: attemptId,
      rootNode: derive.rootNode({ runId }),
      rootNodeAttempt: derive.rootNodeAttempt({ runId, attemptOrdinal: 2 }),
      userTurnItem: derive.userTurnItem({ messageId: "m:1" }),
      runSignalTurnItem: derive.runSignalTurnItem({ runId, signal: "interrupt-request" }),
      pendingProviderThread: derive.pendingProviderThread({ driver, attemptId }),
      providerThread: derive.providerThread(native),
      reimportedProviderThread: deriveReimportedProviderThread("p:1", threadId),
      providerTurn: derive.providerTurn({ driver, nativeTurnId: "t:1" }),
      nodeFromProviderItem: derive.nodeFromProviderItem(item),
      messageFromProviderItem: derive.messageFromProviderItem(item),
      turnItemFromProviderItem: derive.turnItemFromProviderItem(item),
      approvalNode: derive.approvalNode({ requestId: "q:1" }),
      approvalTurnItem: derive.approvalTurnItem({ requestId: "q:1" }),
    },
    null,
    2,
  ),
);

// What upstream tells a client about a failed command: the sentence of
// `userFacingDispatchErrorMessage` and the error as `dispatchCommand` sends it
// (`ws.ts:3239-3252`). Run by regenerate.sh, on stdin, in upstream's apps/server.
//
// A cause in a case is a string, `{ message, cause }` for an Error, or
// `{ missing }` for the store's error about a thread it does not have.
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";
import { OrchestrationV2DispatchCommandError } from "@t3tools/contracts";
import * as O from "./src/orchestration-v2/Orchestrator.ts";
import { ProjectionStoreThreadNotFoundError } from "./src/orchestration-v2/ProjectionStore.ts";
import { userFacingDispatchErrorMessage } from "./src/orchestration-v2/UserFacingErrors.ts";

const command = { commandId: "c", commandType: "thread.archive" };
const cases = [
  { error: "OrchestratorDispatchError", fields: command },
  { error: "OrchestratorDispatchError", fields: command, cause: "Thread t is not active." },
  { error: "OrchestratorDispatchError", fields: command, cause: "   " },
  { error: "OrchestratorDispatchError", fields: command, cause: "  padded " },
  { error: "OrchestratorDispatchError", fields: command, cause: { message: "outer", cause: "inner" } },
  {
    error: "OrchestratorDispatchError",
    fields: command,
    cause: { message: "outer", cause: { message: "middle", cause: { message: "inner" } } },
  },
  {
    error: "OrchestratorDispatchError",
    fields: command,
    cause: { message: "same", cause: { message: "other", cause: { message: "same" } } },
  },
  {
    error: "OrchestratorDispatchError",
    fields: command,
    cause: { message: "Failed to dispatch orchestration command x (y).", cause: "why" },
  },
  {
    error: "OrchestratorDispatchError",
    fields: command,
    cause: { message: "why", cause: { message: "Failed to dispatch orchestration V2 command" } },
  },
  { error: "OrchestratorCommandRejectedError", fields: command, cause: "no" },
  { error: "OrchestratorCommandRejectedError", fields: command },
  { error: "OrchestratorProjectionError", fields: { threadId: "t" }, cause: { message: "gone" } },
  { error: "OrchestratorProjectionError", fields: { threadId: "t" } },
  { error: "OrchestratorProjectionError", fields: { threadId: "t" }, cause: { missing: "t" } },
  { error: "OrchestratorDomainEventStreamError", fields: {} },
  {
    error: "OrchestratorProviderAdapterError",
    fields: { commandId: "c", providerInstanceId: "codex" },
  },
  {
    error: "OrchestratorProviderAdapterError",
    fields: { commandId: "c", providerInstanceId: "codex" },
    cause: { message: "spawn failed" },
  },
  { error: "OrchestratorThreadAlreadyExistsError", fields: { commandId: "c", threadId: "t" } },
  { error: "OrchestratorSubagentThreadReadOnlyError", fields: { commandId: "c", threadId: "t" } },
  {
    error: "OrchestratorThreadMovedError",
    fields: { commandId: "c", threadId: "t", label: "laptop", state: "departed" },
  },
  {
    error: "OrchestratorThreadMovedError",
    fields: { commandId: "c", threadId: "t", label: "laptop", state: "departing" },
  },
  {
    error: "OrchestratorThreadAboveModeLimitError",
    fields: {
      commandId: "c",
      threadId: "t",
      mode: "runtime",
      runtimeMode: "full-access",
      interactionMode: "plan",
    },
  },
  { error: "OrchestratorProviderSelectionBusyError", fields: { commandId: "c", threadId: "t" } },
  {
    error: "OrchestratorSteerBlockedByQuestionError",
    fields: { commandId: "c", threadId: "t", requestIds: ["q1", "q2"] },
  },
  {
    error: "OrchestratorRuntimeModeAboveCeilingError",
    fields: {
      commandId: "c",
      threadId: "t",
      refused: "turn",
      runtimeMode: "full-access",
      maxRuntimeMode: "auto-accept-edits",
      organization: "Acme",
    },
  },
  {
    error: "OrchestratorCommandPreviouslyRejectedError",
    fields: { ...command, detail: "Thread t is not active." },
  },
  {
    error: "OrchestratorCommandIdConflictError",
    fields: { ...command, receiptThreadId: "a", commandThreadId: "b" },
  },
];

const make = (cause) => {
  if (typeof cause === "string") return cause;
  if (cause.missing !== undefined) {
    return new ProjectionStoreThreadNotFoundError({ threadId: cause.missing });
  }
  const error = new Error(cause.message);
  if (cause.cause !== undefined) error.cause = make(cause.cause);
  return error;
};
const encode = Schema.encodeEffect(Schema.toCodecJson(OrchestrationV2DispatchCommandError));

const results = [];
for (const entry of cases) {
  const fields = { ...entry.fields };
  if (entry.cause !== undefined) fields.cause = make(entry.cause);
  const cause = new O[entry.error](fields);
  const detail = userFacingDispatchErrorMessage(cause);
  const wire = await Effect.runPromise(
    encode(
      new OrchestrationV2DispatchCommandError({
        ...command,
        message: detail ?? "Failed to dispatch orchestration V2 command",
        ...(detail === undefined ? {} : { detail }),
        cause,
      }),
    ),
  );
  results.push({ ...entry, message: cause.message, detail: detail ?? null, wire: JSON.stringify(wire) });
}
process.stdout.write(`${JSON.stringify(results, null, 1)}\n`);

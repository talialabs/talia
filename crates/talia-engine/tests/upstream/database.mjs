// The sentence `userFacingDispatchErrorMessage` picks when the database refused
// (`UserFacingErrors.ts:22-45`) and when a provider cannot do what a command
// needs. Run by regenerate.sh, on stdin, in upstream's apps/server.
//
// A cause in a case is a string; `{ sqlite }` for what node:sqlite throws with
// that result code, inside the `SqlError` upstream's client makes of it;
// `{ read }` and `{ message, cause }` for an error around another; or
// `{ capability, provider }` for a refused capability.
import { SqlError, classifySqliteError } from "effect/sql/SqlError";
import { CommandPolicyCapabilityUnsupportedError } from "./src/orchestration-v2/CommandPolicy.ts";
import * as O from "./src/orchestration-v2/Orchestrator.ts";
import { userFacingDispatchErrorMessage } from "./src/orchestration-v2/UserFacingErrors.ts";

// The codes upstream words, some of their extended forms, and ones it does not.
const codes = [
  5, 261, 517, 6, 262, 8, 264, 776, 1032, 10, 266, 778, 11, 267, 13, 14, 270, 26, 0, 1, 7, 19, 2067,
];
const full = { sqlite: 13 };
const causes = [
  ...codes.map((sqlite) => ({ sqlite })),
  { message: "Failed to write 1 orchestration V2 event(s).", cause: full },
  { message: "outer", cause: { message: "middle", cause: { sqlite: 5 } } },
  { message: "Failed to dispatch orchestration command x (y).", cause: full },
  { read: full },
  { read: { sqlite: 11 } },
  { capability: "queued_messages", provider: "claudeAgent" },
  { capability: "rollback", provider: "codex" },
  { capability: "interrupt", provider: "someAgent" },
  { message: "outer", cause: { capability: "native_fork", provider: "grok" } },
];

const make = (spec) => {
  if (typeof spec === "string") return spec;
  if (spec.sqlite !== undefined) {
    const driver = Object.assign(new Error("database or disk is full"), { errcode: spec.sqlite });
    return new SqlError({ reason: classifySqliteError(driver) });
  }
  if (spec.capability !== undefined) {
    return new CommandPolicyCapabilityUnsupportedError({
      commandId: "c",
      threadId: "t",
      providerInstanceId: spec.provider,
      capability: spec.capability,
      detail: "Not supported.",
    });
  }
  const read = spec.read !== undefined;
  const error = new Error(read ? "Failed to read orchestration records." : spec.message);
  error.cause = make(read ? spec.read : spec.cause);
  return error;
};

const results = causes.map((cause) => {
  const error = new O.OrchestratorDispatchError({
    commandId: "c",
    commandType: "thread.archive",
    cause: make(cause),
  });
  return { cause, detail: userFacingDispatchErrorMessage(error) ?? null };
});
process.stdout.write(`${JSON.stringify(results, null, 1)}\n`);

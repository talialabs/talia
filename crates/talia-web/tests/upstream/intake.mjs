// Runs upstream's `ThreadMessageIntake.dispatchCommand` over the cases of
// intake-cases.json and writes down what it dispatched, what it answered and
// what it left in the attachment folder. Run by record.sh, on stdin, in
// upstream's apps/server:
//
//   node --input-type=module - <cases.json> <out.json> < intake.mjs
//
// The thread service is a stand-in that reads the records of the case and
// answers a dispatch as the case says; the attachment files are real.
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";

import { OrchestrationV2Command } from "@t3tools/contracts";
import * as NodeServices from "@effect/platform-node/NodeServices";
import * as Cause from "effect/Cause";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";

import * as ServerConfig from "./src/config.ts";
import * as Orchestrator from "./src/orchestration-v2/Orchestrator.ts";
import * as ThreadManagement from "./src/orchestration-v2/ThreadManagementService.ts";
import * as ThreadMessageIntake from "./src/orchestration-v2/ThreadMessageIntake.ts";
import * as DocumentText from "./src/provider/DocumentText.ts";

const [casesPath, out] = process.argv.slice(2);
const cases = JSON.parse(NodeFS.readFileSync(casesPath, "utf8"));
const codec = Schema.toCodecJson(OrchestrationV2Command);
const decode = Schema.decodeUnknownSync(codec);
const encode = Schema.encodeUnknownSync(codec);

const UUID = /[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g;

/** The ids the run made are not the same in every run. */
const settled = (given, directory) => (value) => {
  const text = JSON.stringify(value)
    .replaceAll(directory, "<dir>")
    .replace(UUID, (uuid) => (given.includes(uuid) ? uuid : "<new>"));
  return JSON.parse(text);
};

const capability = (kind) =>
  kind === "message" ? { type: "message" } : { type: "live", providerSessionId: "session-1" };

function events(command, scenario) {
  const files = (given) => (scenario.outcome === "replay" ? scenario.earlier : given);
  if (scenario.outcome === "unanswered") return [];
  if (command.type === "runtime-request.respond") {
    const byQuestion =
      scenario.outcome === "replay"
        ? { q1: scenario.earlier }
        : command.attachmentsByQuestionId;
    const payload = {
      type: "user_input_request",
      requestId: command.requestId,
      questionAnswer: { attachmentsByQuestionId: byQuestion },
    };
    return [{ event: { type: "turn-item.updated", payload } }];
  }
  const payload = { attachments: files(command.attachments ?? []) };
  return [{ event: { type: "message.updated", payload } }];
}

const run = Effect.fn("run")(function* (scenario) {
  const directory = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "intake-"));
  for (const [name, content] of Object.entries(scenario.files)) {
    NodeFS.writeFileSync(NodePath.join(directory, name), content);
  }
  const given = JSON.stringify(scenario);
  const settle = settled(given, directory);
  const records = scenario.records;
  const dispatched = [];
  const threads = {
    hasReceipt: () => Effect.succeed(scenario.receipt),
    getThreadRecords: () =>
      Effect.succeed({
        thread: {
          deletedAt: records.deleted ? new Date(0) : null,
          guestShare: records.guest === undefined ? undefined : { messages: [records.guest] },
        },
        runs: (records.runs ?? []).map((run) => ({ ...run, status: "queued" })),
        runtimeRequests: (records.requests ?? []).map((request) => ({
          id: request.id,
          responseCapability: capability(request.capability),
        })),
      }),
    getMessagesById: () =>
      Effect.succeed(new Map((records.messages ?? []).map((message) => [message.id, message]))),
    dispatch: (command) => {
      const wire = encode(command);
      dispatched.push(settle(wire));
      const failure = { commandId: command.commandId, commandType: command.type, cause: "why" };
      if (scenario.outcome === "rejected") {
        return Effect.fail(new Orchestrator.OrchestratorCommandRejectedError(failure));
      }
      if (scenario.outcome === "failed") {
        return Effect.fail(new Orchestrator.OrchestratorDispatchError(failure));
      }
      return Effect.succeed({ sequence: 1, storedEvents: events(wire, scenario) });
    },
  };
  const layer = Layer.mergeAll(
    NodeServices.layer,
    Layer.succeed(ThreadManagement.ThreadManagementService, threads),
    Layer.succeed(ServerConfig.ServerConfig, { attachmentsDir: directory }),
    Layer.succeed(DocumentText.DocumentText, { ensure: () => Effect.succeed(undefined) }),
  );
  const exit = yield* ThreadMessageIntake.dispatchCommand(decode(scenario.command), {
    managesProviders: scenario.managesProviders,
  }).pipe(Effect.provide(layer), Effect.exit);
  let error = null;
  if (Exit.isFailure(exit)) {
    const found = Cause.findErrorOption(exit.cause);
    if (Option.isNone(found)) throw new Error(Cause.pretty(exit.cause));
    const failed = found.value;
    const told = ["AttachmentClaimError", "EnvironmentAuthorizationError"].includes(failed._tag);
    error = { tag: failed._tag, ...(told ? { message: failed.message } : {}) };
  }
  const files = settle(NodeFS.readdirSync(directory)).sort();
  NodeFS.rmSync(directory, { recursive: true });
  return { name: scenario.name, dispatched, error, files };
});

const results = [];
for (const scenario of cases) results.push(await Effect.runPromise(run(scenario)));
NodeFS.writeFileSync(out, `${JSON.stringify(results, null, 1)}\n`);

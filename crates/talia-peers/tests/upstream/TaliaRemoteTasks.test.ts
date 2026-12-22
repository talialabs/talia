// Runs upstream's `RemoteDelegation.ts` against a scripted linked environment
// and a small copy of the parent's records, and writes down every call it makes
// there, every command it gives here and what it answers. `record-tasks.sh`
// copies this file next to it.
import * as NodeFS from "node:fs";

import { it } from "@effect/vitest";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Queue from "effect/Queue";
import * as Schedule from "effect/Schedule";
import * as Stream from "effect/Stream";
import * as SecureRandom from "effect/crypto/SecureRandom";
import { OrchestratorMcpFailure } from "@t3tools/contracts";

import * as ServerEnvironment from "../environment/ServerEnvironment.ts";
import * as ProjectionStore from "../orchestration-v2/ProjectionStore.ts";
import * as ThreadManagement from "../orchestration-v2/ThreadManagementService.ts";
import * as ProjectService from "../project/ProjectService.ts";
import * as RepositoryIdentityResolver from "../project/RepositoryIdentityResolver.ts";
import * as ProviderRegistry from "../provider/ProviderRegistry.ts";
import * as PeerForwarding from "./PeerForwarding.ts";
import * as PeerLinks from "./PeerLinks.ts";
import * as RemoteDelegation from "./RemoteDelegation.ts";

type Json = any;
const { cases } = JSON.parse(NodeFS.readFileSync(process.env.TALIA_TASK_CASES!, "utf8"));
const out = process.env.TALIA_TASK_OUT!;

const refusal = (error: Json) => new OrchestratorMcpFailure(error);

/** What the engine stores of a command, as far as these cases look at it. The Rust test does the same. */
const apply = (state: Json, command: Json) => {
  const task = state.tasks.find((candidate: Json) => candidate.id === command.taskId);
  switch (command.type) {
    case "delegated_task.remote.request": {
      const added = {
        id: `node:recorded:${command.commandId}`,
        title: command.title ?? null,
        status: command.queued ? "pending" : "running",
        result: null,
        runId: command.parentRunId,
        driver: command.driver,
        providerInstanceId: command.modelSelection.instanceId,
        model: command.modelSelection.model,
        remoteChild: command.remoteChild,
        startedAt: null,
        completedAt: null,
      };
      const known = state.tasks.some((candidate: Json) => candidate.id === added.id);
      if (known) return [];
      state.tasks.push(added);
      return [added];
    }
    case "delegated_task.remote.start":
      task.status = "running";
      return [task];
    case "delegated_task.remote.complete": {
      if (task.result !== null) {
        if (command.stoppedThere === "stopped") task.remoteChild.stoppedThere = true;
        return [task];
      }
      task.status = command.status;
      task.result = command.result;
      if (command.executedModel !== undefined) task.executedModel = command.executedModel;
      if (command.remoteResultRunId !== undefined) task.remoteResultRunId = command.remoteResultRunId;
      if (command.stoppedThere !== undefined) task.remoteChild.stoppedThere = true;
      return [task];
    }
    default:
      return [];
  }
};

const dates = (task: Json) => ({
  ...task,
  startedAt: task.startedAt == null ? null : DateTime.makeUnsafe(task.startedAt),
  completedAt: task.completedAt == null ? null : DateTime.makeUnsafe(task.completedAt),
});

const play = (given: Json) =>
  Effect.gen(function* () {
    const state = structuredClone({ runs: [], tasks: [], answers: [], refuse: {}, ...given });
    const log: Array<Json> = [];
    const stored: Array<Json> = [];
    const live: Array<(event: Json) => void> = [];
    let ended = 0;
    let uuids = 0;

    const call = (tool: string, input: Json, cursor?: string) =>
      Effect.suspend(() => {
        const entry = { tool, input: JSON.parse(JSON.stringify(input)), ...(cursor === undefined ? {} : { cursor }) };
        log.push({ call: entry });
        const next = state.answers.shift();
        if (next === undefined) return Effect.never;
        // What happens here while the call is on its way.
        for (const command of next.meanwhile ?? []) store(command);
        if (next.hangs) return Effect.never;
        if (next.dies) return Effect.die(new Error("defect"));
        return next.error ? Effect.fail(refusal(next.error)) : Effect.succeed(next.ok);
      });

    const store = (command: Json) => {
      const events = apply(state, command).map((task: Json) => ({
        type: "subagent.updated",
        threadId: state.parent.id,
        payload: structuredClone(task),
      }));
      stored.push(...events);
      for (const event of events) for (const send of live) send(event);
      return events.map((event: Json) => ({ event }));
    };
    const records = (_id: string, _fields: unknown, filter?: Json) =>
      Effect.sync(() => {
        const { runForMessageId, runStatuses, subagentIds, subagentRemoteResult: by } = filter ?? {};
        const runs = state.runs.filter(
          (run: Json) =>
            (runForMessageId === undefined || run.userMessageId === runForMessageId) &&
            (runStatuses === undefined || runStatuses.includes(run.status)),
        );
        const subagents = state.tasks.filter(
          (task: Json) =>
            (subagentIds === undefined || subagentIds.includes(task.id)) &&
            (by === undefined ||
              (task.remoteResultRunId === by.runId &&
                task.remoteChild.threadId === by.threadId &&
                task.result !== null)),
        );
        return structuredClone({ thread: state.parent, runs, subagents });
      }).pipe(Effect.map((read) => ({ ...read, subagents: read.subagents.map(dates) })));

    const parentId = state.parent.id;
    const services = Layer.mergeAll(
      Layer.mock(PeerForwarding.PeerForwarding)({
        call: ((_scope: Json, tool: Json, _environment: string, input: Json) =>
          call(tool.name, input)) as Json,
        readThread: ((_scope: Json, _environment: string, input: Json) =>
          call("t3_thread_read", input)) as Json,
        interruptThread: ((_scope: Json, _environment: string, input: Json) =>
          call("t3_thread_interrupt", input)) as Json,
        waitForThread: ((_scope: Json, _environment: string, input: Json, cursor: string) =>
          call("t3_thread_wait", input, cursor)) as Json,
      }),
      Layer.mock(PeerLinks.PeerLinks)({
        get: (() => Effect.succeed(Option.fromNullishOr(state.link))) as Json,
        resolve: (() =>
          Effect.succeed({ capabilities: { runScopedThreadWait: state.waitsByRun } })) as Json,
      }),
      Layer.mock(ProviderRegistry.ProviderRegistry)({
        getProviders: Effect.succeed(state.providers ?? []) as Json,
      }),
      Layer.mock(ThreadManagement.ThreadManagementService)({
        getThreadRecords: records as Json,
        getThreadEventSequence: (() => Effect.sync(() => stored.length)) as Json,
        streamStoredEventsFrom: (({ afterSequence }: Json) =>
          Stream.callback((queue: Json) =>
            Effect.sync(() => {
              const send = (event: Json) =>
                event.payload.result !== null && Queue.offerUnsafe(queue, { event });
              stored.slice(afterSequence).forEach(send);
              live.push(send);
            }),
          )) as Json,
        streamReactorEvents: (() => Stream.never) as Json,
        dispatch: ((command: Json) =>
          Effect.suspend(() => {
            log.push({ command: JSON.parse(JSON.stringify(command)) });
            const refused = state.refuse[command.type] ?? 0;
            if (refused > 0) {
              state.refuse[command.type] = refused - 1;
              return Effect.fail(new Error("refused"));
            }
            return Effect.succeed({ sequence: 1, storedEvents: store(command) });
          })) as Json,
      }),
      Layer.mock(ProjectionStore.ProjectionStoreV2)({
        getThreadRecords: records as Json,
        getOpenRemoteDelegatedTasks: Effect.sync(() =>
          state.tasks
            .filter((task: Json) => task.open)
            .map((task: Json) => ({ parentThreadId: parentId, taskId: task.id })),
        ) as Json,
      }),
      Layer.mock(ProjectService.ProjectService)({
        getById: (() => Effect.succeed(Option.some({ workspaceRoot: "/workspace" }))) as Json,
      }),
      Layer.mock(RepositoryIdentityResolver.RepositoryIdentityResolver)({
        resolve: (() =>
          Effect.succeed(state.repository ? { canonicalKey: state.repository } : null)) as Json,
      }),
      Layer.mock(ServerEnvironment.ServerEnvironment)({
        getEnvironmentId: Effect.succeed("environment:here") as Json,
      }),
      Layer.mock(SecureRandom.SecureRandom)({
        uuidV4: (() => Effect.sync(() => `uuid-${++uuids}`)) as Json,
      }),
    );

    const scope: Json = {
      environmentId: "environment:here",
      requestNamespace: "credential:1",
      thread: {
        threadId: parentId,
        providerSessionId: "provider-session:1",
        providerInstanceId: state.caller ?? state.parent.providerInstanceId,
      },
      client: undefined,
      capabilities: new Set(["orchestration"]),
      issuedAt: 0,
    };
    const work = Effect.gen(function* () {
      const remote = yield* RemoteDelegation.RemoteDelegation;
      let answer: Json = null;
      const asked = given.asks;
      if (asked) {
        const task = state.tasks[0];
        const effect: Json =
          asked.kind === "delegate"
            ? remote.delegate(scope, asked.input)
            : asked.kind === "cancel"
              ? remote.cancel(scope, dates(structuredClone(task)), asked.input)
              : asked.kind === "status"
                ? remote.runStatus(scope, dates(structuredClone(task)))
                : remote.followUp(scope, asked.environmentId, asked.input, asked.sent);
        answer = yield* effect.pipe(
          Effect.match({
            onSuccess: (ok: Json) => ({ ok }),
            onFailure: (error: Json) => ({ error: { code: error.code, message: error.message } }),
          }),
        );
      }
      if (given.starts) yield* remote.start();
      // Until nothing more happens.
      let quiet = 0;
      while (quiet < 5) {
        yield* Effect.sleep("10 millis");
        quiet = log.length === ended ? quiet + 1 : 0;
        ended = log.length;
      }
      return { answer, log, tasks: state.tasks.map(({ open: _, ...task }: Json) => task) };
    });
    return yield* work.pipe(
      Effect.provide(RemoteDelegation.layer.pipe(Layer.provide(services))),
      Effect.provideService(RemoteDelegation.FollowRetrySchedule, Schedule.recurs(1000) as Json),
      Effect.scoped,
    ) as Json;
  });

it.live(
  "records",
  () =>
    Effect.gen(function* () {
      const recorded: Array<Json> = [];
      for (const given of cases) {
        recorded.push({ ...given, expected: yield* play(given) });
      }
      NodeFS.writeFileSync(out, `${JSON.stringify({ cases: recorded }, null, 1)}\n`);
    }) as Json,
  120_000,
);

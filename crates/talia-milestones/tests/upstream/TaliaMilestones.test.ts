// talia: records what upstream's milestone hub and its thread feeder do. Not upstream code.
//
// `OrchestrationMilestones.handle` is given committed events over a mock projection store, and
// what reaches `MilestoneHub` is written down with the events and threads that went in. A second
// part runs a script of publishes, reads and follows against the hub alone.
//
// Writes $TALIA_DUMP_DIR/threads.json and $TALIA_DUMP_DIR/hub.json.
import { assert, it } from "@effect/vitest";
import {
  EventId,
  MilestoneEvent,
  type MilestoneFilter,
  type OrchestrationV2AppThread,
  OrchestrationV2AppThread as AppThreadSchema,
  type OrchestrationV2DomainEvent,
  OrchestrationV2DomainEvent as DomainEventSchema,
  ProjectId,
  ProviderInstanceId,
  RunId,
  RuntimeRequestId,
  ThreadId,
  MessageId,
  NodeId,
} from "@t3tools/contracts";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Schema from "effect/Schema";
import * as Stream from "effect/Stream";
import * as TestClock from "effect/testing/TestClock";
// @effect-diagnostics-next-line nodeBuiltinImport:off - a recorder writes its file.
import * as NodeFs from "node:fs";

import * as Orchestrator from "../orchestration-v2/Orchestrator.ts";
import * as ProjectionStore from "../orchestration-v2/ProjectionStore.ts";
import * as MilestoneHub from "./MilestoneHub.ts";
import * as OrchestrationMilestones from "./OrchestrationMilestones.ts";

const T0 = Date.parse("2026-01-01T00:00:00.000Z");
const at = (offset: number) => DateTime.makeUnsafe(T0 + offset);
const iso = (offset: number) => DateTime.formatIso(at(offset));
const instanceId = ProviderInstanceId.make("codex");
const modelSelection = { instanceId, model: "gpt-5.1-codex" };
const encodeMilestone = Schema.encodeSync(Schema.toCodecJson(MilestoneEvent));
const encodeThread = Schema.encodeSync(Schema.toCodecJson(AppThreadSchema));
const encodeDomain = Schema.encodeSync(Schema.toCodecJson(DomainEventSchema));

const write = (name: string, value: unknown) =>
  NodeFs.writeFileSync(
    `${process.env.TALIA_DUMP_DIR}/${name}`,
    `${JSON.stringify(value, null, 1)}\n`,
  );

const thread = (
  id: string,
  project: string,
  extra: Partial<OrchestrationV2AppThread> = {},
): OrchestrationV2AppThread =>
  ({
    createdBy: "user",
    creationSource: "web",
    id: ThreadId.make(id),
    projectId: ProjectId.make(project),
    title: id,
    providerInstanceId: instanceId,
    modelSelection,
    runtimeMode: "full-access",
    interactionMode: "default",
    branch: null,
    worktreePath: null,
    activeProviderThreadId: null,
    lineage: { parentThreadId: null, relationshipToParent: null, rootThreadId: ThreadId.make(id) },
    forkedFrom: null,
    createdAt: at(-1000),
    updatedAt: at(-1000),
    archivedAt: null,
    settledOverride: null,
    settledAt: null,
    lastVisitedAt: null,
    deletedAt: null,
    ...extra,
  }) as OrchestrationV2AppThread;

const parent = thread("thread:parent", "project:one");
const child = thread("thread:child", "project:one", {
  lineage: {
    parentThreadId: parent.id,
    relationshipToParent: "subagent",
    rootThreadId: parent.id,
  },
});
const fork = thread("thread:fork", "project:two", {
  lineage: { parentThreadId: parent.id, relationshipToParent: "fork", rootThreadId: parent.id },
});
const step = thread("thread:step", "project:one", {
  workflowRun: {
    environmentId: "environment:one" as never,
    runId: "workflow-run:review" as never,
    workflow: "review" as never,
    step: "triage" as never,
  },
});
const threads = [parent, child, fork, step];

let events = 0;
const base = (threadId: ThreadId, occurred: number) => ({
  id: EventId.make(`event:${(events += 1)}`),
  threadId,
  occurredAt: at(occurred),
});

const run = (
  threadId: ThreadId,
  id: string,
  status: string,
  { started, completed }: { started: number | null; completed: number | null },
  occurred = 500,
) =>
  ({
    ...base(threadId, occurred),
    type: "run.updated",
    runId: RunId.make(id),
    payload: {
      id: RunId.make(id),
      threadId,
      ordinal: 1,
      providerInstanceId: instanceId,
      modelSelection,
      providerThreadId: null,
      userMessageId: MessageId.make(`message:${id}`),
      rootNodeId: null,
      activeAttemptId: null,
      status,
      requestedAt: at(-500),
      startedAt: started === null ? null : at(started),
      completedAt: completed === null ? null : at(completed),
      checkpointId: null,
      contextHandoffId: null,
    },
  }) as unknown as OrchestrationV2DomainEvent;

const request = (
  threadId: ThreadId,
  id: string,
  kind: string,
  status: string,
  { created, resolved }: { created: number; resolved: number | null },
  occurred = 700,
) =>
  ({
    ...base(threadId, occurred),
    type: "runtime-request.updated",
    payload: {
      id: RuntimeRequestId.make(id),
      nodeId: NodeId.make("node:one"),
      providerTurnId: null,
      nativeRequestRef: null,
      kind,
      status,
      responseCapability: { type: "message" },
      createdAt: at(created),
      resolvedAt: resolved === null ? null : at(resolved),
    },
  }) as unknown as OrchestrationV2DomainEvent;

const both = { started: 10, completed: 100 };

// --- guests' requests and watched pull requests -----------------------------------------------

const asked = (id: string, status: string, submitted = 50) => ({
  id,
  text: "Can you also check the docs?",
  status,
  submittedAt: iso(submitted),
});
/** `thread` with its guest link holding `messages`; `null` for no link. */
const shared = (
  of: OrchestrationV2AppThread,
  messages: ReadonlyArray<unknown> | null,
  { share = "share:one", name = "Sam" as string | null, type = "thread.guest-share-updated" } = {},
  occurred = 800,
) =>
  ({
    ...base(of.id, occurred),
    type,
    payload: {
      ...of,
      guestShare:
        messages === null
          ? null
          : {
              id: share,
              host: "tunnel.example",
              createdAt: iso(0),
              expiresAt: iso(100_000),
              guestName: name,
              messages,
            },
    },
  }) as unknown as OrchestrationV2DomainEvent;

const stamp = (number: number, watchEnded?: boolean) => ({
  host: "github.com",
  repository: "me/app",
  number,
  watchStartedAt: iso(0),
  headSha: "abc",
  ...(watchEnded === undefined ? {} : { watchEnded }),
});
const woke = (
  of: OrchestrationV2AppThread,
  id: string,
  source: unknown,
  { created = 60, outcome = "completed", summary = "#7: checks passed" } = {},
  occurred = 900,
) =>
  ({
    ...base(of.id, occurred),
    type: "message.updated",
    payload: {
      id: MessageId.make(id),
      threadId: of.id,
      runId: null,
      nodeId: null,
      role: "user",
      text: "Checks finished on #7.",
      attachments: [],
      streaming: false,
      createdAt: at(created),
      updatedAt: at(created),
      createdBy: "system",
      creationSource: "server",
      ...(source === null ? {} : { notification: { source, outcome, summary } }),
    },
  }) as unknown as OrchestrationV2DomainEvent;
const monitor = (extra: Record<string, unknown>) => ({ kind: "monitor", ...extra });

const guestsAndWatches: ReadonlyArray<OrchestrationV2DomainEvent> = [
  shared(parent, [asked("guest:one", "pending")]),
  // The same share again tells nothing more.
  shared(parent, [asked("guest:one", "pending")]),
  shared(parent, [asked("guest:one", "sent")]),
  shared(parent, [asked("guest:one", "sent"), asked("guest:two", "pending")]),
  // Waiting from before this server was up: no request, but its end is told.
  shared(parent, [asked("guest:two", "dismissed"), asked("guest:old", "pending", -10)]),
  shared(parent, [asked("guest:old", "sent", -10), asked("guest:never-waited", "sent")]),
  shared(fork, [asked("guest:nameless", "pending", 0)], { name: null }),
  // A new link replaces the old one with a request still waiting.
  shared(fork, [asked("guest:new-link", "pending")], { share: "share:two" }),
  shared(fork, null),
  shared(child, [asked("guest:child-b", "pending"), asked("guest:child-a", "pending")]),
  shared(child, null, { type: "thread.archived" }),
  shared(step, [asked("guest:step", "pending")]),
  shared(step, [asked("guest:step", "pending")], { type: "thread.deleted" }),
  shared(step, null, { type: "thread.deleted" }),
  woke(parent, "message:one", monitor({ pullRequest: stamp(7, true) })),
  woke(parent, "message:one", monitor({ pullRequest: stamp(7, true) })),
  woke(child, "message:two", monitor({ pullRequest: stamp(7), otherPullRequests: [stamp(8, false)] }), {
    outcome: "updated",
    summary: "#7, #8: new comments",
  }),
  woke(step, "message:three", monitor({ pullRequest: stamp(7), otherPullRequests: [stamp(9, true)] }), {
    outcome: "unknown",
    summary: "#9 closed",
  }),
  woke(parent, "message:old", monitor({ pullRequest: stamp(7) }), { created: -1 }),
  woke(parent, "message:no-pull-request", monitor({})),
  woke(parent, "message:background", { kind: "background_task" }),
  woke(parent, "message:plain", null),
];
const feed: ReadonlyArray<OrchestrationV2DomainEvent> = [
  run(parent.id, "run:completed", "completed", both),
  // A later update of a settled run is not a second settlement.
  run(parent.id, "run:completed", "completed", { started: 10, completed: 200 }),
  run(child.id, "run:failed", "failed", both),
  run(fork.id, "run:interrupted", "interrupted", both),
  run(step.id, "run:cancelled", "cancelled", both),
  run(parent.id, "run:waiting", "waiting", both),
  run(parent.id, "run:rolled-back", "rolled_back", both),
  run(parent.id, "run:never-started", "cancelled", { started: null, completed: 100 }),
  run(parent.id, "run:unfinished", "completed", { started: 10, completed: null }),
  run(parent.id, "run:old", "completed", { started: -200, completed: -100 }),
  run(parent.id, "run:just-now", "completed", { started: -200, completed: 0 }),
  run(ThreadId.make("thread:nobody"), "run:orphan", "completed", both),
  ...["user_input", "mcp-elicitation", "command", "file-read", "file-change", "permission", "dynamic_tool_call", "auth_refresh"].map(
    (kind) => request(parent.id, `request:${kind}`, kind, "pending", { created: 50, resolved: null }),
  ),
  request(parent.id, "request:command", "command", "pending", { created: 50, resolved: null }),
  request(parent.id, "request:command", "command", "resolved", { created: 50, resolved: 60 }),
  request(child.id, "request:expired", "user_input", "expired", { created: 50, resolved: 61 }),
  request(step.id, "request:cancelled", "permission", "cancelled", { created: 50, resolved: null }),
  request(parent.id, "request:old", "command", "pending", { created: -1, resolved: null }),
  request(parent.id, "request:old-answer", "command", "resolved", { created: -50, resolved: -1 }),
  // Asked before the server started, answered after.
  request(parent.id, "request:late-answer", "command", "resolved", { created: -50, resolved: 62 }),
  request(parent.id, "request:dynamic", "dynamic_tool_call", "resolved", { created: 50, resolved: 63 }),
  ...guestsAndWatches,
];

const layerFeeder = OrchestrationMilestones.layer.pipe(
  Layer.provideMerge(MilestoneHub.layer),
  Layer.provide(
    Layer.mergeAll(
      Layer.succeed(Orchestrator.OrchestratorV2, {
        streamDomainEvents: Stream.empty,
      } as never),
      Layer.succeed(ProjectionStore.ProjectionStoreV2, {
        getThread: (id: ThreadId) => {
          const found = threads.find((entry) => entry.id === id);
          return found === undefined ? Effect.die(`no thread ${id}`) : Effect.succeed(found);
        },
      } as never),
    ),
  ),
);

it.effect("records what the thread feeder tells", () =>
  Effect.gen(function* () {
    yield* TestClock.setTime(T0);
    yield* Effect.gen(function* () {
      const feeder = yield* OrchestrationMilestones.OrchestrationMilestones;
      const hub = yield* MilestoneHub.MilestoneHub;
      for (const event of feed) yield* feeder.handle(event);
      const { events: told } = yield* hub.recent({
        limit: 1000,
        filter: { includeSubagentChildren: true },
      });
      write("threads.json", {
        startedAt: iso(0),
        threads: threads.map((entry) => encodeThread(entry)),
        events: feed.map((event) => encodeDomain(event)),
        milestones: told.map((event) => encodeMilestone(event)),
      });
      assert.isAbove(told.length, 0);
    }).pipe(Effect.provide(layerFeeder));
  }),
);

// --- the hub alone -------------------------------------------------------------------------

const thrown = (
  n: number,
  extra: Partial<Record<string, unknown>> = {},
): typeof MilestoneEvent.Type =>
  ({
    id: `thread.run_settled:run:${n}`,
    occurredAt: iso(n * 1000),
    projectId: n % 2 === 0 ? "project:even" : "project:odd",
    threadId: `thread:${n % 3}`,
    parentThreadId: null,
    actor: { type: "agent", id: "codex" },
    isSubagentChild: n % 5 === 0,
    ...(n % 4 === 0 ? { workflowRunId: "workflow-run:a" } : {}),
    type: "thread.run_settled",
    runId: `run:${n}`,
    outcome: "completed",
    ...extra,
  }) as never;

const workflow = (n: number, name: string, parentRun: string | null) =>
  ({
    id: `workflow.run_started:workflow-run:${n}`,
    occurredAt: iso(n * 1000),
    projectId: null,
    threadId: null,
    parentThreadId: null,
    actor: { type: "system" },
    isSubagentChild: parentRun !== null,
    workflowRunId: `workflow-run:${n}`,
    workflow: name,
    runTitle: `${name} ${n}`,
    parentWorkflowRunId: parentRun,
    type: "workflow.run_started",
  }) as never;

const published = [
  ...Array.from({ length: 12 }, (_, index) => thrown(index + 1)),
  workflow(13, "review", null),
  workflow(14, "triage", "workflow-run:13"),
  thrown(15, { id: "thread.needs_input:request:1", type: "thread.needs_input", requestId: "request:1", kind: "approval", runId: undefined, outcome: undefined }),
  thrown(3),
];

const summary = (page: {
  readonly events: ReadonlyArray<MilestoneHub.PositionedMilestone>;
  readonly cursor: string;
  readonly truncated: boolean;
  readonly hasMore: boolean;
}) => ({
  events: page.events.map((entry) => [entry.event.id, entry.cursor]),
  cursor: page.cursor,
  truncated: page.truncated,
  hasMore: page.hasMore,
});

const item = (value: MilestoneHub.MilestoneFollowItem) =>
  value._tag === "Milestone"
    ? { tag: value._tag, id: value.event.id, cursor: value.cursor }
    : { tag: value._tag, cursor: value.cursor };

it.effect("records what the hub reads and follows", () =>
  Effect.gen(function* () {
    yield* TestClock.setTime(T0);
    yield* Effect.gen(function* () {
      const hub = yield* MilestoneHub.MilestoneHub;
      const epoch = T0.toString(36);
      const steps: Array<unknown> = [];
      const publish = (event: typeof MilestoneEvent.Type) =>
        Effect.gen(function* () {
          yield* hub.publish(event);
          steps.push({ op: "publish", event: encodeMilestone(event) });
        });
      const read = (options: {
        cursor: string | null;
        maxAgeMs?: number;
        filter?: MilestoneFilter;
        limit: number;
      }) =>
        Effect.map(hub.read(options), (page) =>
          steps.push({ op: "read", options, result: summary(page) }),
        );

      yield* read({ cursor: null, limit: 10 });
      yield* read({ cursor: `${epoch}.0`, limit: 10 });
      for (const event of published) yield* publish(event);
      yield* TestClock.adjust(20_000);
      steps.push({ op: "advance", ms: 20_000 });
      yield* read({ cursor: null, limit: 10 });
      for (const cursor of [
        `${epoch}.0`,
        `${epoch}.3`,
        `${epoch}.15`,
        `${epoch}.16`,
        `${epoch}.`,
        `${epoch}. 4 `,
        `${epoch}.4.9`,
        `${epoch}.-1`,
        `${epoch}.1.5`,
        `${epoch}.x`,
        `${epoch}`,
        "other.3",
        "junk",
        "",
      ]) {
        yield* read({ cursor, limit: 100 });
      }
      yield* read({ cursor: `${epoch}.0`, limit: 3 });
      yield* read({ cursor: `${epoch}.3`, limit: 1 });
      yield* read({ cursor: `${epoch}.0`, limit: 0 });
      yield* read({ cursor: "junk", limit: 3 });
      yield* read({ cursor: `${epoch}.0`, limit: 100, maxAgeMs: 25_000 });
      yield* read({ cursor: `${epoch}.0`, limit: 100, maxAgeMs: 0 });
      yield* read({ cursor: `${epoch}.0`, limit: 100, maxAgeMs: 10_000_000 });
      const filters: ReadonlyArray<MilestoneFilter> = [
        {},
        { includeSubagentChildren: true },
        { types: ["thread.needs_input"] },
        { types: ["workflow.run_started"] },
        { types: ["workflow.run_started"], includeSubagentChildren: true },
        { types: [] },
        { projectIds: [ProjectId.make("project:even")] },
        { threadIds: [ThreadId.make("thread:1")] },
        { threadIds: [] },
        { workflows: ["review"] },
        { workflows: ["triage"], includeSubagentChildren: true },
        { workflowRunIds: ["workflow-run:a"] },
        { workflowRunIds: ["workflow-run:13", "workflow-run:14"], includeSubagentChildren: true },
      ];
      for (const filter of filters) yield* read({ cursor: `${epoch}.0`, limit: 100, filter });

      for (const options of [
        { cursor: null },
        { cursor: `${epoch}.10` },
        { cursor: "junk" },
        { cursor: `${epoch}.0`, filter: { types: ["thread.needs_input"] } as MilestoneFilter },
        { cursor: `${epoch}.0`, filter: { types: ["workflow.run_started"] } as MilestoneFilter },
        { cursor: `${epoch}.0`, filter: { types: [] } as MilestoneFilter },
        { cursor: `${epoch}.0`, maxAgeMs: 8_000 },
      ]) {
        yield* Effect.scoped(
          Effect.gen(function* () {
            const followed = yield* hub.follow(options);
            // What is there already, then one more that is published while it listens.
            const next = thrown(100 + steps.length, { isSubagentChild: false });
            yield* hub.publish(next);
            // The cursor the live one carries, as a milestone or as a position.
            const { cursor: until } = yield* hub.read({ cursor: null, limit: 1 });
            const items = yield* followed.items.pipe(
              Stream.takeUntil((value) => value.cursor === until),
              Stream.runCollect,
            );
            steps.push({
              op: "follow",
              options,
              publishing: encodeMilestone(next),
              result: {
                cursor: followed.cursor,
                truncated: followed.truncated,
                items: Array.from(items, item),
              },
            });
          }),
        );
      }
      write("hub.json", { startedAt: iso(0), steps });
    }).pipe(Effect.provide(MilestoneHub.layer));
  }),
);

it.effect("records what an old cursor and a slow follower lose", () =>
  Effect.gen(function* () {
    yield* TestClock.setTime(T0);
    yield* Effect.gen(function* () {
      const hub = yield* MilestoneHub.MilestoneHub;
      const epoch = T0.toString(36);
      const numbered = (n: number) => thrown(n, { isSubagentChild: false });
      for (let n = 1; n <= 1100; n += 1) yield* hub.publish(numbered(n));
      const reads = [];
      for (const options of [
        { cursor: `${epoch}.0`, limit: 2 },
        { cursor: `${epoch}.99`, limit: 2 },
        { cursor: `${epoch}.100`, limit: 2 },
        { cursor: `${epoch}.101`, limit: 2 },
        { cursor: `${epoch}.1100`, limit: 2 },
      ]) {
        reads.push({ options, result: summary(yield* hub.read(options)) });
      }
      // An evicted milestone's id is remembered, so publishing it again tells nobody.
      yield* hub.publish(numbered(1));
      const again = summary(yield* hub.read({ cursor: `${epoch}.1100`, limit: 2 }));
      const followed = yield* Effect.scoped(
        Effect.gen(function* () {
          const { items } = yield* hub.follow({ cursor: null });
          for (let n = 1101; n <= 1400; n += 1) yield* hub.publish(numbered(n));
          const taken = yield* items.pipe(Stream.take(4), Stream.runCollect);
          return Array.from(taken, item);
        }),
      );
      write("kept.json", { published: 1100, reads, again, behind: { published: 300, items: followed } });
    }).pipe(Effect.provide(MilestoneHub.layer));
  }),
);

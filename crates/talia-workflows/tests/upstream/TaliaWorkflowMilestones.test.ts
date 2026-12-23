// talia: records what upstream's WorkflowStore tells the milestone hub. Not upstream code.
//
// One database, one hub, and the clock moved a second before every call. Writes the milestones,
// in the order they were published, to TALIA_DUMP_MILESTONES.
import * as NodeServices from "@effect/platform-node/NodeServices";
import * as NodeSqliteClient from "@t3tools/shared/nodeSqliteClient";
import { MilestoneEvent } from "@t3tools/contracts";
import { it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Path from "effect/Path";
import * as Schema from "effect/Schema";
import * as TestClock from "effect/testing/TestClock";
import * as NodeFS from "node:fs";

import WorkflowsMigration from "../persistence/Migrations/110_Workflows.ts";
import WorkflowSkippedRunsMigration from "../persistence/Migrations/113_WorkflowSkippedRuns.ts";
import WorkflowRunIndexesMigration from "../persistence/Migrations/114_WorkflowRunIndexes.ts";
import WorkflowRunTagsMigration from "../persistence/Migrations/115_WorkflowRunTags.ts";
import WorkflowMailSenderMigration from "../persistence/Migrations/117_WorkflowMailSender.ts";
import WorkflowPoolsMigration from "../persistence/Migrations/118_WorkflowPools.ts";
import WorkflowRunSubjectMigration from "../persistence/Migrations/119_WorkflowRunSubject.ts";
import WorkflowOpenedRunReceiptsMigration from "../persistence/Migrations/122_WorkflowOpenedRunReceipts.ts";
import WorkflowRunTagIndexMigration from "../persistence/Migrations/123_WorkflowRunTagIndex.ts";
import WorkflowRunResultPreviewsMigration from "../persistence/Migrations/131_WorkflowRunResultPreviews.ts";
import WorkflowRunsByWorkflowIndexMigration from "../persistence/Migrations/154_WorkflowRunsByWorkflowIndex.ts";
import WorkflowExpiryIndexesMigration from "../persistence/Migrations/155_WorkflowExpiryIndexes.ts";
import WorkflowRunsParentWaitIndexMigration from "../persistence/Migrations/158_WorkflowRunsParentWaitIndex.ts";
import * as MilestoneHub from "../milestones/MilestoneHub.ts";
import * as WorkflowStore from "./WorkflowStore.ts";

const T0 = Date.parse("2026-01-01T00:00:00.000Z");
const encode = Schema.encodeSync(Schema.toCodecJson(MilestoneEvent));

it.effect("talia: workflow milestones", () =>
  Effect.gen(function* () {
    const fileSystem = yield* FileSystem.FileSystem;
    const path = yield* Path.Path;
    const directory = yield* fileSystem.makeTempDirectoryScoped({ prefix: "talia-workflows-" });
    const database = NodeSqliteClient.layer({ filename: path.join(directory, "state.sqlite") });
    const migrated = Layer.effectDiscard(
      Effect.andThen(WorkflowsMigration, WorkflowSkippedRunsMigration).pipe(
        Effect.andThen(WorkflowRunIndexesMigration),
        Effect.andThen(WorkflowRunTagsMigration),
        Effect.andThen(WorkflowMailSenderMigration),
        Effect.andThen(WorkflowPoolsMigration),
        Effect.andThen(WorkflowRunSubjectMigration),
        Effect.andThen(WorkflowOpenedRunReceiptsMigration),
        Effect.andThen(WorkflowRunTagIndexMigration),
        Effect.andThen(WorkflowRunResultPreviewsMigration),
        Effect.andThen(WorkflowRunsByWorkflowIndexMigration),
        Effect.andThen(WorkflowExpiryIndexesMigration),
        Effect.andThen(WorkflowRunsParentWaitIndexMigration),
      ),
    );
    yield* Effect.gen(function* () {
      const store = yield* WorkflowStore.WorkflowStore;
      const hub = yield* MilestoneHub.MilestoneHub;
      let second = 0;
      const next = <A, E, R>(effect: Effect.Effect<A, E, R>) =>
        TestClock.setTime(T0 + (second += 1) * 1000).pipe(Effect.andThen(effect));
      const run = (runId: string, key: string, parent?: { runId: string; wait: string }) =>
        store.runStarted({
          runId,
          workflow: "review",
          version: 1,
          engineTag: "review@1",
          idempotencyKey: key,
          input: {},
          ...(parent === undefined ? {} : { parent }),
        });
      const open = (name: string, request: Schema.Json | null) =>
        store.waitOpened({
          runId: "r1",
          name,
          workflow: "review",
          key: undefined,
          token: `token-${name}`,
          schemaJson: "{}",
          requestJson: request === null ? null : WorkflowStore.jsonText(request),
          watchJson: null,
          deadline: null,
        });
      const wake = (name: string, woke: Schema.Json) => store.waitSignalled("r1", name, woke);
      const expired = { expired: true, value: null };

      yield* next(run("r1", "7"));
      yield* next(store.runTitle("r1", "review #7"));
      yield* next(open("approve", { title: "Ship it?" }));
      yield* next(wake("approve", { expired: false, value: { choice: "yes" } }));
      yield* next(open("check", { title: "  " }));
      yield* next(wake("check", expired));
      yield* next(open("checks", null));
      yield* next(wake("checks", { expired: false, value: null }));
      yield* next(open("drop", {}));
      yield* next(wake("drop", { ...expired, withdrawn: { by: "a", reason: null } }));
      yield* next(run("r2", "child", { runId: "r1", wait: "child" }));
      yield* next(store.runPaused("r1", "a".repeat(2001)));
      yield* next(store.runPaused("r1", "again"));
      yield* next(store.runUnpaused("r1"));
      yield* next(store.runUnpaused("r1"));
      yield* next(open("b", { title: "B?" }));
      yield* next(open("a", { title: "A?" }));
      yield* next(store.runEnded("r2", "stopped", "enough", null));
      yield* next(store.runEnded("r1", "completed", null, null));
      yield* next(store.runEnded("r1", "cancelled", "late", null));
      yield* next(open("late", { title: "Still there?" }));

      const published = (yield* hub.recent({ filter: { includeSubagentChildren: true } })).events.map((event) => encode(event));
      NodeFS.writeFileSync(
        process.env.TALIA_DUMP_MILESTONES!,
        `${JSON.stringify(published, null, 1)}\n`,
      );
    }).pipe(
      Effect.provide(
        WorkflowStore.layer.pipe(
          Layer.provideMerge(Layer.merge(migrated, MilestoneHub.layer)),
          Layer.provideMerge(database),
        ),
      ),
    );
  }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
);

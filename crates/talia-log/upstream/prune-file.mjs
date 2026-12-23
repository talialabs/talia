// Upstream's own maintenance on one database file, as if it was `<time>`:
//   node --input-type=module - <file> <time> < prune-file.mjs
// with upstream's server package as the working directory. For prove-prune.
import * as NodeSqliteClient from "@t3tools/shared/nodeSqliteClient";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as TestClock from "effect/testing/TestClock";

import * as EffectOutbox from "./src/orchestration-v2/EffectOutbox.ts";
import * as ProjectionMaintenance from "./src/orchestration-v2/ProjectionMaintenance.ts";

const [filename, at] = process.argv.slice(2);
const database = NodeSqliteClient.layer({ filename });
const program = Effect.gen(function* () {
  yield* TestClock.setTime(Date.parse(at));
  const maintenance = yield* ProjectionMaintenance.ProjectionMaintenanceV2;
  const outbox = yield* EffectOutbox.EffectOutboxV2;
  const pruned = yield* maintenance.pruneEventStore();
  const effects = yield* outbox.pruneSettled;
  console.log(
    JSON.stringify({
      deleted: { events: pruned.deletedEventCount, receipts: pruned.deletedReceiptCount },
      purged: pruned.purgedRowCount,
      effects,
    }),
  );
});
await Effect.runPromise(
  program.pipe(
    Effect.provide(
      Layer.mergeAll(
        EffectOutbox.layer.pipe(Layer.provide(database)),
        ProjectionMaintenance.layer.pipe(Layer.provide(database)),
        TestClock.layer(),
      ),
    ),
  ),
);

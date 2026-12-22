// Runs the cases of cases.json through upstream's own HomeWidgetService on an
// in-memory database, with a clock and random bytes the Rust test repeats.
// See record.sh.
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";

import * as SecureRandom from "effect/crypto/SecureRandom";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Logger from "effect/Logger";
import * as Schema from "effect/Schema";
import * as SqlClient from "effect/sql/SqlClient";
import { TestClock } from "effect/testing";

import {
  HomeWidget,
  HomeWidgetApplyEditsInput,
  HomeWidgetApplyEditsResult,
  HomeWidgetContent,
  HomeWidgetDeleteResult,
  HomeWidgetError,
  HomeWidgetListResult,
} from "@t3tools/contracts";
import * as HomeWidgets from "./src/homeWidgets.ts";
import * as Sqlite from "./src/persistence/Sqlite.ts";

const [here] = process.argv.slice(2);
const cases = JSON.parse(NodeFS.readFileSync(NodePath.join(here, "cases.json"), "utf8"));
const START = Date.UTC(2026, 0, 2, 3, 4, 5, 6);

// The n-th draw is n in every byte.
const random = () => {
  let draws = 0;
  return Layer.succeed(
    SecureRandom.SecureRandom,
    SecureRandom.make((size) => new Uint8Array(size).fill(++draws)),
  );
};

const answer = (schema, effect) =>
  effect.pipe(
    Effect.map((value) => ({ ok: Schema.encodeSync(schema)(value) })),
    Effect.catch((error) => Effect.succeed({ error: Schema.encodeSync(HomeWidgetError)(error) })),
  );

const run = (steps) =>
  Effect.gen(function* () {
    yield* TestClock.setTime(START);
    const widgets = yield* HomeWidgets.HomeWidgetService;
    const sql = yield* SqlClient.SqlClient;
    const ids = [];
    const named = (text) => text.replace(/\$(\d+)/g, (_, n) => ids[Number(n) - 1]);
    const answers = [];
    for (const step of steps) {
      if (step.advance !== undefined) {
        yield* TestClock.adjust(step.advance);
      } else if (step.sql !== undefined) {
        yield* sql.unsafe(named(step.sql));
      } else if (step.list) {
        answers.push(yield* answer(HomeWidgetListResult, widgets.list()));
      } else if (step.delete !== undefined) {
        answers.push(yield* answer(HomeWidgetDeleteResult, widgets.delete(named(step.delete))));
      } else if (step.edits !== undefined) {
        const input = Schema.decodeUnknownSync(HomeWidgetApplyEditsInput)({
          ...step.edits,
          id: named(step.edits.id),
        });
        answers.push(yield* answer(HomeWidgetApplyEditsResult, widgets.applyEdits(input)));
      } else {
        // As the tool's parameters are decoded before the service sees them.
        const content = Schema.decodeUnknownSync(HomeWidgetContent)(step.set);
        for (let turn = 0; turn < (step.repeat ?? 1); turn++) {
          const result = yield* answer(
            HomeWidget,
            widgets.set({
              id: step.id === undefined ? undefined : named(step.id),
              content,
              threadId: step.thread,
            }),
          );
          if (step.id === undefined && result.ok !== undefined) ids.push(result.ok.id);
          if (step.repeat === undefined) answers.push(result);
        }
      }
    }
    const rows = yield* sql`SELECT * FROM home_widgets ORDER BY widget_id`;
    return { answers, rows };
  });

for (const { name, steps } of cases) {
  const layer = HomeWidgets.layer.pipe(
    Layer.provideMerge(Layer.mergeAll(Sqlite.layerMemory, random())),
    Layer.provideMerge(TestClock.layer()),
    Layer.provideMerge(Logger.layer([])),
  );
  const result = await Effect.runPromise(run(steps).pipe(Effect.provide(layer)));
  NodeFS.writeFileSync(
    NodePath.join(here, "expected", `${name}.json`),
    `${JSON.stringify(result, null, 1)}\n`,
  );
  console.log(name, result.answers.length);
}

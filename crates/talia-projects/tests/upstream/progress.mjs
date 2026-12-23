// When the redesign's import says how far it is (`AgentSessionImporter.ts`,
// `reportProgress`), into expected/progress.json. Run by record.sh.
import * as NodeFS from "node:fs";
import { between, effect, source } from "../../../../tools/redesign-source.mjs";

const Effect = await effect("effect/Effect");
const Clock = await effect("effect/Clock");
const TestClock = await effect("effect/testing/TestClock");

const importer = source("project/AgentSessionImporter.ts");
const interval = Number(/const IMPORT_PROGRESS_INTERVAL_MS = (\d+);/.exec(importer)[1]);
const paced = between(importer, "let lastReportedAt", "yield* Stream.runForEach");
const make = new Function(
  "Effect",
  "Clock",
  "IMPORT_PROGRESS_INTERVAL_MS",
  "onProgress",
  `let importedCount = 0, skippedCount = 0;
  ${paced}
  return { reportProgress, count: (imported, skipped) => { importedCount = imported; skippedCount = skipped; } };`,
);

// Each step: the clock, then how many are imported and skipped so far.
const cases = [
  [[1000, 1, 0], [1249, 2, 0], [1250, 2, 1], [1300, 3, 1], [1500, 4, 1]],
  [[0, 0, 0]],
  [[0, 0, 0], [125, 0, 0], [250, 0, 0]],
  [[0, 1, 0], [125, 2, 0], [250, 3, 0], [375, 4, 0], [500, 5, 0]],
  [[5000, 0, 1], [5001, 1, 1], [9000, 1, 2]],
];

const recorded = [];
for (const steps of cases) {
  const told = [];
  const program = Effect.gen(function* () {
    const paced = make(Effect, Clock, interval, (count) => Effect.sync(() => told.push(count)));
    for (const [now, imported, skipped] of steps) {
      yield* TestClock.setTime(now);
      paced.count(imported, skipped);
      yield* paced.reportProgress;
    }
  });
  await Effect.runPromise(program.pipe(Effect.provide(TestClock.layer()), Effect.scoped));
  recorded.push({ steps, told });
}
NodeFS.writeFileSync(new URL("./expected/progress.json", import.meta.url), `${JSON.stringify(recorded, null, 1)}\n`);

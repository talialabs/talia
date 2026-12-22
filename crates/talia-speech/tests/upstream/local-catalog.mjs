// Takes upstream's list of local speech models out of the recorded answer, for
// talia to serve: an install's size is its files and, while it is missing, the
// speech runtime, which differs by platform.
//
//   node local-catalog.mjs <expected.json> <runtime.ts> <output>
import { readFileSync, writeFileSync } from "node:fs";

const [recorded, runtimeModule, output] = process.argv.slice(2);
const { audioCppRuntime } = await import(runtimeModule);
const runtime = audioCppRuntime(process.platform, process.arch).size;
const answer = JSON.parse(readFileSync(recorded, "utf8")).steps.find(
  (step) => step.name === "synthesis local",
).answer.body;
const { wordTimingModel, models, ...catalog } = answer;
const data = {
  catalog,
  wordTimingFiles: wordTimingModel.size - runtime,
  models: models.map(({ install, ...model }) => ({ ...model, files: install.size - runtime })),
};
writeFileSync(output, `${JSON.stringify(data, null, 1)}\n`);

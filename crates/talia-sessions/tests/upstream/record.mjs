// Runs the cases against upstream's ProviderSessionManager with the fake
// adapter of its own test file, and writes what it stored to the folder named
// on the command line. See record.sh.
//
// The test file exports nothing, so its part before the first test is loaded
// together with runner.ts as one module that exists only in memory.
import { readFileSync, writeFileSync } from "node:fs";
import { registerHooks } from "node:module";
import { pathToFileURL } from "node:url";

import { cases } from "./cases.mjs";

const folder = `${process.env.TALIA_UPSTREAM}/apps/server/src/orchestration-v2`;
const url = pathToFileURL(`${folder}/ProviderSessionManager.recorded.ts`).href;

function replaceOnce(text, from, to) {
  if (text.split(from).length !== 2) throw new Error(`upstream's test file changed: ${from}`);
  return text.replace(from, () => to);
}

let source = readFileSync(`${folder}/ProviderSessionManager.test.ts`, "utf8");
source = source.slice(0, source.indexOf("\nit.effect("));
source = replaceOnce(
  source,
  'import { assert, it } from "@effect/vitest";',
  'import * as assert from "node:assert";',
);
// What is stored is noted on its way through the event sink.
source = replaceOnce(source, "const layerTestEventSink =", "const layerPlainEventSink =");
source = replaceOnce(
  source,
  "const layerFailingReleaseEventSink =",
  "const layerTestEventSink = notingSink(layerPlainEventSink);\nconst layerFailingReleaseEventSink =",
);
source += readFileSync(new URL("./runner.ts", import.meta.url), "utf8");

registerHooks({
  resolve: (specifier, context, next) =>
    specifier === url ? { url, shortCircuit: true } : next(specifier, context),
  load: (at, context, next) =>
    at === url ? { format: "module-typescript", source, shortCircuit: true } : next(at, context),
});

const { record, CodexCapabilities } = await import(url);
const recorded = [];
for (const one of cases) {
  recorded.push({ ...one, expected: await record(one) });
}
// The capabilities are the fake adapter's and the same in every session.
const shorten = (key, value) => (key === "capabilities" ? undefined : value);
const lines = recorded.map((one) => JSON.stringify(one, shorten));
writeFileSync(`${process.argv[2]}/expected.json`, `[\n${lines.join(",\n")}\n]\n`);
writeFileSync(`${process.argv[2]}/capabilities.json`, `${JSON.stringify(CodexCapabilities)}\n`);
process.exit(0);

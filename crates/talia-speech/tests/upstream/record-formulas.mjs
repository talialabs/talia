// Runs upstream's `MathSpeech.ts` under Node over the made-up KaTeX and Speech
// Rule Engine of tests/it, and records the words into formulas.json.
//
//   . scripts/upstream-env.sh && node crates/talia-speech/tests/upstream/record-formulas.mjs "$TALIA_UPSTREAM"
//
// It reaches no network and writes only to a temporary folder.
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { registerHooks } from "node:module";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { pathToFileURL } from "node:url";

const upstream = process.argv[2];
const here = import.meta.dirname;
const cases = JSON.parse(readFileSync(join(here, "formula-cases.json"), "utf8"));

// Upstream's file as it is, beside the made-up packages; the rest of what it
// imports is the server's.
const work = mkdtempSync(join(tmpdir(), "talia-formulas-"));
for (const [name, main, made] of [
  ["katex", "dist/katex.js", "katex.js"],
  ["speech-rule-engine", "lib/sre.js", "sre.js"],
]) {
  const file = join(work, "node_modules", name, main);
  mkdirSync(dirname(file), { recursive: true });
  writeFileSync(join(work, "node_modules", name, "package.json"), JSON.stringify({ main }));
  copyFileSync(join(here, "../it", made), file);
}
const copy = join(work, "MathSpeech.ts");
copyFileSync(`${upstream}/apps/server/src/speech/MathSpeech.ts`, copy);
writeFileSync(join(work, "package.json"), '{"type":"module"}');

const server = pathToFileURL(`${upstream}/apps/server/src/bin.ts`).href;
registerHooks({
  resolve: (specifier, context, next) =>
    next(specifier, /^(effect|@t3tools)\b/.test(specifier) && !context.parentURL?.includes("node_modules") ? { ...context, parentURL: server } : context),
});
const Effect = await import(import.meta.resolve("effect/Effect", server));
const MathSpeech = await import(pathToFileURL(copy).href);

const program = Effect.gen(function* () {
  const speech = yield* MathSpeech.MathSpeech;
  const recorded = [];
  for (const one of cases) recorded.push(yield* speech.speak(one.formulas, one.language));
  return recorded;
});
const recorded = await Effect.runPromise(Effect.provide(program, MathSpeech.layer));
rmSync(work, { recursive: true, force: true });
writeFileSync(join(here, "formulas.json"), `${JSON.stringify(recorded, null, 1)}\n`);

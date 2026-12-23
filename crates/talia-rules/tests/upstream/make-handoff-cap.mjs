// How many bytes of history upstream hands over for a value of
// `T3CODE_CONTEXT_HANDOFF_TOKEN_CAP`.
//
//   . scripts/upstream-env.sh && node crates/talia-rules/tests/upstream/make-handoff-cap.mjs
import { writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const upstream = process.env.TALIA_UPSTREAM;
if (!upstream) throw new Error("source scripts/upstream-env.sh first");
const core = join(upstream, "packages/provider-core");
const resolve = createRequire(join(core, "package.json")).resolve;
const load = (path) => import(pathToFileURL(path).href);
const Effect = await load(resolve("effect/Effect"));
const ConfigProvider = await load(resolve("effect/ConfigProvider"));
const budget = await load(join(core, "src/server/handoffBudget.ts"));

const settings = [
  null, "", " ", "0", "1", "-5", "1023", "1024", "1025", "2000", " 2000", "2000 ", "+2000",
  "02000", "2000.0", "2000.5", "2e3", "0x800", "2_000", "2,000", "15999", "16000", "16001",
  "64000", "99999999", "9007199254740993", "1e400", "Infinity", "NaN", "many", "2000.", ".5e4",
  "-0", "-1e20", "-9007199254740991", "-9007199254740992", "2000E0", "20000e-1", "2e+3", "inf",
  "-Infinity", ".", "e3", "1e", "2000\n", "\t2000",
];
const cases = [];
for (const setting of settings) {
  const env = setting === null ? {} : { T3CODE_CONTEXT_HANDOFF_TOKEN_CAP: setting };
  const cap = await Effect.runPromise(
    budget.handoffTokenCapConfig.pipe(
      Effect.orElseSucceed(() => budget.DEFAULT_HANDOFF_TOKEN_CAP),
      Effect.provideService(ConfigProvider.ConfigProvider, ConfigProvider.fromEnv({ env })),
    ),
  );
  cases.push({ setting, bytes: budget.handoffByteCap(cap) });
}
writeFileSync(
  join(import.meta.dirname, "../data/handoff_cap.json"),
  `[\n${cases.map((value) => `  ${JSON.stringify(value)}`).join(",\n")}\n]\n`,
);
console.log(`${cases.length} settings`);

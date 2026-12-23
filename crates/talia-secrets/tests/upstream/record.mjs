// Runs upstream's code on scenarios.json. See record.sh.
import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import * as SecretResolver from "@t3tools/secret-provider-core/server/SecretResolver";
import { definition } from "@t3tools/secret-provider-onepassword/shared/definition";
import { driver } from "@t3tools/secret-provider-onepassword/server/driver";
import * as FeatureFlags from "@t3tools/shared/FeatureFlags";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Logger from "effect/Logger";
import * as Schema from "effect/Schema";
import * as FS from "node:fs";
import * as OS from "node:os";
import * as Path from "node:path";

const here = process.env.HERE;
const scenarios = JSON.parse(FS.readFileSync(Path.join(here, "scenarios.json"), "utf8"));
const none = FS.mkdtempSync(Path.join(OS.tmpdir(), "none-"));

const writeSecrets = (dir, secrets) => {
  FS.rmSync(Path.join(dir, "secrets"), { recursive: true, force: true });
  FS.mkdirSync(Path.join(dir, "secrets"));
  for (const [reference, value] of Object.entries(secrets)) {
    FS.writeFileSync(Path.join(dir, "secrets", reference.replace(/[/ ?=]/g, "_")), value);
  }
};

const takeCalls = (dir) => {
  const file = Path.join(dir, "calls");
  if (!FS.existsSync(file)) return [];
  const text = FS.readFileSync(file, "utf8");
  FS.rmSync(file);
  // A template ends its line at a newline of its own, which it has none of.
  return text.split("\n").filter(Boolean).map((line) => line.split("\t"));
};

const named = (pairs) => pairs.map(([provider, reference]) => ({ provider, reference }));

const runCase = (testCase) => {
  const dir = FS.mkdtempSync(Path.join(OS.tmpdir(), "op-"));
  writeSecrets(dir, testCase.secrets);
  process.env.FAKE_OP = dir;
  process.env.PATH = here;
  let providers = testCase.providers;
  const layer = SecretResolver.layer({
    drivers: [driver],
    secretProviders: Effect.sync(() => providers),
  }).pipe(Layer.provide(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)));
  return Effect.gen(function* () {
    const resolver = yield* SecretResolver.SecretResolver;
    const answers = [];
    for (const step of testCase.steps) {
      if (step.read || step.fresh) {
        const values = yield* resolver.read(named(step.read ?? step.fresh), {
          fresh: step.fresh !== undefined,
        });
        answers.push({ values: values.map((value) => value ?? null), calls: takeCalls(dir) });
      } else if ("invalidate" in step) {
        yield* resolver.invalidate(step.invalidate === null ? undefined : named(step.invalidate));
      } else if ("label" in step) {
        answers.push({ label: yield* resolver.label(step.label) });
      } else if ("locked" in step) {
        if (step.locked) FS.writeFileSync(Path.join(dir, "locked"), "");
        else FS.rmSync(Path.join(dir, "locked"));
      } else if ("secrets" in step) {
        writeSecrets(dir, step.secrets);
      } else if ("providers" in step) {
        providers = step.providers;
      } else if ("path" in step) {
        process.env.PATH = step.path === "fake" ? here : none;
      }
    }
    return { name: testCase.name, answers };
  }).pipe(Effect.provide(layer), Effect.provide(Logger.layer([])));
};

const expanded = (value) =>
  typeof value?.repeat === "string" ? value.repeat.repeat(value.times) : value;
const isConfig = Schema.is(definition.configSchema);
const definitions = {
  references: scenarios.references.map((entry) => {
    const reference = typeof entry === "string" ? entry : `op://v/i/${expanded(entry)}`;
    return [reference, definition.isReference(reference)];
  }),
  configs: scenarios.configs.map((entry) => {
    const config = typeof entry.repeat === "string" ? { account: expanded(entry) } : entry;
    return [config, isConfig(config)];
  }),
};

definitions.flags = [];
for (const list of scenarios.flags) {
  const flags = await Effect.runPromise(
    FeatureFlags.resolve(list ?? undefined).pipe(Effect.provide(Logger.layer([]))),
  );
  definitions.flags.push([list, flags.secretProviders]);
}

const cases = [];
for (const testCase of scenarios.cases) cases.push(await Effect.runPromise(runCase(testCase)));
FS.writeFileSync(Path.join(here, "expected.json"), `${JSON.stringify(cases, null, 1)}\n`);
FS.writeFileSync(
  Path.join(here, "expected-definitions.json"),
  `${JSON.stringify(definitions, null, 1)}\n`,
);

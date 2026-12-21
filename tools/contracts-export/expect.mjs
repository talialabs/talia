// Records what upstream itself makes of values, so that the crates' tests can
// compare without Node.
//
//   node tools/contracts-export/expect.mjs <upstream-checkout> [--answer-key <dir> --out <file>]
//
// Without options it rewrites
//
//   crates/talia-contracts-rpc/tests/fixtures/samples.jsonl
//     sample values for every method's payload, success and error type and for
//     the core types, each with what upstream's decoder and encoder turn it into;
//   crates/talia-contracts/tests/fixtures/answer-key.json
//     the values of verifier/expected that upstream no longer accepts, or
//     writes back differently.
//
// With --answer-key it does only the second for another directory.
import * as fs from "node:fs";
import { createRequire } from "node:module";
import * as path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { createSampler } from "./samples.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const repo = path.resolve(here, "../..");
const [upstreamArg, ...options] = process.argv.slice(2);
if (upstreamArg === undefined) {
  console.error("usage: expect.mjs <upstream-checkout> [--answer-key <dir> --out <file>]");
  process.exit(2);
}
const option = (name) => {
  const at = options.indexOf(name);
  return at < 0 ? undefined : options[at + 1];
};

const contractsDir = path.join(path.resolve(upstreamArg), "packages/contracts");
const upstreamRequire = createRequire(path.join(contractsDir, "package.json"));
const effectRoot = path.dirname(upstreamRequire.resolve("effect/package.json"));
const effect = (file) => import(pathToFileURL(path.join(effectRoot, "dist", file)).href);
const Schema = await effect("Schema.js");
const Arbitrary = await effect("Arbitrary.js");
const Effect = await effect("Effect.js");
const RpcSchema = await effect("rpc/RpcSchema.js");

const exportsByName = new Map();
for (const file of fs.readdirSync(path.join(contractsDir, "src")).sort()) {
  if (!file.endsWith(".ts") || file.endsWith(".test.ts") || file === "index.ts") continue;
  const module = await import(pathToFileURL(path.join(contractsDir, "src", file)).href);
  for (const [name, value] of Object.entries(module)) if (Schema.isSchema(value)) exportsByName.set(name, value);
}
const named = (name) => {
  const schema = exportsByName.get(name);
  if (schema === undefined) throw new Error(`expect: contracts no longer exports ${name}`);
  return schema;
};

const reason = (error) => String(error?.message ?? error).replace(/\s+/g, " ").slice(0, 300);
/** What upstream writes after reading `input`, or why it does not read it. */
function through(codec, input) {
  try {
    const decoded = Schema.decodeUnknownSync(codec)(input);
    return { decoded, output: JSON.stringify(Schema.encodeSync(codec)(decoded)) };
  } catch (error) {
    return { error: reason(error) };
  }
}
const writeFile = (file, text) => {
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, text);
};

// --- The answer key -----------------------------------------------------------
const answerKeyParts = {
  command: Schema.toCodecJson(named("OrchestrationV2Command")),
  storedEvent: Schema.toCodecJson(named("OrchestrationV2StoredEvent")),
  projection: Schema.toCodecJson(named("OrchestrationV2ThreadProjection")),
  shellSnapshot: Schema.toCodecJson(named("OrchestrationV2ThreadShellSnapshot")),
};
function jsonFiles(dir) {
  return fs
    .readdirSync(dir, { withFileTypes: true })
    .flatMap((entry) => {
      const full = path.join(dir, entry.name);
      return entry.isDirectory() ? jsonFiles(full) : entry.name.endsWith(".json") ? [full] : [];
    })
    .sort();
}
/** Every contract value of one answer key file, with a JSON pointer to it. */
export function answerKeyValues(document) {
  const values = [];
  const add = (part, pointer, value) => values.push({ part, pointer, value });
  (document.commands ?? []).forEach((command, index) => add("command", `/commands/${index}`, command));
  (document.steps ?? []).forEach((step, index) => {
    if (step.command !== undefined) add("command", `/steps/${index}/command`, step.command);
  });
  const result = document.result ?? {};
  const token = (key) => key.replaceAll("~", "~0").replaceAll("/", "~1");
  for (const [key, value] of Object.entries(result.projections ?? {})) add("projection", `/result/projections/${token(key)}`, value);
  if (result.shellSnapshot != null) add("shellSnapshot", "/result/shellSnapshot", result.shellSnapshot);
  for (const [key, value] of Object.entries(result.capturedShellSnapshots ?? {})) add("shellSnapshot", `/result/capturedShellSnapshots/${token(key)}`, value);
  (result.storedEvents ?? []).forEach((event, index) => add("storedEvent", `/result/storedEvents/${index}`, event));
  return values;
}
function recordAnswerKey(dir, out) {
  const counts = {};
  const rejected = [];
  const changed = [];
  for (const file of jsonFiles(dir)) {
    const document = JSON.parse(fs.readFileSync(file, "utf8"));
    const relative = path.relative(dir, file);
    for (const { part, pointer, value } of answerKeyValues(document)) {
      counts[part] = (counts[part] ?? 0) + 1;
      const result = through(answerKeyParts[part], value);
      if (result.error !== undefined) rejected.push({ file: relative, pointer, reason: result.error });
      else if (result.output !== JSON.stringify(value)) changed.push({ file: relative, pointer, value: JSON.parse(result.output) });
    }
  }
  writeFile(out, `${JSON.stringify({ counts, rejected, changed })}\n`);
  console.error(`expect: answer key ${JSON.stringify(counts)}, ${rejected.length} rejected, ${changed.length} written back differently`);
}

if (option("--answer-key") !== undefined) {
  recordAnswerKey(path.resolve(option("--answer-key")), path.resolve(option("--out")));
  process.exit(0);
}
recordAnswerKey(path.join(repo, "verifier/expected"), path.join(repo, "crates/talia-contracts/tests/fixtures/answer-key.json"));

// --- Samples ------------------------------------------------------------------
const schemaDir = path.join(repo, "crates/talia-contracts/schema");
const defs = JSON.parse(fs.readFileSync(path.join(schemaDir, "contracts.schema.json"), "utf8")).$defs;
const methods = JSON.parse(fs.readFileSync(path.join(schemaDir, "rpc.json"), "utf8")).methods;
const roots = JSON.parse(fs.readFileSync(path.join(here, "roots.json"), "utf8"));
const { WsRpcGroup } = await import(pathToFileURL(path.join(contractsDir, "src/rpc.ts")).href);

const targets = [];
for (const name of roots.core) {
  if (!(name in defs)) continue;
  targets.push({ target: name, schema: { $ref: `#/$defs/${name}` }, upstream: named(name) });
}
for (const method of methods) {
  const rpc = WsRpcGroup.requests.get(method.method);
  const stream = RpcSchema.isStreamSchema(rpc.successSchema);
  const failures = new Set([rpc.errorSchema]);
  if (stream) failures.add(rpc.successSchema.error);
  for (const middleware of rpc.middlewares) failures.add(middleware.error);
  targets.push({ target: `${method.method}#payload`, schema: method.payload, upstream: rpc.payloadSchema });
  targets.push({ target: `${method.method}#success`, schema: method.success, upstream: stream ? rpc.successSchema.success : rpc.successSchema });
  targets.push({ target: `${method.method}#error`, schema: method.error, upstream: Schema.Union([...failures]) });
}

// What upstream stores: the event encoded with the storage schema and written
// with JSON.stringify.
const storedEvent = named("OrchestrationV2DomainEventJson");

/** Whether an array anywhere in `after` is shorter than in `before`. */
function shrinks(before, after) {
  if (Array.isArray(before) && Array.isArray(after)) return after.length < before.length || before.some((item, index) => shrinks(item, after[index]));
  if (before === null || after === null || typeof before !== "object" || typeof after !== "object") return false;
  return Object.keys(before).some((key) => key in after && shrinks(before[key], after[key]));
}

const loneSurrogate = /\\ud[89a-f][0-9a-f]{2}/i;
const sampler = createSampler(defs);
const lines = [];
const unsampled = [];
let rejectedCandidates = 0;
for (const { target, schema, upstream } of targets) {
  const codec = Schema.toCodecJson(upstream);
  const seen = new Set();
  let kept = 0;
  const keep = (input) => {
    const text = JSON.stringify(input);
    if (text === undefined || seen.has(text) || loneSurrogate.test(text)) return false;
    // The compact wire forms are not typed; see the crate's README.
    if (/"(idTable|compactShell|sparseWire)":/.test(text)) return false;
    const result = through(codec, input);
    if (result.error !== undefined) {
      rejectedCandidates++;
      return false;
    }
    // Upstream drops an element it cannot decode, which for a generated value
    // means a check the Rust types do not make.
    if (shrinks(input, JSON.parse(result.output))) return false;
    if (loneSurrogate.test(result.output)) return false;
    seen.add(text);
    const line = [`"t":${JSON.stringify(target)}`, `"in":${text}`];
    if (result.output !== text) line.push(`"out":${result.output}`);
    if (target === "OrchestrationV2DomainEvent") {
      line.push(`"stored":${JSON.stringify(Schema.encodeSync(storedEvent)(result.decoded))}`);
    }
    lines.push(`{${line.join(",")}}`);
    kept++;
    return true;
  };

  // Steered by the exported schema, so that every member and key is reached.
  let idle = 0;
  for (let attempt = 0; attempt < 600 && idle < 40; attempt++) {
    const { value, touched } = sampler.sample(schema, attempt);
    const failure = through(codec, value).error;
    if (failure !== undefined) {
      if (process.env.TALIA_EXPLAIN !== undefined && target === process.env.TALIA_EXPLAIN && attempt % 97 === 1) console.error(failure, JSON.stringify(value).slice(0, 600));
      rejectedCandidates++;
      idle++;
      continue;
    }
    const added = sampler.commit(touched);
    if (added || kept < 2) keep(value);
    idle = added ? 0 : idle + 1;
  }
  // Upstream's own generator, for values the schema export says nothing about.
  try {
    const arbitrary = Arbitrary.schema(Schema.toType(codec));
    const values = Effect.runSync(Arbitrary.sampleEffect(arbitrary, { count: 3, seed: 7, size: 2 }));
    for (const value of values) {
      let wire;
      try {
        wire = JSON.parse(JSON.stringify(Schema.encodeSync(codec)(value)));
      } catch {
        continue;
      }
      keep(wire);
    }
  } catch {
    // Some patterns and filters cannot be generated; the sampler covers those.
  }
  if (kept === 0) unsampled.push(target);
}
writeFile(path.join(repo, "crates/talia-contracts-rpc/tests/fixtures/samples.jsonl"), `${lines.join("\n")}\n`);
console.error(
  `expect: ${lines.length} samples for ${targets.length - unsampled.length} of ${targets.length} types, ${rejectedCandidates} candidates upstream refused`,
);
if (unsampled.length > 0) console.error(`expect: no accepted sample for ${unsampled.join(", ")}`);

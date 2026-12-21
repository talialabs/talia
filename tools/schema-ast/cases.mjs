// Records what upstream's decoder and encoder answer for generated inputs, for
// `crates/talia-schema/tests/it`. Run through `regenerate.sh`.
//
// One line a schema: `{"s":name,"c":[decodes],"x":[encodes]}`. A decode is
// `{"i":input}` when upstream gives the input back, `{"i":input,"o":output}` or
// `{"i":input,"e":text}`. An encode has the decoded value in talia's plain form
// as `v`, and `o` or `e`.
import * as fs from "node:fs";
import * as path from "node:path";

import { captures } from "./lib/closures.mjs";
import { makeLiteral } from "./lib/describe.mjs";
import { getters, predicates, sourceHash } from "./lib/functions.mjs";
import { predicateInputs, transformInputs } from "./lib/inputs.mjs";
import { loadUpstream } from "./lib/upstream.mjs";

const upstreamDir = process.env.TALIA_UPSTREAM;
if (!upstreamDir) throw new Error("schema-ast: set TALIA_UPSTREAM (. scripts/upstream-env.sh)");
const crate = path.join(import.meta.dirname, "../../crates/talia-schema");
const out = process.argv[2] ?? path.join(crate, "tests/data/cases.jsonl");
/** The descriptions tell which names share a schema. */
const described = JSON.parse(fs.readFileSync(path.join(crate, "data/schemas.json"), "utf8"));

const up = await loadUpstream(upstreamDir);
const { Schema, SchemaIssue, SchemaParser, Cause, Option, DateTime, Duration, Redacted } = up;
const { UnknownUnionMember } = up.contracts;

// A generator seeded by the schema's name, so that a new schema upstream does
// not move the others' cases.
function seeded(text) {
  let state = 2166136261;
  for (const c of text) state = Math.imul(state ^ c.codePointAt(0), 16777619);
  const next = () => {
    state = (state + 0x6d2b79f5) | 0;
    let t = Math.imul(state ^ (state >>> 15), 1 | state);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
  const int = (n) => Math.floor(next() * n);
  return { next, int, pick: (list) => list[int(list.length)], chance: (p) => next() < p };
}

const uuid = "550e8400-e29b-41d4-a716-446655440000";
const strings = [
  "a", "abc", "thread-1", " padded ", "", "   ", "\u00a0x\u00a0", "x".repeat(49), "x".repeat(65),
  "y".repeat(129), "z".repeat(257), "w".repeat(600), "https://example.com/path",
  "http://localhost:3000", "https://user:pw@example.com/?q=1#f", "wss://a.example", "file:///x",
  "HTTPS://Example.com", "https://", "/home/user/project", "src/index.ts", "feature/branch-1",
  "2026-01-02T03:04:05.000Z", "2026-01-02T03:04:05+02:00", "2026-01-02T03:04:05", "2026-01-02",
  "Fri, 02 Jan 2026 03:04:05 GMT", "2026-13-45", "2026-02-30T00:00:00Z", uuid, uuid.toUpperCase(),
  "a@b.co", "0", "1", "42", "-3.5", "1e3", "0x1F", "NaN", "Infinity", "-Infinity", "true", "null",
  "{}", "[1]", '{"a":1}', "{{body.id}}", "{{ request }}", "#aabbcc", "--my-flag", "MY_VAR",
  "camelCase1", "script.build.run", "script..run", "local", "gpt-5", "claude", "codex", "ssh",
  "YWJj", "YWJjZA==", "abc=", "\u00e9", "e\u0301", "\ud83d\ude00\ud83d\ude00", "multi\nline",
  "tab\there", "trailing\\ ", "ctrl+k", "Enter", "id_1", "sha256:abc", "image/png",
  "application/pdf", "en-US", "America/New_York", "project:one", "worktree",
  "{{headers.x-id}}-{{query.a.b}}", "{{body}} {{nope}}", "{{body..a}}", "{{{body.a}}}", "{{ }}",
  "http://a.example/path", "http://a.example/?q=1", "http://a.example/#f", "https://a.example",
  "2026-01-02T03:04Z", "2026-01-02T24:00Z", "2026-01-02T03:04:60Z", "2026-02-29T00:00+01:00",
  "2028-02-29T23:59:59.123456-11:30", "  https://x.example  ", "https:///x", "__proto__", "t3-code",
  "chatgpt", "openai", "eas", "simlock", "ios", "android", "rename", "regenerate_title", "abort",
  "t3-code-direct", "flat-text", "tree", "fill", "freeform", "preset", "cpu", "auto", "SparseServerSettings",
  "turn-item.updated", "~/x", "a\u200bb", "line\u2028break", "\ufeffbom",
];
const numbers = [0, 1, 2, 3, 5, 10, 42, 100, 1000, 5000, 65535, 1000000, 20000000, 90000000, -1, -10, 0.5, 1.5, 99.9, 1e21, 2 ** 53];
const scalars = [null, true, false, 0, 1, -1, 1.5, "", "   ", "zzz", "a b", 1e21];
const oddities = [...scalars, [], {}, [null], { a: 1 }, ["a"], { _tag: "Nope" }];

const randomJson = (rng, depth = 0) => {
  if (depth > 2 || rng.chance(0.5)) return rng.pick([null, true, 1, 2.5, "a", "text"]);
  if (rng.chance(0.5)) return [randomJson(rng, depth + 1)];
  return { b: randomJson(rng, depth + 1), a: randomJson(rng, depth + 1), 2: 1 };
};

const pools = new Map();
/** The pool's values the node itself accepts. */
function accepted(ast, pool) {
  let found = pools.get(ast);
  if (found === undefined) {
    const decode = SchemaParser.decodeUnknownExit(Schema.make(ast));
    found = pool.filter((value) => decode(value)._tag === "Success");
    pools.set(ast, found);
  }
  return found;
}

/** A wire side that takes anything, so says nothing about what to send. */
const opaque = (ast) => {
  if (ast.encoding !== undefined) return false;
  if (ast._tag === "Unknown") return true;
  if (ast._tag === "Declaration") {
    return ast.annotations?.["~constructor"] === undefined && ast.annotations?.representation === undefined;
  }
  // A bag of anything, as the MCP tools take their arguments.
  return (
    ast._tag === "Objects" &&
    ast.propertySignatures.length === 0 &&
    ast.indexSignatures.length > 0 &&
    ast.indexSignatures.every((index) => index.type._tag === "Unknown")
  );
};

// `toward`, when given, holds every node the steered one can be reached from:
// the generator takes the way through them, and often breaks the value of
// `toward.target` itself.
function generate(ast, rng, depth, toward) {
  if (toward !== undefined && ast === toward.target) {
    const inside = new Set(toward);
    if (ast._tag === "String" && rng.chance(0.5)) return rng.pick(strings);
    if (ast._tag === "Number" && rng.chance(0.5)) return rng.pick(numbers);
    const value = generate(ast, rng, depth, inside);
    return value !== undefined && rng.chance(0.5) ? mutate(value, rng) : value;
  }
  const go = (child, deeper = depth + 1) => generate(child, rng, deeper, toward);
  const wanted = (child) => toward !== undefined && toward.has(child);
  if (ast.encoding !== undefined) {
    const to = ast.encoding[ast.encoding.length - 1].to;
    // For the opt-in wire forms, build from the decoded side.
    if (!(opaque(to) && (ast._tag === "Objects" || ast._tag === "Union"))) return go(to, depth);
  }
  switch (ast._tag) {
    case "String":
    case "Number": {
      const pool = ast._tag === "String" ? strings : numbers;
      const good = accepted(ast, pool);
      // The short ones mostly, to keep the recording small.
      const short = good.filter((value) => String(value).length < 40);
      if (short.length > 0 && rng.chance(0.9)) return rng.pick(short);
      return rng.pick(good.length > 0 ? good : pool);
    }
    case "Boolean":
      return rng.chance(0.5);
    case "Null":
      return null;
    case "Undefined":
      return undefined;
    case "Void":
      return rng.pick([null, 1, {}]);
    case "Literal":
      return ast.literal;
    case "Never":
      return 1;
    case "Unknown":
    case "Any":
      return randomJson(rng);
    case "Objects": {
      if (ast.propertySignatures.length === 0 && ast.indexSignatures.length === 0) return randomJson(rng);
      const object = {};
      for (const property of ast.propertySignatures) {
        const optional = property.type.context?.isOptional;
        if (optional && !wanted(property.type) && rng.chance(depth > 2 ? 0.85 : 0.45)) continue;
        const value = go(property.type);
        if (value !== undefined) object[property.name] = value;
      }
      for (const index of ast.indexSignatures) {
        // Beside named properties, more keys are mostly arguments a tool refuses.
        if (ast.propertySignatures.length > 0 && !wanted(index.type) && rng.chance(0.85)) continue;
        const count = wanted(index.type) ? 1 + rng.int(2) : depth > 3 ? 0 : rng.int(3);
        for (let i = 0; i < count; i++) {
          const key = go(up.SchemaAST.toEncoded(index.parameter));
          if (typeof key === "string") object[key] = go(index.type);
        }
      }
      return object;
    }
    case "Arrays": {
      const items = ast.elements.map((element) => go(element) ?? null);
      for (const element of ast.rest) {
        const count = wanted(element) ? rng.pick([1, 1, 2, 3]) : depth > 3 ? 0 : rng.pick([0, 1, 1, 2, 3]);
        for (let i = 0; i < count; i++) items.push(go(element) ?? null);
      }
      return items;
    }
    case "Union": {
      if (ast.types.length === 0) return 1;
      const through = ast.types.filter(wanted);
      if (through.length > 0 && rng.chance(0.9)) return go(rng.pick(through));
      const leaves = ast.types.filter((type) => ["Null", "Literal", "String", "Number", "Boolean"].includes(type._tag));
      return go(rng.pick(depth > 4 && leaves.length > 0 ? leaves : ast.types));
    }
    case "Suspend":
      return depth > 5 && !wanted(ast.thunk()) ? rng.pick([null, "a"]) : go(ast.thunk());
    case "TemplateLiteral":
      return ast.encodedParts.map((part) => (part._tag === "Literal" ? String(part.literal) : go(part))).join("");
    default:
      return randomJson(rng);
  }
}

/** Every value inside, with the object that holds it. */
function places(value, holder, key, found) {
  if (holder !== undefined) found.push([holder, key]);
  if (value !== null && typeof value === "object") {
    for (const name of Object.keys(value)) places(value[name], value, Array.isArray(value) ? Number(name) : name, found);
  }
  return found;
}

/** Breaks one thing, or two. */
function mutate(value, rng) {
  const copy = structuredClone(value);
  const times = rng.chance(0.25) ? 2 : 1;
  for (let n = 0; n < times; n++) {
    const found = places(copy, undefined, undefined, []);
    const objects = [copy, ...found.map(([holder, key]) => holder[key])].filter((v) => v !== null && typeof v === "object");
    if (found.length === 0) {
      if (objects.length === 0) return rng.pick(oddities);
      const target = rng.pick(objects);
      if (Array.isArray(target)) target.push(rng.pick(oddities));
      else target[rng.pick(["extra", "_tag", "type", "id"])] = rng.pick(oddities);
      continue;
    }
    const [holder, key] = rng.pick(found);
    const current = holder[key];
    switch (rng.int(7)) {
      case 0:
        if (Array.isArray(holder)) holder.splice(key, 1);
        else delete holder[key];
        break;
      case 1:
        holder[key] = structuredClone(rng.pick(oddities));
        break;
      case 2:
        if (typeof current === "string") holder[key] = rng.pick([` ${current} `, `${current}!`, current.toUpperCase(), rng.pick(strings)]);
        else if (typeof current === "number") holder[key] = rng.pick([-current - 1, current + 0.5, rng.pick(numbers), String(current)]);
        else holder[key] = structuredClone(rng.pick(oddities));
        break;
      case 3: {
        const target = rng.pick(objects);
        if (Array.isArray(target)) {
          // Once in a while enough copies to pass a length limit.
          if (target.length > 0 && rng.chance(0.15)) target.push(...Array(12).fill(structuredClone(rng.pick(target))));
          else if (target.length > 0) target.push(structuredClone(rng.pick(target)));
          else target.push(rng.pick(scalars));
        } else target[rng.pick(["extra", "extraKey", "3", "constructor", ""])] = rng.pick(scalars);
        break;
      }
      case 4:
        if (!Array.isArray(holder)) {
          delete holder[key];
          holder[`${key}x`] = current;
        } else holder[key] = null;
        break;
      case 5:
        if (typeof current === "string") holder[key] = rng.pick(["nope", "", strings[rng.int(strings.length)]]);
        else holder[key] = null;
        break;
      default:
        if (Array.isArray(current)) holder[key] = [...current, null];
        else if (current !== null && typeof current === "object") holder[key] = rng.pick([[current], Object.values(current)[0] ?? 1]);
        else holder[key] = [current];
    }
  }
  return copy;
}

/** A decoded value as talia writes it. */
function plain(value) {
  if (value === null || typeof value !== "object") {
    // A non-finite number stays as it is on the wire.
    return typeof value === "number" && !Number.isFinite(value) ? String(value) : value;
  }
  if (Array.isArray(value)) return Array.from(value, (item) => plain(item) ?? null);
  if (Option.isOption(value)) return Option.isSome(value) ? { _tag: "Some", value: plain(value.value) } : { _tag: "None" };
  if (DateTime.isDateTime(value)) return DateTime.formatIso(value);
  if (Duration.isDuration(value)) return plain(Duration.toMillis(value));
  if (Redacted.isRedacted(value)) return plain(Redacted.value(value));
  if (value instanceof Uint8Array) return Buffer.from(value).toString("base64");
  if (value instanceof UnknownUnionMember) return { [value.tag]: value.value };
  // A schema's error class is written as its fields, which its `toJSON` does
  // only when it is tagged.
  if (value instanceof Error && value.constructor !== Error) {
    return plain(typeof value._tag === "string" ? { ...value.toJSON() } : { ...value });
  }
  if (value instanceof Error) {
    const error = { name: value.name, message: value.message };
    if (value.cause !== undefined) error.cause = plain(value.cause);
    return error;
  }
  // `fromEntries` keeps a key called `__proto__`.
  const keys = Object.keys(value).filter((key) => value[key] !== undefined);
  return Object.fromEntries(keys.map((key) => [key, plain(value[key])]));
}

const format = SchemaIssue.makeFormatterDefault();
const flagged = new Map();
/**
 * Deletes the properties that hold `undefined`, which talia's plain form cannot
 * tell from absent ones.
 */
function dropUndefined(value) {
  if (value === null || typeof value !== "object" || ArrayBuffer.isView(value)) return value;
  if (Option.isOption(value)) {
    if (Option.isSome(value)) dropUndefined(value.value);
    return value;
  }
  for (const key of Object.keys(value)) {
    if (value[key] === undefined && !Array.isArray(value)) delete value[key];
    else dropUndefined(value[key]);
  }
  return value;
}

/** `[true, value]`, `[false, text]`, or `undefined` for a defect. */
function outcome(exit) {
  if (exit._tag === "Success") return [true, exit.value];
  const issue = Cause.squash(exit.cause);
  return SchemaIssue.isIssue(issue) ? [false, format(issue)] : undefined;
}

const counts = { decode: 0, encode: 0, defects: 0, long: 0 };
const transcripts = new Map();

/** What has been recorded for a root, and how to record more. */
function transcript(root) {
  let found = transcripts.get(root.name);
  if (found !== undefined) return found;
  const schema = Schema.make(root.ast);
  const decode = SchemaParser.decodeUnknownExit(schema, root.options);
  const encode = SchemaParser.encodeUnknownExit(schema, root.options);
  const inputs = new Set();
  const decodes = [];
  const encodes = [];
  const encoded = new Set();
  const usual = root.name.startsWith("mcp:") ? 2500 : 1200;

  /** Records an encode of a decoded value; the wire value when there is one. */
  const recordEncode = (value) => {
    const given = JSON.stringify(plain(value) ?? null);
    if (encoded.has(given)) return;
    encoded.add(given);
    const back = outcome(encode(value, root.options));
    if (back === undefined) return void counts.defects++;
    const wire = back[0] ? JSON.parse(JSON.stringify(back[1] ?? null)) : undefined;
    const line = back[0] ? { v: JSON.parse(given), o: wire } : { v: JSON.parse(given), e: back[1] };
    if (JSON.stringify(line).length > found.limit) return void counts.long++;
    encodes.push(line);
    return wire;
  };

  /** Records a decode; the decoded value when there is one. */
  const record = (value) => {
    if (value === undefined) return;
    const text = JSON.stringify(value);
    if (inputs.has(text)) return;
    inputs.add(text);
    // What a JSON parser would hand over.
    const input = JSON.parse(text);
    const result = outcome(decode(input, root.options));
    if (result === undefined) return void counts.defects++;
    const [ok, answer] = result;
    const entry = { i: JSON.parse(text) };
    if (!ok) entry.e = answer;
    else {
      const written = JSON.stringify(plain(answer) ?? null);
      if (written !== text) entry.o = JSON.parse(written);
    }
    if (JSON.stringify(entry).length > found.limit) return void counts.long++;
    decodes.push(entry);
    return ok ? { answer } : undefined;
  };

  found = { record, recordEncode, decodes, encodes, limit: usual, usual };
  transcripts.set(root.name, found);
  return found;
}

// How many valid values to make for a schema, and how many ways to break each.
const budget = (name, position) => {
  if (name.startsWith("mcp:")) return [3, 4];
  if (name.startsWith("http:")) return [3, 3];
  if (name.startsWith("rpc:") && name.endsWith(":payload")) return [3, 4];
  if (name.startsWith("rpc:")) return [2, 1];
  return position % 11 === 0 ? [2, 2] : [0, 0];
};

const seen = new Set();
// What the server decodes comes first: it keeps its budget when a contract
// export shares the schema.
const rank = ({ name }) =>
  name.startsWith("mcp:") || name.startsWith("http:") || name.endsWith(":payload") ? 0 : name.includes(":") ? 1 : 2;
const roots = [...up.roots].sort((a, b) => rank(a) - rank(b) || (a.name < b.name ? -1 : 1));
let contracts = 0;
for (const root of roots) {
  const ids = described.roots[root.name];
  if (ids === undefined) throw new Error(`schema-ast: ${root.name} is not described; run export.mjs`);
  const same = `${ids[0]} ${JSON.stringify(ids[2])}`;
  if (seen.has(same)) continue;
  seen.add(same);
  const position = root.name.includes(":") ? 0 : contracts++;
  const [valid, broken] = budget(root.name, position);
  if (valid === 0) continue;

  const rng = seeded(root.name);
  const { record, recordEncode, encodes } = transcript(root);
  // The server encodes what its handlers answer.
  const encoding = /^rpc:.*:(success|error)$|^[A-Z]/.test(root.name);
  const both = (value) => {
    const decoded = record(value);
    if (decoded !== undefined && encoding && encodes.length < 4) recordEncode(dropUndefined(decoded.answer));
  };

  if (root.name.startsWith("rpc:") && root.name.endsWith(":payload")) [null, "", 0, [], {}].forEach(both);
  else if (root.name.includes(":")) [null, {}].forEach(both);
  for (let i = 0; i < valid; i++) {
    const value = generate(root.ast, rng, 0);
    both(value);
    for (let j = 0; j < broken; j++) both(mutate(value === undefined ? null : value, rng));
  }
}

await steered();
handmade();

const lines = [];
for (const name of [...transcripts.keys()].sort()) {
  const { decodes, encodes } = transcripts.get(name);
  if (decodes.length === 0 && encodes.length === 0) continue;
  counts.decode += decodes.length;
  counts.encode += encodes.length;
  lines.push(JSON.stringify({ s: name, c: decodes, x: encodes.length > 0 ? encodes : undefined }));
}

fs.mkdirSync(path.dirname(out), { recursive: true });
const text = `${lines.join("\n")}\n`;
fs.writeFileSync(out, text);
console.log(`${lines.length} schemas, ${counts.decode} decodes, ${counts.encode} encodes, ${Buffer.byteLength(text)} bytes`);
console.log(`left out: ${counts.defects} defects, ${counts.long} long cases`);
await functions();
process.exit(0);

/**
 * Every hand-written predicate and transformation run on its own, on inputs
 * chosen for it: `crates/talia-schema/src/recorded.rs` reads these.
 */
async function functions() {
  const literal = makeLiteral(up);
  const context = { up, literal, visit: () => undefined, pin: () => {} };
  const reachable = new Set(roots.map((root) => root.ast));
  for (const ast of reachable) {
    for (const link of ast.encoding ?? []) reachable.add(link.to);
    for (const property of ast.propertySignatures ?? []) reachable.add(property.type);
    for (const index of ast.indexSignatures ?? []) reachable.add(index.type);
    for (const child of [...(ast.elements ?? []), ...(ast.rest ?? []), ...(ast.types ?? [])]) reachable.add(child);
    if (ast._tag === "Suspend") reachable.add(ast.thunk());
  }

  const lines = new Map();
  const unused = new Set([...Object.keys(predicateInputs), ...Object.keys(transformInputs)]);
  const add = (kind, spec, inputs, run) => {
    const key = `${kind} ${JSON.stringify(spec)}`;
    if (lines.has(key)) return;
    const found = [];
    for (const input of typeof inputs === "function" ? inputs(spec, up) : inputs) {
      let result;
      try {
        result = run(input);
      } catch {
        // Not an input the schema before it lets through.
        continue;
      }
      if (result !== undefined) found.push([literal(input), result]);
    }
    unused.delete(spec.f);
    lines.set(key, JSON.stringify({ [kind]: spec, c: found }));
  };

  const addCheck = async (check, ast) => {
    if (check._tag === "FilterGroup") {
      for (const inner of check.checks) await addCheck(inner, ast);
      return;
    }
    if (check.annotations?.representation?.id !== undefined) return;
    const { filter } = await captures(check.run, ["filter"]);
    const spec = await predicates[sourceHash(filter)](filter, context);
    const inputs = predicateInputs[spec.f];
    if (inputs === undefined) return;
    add("check", spec, inputs, (input) => {
      const answer = filter(input, ast, {});
      if (answer === undefined || answer === true) return true;
      return answer === false || typeof answer === "string" ? answer : undefined;
    });
  };

  const addTransform = async (transformation, getter) => {
    if (transformation._tag === "Middleware" || getter.transform === undefined) return;
    const spec = await getters[sourceHash(getter.transform)](getter.transform, context);
    // The ones that decode with another schema are only run through it.
    if (spec === null || "s" in spec || "at" in spec) return;
    const inputs = transformInputs[spec.f];
    if (inputs === undefined) return;
    const optional = getter._tag.startsWith("TransformOptional");
    add("transform", spec, inputs, (input) => {
      let answer = getter.transform(optional ? Option.some(input) : input, {});
      if (getter._tag.endsWith("Effect")) {
        const exit = up.Effect.runSyncExit(answer);
        if (exit._tag !== "Success") {
          const issue = Cause.squash(exit.cause);
          return SchemaIssue.isIssue(issue) ? { e: format(issue) } : undefined;
        }
        answer = exit.value;
      }
      if (optional) {
        if (Option.isNone(answer)) return { none: true };
        answer = answer.value;
      }
      return { v: plain(answer) ?? null };
    });
  };

  for (const ast of reachable) {
    for (const check of [...(ast.checks ?? []), ...(ast.encodingChecks ?? [])]) await addCheck(check, ast);
    for (const link of ast.encoding ?? []) {
      await addTransform(link.transformation, link.transformation.decode);
      await addTransform(link.transformation, link.transformation.encode);
    }
  }

  const file = path.join(path.dirname(out), "functions.jsonl");
  const written = `${[...lines.keys()].sort().map((key) => lines.get(key)).join("\n")}\n`;
  fs.writeFileSync(file, written);
  console.log(`${lines.size} functions, ${Buffer.byteLength(written)} bytes`);
  if (unused.size > 0) console.log(`inputs never used: ${[...unused].join(" ")}`);
}

/**
 * Random values seldom reach a hand-written predicate or transformation deep in
 * a schema, so for each one, find the smallest schema holding it and generate
 * values that go there.
 */
async function steered() {
  const children = (ast) => {
    const found = [];
    for (const link of ast.encoding ?? []) found.push(link.to);
    if (ast._tag === "Objects") {
      for (const property of ast.propertySignatures) found.push(property.type);
      for (const index of ast.indexSignatures) found.push(index.type);
    }
    if (ast._tag === "Arrays") found.push(...ast.elements, ...ast.rest);
    if (ast._tag === "Union") found.push(...ast.types);
    if (ast._tag === "Suspend") found.push(ast.thunk());
    return found;
  };
  const sourceOf = new Map();
  const custom = async (check) => {
    if (check._tag === "FilterGroup") return (await Promise.all(check.checks.map(custom))).flat();
    if (check.annotations?.representation?.id !== undefined) return [];
    let source = sourceOf.get(check.run);
    if (source === undefined) {
      const { filter } = await captures(check.run, ["filter"]);
      sourceOf.set(check.run, (source = `check ${filter} ${check.annotations?.expected ?? ""}`));
    }
    return [source];
  };
  /** The hand-written functions a node runs. */
  const features = async (ast) => {
    const found = [];
    for (const check of [...(ast.checks ?? []), ...(ast.encodingChecks ?? [])]) found.push(...(await custom(check)));
    for (const link of ast.encoding ?? []) {
      if (link.transformation._tag === "Middleware") {
        found.push(`middleware ${link.transformation.decode}`);
        continue;
      }
      for (const getter of [link.transformation.decode, link.transformation.encode]) {
        if (getter?.transform !== undefined) found.push(`transform ${getter.transform}`);
      }
    }
    return found;
  };

  // For each function, the nodes running it and the smallest roots holding one.
  const holders = new Map();
  const reachable = (from) => {
    const nodes = new Set([from]);
    for (const ast of nodes) for (const child of children(ast)) nodes.add(child);
    return nodes;
  };
  const featuresOf = new Map();
  for (const root of roots) {
    const nodes = reachable(root.ast);
    for (const ast of nodes) {
      let found = featuresOf.get(ast);
      if (found === undefined) featuresOf.set(ast, (found = await features(ast)));
      for (const feature of found) {
        let list = holders.get(feature);
        if (list === undefined) holders.set(feature, (list = []));
        list.push({ root, node: ast, size: nodes.size, server: root.name.includes(":") ? 0 : 1 });
      }
    }
  }

  for (const [feature, list] of [...holders].sort(([a], [b]) => (a < b ? -1 : 1))) {
    list.sort((a, b) => a.size - b.size || a.server - b.server || (a.root.name < b.root.name ? -1 : 1));
    // The smallest holder, and the smallest the server itself decodes.
    const chosen = new Set([list[0], list.find((held) => held.server === 0)]);
    for (const held of chosen) {
      if (held === undefined) continue;
      const { root, node } = held;
      // A few large cases for a function only large values reach.
      const attempt = (limit, most, tries) => {
      const nodes = reachable(root.ast);
      const parents = new Map();
      for (const ast of nodes) {
        for (const child of children(ast)) {
          if (!parents.has(child)) parents.set(child, []);
          parents.get(child).push(ast);
        }
      }
      const toward = new Set([node]);
      for (const ast of toward) for (const parent of parents.get(ast) ?? []) toward.add(parent);
      toward.target = node;

      const rng = seeded(`${feature} ${root.name}`);
      const found = transcript(root);
      const { record, recordEncode, decodes, encodes } = found;
      found.limit = limit ?? found.usual;
      const isTransform = feature.startsWith("transform ");
      const before = [decodes.length, encodes.length];
      const room = () => decodes.length - before[0] < most && encodes.length - before[1] < 10;
      const both = (value) => {
        const decoded = record(value);
        if (decoded === undefined) return;
        const answer = dropUndefined(decoded.answer);
        if (isTransform) recordEncode(answer);
        // The opt-ins of the compact wire forms: what they encode to is
        // decoded in turn, whole and broken.
        if (answer === null || typeof answer !== "object" || Array.isArray(answer)) return;
        for (const flags of [{ compactShell: true }, { idTable: true }, { compactShell: true, idTable: true }, { sparseWire: true }]) {
          if (!Object.keys(flags).every((flag) => wireFlags(root).has(flag))) continue;
          const wire = recordEncode(Object.assign(Object.create(Object.getPrototypeOf(answer)), answer, flags));
          if (wire === undefined) continue;
          record(wire);
          record(mutate(wire, rng));
        }
      };
      for (let i = 0; i < tries && room(); i++) {
        const value = generate(root.ast, rng, 0, toward);
        both(value);
        if (i % 2 === 0 && value !== undefined) record(mutate(value, rng));
      }
      found.limit = found.usual;
      // How many values upstream took.
      return [...decodes.slice(before[0]), ...encodes.slice(before[1])].filter((entry) => entry.e === undefined).length;
      };
      if (attempt(undefined, 14, 30) < 3) attempt(16000, 6, 30);
    }
  }

  function wireFlags(root) {
    let flags = flagged.get(root.name);
    if (flags === undefined) {
      flags = new Set();
      for (const ast of reachable(root.ast)) {
        if (ast._tag !== "Objects") continue;
        for (const property of ast.propertySignatures) {
          if (["compactShell", "idTable", "sparseWire"].includes(property.name)) flags.add(property.name);
        }
      }
      flagged.set(root.name, flags);
    }
    return flags;
  }
}

/**
 * Written by hand where random values do not get: the settings documents, whose
 * older forms upstream still reads, and a rule between two fields. Upstream
 * answers these too.
 */
function handmade() {
  const settings = [
    {},
    { sourceControlWritingStyle: "be brief" },
    { sourceControlWritingStyle: { customInstructions: "" } },
    { sourceControlWritingStyle: { mode: "custom", customInstructions: "x", followChangeRequestTemplates: false } },
    { hiddenThreadTags: ["a", 1, null, " b ", "a"] },
    { environmentIcon: { kind: "nope" }, worktreeSubmodules: "nope", defaultThreadEnvMode: "nope" },
    { environmentIcon: null, worktreeSubmodules: null, defaultThreadEnvMode: null },
    { environmentIcon: { kind: "lucide", name: "star", color: "red" }, worktreeSubmodules: true, defaultThreadEnvMode: "worktree" },
    { enableAgentBrowserAccess: false, projectAgentBrowserAccessOverrides: { p1: true }, projectAutoPullOverrides: { p2: false } },
    { projectSettingsOverrides: { p1: { defaultAutoPull: true, enableAgentBrowserAccess: false, defaultProjectScripts: [] } } },
    { providerHealthRefreshInterval: "Infinity", automaticGitFetchInterval: 5000 },
    { providerInstances: { codex: { driver: "codex", environment: [{ name: "A", value: "b", sensitive: false }] } } },
    { deviceHosts: [{ id: "a", kind: "ssh", label: "A", destination: "u@h" }], easDeviceHosts: [], sparseWire: true },
    { speechModelUnloadTimeout: "never", disabledSkills: { codex: ["a", " a "] } },
  ];
  const documents = {
    ServerSettings: settings,
    ServerSettingsUpdateResult: [
      ...settings,
      { _tag: "SparseServerSettings", settings: {} },
      { _tag: "SparseServerSettings", settings: { sparseWire: true, enableAgentBrowserAccess: false } },
      {
        _tag: "SparseServerSettings",
        settings: { projectSettingsOverrides: { p1: { defaultAutoPull: true } }, providerHealthRefreshInterval: 60000 },
      },
      { _tag: "SparseServerSettings", settings: 1 },
    ],
    ClientSettingsSchema: [
      {},
      { confirmQuit: true },
      { confirmQuit: false },
      { confirmQuit: "hold" },
      { readAloud: { provider: "chatgpt" } },
      { readAloud: { provider: "openai" } },
      { readAloud: { provider: "nope" } },
    ],
    "mcp:request_secret:parameters": [
      { label: "a", reason: "b", fields: [{ name: "a", label: "A" }, { name: "b", label: "B" }] },
      { label: "a", reason: "b", fields: [{ name: "a", label: "A" }, { name: "a", label: "B" }] },
    ],
  };
  for (const [name, inputs] of Object.entries(documents)) {
    const root = roots.find((candidate) => candidate.name === name);
    if (root === undefined) throw new Error(`schema-ast: there is no schema ${name} to write cases for`);
    const rng = seeded(`by hand ${name}`);
    const found = transcript(root);
    found.limit = 40000;
    const encodes = found.encodes.length;
    for (const input of inputs) {
      const decoded = found.record(input);
      if (decoded === undefined) continue;
      const answer = dropUndefined(decoded.answer);
      if (found.encodes.length - encodes < 3) {
        found.recordEncode(answer);
        if (input.sparseWire || input.settings?.sparseWire) found.recordEncode(Object.assign(answer, { sparseWire: true }));
      }
      found.record(mutate(input, rng));
    }
    found.limit = found.usual;
  }
}

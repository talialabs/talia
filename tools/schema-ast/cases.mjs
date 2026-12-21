// Records what upstream's decoder and encoder answer for generated inputs, for
// `crates/talia-schema/tests/it`. Run through `regenerate.sh`.
//
// One line a schema: `{"s":name,"c":[decodes],"x":[encodes]}`. A decode is
// `{"i":input}` when upstream gives the input back, `{"i":input,"o":output}` or
// `{"i":input,"e":text}`. An encode has the decoded value in talia's plain form
// as `v`, and `o` or `e`.
import * as fs from "node:fs";
import * as path from "node:path";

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
];
const numbers = [0, 1, 2, 3, 5, 10, 42, 100, 1000, 5000, 65535, 1000000, -1, -10, 0.5, 1.5, 99.9, 1e21, 2 ** 53];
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

function generate(ast, rng, depth) {
  if (ast.encoding !== undefined) return generate(ast.encoding[ast.encoding.length - 1].to, rng, depth);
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
        if (optional && rng.chance(depth > 2 ? 0.85 : 0.45)) continue;
        const value = generate(property.type, rng, depth + 1);
        if (value !== undefined) object[property.name] = value;
      }
      for (const index of ast.indexSignatures) {
        const count = depth > 3 ? 0 : rng.int(3);
        for (let i = 0; i < count; i++) {
          const key = generate(up.SchemaAST.toEncoded(index.parameter), rng, depth + 1);
          if (typeof key === "string") object[key] = generate(index.type, rng, depth + 1);
        }
      }
      return object;
    }
    case "Arrays": {
      const items = ast.elements.map((element) => generate(element, rng, depth + 1) ?? null);
      for (const element of ast.rest) {
        const count = depth > 3 ? 0 : rng.pick([0, 1, 1, 2, 3]);
        for (let i = 0; i < count; i++) items.push(generate(element, rng, depth + 1) ?? null);
      }
      return items;
    }
    case "Union": {
      if (ast.types.length === 0) return 1;
      const leaves = ast.types.filter((type) => ["Null", "Literal", "String", "Number", "Boolean"].includes(type._tag));
      return generate(rng.pick(depth > 4 && leaves.length > 0 ? leaves : ast.types), rng, depth + 1);
    }
    case "Suspend":
      return depth > 5 ? rng.pick([null, "a"]) : generate(ast.thunk(), rng, depth + 1);
    case "TemplateLiteral":
      return ast.encodedParts.map((part) => (part._tag === "Literal" ? String(part.literal) : generate(part, rng, depth + 1))).join("");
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
          if (target.length > 0) target.push(structuredClone(rng.pick(target)));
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
  const object = {};
  for (const key of Object.keys(value)) {
    if (value[key] !== undefined) object[key] = plain(value[key]);
  }
  return object;
}

const format = SchemaIssue.makeFormatterDefault();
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

// How many valid values to make for a schema, and how many ways to break each.
const budget = (name, position) => {
  if (name.startsWith("mcp:")) return [6, 5];
  if (name.startsWith("http:")) return [4, 4];
  if (name.startsWith("rpc:") && name.endsWith(":payload")) return [4, 5];
  if (name.startsWith("rpc:")) return [2, 2];
  return position % 4 === 0 ? [2, 2] : [0, 0];
};

const seen = new Set();
const lines = [];
const counts = { decode: 0, encode: 0, defects: 0, long: 0 };
const roots = [...up.roots].sort((a, b) => (a.name < b.name ? -1 : 1));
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
  const schema = Schema.make(root.ast);
  const decode = SchemaParser.decodeUnknownExit(schema, root.options);
  const encode = SchemaParser.encodeUnknownExit(schema, root.options);
  const inputs = new Set();
  const decodes = [];
  const encodes = [];
  const encoded = new Set();
  const limit = root.name.startsWith("mcp:") ? 2500 : 1200;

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
    if (JSON.stringify(entry).length > limit) return void counts.long++;
    decodes.push(entry);

    // The server encodes what its handlers answer.
    if (!ok || encodes.length >= 4 || !/^rpc:.*:(success|error)$|^[A-Z]/.test(root.name)) return;
    const given = JSON.stringify(plain(answer) ?? null);
    if (encoded.has(given)) return;
    encoded.add(given);
    const back = outcome(encode(dropUndefined(answer), root.options));
    if (back === undefined) return void counts.defects++;
    const line = back[0] ? { v: JSON.parse(given), o: JSON.parse(JSON.stringify(back[1] ?? null)) } : { v: JSON.parse(given), e: back[1] };
    if (JSON.stringify(line).length <= limit) encodes.push(line);
  };

  if (root.name.startsWith("rpc:") && root.name.endsWith(":payload")) [null, "", 0, [], {}].forEach(record);
  else if (root.name.includes(":")) [null, {}].forEach(record);
  for (let i = 0; i < valid; i++) {
    const value = generate(root.ast, rng, 0);
    record(value);
    for (let j = 0; j < broken; j++) record(mutate(value === undefined ? null : value, rng));
  }
  if (decodes.length === 0) continue;
  counts.decode += decodes.length;
  counts.encode += encodes.length;
  lines.push(JSON.stringify({ s: root.name, c: decodes, x: encodes.length > 0 ? encodes : undefined }));
}

fs.mkdirSync(path.dirname(out), { recursive: true });
const text = `${lines.join("\n")}\n`;
fs.writeFileSync(out, text);
console.log(`${lines.length} schemas, ${counts.decode} decodes, ${counts.encode} encodes, ${Buffer.byteLength(text)} bytes`);
console.log(`left out: ${counts.defects} defects, ${counts.long} long cases`);
process.exit(0);

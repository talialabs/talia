// Generates the Rust types of `talia-contracts` from the exported schema.
//
//   node tools/contracts-export/generate.mjs <schema-dir> <core-out-dir> <rpc-out-dir>
//
// It reads `contracts.schema.json`, `rpc.json` and `aliases.json` (written by
// export.mjs) and writes one Rust file per upstream source file, split over two
// crates: the core types (what `roots.json` names as core and everything those
// reach) and the rest, which only RPC methods carry. It needs no upstream
// checkout. Every struct and enum is a `$defs` entry; the exporter has already
// given a name to everything upstream wrote inline.
import * as fs from "node:fs";
import * as path from "node:path";
import { fileURLToPath } from "node:url";

const [schemaArg, coreArg, rpcArg, registryArg] = process.argv.slice(2);
if (schemaArg === undefined || coreArg === undefined || rpcArg === undefined || registryArg === undefined) {
  console.error("usage: generate.mjs <schema-dir> <core-out-dir> <rpc-out-dir> <registry-file>");
  process.exit(2);
}
const schemaDir = path.resolve(schemaArg);
const here = path.dirname(fileURLToPath(import.meta.url));
const roots = JSON.parse(fs.readFileSync(path.join(here, "roots.json"), "utf8"));
const readJson = (file) => JSON.parse(fs.readFileSync(path.join(schemaDir, file), "utf8"));
const defs = readJson("contracts.schema.json").$defs;
// Keys a newer upstream writes, or talia itself, that the pinned one does not have. A decoder of
// the pin drops them; talia writes one only when a client or an agent sent it.
Object.assign(defs, roots.addedDefs);
for (const { key, schema, after } of roots.additions) {
  for (const [name, previous] of Object.entries(after)) {
    const entries = Object.entries(defs[name]?.properties ?? {});
    const at = entries.findIndex(([property]) => property === previous) + 1;
    if (at === 0 || entries.some(([property]) => property === key)) {
      throw new Error(`generate: ${key} cannot be added to ${name} after ${previous}`);
    }
    entries.splice(at, 0, [key, schema]);
    defs[name].properties = Object.fromEntries(entries);
  }
}
const rpc = readJson("rpc.json").methods;
const builtinAliases = readJson("aliases.json").aliases;
const upstreamInfo = readJson("upstream.json");

const report = { jsonFields: [], fallbacks: [], compactWires: [], sequentialUnions: [], boxed: [] };

// --- The two crates -------------------------------------------------------------
const refsOf = (value, out = new Set()) => {
  if (Array.isArray(value)) value.forEach((item) => refsOf(item, out));
  else if (value !== null && typeof value === "object") {
    if (typeof value.$ref === "string") out.add(value.$ref.slice("#/$defs/".length));
    Object.values(value).forEach((item) => refsOf(item, out));
  }
  return out;
};
const reachable = (start) => {
  const seen = new Set();
  const stack = [...start];
  while (stack.length > 0) {
    const name = stack.pop();
    if (seen.has(name) || !(name in defs)) continue;
    seen.add(name);
    stack.push(...refsOf(defs[name]));
  }
  return seen;
};
const coreDefs = reachable([
  ...roots.core,
  ...rpc
    .filter((method) => roots.coreMethodPrefixes.some((prefix) => method.method.startsWith(prefix)))
    .flatMap((method) => [...refsOf([method.payload, method.success, method.error])]),
]);
for (const name of roots.core) if (!(name in defs)) throw new Error(`generate: core root ${name} is not exported`);
const crates = {
  core: { out: path.resolve(coreArg), root: "crate", modules: new Map(), defaults: [], known: [], fromNull: [] },
  rpc: { out: path.resolve(rpcArg), root: "talia_contracts", modules: new Map(), defaults: [], known: [], fromNull: [] },
};
/** The crate being written: set for each definition before its code is made. */
let current = crates.core;
const crateOf = (name) => (coreDefs.has(name) ? crates.core : crates.rpc);

// --- Names --------------------------------------------------------------------
const RUST_KEYWORDS = new Set(
  "as break const continue crate else enum extern false fn for if impl in let loop match mod move mut pub ref return self Self static struct super trait true type unsafe use where while async await dyn abstract become box do final macro override priv typeof unsized virtual yield try gen".split(
    " ",
  ),
);
const words = (text) =>
  String(text)
    .replace(/([a-z0-9])([A-Z])/g, "$1 $2")
    .replace(/([A-Z]+)([A-Z][a-z])/g, "$1 $2")
    .split(/[^A-Za-z0-9]+/)
    .filter((word) => word.length > 0);
const capitalise = (word) => word[0].toUpperCase() + word.slice(1).toLowerCase();
/** PascalCase for names made from values: `thread.create` becomes `ThreadCreate`. */
function pascalFromValue(text) {
  const out = words(text).map(capitalise).join("");
  if (out === "") return "";
  return /^[0-9]/.test(out) ? `N${out}` : out;
}
function snake(text) {
  let out = words(text)
    .map((word) => word.toLowerCase())
    .join("_");
  if (out === "") out = "field";
  if (/^[0-9]/.test(out)) out = `n${out}`;
  return out;
}
const fieldIdent = (name) => (RUST_KEYWORDS.has(name) ? (["self", "Self", "super", "crate"].includes(name) ? `${name}_` : `r#${name}`) : name);

/** Upstream names are already PascalCase, apart from a few constants. */
const rustTypeNames = new Map();
{
  const taken = new Set();
  const all = [
    ...Object.keys(defs),
    ...Object.values(defs).flatMap((def) => def["x-talia-aliases"] ?? []),
    ...Object.keys(builtinAliases),
  ];
  for (const name of all) {
    let rust = /^[A-Z][A-Za-z0-9]*$/.test(name) && !/^[A-Z0-9]+$/.test(name) ? name : words(name).map(capitalise).join("");
    if (/^[0-9]/.test(rust) || rust === "") rust = `T${rust}`;
    while (taken.has(rust) || RUST_KEYWORDS.has(rust)) rust += "_";
    taken.add(rust);
    rustTypeNames.set(name, rust);
  }
}
const rustName = (name) => {
  const rust = rustTypeNames.get(name);
  if (rust === undefined) throw new Error(`generate: no definition named ${name}`);
  return rust;
};
const refName = (schema) => schema.$ref.slice("#/$defs/".length);
const isRef = (schema) => typeof schema.$ref === "string";
const resolve = (schema) => {
  let out = schema;
  for (let guard = 0; isRef(out) && guard < 64; guard++) out = defs[refName(out)];
  return out;
};

// --- Hand-written types the generated code refers to --------------------------------
const HAND_WRITTEN = new Set(["TrimmedString", "TrimmedNonEmptyString", "GitRefName", "NonBlankString", "CliArgsString", "ProviderOptionSelections"]);
function stringType(keywords) {
  const trim = keywords?.trim;
  const nonBlank = keywords?.nonBlank === true;
  if (trim === "unicode") return nonBlank ? "TrimmedNonEmptyString" : "TrimmedString";
  if (trim === "ascii" && nonBlank) return "GitRefName";
  if (trim === "cli" && !nonBlank) return "CliArgsString";
  if (trim === undefined && nonBlank) return "NonBlankString";
  if (trim === undefined) return "String";
  report.fallbacks.push(`string with trim=${trim} nonBlank=${nonBlank} has no hand-written type; used String`);
  return "String";
}

// --- Where upstream's codec does more than the schema says ----------------------
/**
 * Definitions whose decoder rewrites old data first; the value names a function
 * of `talia-contracts/src/legacy.rs`. `drop` lists union members that decoding
 * never yields after the rewrite, and `encode` asks for a hand-written write.
 */
const LEGACY = {
  ModelSelection: { read: "model_selection" },
  // The defaulted copy of ModelSelection in the settings.
  ServerSettingsFullWireTextGenerationModelSelection: { read: "model_selection" },
  SourceControlWritingStyleSettings: { read: "writing_style" },
  Project: { read: "project_icon" },
  OrchestrationProjectShell: { read: "project_icon" },
  ChatFileAttachment: { read: "file_attachment", write: "file" },
  OrchestrationV2NotificationSource: {
    read: "notification_source",
    drop: ["OrchestrationV2NotificationSourceSubagent", "OrchestrationV2NotificationSourceCommand", "OrchestrationV2NotificationSourceVariant8"],
  },
  OrchestrationV2PendingBackgroundTask: { read: "pending_background_task", drop: ["OrchestrationV2PendingBackgroundTaskVariant4"] },
};
/**
 * Unions of a struct and the legacy form its decoder turns into that struct. The
 * struct is all a reader ever holds, so it stands for the union.
 */
const STANDS_FOR = { ServerSettingsFullWireSourceControlWritingStyle: "SourceControlWritingStyleSettings" };
/** Keys upstream's encoder writes although its decoder does not require them. */
const ALWAYS_WRITTEN = { "DeviceServiceState.easHosts": [], "DeviceServiceState.simlockHosts": [] };
for (const [name, rule] of Object.entries(LEGACY)) {
  if (!(name in defs)) throw new Error(`generate: LEGACY names ${name}, which is not exported`);
  if (rule.drop === undefined) continue;
  const members = defs[name].anyOf.filter((member) => !rule.drop.includes(refName(member)));
  if (members.length + rule.drop.length !== defs[name].anyOf.length) throw new Error(`generate: ${name} no longer has the members LEGACY drops`);
  defs[name] = { ...defs[name], anyOf: members };
  for (const dropped of rule.drop) delete defs[dropped];
}
for (const [where, value] of Object.entries(ALWAYS_WRITTEN)) {
  const [name, property] = where.split(".");
  const schema = defs[name]?.properties?.[property];
  if (schema === undefined) throw new Error(`generate: ALWAYS_WRITTEN names ${where}, which is not exported`);
  Object.assign(schema, { default: value, "x-talia-null-as-default": true });
}
for (const [union, struct] of Object.entries(STANDS_FOR)) {
  if (!defs[union]?.anyOf?.some((member) => member.$ref === `#/$defs/${struct}`)) throw new Error(`generate: ${union} is no longer a union with ${struct}`);
  delete defs[union];
  const replace = (node) => {
    if (node === null || typeof node !== "object") return;
    if (node.$ref === `#/$defs/${union}`) node.$ref = `#/$defs/${struct}`;
    for (const value of Object.values(node)) replace(value);
  };
  replace(defs);
}
const legacyPath = (rule) => `crate::legacy::${rule.read}`;
for (const name of Object.keys(LEGACY)) if (!coreDefs.has(name)) coreDefs.add(name);

// --- Literals -----------------------------------------------------------------
const literalNames = new Map();
const literalTaken = new Set();
function literalType(value) {
  const key = JSON.stringify(value);
  let name = literalNames.get(key);
  if (name === undefined) {
    let base;
    if (typeof value === "string") base = pascalFromValue(value) || "Empty";
    else if (typeof value === "boolean") base = value ? "True" : "False";
    else if (typeof value === "number" && Number.isInteger(value)) base = value < 0 ? `Minus${-value}` : `N${value}`;
    else if (typeof value === "number" && Number.isFinite(value)) base = `${value < 0 ? "Minus" : "N"}${String(Math.abs(value)).replace(/[^0-9]+/g, "P")}`;
    else if (value === null) base = "Null";
    else throw new Error(`generate: unsupported literal ${key}`);
    name = base;
    for (let suffix = 2; literalTaken.has(name); suffix++) name = `${base}${suffix}`;
    literalTaken.add(name);
    literalNames.set(key, name);
  }
  return `lit::${name}`;
}

// --- Type expressions -----------------------------------------------------------
const NULL = (schema) => schema.type === "null";

/** Splits a schema into its non-null part and whether null is allowed. */
function splitNull(schema) {
  if (Array.isArray(schema.anyOf)) {
    const rest = schema.anyOf.filter((member) => !NULL(member));
    if (rest.length !== schema.anyOf.length) {
      const { anyOf: _, ...keywords } = schema;
      if (rest.length === 1) return { inner: { ...rest[0], ...carry(keywords) }, nullable: true };
      return { inner: { ...keywords, anyOf: rest }, nullable: true };
    }
  }
  return { inner: schema, nullable: false };
}
/** Keywords that describe the value and so stay with it when a null member is split off. */
const carry = (keywords) =>
  Object.fromEntries(Object.entries(keywords).filter(([key]) => ["x-talia-lenient", "x-talia-effect", "x-talia-forward-compatible"].includes(key)));

/** Whether null is a value of the schema: a nullable union, the null type, or an untyped value. */
function acceptsNull(schema, guard = 0) {
  if (schema["x-talia-option"] !== undefined) return false;
  if (isRef(schema)) return guard < 64 && acceptsNull(defs[refName(schema)], guard + 1);
  if (Array.isArray(schema.anyOf)) return schema.anyOf.some((member) => acceptsNull(member, guard + 1));
  if ("const" in schema) return schema.const === null;
  if (Array.isArray(schema.enum)) return schema.enum.includes(null);
  if (schema.type === undefined) return !("not" in schema);
  return schema.type === "null";
}

/** Whether the schema is a name for `Option<…>`: its definition is a nullable union. */
function namesOption(schema, guard = 0) {
  if (!isRef(schema) || guard >= 64) return false;
  const def = defs[refName(schema)];
  return def["x-talia-option"] === undefined && (splitNull(def).nullable || namesOption(def, guard + 1));
}

function integerType(schema) {
  const minimum = Math.max(schema.minimum ?? -Infinity, schema.exclusiveMinimum ?? -Infinity);
  return minimum >= 0 ? "u64" : "i64";
}

function typeOf(schema, where) {
  if (schema["x-talia-option"] !== undefined) return `EffectOption<${typeOf(schema["x-talia-option"], where)}>`;
  if (isRef(schema)) return rustName(refName(schema));
  const { inner, nullable } = splitNull(schema);
  if (nullable) return `Option<${typeOf(inner, where)}>`;
  if ("const" in schema) return literalType(schema.const);
  if (Array.isArray(schema.anyOf) || Array.isArray(schema.enum)) {
    report.fallbacks.push(`${where}: an inline union the exporter did not name; used serde_json::Value`);
    return "serde_json::Value";
  }
  switch (schema.type) {
    case "string":
      if (schema["x-talia-effect"] === "effect/schema/DateTimeUtc") return "DateTimeUtc";
      return stringType(schema["x-talia-string"]);
    case "integer":
      return integerType(schema);
    case "number":
      return "Number";
    case "boolean":
      return "bool";
    case "null":
      return "()";
    case "array":
      return arrayType(schema, where);
    case "object":
      report.fallbacks.push(`${where}: an inline object the exporter did not name; used serde_json::Value`);
      return "serde_json::Value";
    case undefined:
      if ("not" in schema) {
        report.fallbacks.push(`${where}: never; used serde_json::Value`);
      } else {
        report.jsonFields.push(where);
      }
      return "serde_json::Value";
    default:
      report.fallbacks.push(`${where}: type ${JSON.stringify(schema.type)}; used serde_json::Value`);
      return "serde_json::Value";
  }
}

function arrayType(schema, where) {
  const prefix = schema.prefixItems ?? [];
  if (prefix.length > 0 && schema.items === false) {
    const required = schema.minItems ?? 0;
    if (required === prefix.length) return `(${prefix.map((item, index) => typeOf(item, `${where}[${index}]`)).join(", ")}${prefix.length === 1 ? "," : ""})`;
    report.fallbacks.push(`${where}: a tuple with optional elements; used Vec<serde_json::Value>`);
    return "Vec<serde_json::Value>";
  }
  if (prefix.length > 0) {
    // NonEmptyArray: the first element, then more of the same.
    if (prefix.every((item) => JSON.stringify(item) === JSON.stringify(schema.items))) return `Vec<${typeOf(schema.items, `${where}[]`)}>`;
    report.fallbacks.push(`${where}: a tuple with a rest element; used Vec<serde_json::Value>`);
    return "Vec<serde_json::Value>";
  }
  if (schema.items === false) return "[(); 0]";
  const item = typeOf(schema.items ?? {}, `${where}[]`);
  return schema["x-talia-forward-compatible"] === "array" ? `LenientVec<${item}>` : `Vec<${item}>`;
}

// --- Recursion -------------------------------------------------------------------
// A type that contains itself by value needs a Box. Vec and maps already put
// their contents on the heap.
const byValueEdges = new Map();
function byValueRefs(schema, out) {
  if (isRef(schema)) return void out.add(refName(schema));
  if (schema["x-talia-option"] !== undefined) return byValueRefs(schema["x-talia-option"], out);
  for (const member of schema.anyOf ?? []) byValueRefs(member, out);
  if (schema.type === "array" && schema.items === false) for (const item of schema.prefixItems ?? []) byValueRefs(item, out);
}
for (const [name, def] of Object.entries(defs)) {
  const out = new Set();
  if (def.type === "object") {
    for (const property of Object.values(def.properties ?? {})) byValueRefs(property, out);
  } else {
    byValueRefs(def, out);
  }
  byValueEdges.set(name, out);
}
const reachCache = new Map();
function reaches(from, to) {
  const key = `${from}>${to}`;
  if (reachCache.has(key)) return reachCache.get(key);
  const seen = new Set();
  const stack = [from];
  let found = false;
  while (stack.length > 0 && !found) {
    const current = stack.pop();
    for (const next of byValueEdges.get(current) ?? []) {
      if (next === to) {
        found = true;
        break;
      }
      if (!seen.has(next)) {
        seen.add(next);
        stack.push(next);
      }
    }
  }
  reachCache.set(key, found);
  return found;
}
/** Wraps the references in `type` that lead back to `owner` in a Box. */
function boxRecursive(type, schema, owner) {
  const targets = new Set();
  byValueRefs(schema, targets);
  let out = type;
  for (const target of targets) {
    if (target === owner || reaches(target, owner)) {
      const rust = rustName(target);
      out = out.replace(new RegExp(`(?<![A-Za-z0-9_<]Box<)\\b${rust}\\b(?![A-Za-z0-9_])`, "g"), `Box<${rust}>`);
    }
  }
  return out;
}

// --- Output buffers ----------------------------------------------------------------
const moduleOf = (file) => snake(file.replace(/\.ts$/, ""));
function emit(file, code) {
  const module = moduleOf(file);
  if (!current.modules.has(module)) current.modules.set(module, { file, items: [] });
  current.modules.get(module).items.push(code);
}
const docLine = (text) => `/// ${text}`;
const rustString = (text) => JSON.stringify(text).replace(/\$/g, "$");
const rawString = (text) => {
  let hashes = "#";
  while (text.includes(`"${hashes}`)) hashes += "#";
  return `r${hashes}"${text}"${hashes}`;
};
const DERIVE = "#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]";

// --- Structs ------------------------------------------------------------------------
function structFields(name, def) {
  const required = new Set(def.required ?? []);
  const taken = new Set();
  const fields = [];
  for (const [property, schema] of Object.entries(def.properties ?? {})) {
    let ident = snake(property);
    while (taken.has(ident)) ident += "_";
    taken.add(ident);
    const where = `${name}.${property}`;
    const attributes = [];
    if (ident !== property) attributes.push(`rename = ${rustString(property)}`);
    const { inner, nullable } = splitNull(schema);
    const lenient = schema["x-talia-lenient"] === true;
    const hasDefault = "default" in schema;
    // `Schema.optional` allows the key to be present with the value `undefined`, which upstream
    // writes as null. That is not the same wire form as leaving the key out, so both are kept.
    // (The forward-compatible helpers are different: their encoder drops an undefined value.)
    const nullOnWire = nullable || schema["x-talia-undefined-or"] === true;
    let type = typeOf(inner, where);
    const notes = [];
    if (lenient) {
      // ForwardCompatibleOptional, ForwardCompatibleNullable, OmittedWhenNull.
      notes.push("Forward compatible: a value that does not decode reads as absent.");
      notes.push("Upstream does not run its JSON codec inside this field: leave an optional key in it out, never null.");
      if (required.has(property)) {
        type = `Option<${type}>`;
        attributes.push("default", `deserialize_with = "${current.root}::forward::lenient_option"`);
      } else if (nullable && schema["x-talia-omitted-when-null"] !== true) {
        type = `Option<Option<${type}>>`;
        attributes.push("default", `skip_serializing_if = "Option::is_none"`, `with = "${current.root}::forward::lenient_double_option"`);
      } else {
        type = `Option<${type}>`;
        attributes.push("default", `skip_serializing_if = "Option::is_none"`, `deserialize_with = "${current.root}::forward::lenient_option"`);
      }
    } else if (required.has(property)) {
      if (nullable) type = `Option<${type}>`;
    } else if (hasDefault && schema["x-talia-may-be-unset"] === true) {
      // Upstream's writer may leave this key unset, and its encoder then writes no key; its
      // decoder fills the default (see `stored.rs`).
      if ("x-talia-null-reads" in schema) throw new Error(`generate: ${where} may be unset and also reads null as a value`);
      const inner = nullable ? `Option<${type}>` : type;
      type = `Defaulted<${inner}>`;
      const fn = `${snake(name)}__${ident}`;
      const acceptNull = schema["x-talia-null-as-default"] === true;
      current.defaults.push({ fn, type: boxRecursive(type, schema, name), json: JSON.stringify(schema.default), acceptNull, defaulted: true, where });
      attributes.push(`default = "defaults::${fn}"`, `skip_serializing_if = "${current.root}::stored::Defaulted::is_unset"`);
      if (acceptNull) attributes.push(`deserialize_with = "defaults::${fn}_or_null"`);
      notes.push(`Reading an absent key gives \`${JSON.stringify(schema.default)}\`, as upstream's decoder does.`);
    } else if (hasDefault) {
      // Optional on the wire, always present after decoding.
      const value = schema.default;
      if (nullable) type = `Option<${type}>`;
      if (value === null && nullable) {
        attributes.push("default");
      } else {
        const fn = `${snake(name)}__${ident}`;
        // Where upstream reads null as it reads an absent key, so does the field.
        const acceptNull = schema["x-talia-null-as-default"] === true;
        current.defaults.push({ fn, type: boxRecursive(type, schema, name), json: JSON.stringify(value), acceptNull, where });
        attributes.push(`default = "defaults::${fn}"`);
        if (acceptNull) attributes.push(`deserialize_with = "defaults::${fn}_or_null"`);
      }
      notes.push(`Absent on the wire decodes to \`${JSON.stringify(value)}\`.`);
    } else if (nullOnWire) {
      // Absent and null are different on the wire.
      // In a stored payload upstream writes the value with JSON.stringify, which drops a key whose
      // value is undefined. Where null is not a value of the field, `Some(None)` can only have been
      // undefined, so the stored form leaves it out (see `stored.rs`).
      const undefinedOnly = !nullable && schema["x-talia-undefined-or"] === true && !acceptsNull(inner);
      type = `Option<Option<${type}>>`;
      attributes.push("default", `skip_serializing_if = ${undefinedOnly ? `"${current.root}::stored::skip_undefined"` : '"Option::is_none"'}`, `with = "${current.root}::serde_util::double_option"`);
    } else if (namesOption(inner)) {
      // The same for a type that has the null itself: its name is an `Option` already.
      type = `Option<${type}>`;
      attributes.push("default", `skip_serializing_if = "Option::is_none"`, `with = "${current.root}::serde_util::double_option"`);
    } else {
      type = `Option<${type}>`;
      attributes.push("default", `skip_serializing_if = "Option::is_none"`);
    }
    if ("x-talia-null-reads" in schema) {
      // Upstream reads null here as a value, for instance `[]` for bad tags.
      const value = schema["x-talia-null-reads"];
      const fn = `${snake(name)}__${ident}__from_null`;
      current.fromNull.push({ fn, type: boxRecursive(type, schema, name), json: JSON.stringify(value), where });
      const at = attributes.findIndex((attribute) => attribute.startsWith("with = "));
      if (at >= 0) attributes.splice(at, 1);
      else throw new Error(`generate: ${where} reads null as a value but is not an optional key`);
      attributes.push(`deserialize_with = "defaults::${fn}"`, `serialize_with = "${current.root}::serde_util::double_option::serialize"`);
      notes.push(`Null on the wire reads as \`${JSON.stringify(value)}\`.`);
    }
    const dropped = schema["x-talia-drops-unknown"];
    if (dropped !== undefined) {
      if (!required.has(property) || !type.startsWith("Vec<")) throw new Error(`generate: ${where} drops unknown members but is not a required array`);
      const fn = `${snake(name)}__${ident}__known`;
      const tags = [...new Set(leafObjects(elementAt(schema.items, dropped.path)).flatMap((object) => tagValues(object, dropped.tag)))];
      current.known.push({ fn, type: boxRecursive(type, schema, name), path: [...dropped.path, dropped.tag], tags, where });
      attributes.push(`deserialize_with = "defaults::${fn}"`);
      notes.push(`Elements with a \`${dropped.tag}\` this build does not know are left out.`);
    }
    fields.push({ ident: fieldIdent(ident), type: boxRecursive(type, schema, name), attributes, notes });
  }
  return fields;
}

/** The hand-written halves around a derived struct that rewrites what it reads. */
function legacyImpls(rust, rule) {
  const write = rule.write === "file"
    ? [
        "        // A file over the old cap travels with its real size beside the cap.",
        "        if self.size_bytes > crate::legacy::MAX_WIRE_FILE_BYTES {",
        "            let mut wire = self.clone();",
        "            wire.full_size_bytes = Some(wire.size_bytes);",
        "            wire.size_bytes = crate::legacy::MAX_WIRE_FILE_BYTES;",
        "            return Self::serialize(&wire, serializer);",
        "        }",
        "        Self::serialize(self, serializer)",
      ]
    : ["        Self::serialize(self, serializer)"];
  return [
    `impl Serialize for ${rust} {`,
    "    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {",
    ...write,
    "    }",
    "}",
    `impl<'de> Deserialize<'de> for ${rust} {`,
    "    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {",
    "        let mut value = serde_json::Value::deserialize(deserializer)?;",
    `        ${legacyPath(rule)}(&mut value);`,
    "        Self::deserialize(value).map_err(serde::de::Error::custom)",
    "    }",
    "}",
  ];
}

const elementAt = (items, path) => path.reduce((schema, key) => resolve(schema).properties[key], items);

// Types that hold a secret once it is read, and the fields that may: a Debug of
// them does not show those.
const SILENT = {
  ProviderInstanceConfig: ["config"],
  ProviderInstanceEnvironmentVariable: ["value"],
};

/** `Debug` written out, without the fields of `SILENT`. */
function silentDebug(rust, fields) {
  const shown = fields.filter((field) => !SILENT[rust].includes(field.ident));
  return [
    `impl std::fmt::Debug for ${rust} {`,
    "    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {",
    `        f.debug_struct(${rustString(rust)})`,
    ...shown.map((field) => `            .field(${rustString(field.ident)}, &self.${field.ident})`),
    "            .finish_non_exhaustive()",
    "    }",
    "}",
  ];
}

function emitStruct(name, def) {
  const rust = rustName(name);
  const rule = LEGACY[name];
  const derived = SILENT[rust] === undefined ? DERIVE : DERIVE.replace("Debug, ", "");
  const derive = rule === undefined ? derived : `${derived}\n#[serde(remote = "Self")]`;
  const lines = [typeDoc(name, def), derive, `pub struct ${rust} {`];
  const fields = structFields(name, def);
  for (const field of fields) {
    for (const note of field.notes) lines.push(`    ${docLine(note)}`);
    if (field.attributes.length > 0) lines.push(`    #[serde(${field.attributes.join(", ")})]`);
    lines.push(`    pub ${field.ident}: ${field.type},`);
  }
  if (def.additionalProperties !== false && def.additionalProperties !== undefined) {
    lines.push(`    /// Keys other than the ones above.`);
    lines.push(`    #[serde(flatten)]`);
    lines.push(`    pub additional: IndexMap<${mapKeyType(def)}, ${typeOf(def.additionalProperties, `${name}{}`)}>,`);
  }
  lines.push("}");
  if (SILENT[rust] !== undefined) lines.push(...silentDebug(rust, fields));
  if (rule !== undefined) lines.push(...legacyImpls(rust, rule));
  emit(def["x-talia-source"], lines.join("\n"));
}

function mapKeyType(def) {
  const names = def.propertyNames;
  if (names === undefined) return "String";
  const resolved = resolve(names);
  // Keys are JSON strings: string newtypes and unit enums both work as map keys.
  if (isRef(names) && (resolved.type === "string" || Array.isArray(resolved.enum))) return rustName(refName(names));
  if (resolved.type === "string") return stringType(resolved["x-talia-string"]);
  return "String";
}

function typeDoc(name, def) {
  const notes = [`Upstream \`${name}\`, \`packages/contracts/src/${def["x-talia-source"]}\`.`];
  if (def["x-talia-inline"] === true) notes[0] = `Written inline upstream, in \`packages/contracts/src/${def["x-talia-source"]}\`; the name comes from where it sits.`;
  if (def["x-talia-compact-wire"] === true) {
    notes.push("", "This is the plain wire form. Upstream can also send a compact form of this type, which is not modelled here.");
    report.compactWires.push(name);
  }
  return notes.map((line) => (line === "" ? "///" : docLine(line))).join("\n");
}

// --- Enums of literals ----------------------------------------------------------------
function emitEnum(name, def) {
  const rust = rustName(name);
  const values = def.enum;
  if (values.every((value) => typeof value === "string")) {
    const taken = new Set();
    const lines = [typeDoc(name, def), "#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]", `pub enum ${rust} {`];
    const variants = [];
    for (const value of values) {
      let variant = pascalFromValue(value) || "Empty";
      if (variant === "Self") variant = "Self_";
      for (let suffix = 2, base = variant; taken.has(variant); suffix++) variant = `${base}${suffix}`;
      taken.add(variant);
      variants.push({ variant, value });
      lines.push(`    #[serde(rename = ${rustString(value)})]`, `    ${variant},`);
    }
    lines.push("}");
    lines.push(`impl ${rust} {`);
    lines.push(`    /// The value as upstream writes it.`);
    lines.push(`    #[must_use]`);
    lines.push(`    pub const fn as_str(self) -> &'static str {`);
    lines.push(`        match self {`);
    for (const { variant, value } of variants) lines.push(`            Self::${variant} => ${rustString(value)},`);
    lines.push(`        }`, `    }`, `}`);
    emit(def["x-talia-source"], lines.join("\n"));
    return;
  }
  // Literals that are not all strings: one variant per literal.
  const lines = [typeDoc(name, def), DERIVE, "#[serde(untagged)]", `pub enum ${rust} {`];
  for (const value of values) {
    const literal = literalType(value);
    lines.push(`    ${literal.slice("lit::".length)}(${literal}),`);
  }
  lines.push("}");
  emit(def["x-talia-source"], lines.join("\n"));
}

// --- Sizes ------------------------------------------------------------------------------
/** A union member larger than this many bytes is boxed, so that one large member does not size them all. */
const BOX_ABOVE = 192;
const sizes = new Map();
/** An estimate of the bytes a value of the schema takes, close enough to choose what to box. */
function sizeOf(schema, seen = new Set()) {
  if (schema["x-talia-option"] !== undefined) return sizeOf(schema["x-talia-option"], seen);
  if (isRef(schema)) {
    const name = refName(schema);
    if (sizes.has(name)) return sizes.get(name);
    if (seen.has(name)) return 8;
    seen.add(name);
    const size = sizeOf(defs[name], seen);
    seen.delete(name);
    sizes.set(name, size);
    return size;
  }
  if (Array.isArray(schema.anyOf)) {
    const members = schema.anyOf.map((member) => sizeOf(member, seen));
    const nonNull = schema.anyOf.filter((member) => !NULL(member));
    if (nonNull.length === 1) return Math.max(...members);
    return 8 + Math.max(...members.map((size) => (size > BOX_ABOVE ? 8 : size)));
  }
  if ("const" in schema) return 0;
  if (Array.isArray(schema.enum)) return 1;
  switch (schema.type) {
    case "string":
      return schema["x-talia-effect"] === "effect/schema/DateTimeUtc" ? 8 : 24;
    case "integer":
    case "number":
      return 16;
    case "boolean":
      return 1;
    case "null":
      return 0;
    case "array":
      return 24;
    case "object": {
      if (schema.properties === undefined) return 72;
      let total = Object.values(schema.properties).reduce((sum, property) => sum + sizeOf(property, seen), 0);
      if (schema.additionalProperties !== false && schema.additionalProperties !== undefined) total += 72;
      return total;
    }
    default:
      return 72;
  }
}
/** `type`, boxed when the member it holds is large. */
function boxLarge(type, member, union) {
  if (NULL(member) || type.startsWith("Box<") || type.startsWith("Option<") || sizeOf(member) <= BOX_ABOVE) return type;
  report.boxed.push(`${union}: ${type}`);
  return `Box<${type}>`;
}

// --- Unions -----------------------------------------------------------------------------
/** The object definitions a union member can be, following nested unions. */
function leafObjects(schema, seen = new Set()) {
  const resolved = resolve(schema);
  if (resolved.type === "object" && resolved.properties !== undefined) return [resolved];
  if (Array.isArray(resolved.anyOf) && resolved["x-talia-option"] === undefined) {
    if (seen.has(resolved)) return [];
    seen.add(resolved);
    const out = [];
    for (const member of resolved.anyOf) {
      const leaves = leafObjects(member, seen);
      if (leaves === undefined) return undefined;
      out.push(...leaves);
    }
    return out;
  }
  return undefined;
}
/** The string values a property takes in an object definition, when it is a literal. */
function tagValues(object, property) {
  if (!(object.required ?? []).includes(property)) return undefined;
  const schema = resolve(object.properties[property] ?? {});
  if (typeof schema.const === "string") return [schema.const];
  if (Array.isArray(schema.enum) && schema.enum.every((value) => typeof value === "string")) return schema.enum;
  return undefined;
}

function variantName(unionName, member, index, taken) {
  let base;
  if (isRef(member)) {
    const target = refName(member);
    base = rustName(target);
    const prefix = rustName(unionName);
    if (base.startsWith(prefix) && base.length > prefix.length && /^[A-Z]/.test(base.slice(prefix.length))) base = base.slice(prefix.length);
  } else if (member["x-talia-option"] !== undefined) base = "Option";
  else if ("const" in member) base = literalType(member.const).slice("lit::".length);
  else if (member.type === "null") base = "Null";
  else if (member.type === "string") base = "String";
  else if (member.type === "boolean") base = "Bool";
  else if (member.type === "integer") base = "Integer";
  else if (member.type === "number") base = "Number";
  else if (member.type === "array") base = "Array";
  else base = `Variant${index}`;
  if (base === "Self") base = "Self_";
  let name = base;
  for (let suffix = 2; taken.has(name); suffix++) name = `${base}${suffix}`;
  taken.add(name);
  return name;
}

function emitUnion(name, def) {
  const rust = rustName(name);
  const file = def["x-talia-source"];
  const members = def.anyOf;
  const nonNull = members.filter((member) => !NULL(member));
  if (nonNull.length === 1 && def["x-talia-forward-compatible"] === undefined) {
    const type = members.length > 1 ? `Option<${typeOf(nonNull[0], name)}>` : typeOf(nonNull[0], name);
    emit(file, `${typeDoc(name, def)}\npub type ${rust} = ${boxRecursive(type, nonNull[0], name)};`);
    return;
  }
  const taken = new Set();
  const variants = members.map((member, index) => {
    const variant = variantName(name, member, index, taken);
    if (NULL(member)) return { variant, member, unit: true };
    return { variant, member, type: boxLarge(boxRecursive(typeOf(member, `${name}::${variant}`), member, name), member, name) };
  });
  const forward = def["x-talia-forward-compatible"]?.union;

  // Members that are all objects are told apart by a literal property.
  const leaves = variants.map((entry) => (entry.unit ? undefined : leafObjects(entry.member)));
  const allObjects = leaves.every((list, index) => variants[index].unit || (list !== undefined && list.length > 0));
  let tag;
  if (allObjects) {
    const candidates = new Map();
    const objects = leaves.filter((list) => list !== undefined).flat();
    for (const property of Object.keys(objects[0].properties)) {
      if (objects.every((object) => tagValues(object, property) !== undefined)) {
        candidates.set(property, new Set(objects.flatMap((object) => tagValues(object, property))).size);
      }
    }
    const preferred = ["type", "kind", "_tag"];
    tag = forward ?? [...candidates.keys()].sort((a, b) => candidates.get(b) - candidates.get(a) || preferred.indexOf(b) - preferred.indexOf(a))[0];
    if (forward !== undefined && !candidates.has(forward)) tag = undefined;
  }

  const lines = [typeDoc(name, def)];
  if (forward !== undefined) lines.push("///", `/// Forward compatible: a \`${forward}\` this build does not know decodes to \`Unknown\`, which cannot be encoded.`);
  if (tag === undefined) {
    lines.push(DERIVE, "#[serde(untagged)]", `pub enum ${rust} {`);
    for (const entry of variants) lines.push(entry.unit ? `    ${entry.variant},` : `    ${entry.variant}(${entry.type}),`);
    lines.push("}");
    if (allObjects) report.sequentialUnions.push(name);
    emit(file, lines.join("\n"));
    return;
  }

  lines.push("#[derive(Debug, Clone, PartialEq, Serialize)]", "#[serde(untagged)]", `pub enum ${rust} {`);
  for (const entry of variants) lines.push(entry.unit ? `    ${entry.variant},` : `    ${entry.variant}(${entry.type}),`);
  if (forward !== undefined) lines.push(`    /// A member with a \`${forward}\` this build does not know.`, `    Unknown(UnknownUnionMember),`);
  lines.push("}");

  // tag value -> the variants that can have it, in upstream's order.
  const byTag = new Map();
  variants.forEach((entry, index) => {
    if (entry.unit) return;
    for (const value of new Set(leaves[index].flatMap((object) => tagValues(object, tag)))) {
      if (!byTag.has(value)) byTag.set(value, []);
      byTag.get(value).push(entry);
    }
  });
  const nullVariant = variants.find((entry) => entry.unit);
  lines.push(`impl<'de> Deserialize<'de> for ${rust} {`);
  lines.push(`    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {`);
  const legacy = LEGACY[name];
  if (legacy === undefined) lines.push(`        let value = serde_json::Value::deserialize(deserializer)?;`);
  else lines.push(`        let mut value = serde_json::Value::deserialize(deserializer)?;`, `        ${legacyPath(legacy)}(&mut value);`);
  if (nullVariant !== undefined) lines.push(`        if value.is_null() {`, `            return Ok(Self::${nullVariant.variant});`, `        }`);
  lines.push(`        match ${current.root}::serde_util::tag_of(&value, ${rustString(tag)}) {`);
  for (const [value, entries] of byTag) {
    if (entries.length === 1) {
      lines.push(`            Some(${rustString(value)}) => ${current.root}::serde_util::member(&value).map(Self::${entries[0].variant}),`);
    } else {
      lines.push(`            Some(${rustString(value)}) => {`);
      entries.forEach((entry, index) => {
        if (index < entries.length - 1) {
          lines.push(`                if let Ok(member) = ${current.root}::serde_util::member::<_, D::Error>(&value) {`, `                    return Ok(Self::${entry.variant}(member));`, `                }`);
        } else {
          lines.push(`                ${current.root}::serde_util::member(&value).map(Self::${entry.variant})`);
        }
      });
      lines.push(`            }`);
    }
  }
  if (forward !== undefined) {
    lines.push(`            Some(other) => Ok(Self::Unknown(UnknownUnionMember::new(${rustString(tag)}, other))),`);
    lines.push(`            None => Err(${current.root}::serde_util::missing_tag(${rustString(rust)}, ${rustString(tag)})),`);
  } else {
    lines.push(`            other => Err(${current.root}::serde_util::unknown_tag(${rustString(rust)}, ${rustString(tag)}, other)),`);
  }
  lines.push(`        }`, `    }`, `}`);
  emit(file, lines.join("\n"));
}

// --- Everything else ---------------------------------------------------------------------
function emitAlias(name, def, type) {
  emit(def["x-talia-source"], `${typeDoc(name, def)}\npub type ${rustName(name)} = ${type};`);
}

for (const [name, def] of Object.entries(defs)) {
  const rust = rustName(name);
  current = crateOf(name);
  if (HAND_WRITTEN.has(name)) {
    // Written by hand in `crate::strings`; nothing to generate.
  } else if (def["x-talia-option"] !== undefined) {
    emitAlias(name, def, typeOf(def, name));
  } else if (isRef(def)) {
    emitAlias(name, def, typeOf(def, name));
  } else if (Array.isArray(def.anyOf)) {
    emitUnion(name, def);
  } else if (Array.isArray(def.enum)) {
    emitEnum(name, def);
  } else if (def.type === "object" && def.properties !== undefined) {
    emitStruct(name, def);
  } else if (def.type === "object") {
    const value = def.additionalProperties === false || def.additionalProperties === undefined ? "serde_json::Value" : typeOf(def.additionalProperties, `${name}{}`);
    if (def.additionalProperties === false) {
      emit(def["x-talia-source"], `${typeDoc(name, def)}\n${DERIVE}\npub struct ${rust} {}`);
    } else {
      emitAlias(name, def, `IndexMap<${mapKeyType(def)}, ${value}>`);
    }
  } else if (def.type === "string" && typeof def["x-talia-brand"] === "string" && def["x-talia-effect"] === undefined) {
    const base = stringType(def["x-talia-string"]);
    emit(def["x-talia-source"], `${current.root}::branded_string!(\n    ${typeDoc(name, def).split("\n").join("\n    ")}\n    ${rust},\n    ${base}\n);`);
  } else {
    emitAlias(name, def, typeOf(def, name));
  }
  for (const alias of def["x-talia-aliases"] ?? []) {
    emit(def["x-talia-source"], `${docLine(`Upstream \`${alias}\`: the same schema as [\`${rust}\`].`)}\npub type ${rustName(alias)} = ${rust};`);
  }
}
current = crates.core;
for (const [name, schema] of Object.entries(builtinAliases)) {
  emit("baseSchemas.ts", `${docLine(`Upstream \`${name}\`: one of Effect's own schemas under another name.`)}\npub type ${rustName(name)} = ${typeOf(schema, name)};`);
}

// --- RPC table ------------------------------------------------------------------------------
const tableLines = [
  "/// Name and kind of a method, for code that does not need the types.",
  "#[derive(Debug, Clone, Copy, PartialEq, Eq)]",
  "pub struct RpcMethod {",
  "    /// The method name on the wire.",
  "    pub method: &'static str,",
  "    /// Upstream's key for it in `WS_METHODS` or `ORCHESTRATION_V2_WS_METHODS`.",
  "    pub key: &'static str,",
  "    /// Whether it is a stream.",
  "    pub stream: bool,",
  "}",
  "",
  "/// Every method of `WsRpcGroup`, in upstream's order.",
  "pub const METHODS: &[RpcMethod] = &[",
  ...rpc.map((method) => `    RpcMethod { method: ${rustString(method.method)}, key: ${rustString(method.key)}, stream: ${method.stream} },`),
  "];",
];
current = crates.rpc;
const rpcLines = [
  "/// One method of upstream's `WsRpcGroup`.",
  "pub trait Rpc {",
  "    /// The method name on the wire: the `tag` of a Request.",
  "    const METHOD: &'static str;",
  "    /// Whether the method answers with a stream of `Success` values.",
  "    const STREAM: bool;",
  "    /// The Request payload.",
  "    type Payload: Serialize + DeserializeOwned;",
  "    /// The success value, or one item of the stream.",
  "    type Success: Serialize + DeserializeOwned;",
  "    /// The error of a failed Exit: the method's own errors, its stream's and the middleware's.",
  "    type Error: Serialize + DeserializeOwned;",
  "}",
];
for (const method of rpc) {
  rpcLines.push(
    "",
    docLine(`\`${method.method}\`${method.stream ? " (stream)" : ""}.`),
    "#[derive(Debug, Clone, Copy, PartialEq, Eq)]",
    `pub struct ${method.name}Rpc;`,
    `impl Rpc for ${method.name}Rpc {`,
    `    const METHOD: &'static str = ${rustString(method.method)};`,
    `    const STREAM: bool = ${method.stream};`,
    `    type Payload = ${typeOf(method.payload, `${method.method} payload`)};`,
    `    type Success = ${typeOf(method.success, `${method.method} success`)};`,
    `    type Error = ${typeOf(method.error, `${method.method} error`)};`,
    "}",
  );
}

// --- Writing --------------------------------------------------------------------------------
const HEADER = `// @generated by tools/contracts-export/generate.mjs from crates/talia-contracts/schema.
// Upstream ${upstreamInfo.repository} at ${upstreamInfo.commit}. Do not edit; regenerate.
`;
const ALLOW =
  "#![allow(clippy::large_enum_variant, clippy::enum_variant_names, clippy::upper_case_acronyms, clippy::option_option, clippy::type_complexity, clippy::doc_markdown, clippy::struct_field_names, non_snake_case)]";

function writeCrate(crate, isCore) {
  const outDir = crate.out;
  fs.rmSync(outDir, { recursive: true, force: true });
  fs.mkdirSync(outDir, { recursive: true });
  const moduleNames = [...crate.modules.keys()].sort();
  for (const module of moduleNames) {
    const { file, items } = crate.modules.get(module);
    const body = [
      HEADER,
      `//! Types from upstream's \`packages/contracts/src/${file}\`.`,
      "",
      "#[allow(unused_imports)]",
      "use super::prelude::*;",
      "",
      items.join("\n\n"),
      "",
    ].join("\n");
    fs.writeFileSync(path.join(outDir, `${module}.rs`), body);
  }

  const defaultLines = [HEADER, "//! What an absent key decodes to, for keys upstream gives a decoding default.", "//! The values were read from upstream's decoder by the exporter.", "", "#[allow(unused_imports)]", "use super::prelude::*;", ""];
  for (const { fn, type, json, acceptNull, defaulted, where } of crate.defaults) {
    defaultLines.push(docLine(`Default of \`${where}\`.`));
    const value = `${crate.root}::serde_util::decoding_default(${rustString(where)}, ${rawString(json)})`;
    defaultLines.push(`pub(crate) fn ${fn}() -> ${type} {`, `    ${defaulted === true ? `Defaulted::absent(${value})` : value}`, `}`);
    if (acceptNull) {
      defaultLines.push(`pub(crate) fn ${fn}_or_null<'de, D: Deserializer<'de>>(deserializer: D) -> Result<${type}, D::Error> {`);
      // A null is a key that is there, so it is set in every mode.
      const read = defaulted === true ? `Ok(Defaulted::new(Option::deserialize(deserializer)?.unwrap_or_else(|| ${value})))` : `Ok(Option::deserialize(deserializer)?.unwrap_or_else(${fn}))`;
      defaultLines.push(`    ${read}`, `}`);
    }
    defaultLines.push("");
  }
  for (const { fn, type, json, where } of crate.fromNull) {
    const inner = type.replace(/^Option<Option<(.*)>>$/, "$1");
    defaultLines.push(
      docLine(`\`${where}\`, where null is a value.`),
      `pub(crate) fn ${fn}<'de, D: Deserializer<'de>>(deserializer: D) -> Result<${type}, D::Error> {`,
      `    let value = Option::<${inner}>::deserialize(deserializer)?;`,
      `    Ok(Some(Some(value.unwrap_or_else(|| ${crate.root}::serde_util::decoding_default(${rustString(where)}, ${rawString(json)})))))`,
      "}",
      "",
    );
  }
  for (const { fn, type, path: tagPath, tags, where } of crate.known) {
    defaultLines.push(
      docLine(`\`${where}\`, without the elements whose tag is unknown.`),
      `pub(crate) fn ${fn}<'de, D: Deserializer<'de>>(deserializer: D) -> Result<${type}, D::Error> {`,
      `    ${crate.root}::forward::known_elements(deserializer, &[${tagPath.map(rustString).join(", ")}], &[${tags.map(rustString).join(", ")}])`,
      "}",
      "",
    );
  }
  defaultLines.push(`/// Evaluates every default, so that a test can prove they all decode.`);
  defaultLines.push(`#[cfg(test)]`, `pub(crate) fn evaluate_all() -> usize {`);
  for (const { fn } of crate.defaults) defaultLines.push(`    let _ = ${fn}();`);
  defaultLines.push(`    ${crate.defaults.length}`, `}`);
  fs.writeFileSync(path.join(outDir, "defaults.rs"), `${defaultLines.join("\n")}\n`);

  if (isCore) {
    const literalLines = [HEADER, "//! One type per literal value that a schema fixes a field to.", "", "use crate::literal;", ""];
    for (const [key, name] of [...literalNames].sort(([, a], [, b]) => (a < b ? -1 : 1))) {
      const value = JSON.parse(key);
      const kind = typeof value === "string" ? "str" : typeof value === "boolean" ? "bool" : value === null ? "null" : Number.isInteger(value) ? "int" : "float";
      literalLines.push(`literal!(${name}, ${kind}, ${value === null ? "()" : typeof value === "string" ? rustString(value) : String(value)});`);
    }
    fs.writeFileSync(path.join(outDir, "lit.rs"), `${literalLines.join("\n")}\n`);
    fs.writeFileSync(path.join(outDir, "methods.rs"), `${[HEADER, "//! The methods of upstream's `WsRpcGroup`: names and kinds. The types each one", "//! carries are in `talia-contracts-rpc`.", "", ...tableLines].join("\n")}\n`);
  } else {
    fs.writeFileSync(path.join(outDir, "methods.rs"), `${[HEADER, "//! The types each method of upstream's `WsRpcGroup` carries.", "", "use serde::de::DeserializeOwned;", "", "#[allow(unused_imports)]", "use super::prelude::*;", "", ...rpcLines].join("\n")}\n`);
  }

  const root = crate.root;
  const prelude = [
    "mod prelude {",
    "    pub use indexmap::IndexMap;",
    "",
    "    pub use serde::{Deserialize, Deserializer, Serialize};",
    "",
    ...(isCore ? [] : ["    pub use talia_contracts::*;"]),
    "    pub use super::*;",
    "    pub(crate) use super::defaults;",
    "    #[allow(unused_imports)]",
    `    pub use ${root}::datetime::DateTimeUtc;`,
    "    #[allow(unused_imports)]",
    `    pub use ${root}::forward::{LenientVec, UnknownUnionMember};`,
    "    #[allow(unused_imports)]",
    `    pub use ${root}::number::Number;`,
    "    #[allow(unused_imports)]",
    `    pub use ${root}::option::EffectOption;`,
    "    #[allow(unused_imports)]",
    `    pub use ${root}::stored::Defaulted;`,
    "    #[allow(unused_imports)]",
    `    pub use ${root}::ProviderOptionSelections;`,
    "    #[allow(unused_imports)]",
    `    pub use ${root}::strings::{CliArgsString, GitRefName, NonBlankString, TrimmedNonEmptyString, TrimmedString};`,
    "}",
    "",
  ];
  const modLines = [
    HEADER,
    "//! Generated from upstream's Effect schemas. See the crate documentation.",
    "",
    ALLOW,
    "",
    ...(isCore ? ["/// The upstream commit the schema was exported from.", `pub const UPSTREAM_COMMIT: &str = ${rustString(upstreamInfo.commit)};`, ""] : []),
    "pub(crate) mod defaults;",
    ...(isCore ? ["pub mod lit;"] : []),
    // The RPC crate keeps its module private: `talia_contracts::methods` is
    // re-exported there too, and two modules of one name would be ambiguous.
    isCore ? "pub mod methods;" : "mod methods;",
    ...moduleNames.map((module) => `mod ${module};`),
    "",
    ...(isCore ? [] : ["pub use methods::*;"]),
    ...moduleNames.map((module) => `pub use ${module}::*;`),
    "",
    ...prelude,
  ];
  fs.writeFileSync(path.join(outDir, "mod.rs"), modLines.join("\n"));
  return moduleNames.length;
}
// --- The test registry -------------------------------------------------------
// The tests compare by name, so they need the type behind each name. It is a
// test file so that the libraries do not compile serde for every type.
current = crates.rpc;
const arms = [];
for (const name of roots.core) arms.push([name, rustName(name)]);
for (const method of rpc) {
  for (const part of ["payload", "success", "error"]) arms.push([`${method.method}#${part}`, `<${method.name}Rpc as Rpc>::${capitalise(part)}`]);
}
fs.writeFileSync(
  path.resolve(registryArg),
  [
    HEADER,
    "//! The type behind each name in `tests/fixtures/samples.jsonl`.",
    "",
    "use talia_contracts_rpc::*;",
    "",
    "use crate::samples::{Outcome, run};",
    "",
    "#[rustfmt::skip]",
    "pub fn round_trip(target: &str, input: &str) -> Option<Outcome> {",
    "    Some(match target {",
    ...arms.map(([name, type]) => `        ${rustString(name)} => run::<${type}>(input),`),
    "        _ => return None,",
    "    })",
    "}",
    "",
  ].join("\n"),
);
const coreModules = writeCrate(crates.core, true);
const rpcModules = writeCrate(crates.rpc, false);

const unique = (list) => [...new Set(list)].sort();
const reportLines = [
  `definitions: ${Object.keys(defs).length} (core ${coreDefs.size}, rpc ${Object.keys(defs).length - coreDefs.size})`,
  `rpc methods: ${rpc.length}`,
  `literal types: ${literalNames.size}`,
  `decoding defaults: ${crates.core.defaults.length + crates.rpc.defaults.length}`,
  `boxed union members: ${report.boxed.length}`,
  "",
  `# Fields typed serde_json::Value because upstream's schema is unknown or free-form JSON (${unique(report.jsonFields).length})`,
  ...unique(report.jsonFields),
  "",
  `# Places the generator could not express and typed loosely (${unique(report.fallbacks).length})`,
  ...unique(report.fallbacks),
  "",
  `# Types with a compact wire form that is not modelled (${unique(report.compactWires).length})`,
  ...unique(report.compactWires),
  "",
  `# Unions of objects with no literal property in common; members are tried in order (${unique(report.sequentialUnions).length})`,
  ...unique(report.sequentialUnions),
  "",
];
fs.writeFileSync(path.join(schemaDir, "generation-report.txt"), reportLines.join("\n"));
console.error(
  `contracts-generate: ${Object.keys(defs).length} definitions (core ${coreDefs.size}) in ${coreModules} + ${rpcModules} modules, ${literalNames.size} literals, ${unique(report.fallbacks).length} fallbacks, ${report.boxed.length} boxed`,
);

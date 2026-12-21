// Exports upstream's wire contracts as JSON Schema.
//
//   node tools/contracts-export/export.mjs <upstream-checkout> <output-dir>
//
// It loads `packages/contracts` from the given checkout, runs Effect's own
// canonical JSON codec derivation (`toCodecJsonAST`, the function behind
// `Schema.toCodecJson`) over every schema that the WebSocket RPC group or the
// extra roots below can reach, and writes what that codec puts on the wire as
// JSON Schema 2020-12 with a few `x-talia-*` keywords. Nothing is written to
// the checkout. See README.md next to this file for why this is a walk over the
// codec AST and not `OpenRpc.fromRpcGroup`.
import * as fs from "node:fs";
import { createRequire, registerHooks } from "node:module";
import * as path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const [upstreamArg, outArg] = process.argv.slice(2);
if (upstreamArg === undefined || outArg === undefined) {
  console.error("usage: export.mjs <upstream-checkout> <output-dir>");
  process.exit(2);
}
const upstream = path.resolve(upstreamArg);
const outDir = path.resolve(outArg);
const contractsDir = path.join(upstream, "packages/contracts");
const here = path.dirname(fileURLToPath(import.meta.url));

// --- Brands -----------------------------------------------------------------
//
// `Schema.brand` keeps the AST of the schema it brands, so `ThreadId`,
// `ProjectId` and every other id are one and the same node at run time and a
// field's brand cannot be recovered from the AST. The hook below changes
// `brand`, in memory and for this process only, to annotate the AST with the
// brand. Decoding and encoding are unaffected.
const BRAND_KEY = "x-talia-brand";
const brandBases = new WeakMap();
globalThis.__taliaBrandBases = brandBases;
const brandOriginal = `export function brand(identifier) {
  return schema => make(schema.ast, {
    schema,
    identifier
  });
}`;
const brandPatched = `export function brand(identifier) {
  return schema => {
    const branded = SchemaAST.annotate(schema.ast, { ${JSON.stringify(BRAND_KEY)}: identifier });
    globalThis.__taliaBrandBases.set(branded, schema.ast);
    return make(branded, { schema, identifier });
  };
}`;
// The server's own command union is not exported; the surface list needs its
// types, so this process hands it out too.
const INTERNAL_COMMANDS = "OrchestrationV2InternalCommand";

let brandPatchApplied = false;
registerHooks({
  load(url, context, nextLoad) {
    const result = nextLoad(url, context);
    if (url.endsWith("/packages/contracts/src/orchestrationV2.ts")) {
      return { ...result, source: `${result.source}\n;globalThis.__taliaInternalCommands = ${INTERNAL_COMMANDS};\n` };
    }
    if (!/\/effect\/dist\/Schema\.js$/.test(url)) return result;
    const source = String(result.source);
    if (source.split(brandOriginal).length !== 2 || !/import \* as SchemaAST from/.test(source)) {
      throw new Error("contracts-export: Effect's Schema.brand is not the shape this exporter patches");
    }
    brandPatchApplied = true;
    return { ...result, source: source.replace(brandOriginal, brandPatched) };
  },
});

// --- Loading upstream ---------------------------------------------------------
const upstreamRequire = createRequire(path.join(contractsDir, "package.json"));
const effectPackage = upstreamRequire.resolve("effect/package.json");
const effectRoot = path.dirname(effectPackage);
const effectVersion = JSON.parse(fs.readFileSync(effectPackage, "utf8")).version;
const effect = (file) => import(pathToFileURL(path.join(effectRoot, "dist", file)).href);
const Schema = await effect("Schema.js");
const SchemaAST = await effect("SchemaAST.js");
const ToCodec = await effect("internal/schema/toCodec.js");
const RpcSchema = await effect("rpc/RpcSchema.js");
if (!brandPatchApplied) throw new Error("contracts-export: the Schema.brand patch did not load");

const sourceFiles = fs
  .readdirSync(path.join(contractsDir, "src"))
  .filter((file) => file.endsWith(".ts") && !file.endsWith(".test.ts") && file !== "index.ts")
  .sort();
/** name -> { schema, file } for every schema a contracts module exports. */
const exportsByName = new Map();
const methodKeys = new Map();
for (const file of sourceFiles) {
  const module = await import(pathToFileURL(path.join(contractsDir, "src", file)).href);
  for (const [name, value] of Object.entries(module)) {
    if (Schema.isSchema(value)) {
      const previous = exportsByName.get(name);
      if (previous !== undefined && previous.schema !== value) {
        throw new Error(`contracts-export: ${name} is exported twice with different schemas`);
      }
      // A re-export sorts after its definition only by luck, so prefer the
      // file whose source declares the name.
      const declares = new RegExp(`export (const|class) ${name}\\b`).test(
        fs.readFileSync(path.join(contractsDir, "src", file), "utf8"),
      );
      if (previous === undefined || (declares && !previous.declares)) {
        exportsByName.set(name, { schema: value, file, declares });
      }
    } else if (/^[A-Z0-9_]*WS_METHODS$/.test(name)) {
      for (const [key, method] of Object.entries(value)) methodKeys.set(method, key);
    }
  }
}
const { WsRpcGroup } = await import(pathToFileURL(path.join(contractsDir, "src/rpc.ts")).href);

// --- Identity of schemas ------------------------------------------------------
//
// A schema used as a field keeps its body (and so `getContextOwner`) and its
// transformations when the field is made optional or when the codec is derived.
// Those two together identify "this is `ThreadId`" at every place it is used.
const objectIds = new WeakMap();
let nextObjectId = 1;
const idOf = (object) => {
  let id = objectIds.get(object);
  if (id === undefined) objectIds.set(object, (id = nextObjectId++));
  return id;
};
const identityOf = (ast) =>
  [idOf(SchemaAST.getContextOwner(ast)), ...(ast.encoding ?? []).map((link) => idOf(link.transformation))].join(":");
const codecOf = (ast) => ToCodec.toCodecJsonAST(ast);
const lastEncoding = (ast) => SchemaAST.getLastEncoding(ast);
/** Annotations of the node; Effect keeps them on the last check when there are checks. */
const annotationsOf = (ast) =>
  ast.checks !== undefined && ast.checks.length > 0 ? ast.checks[ast.checks.length - 1].annotations : ast.annotations;

// Effect's own exported schemas (`Schema.String`, `Schema.Int`, ...) must not
// lend their identity to a contracts export that merely aliases them, or every
// string in the output would be called `IsoDateTime`.
const builtinIdentities = new Set();
for (const value of Object.values(Schema)) {
  if (Schema.isSchema(value)) {
    try {
      builtinIdentities.add(identityOf(codecOf(value.ast)));
    } catch {
      // Schemas with no JSON form are not on the wire.
    }
  }
}

// Deriving the codec rebuilds some nodes, for instance everything on the wire
// side of a `decodeTo`, and a rebuilt node is not the object the export holds.
// A structural signature finds those again: two nodes get the same one only when
// they have the same shape built from the same leaves, checks and transformations
// (compared by object), so they are the same schema on the wire.
const signatures = new WeakMap();
const signatureIds = new Map();
function signatureOf(ast) {
  let id = signatures.get(ast);
  if (id !== undefined) return id;
  const checkIds = (checks) =>
    (checks ?? []).map((check) => (check._tag === "FilterGroup" ? `[${checkIds(check.checks)}]` : idOf(check.run ?? check))).join(",");
  const parts = [ast._tag, annotationsOf(ast)?.[BRAND_KEY] ?? "", checkIds(ast.checks), SchemaAST.isOptional(ast) ? "?" : ""];
  switch (ast._tag) {
    case "Literal":
      parts.push(typeof ast.literal, String(ast.literal));
      break;
    case "Enum":
      parts.push(JSON.stringify(ast.enums));
      break;
    case "Objects":
      for (const property of ast.propertySignatures) parts.push(String(property.name), signatureOf(property.type));
      for (const index of ast.indexSignatures) parts.push("[]", signatureOf(index.parameter), signatureOf(index.type));
      break;
    case "Arrays":
      parts.push(...ast.elements.map(signatureOf), "...", ...ast.rest.map(signatureOf));
      break;
    case "Union":
      parts.push(ast.mode ?? "", ...ast.types.map(signatureOf));
      break;
    case "String":
    case "Number":
    case "Boolean":
    case "Null":
    case "Undefined":
    case "Void":
    case "Unknown":
    case "Any":
    case "Never":
      break;
    default:
      // Declarations, suspended and template-literal nodes: only the same object matches.
      parts.push(idOf(ast.encoding === undefined ? ast : SchemaAST.getContextOwner(ast)));
  }
  // A rebuilt `undefined` can lack the codec's link to null, and a rebuilt
  // `unknown` its link to JSON. Neither changes the wire: upstream's encoder
  // writes `[{"a":null}]` for an element of a ForwardCompatibleArray whose
  // optional `a` is undefined, and `shape` describes both forms the same way.
  if (!["Undefined", "Void", "Unknown", "Any"].includes(ast._tag)) {
    for (const link of ast.encoding ?? []) parts.push(">", idOf(link.transformation), signatureOf(link.to));
  }
  const text = parts.join("\u0001");
  id = signatureIds.get(text);
  if (id === undefined) signatureIds.set(text, (id = signatureIds.size + 1));
  signatures.set(ast, id);
  return id;
}

const namesByIdentity = new Map();
/** signature -> the identities of the exports that have it. */
const identitiesBySignature = new Map();
const builtinAliases = new Map();
for (const [name, entry] of [...exportsByName].sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))) {
  let codec;
  try {
    codec = codecOf(entry.schema.ast);
  } catch (cause) {
    entry.unsupported = String(cause?.message ?? cause);
    continue;
  }
  entry.codec = codec;
  const identity = identityOf(codec);
  if (builtinIdentities.has(identity)) {
    builtinAliases.set(name, entry);
    continue;
  }
  const names = namesByIdentity.get(identity);
  if (names === undefined) namesByIdentity.set(identity, [name]);
  else names.push(name);
  if (hasFields(codec)) {
    const signature = signatureOf(codec);
    if (!identitiesBySignature.has(signature)) identitiesBySignature.set(signature, new Set());
    identitiesBySignature.get(signature).add(identity);
  }
}
/**
 * Structs and unions of structs. Only these are matched by structure: the same
 * fields of the same types is the same schema, whereas two unrelated lists of
 * literals can happen to hold the same words.
 */
function hasFields(ast) {
  const struct = (node) => node._tag === "Objects" && node.propertySignatures.length > 0;
  return struct(ast) || (ast._tag === "Union" && ast.types.some(struct));
}
/** The exports a node is one of: by object, or failing that by structure when only one export has it. */
function exportedNames(ast) {
  const identity = identityOf(ast);
  const names = namesByIdentity.get(identity);
  if (names !== undefined || !hasFields(ast)) return names;
  const identities = identitiesBySignature.get(signatureOf(ast));
  if (identities === undefined || identities.size !== 1) return undefined;
  const [only] = identities;
  namesByIdentity.set(identity, namesByIdentity.get(only));
  return namesByIdentity.get(only);
}
/** The name used for a schema several exports share: the shortest, then the first. */
const canonicalName = (names) => [...names].sort((a, b) => a.length - b.length || (a < b ? -1 : 1))[0];

// --- Emitting -----------------------------------------------------------------
const defs = {};
const defOrigins = new Map();
const warnings = [];
const warn = (message) => {
  if (!warnings.includes(message)) warnings.push(message);
};
const ref = (name) => ({ $ref: `#/$defs/${name}` });
const pascal = (text) =>
  String(text)
    .split(/[^A-Za-z0-9]+/)
    .filter((part) => part.length > 0)
    .map((part) => part[0].toUpperCase() + part.slice(1))
    .join("");

/** Names given to schemas that upstream wrote inline, by identity. */
const inlineNames = new Map();
const takenNames = new Set(exportsByName.keys());
function claimName(wanted) {
  let name = wanted;
  for (let suffix = 2; takenNames.has(name); suffix++) name = `${wanted}${suffix}`;
  takenNames.add(name);
  return name;
}

function define(name, file, build) {
  if (!(name in defs)) {
    defs[name] = {}; // placeholder, so recursive schemas terminate
    defOrigins.set(name, file);
    const built = build();
    defs[name] = { ...built, "x-talia-source": file };
  }
  return ref(name);
}

/** Where a schema sits: the definition it is part of and the words leading to it. */
const child = (context, word, extra) => ({ def: context.def, file: context.file, words: [...context.words, word], ...extra });

/** JSON Schema keywords of the checks on an encoded node, from Effect's own callbacks. */
function checkKeywords(ast, type) {
  const out = {};
  const visit = (check) => {
    if (check._tag === "FilterGroup") return check.checks.forEach(visit);
    // `toJsonSchema` leaves some patterns out; the representation always has them.
    const representation = check.annotations?.representation;
    if (representation?.id === "effect/schema/isPattern") {
      out.pattern = representation.payload.source;
      if (representation.payload.flags !== "") out["x-talia-pattern-flags"] = representation.payload.flags;
    }
    const callback = check.annotations?.toJsonSchema;
    if (callback === undefined) return;
    let fragment;
    try {
      fragment = callback({ type, schemas: [] });
    } catch {
      return;
    }
    if (Array.isArray(fragment)) fragment = fragment[0];
    for (const [key, value] of Object.entries(fragment ?? {})) {
      if (key === "type") {
        if (value === "integer") out.type = "integer";
      } else if (["minimum", "maximum", "exclusiveMinimum", "exclusiveMaximum", "minLength", "maxLength", "minItems", "maxItems", "pattern", "format"].includes(key)) {
        if (key.startsWith("min") && typeof out[key] === "number") out[key] = Math.max(out[key], value);
        else if (key.startsWith("max") && typeof out[key] === "number") out[key] = Math.min(out[key], value);
        else out[key] = value;
      }
    }
  };
  ast.checks?.forEach(visit);
  return out;
}

/** The node whose encoding link leads to the last encoded node. */
const beforeLastEncoding = (ast) => {
  let before;
  for (let node = ast; node.encoding !== undefined; node = node.encoding[node.encoding.length - 1].to) before = node;
  return before;
};

// Upstream's string transformations live in baseSchemas.ts. A schema built from
// one of them keeps the transformation object and the non-blank filter object,
// whatever further checks it adds, so those identify how a string is trimmed.
const baseExport = (name) => {
  const entry = exportsByName.get(name);
  if (entry === undefined) throw new Error(`contracts-export: baseSchemas.ts no longer exports ${name}`);
  return entry.schema.ast;
};
const trimTransformations = new Map([
  [baseExport("TrimmedString").encoding[0].transformation, "unicode"],
  [baseExport("GitRefName").encoding[0].transformation, "ascii"],
  [baseExport("CliArgsString").encoding[0].transformation, "cli"],
]);
const nonBlankFilters = new Set([baseExport("TrimmedNonEmptyString").checks[0], baseExport("GitRefName").checks[0]]);
function stringKeywords(ast) {
  let trim;
  let nonBlank = false;
  for (let node = ast; ; node = node.encoding[node.encoding.length - 1].to) {
    for (const check of node.checks ?? []) {
      // The brand hook re-annotates the last check, which copies it.
      if (nonBlankFilters.has(check) || [...nonBlankFilters].some((filter) => filter.run === check.run)) nonBlank = true;
    }
    if (node.encoding === undefined) break;
    for (const link of node.encoding) trim ??= trimTransformations.get(link.transformation);
  }
  if (trim === undefined && !nonBlank) return undefined;
  return { ...(trim === undefined ? {} : { trim }), ...(nonBlank ? { nonBlank: true } : {}) };
}

/** Length and pattern checks on every node of a string's transformation chain before the encoded one. */
function decodedStringChecks(ast) {
  const out = {};
  for (let node = ast; node.encoding !== undefined; node = node.encoding[node.encoding.length - 1].to) {
    Object.assign(out, checkKeywords(node, "string"));
  }
  delete out.type;
  delete out.format;
  return out;
}

const isJsonDeclaration = (ast) =>
  ["effect/schema/Json", "effect/schema/MutableJson"].includes(ast.annotations?.representation?.id);

const passesThroughUnknown = (ast) => {
  for (let node = ast; ; ) {
    if (node.encoding === undefined) return false;
    node = node.encoding[node.encoding.length - 1].to;
    if (node._tag === "Unknown") return true;
  }
};

/** JSON Schema for a codec node wherever it is used: a reference when it has a name. */
function nodeSchema(ast, context) {
  const identity = identityOf(ast);
  const exported = exportedNames(ast);
  if (exported !== undefined) {
    const name = canonicalName(exported);
    const { file, schema } = exportsByName.get(name);
    return define(name, file, () => {
      const aliases = exported.filter((other) => other !== name);
      let built = shape(ast, { def: name, file, words: [] });
      // An optional use of an exported struct (`X.pipe(withDecodingDefault)`)
      // shares its identity, and must not become X's definition.
      if (schema.ast._tag === "Objects" && built.anyOf?.length === 2 && built.anyOf[1]["x-talia-undefined"] === true) {
        built = built.anyOf[0];
      }
      return { ...built, ...(aliases.length > 0 ? { "x-talia-aliases": aliases } : {}) };
    });
  }
  const brand = annotationsOf(ast)?.[BRAND_KEY];
  if (typeof brand === "string" && !builtinIdentities.has(identity)) {
    let name = inlineNames.get(identity);
    if (name === undefined) inlineNames.set(identity, (name = claimName(pascal(brand))));
    return define(name, context.file, () => shape(ast, { def: name, file: context.file, words: [] }));
  }
  return shape(ast, context);
}

/** Gives a schema upstream wrote inline a definition of its own, named after where it sits. */
function hoist(ast, context, build) {
  if (context.words.length === 0 && context.root !== true) return build(context);
  const identity = identityOf(ast);
  let name = inlineNames.get(identity);
  if (name === undefined) inlineNames.set(identity, (name = claimName(context.def + context.words.map(pascal).join(""))));
  return define(name, context.file, () => ({ ...build({ def: name, file: context.file, words: [] }), "x-talia-inline": true }));
}

function brandKeywords(ast) {
  const brand = annotationsOf(ast)?.[BRAND_KEY];
  if (typeof brand !== "string") return {};
  // `annotate` copies the node, so the hook may have seen either this node or its owner.
  const base = brandBases.get(SchemaAST.getContextOwner(ast)) ?? brandBases.get(ast);
  const baseNames = base === undefined ? undefined : namesByIdentity.get(identityOf(codecOf(base)));
  return { "x-talia-brand": brand, ...(baseNames === undefined ? {} : { "x-talia-brand-of": canonicalName(baseNames) }) };
}

// --- Comparing two candidate shapes ----------------------------------------------
function snapshot() {
  return { defs: { ...defs }, inlineNames: new Map(inlineNames), takenNames: new Set(takenNames), warnings: [...warnings] };
}
function restore(saved) {
  warnings.splice(0, warnings.length, ...saved.warnings);
  for (const name of Object.keys(defs)) if (!(name in saved.defs)) delete defs[name];
  for (const name of Object.keys(saved.defs)) defs[name] = saved.defs[name];
  inlineNames.clear();
  for (const [key, value] of saved.inlineNames) inlineNames.set(key, value);
  takenNames.clear();
  for (const name of saved.takenNames) takenNames.add(name);
}
/** Whether a shape has a free-form value in it, looking only into definitions made for it. */
function containsUnknown(schema, olderDefs, seen = new Set()) {
  if (typeof schema.$ref === "string") {
    const name = schema.$ref.slice("#/$defs/".length);
    if (name in olderDefs || seen.has(name)) return false;
    seen.add(name);
    return containsUnknown(defs[name], olderDefs, seen);
  }
  if (Array.isArray(schema.anyOf)) return schema.anyOf.some((member) => containsUnknown(member, olderDefs, seen));
  if (schema.type === "array") return [...(schema.prefixItems ?? []), ...(typeof schema.items === "object" ? [schema.items] : [])].some((item) => containsUnknown(item, olderDefs, seen));
  if (schema.type === "object") {
    return [...Object.values(schema.properties ?? {}), ...(typeof schema.additionalProperties === "object" ? [schema.additionalProperties] : [])].some((value) => containsUnknown(value, olderDefs, seen));
  }
  return schema.type === undefined && !("const" in schema) && !("enum" in schema) && !("not" in schema);
}
/** Whether `loose` says "any value" at a place where `typed` has a type. */
function hidesTypes(loose, typed, defsLoose, defsTyped, seen) {
  const deref = (schema, table) => {
    let out = schema;
    while (typeof out.$ref === "string") out = table[out.$ref.slice("#/$defs/".length)] ?? {};
    return out;
  };
  if (typeof loose.$ref === "string" && typeof typed.$ref === "string") {
    const key = `${loose.$ref}|${typed.$ref}`;
    if (seen.has(key)) return false;
    seen.add(key);
  }
  const left = deref(loose, defsLoose);
  const right = deref(typed, defsTyped);
  const free = (schema) => schema.type === undefined && !("const" in schema) && !("enum" in schema) && !("anyOf" in schema) && !("not" in schema);
  if (free(left)) return !free(right);
  if (free(right)) return false;
  const again = (a, b) => a !== undefined && b !== undefined && typeof a === "object" && typeof b === "object" && hidesTypes(a, b, defsLoose, defsTyped, seen);
  if (Array.isArray(left.anyOf) || Array.isArray(right.anyOf)) {
    const membersLeft = left.anyOf ?? [left];
    const membersRight = right.anyOf ?? [right];
    // Members keep their order on both sides; without that, compare every pair.
    if (membersLeft.length === membersRight.length) return membersLeft.some((member, index) => again(member, membersRight[index]));
    return membersLeft.some((member) => free(deref(member, defsLoose)) && membersRight.some((other) => !free(deref(other, defsTyped))));
  }
  if (left.type === "array" && right.type === "array") {
    return again(left.items, right.items) || (left.prefixItems ?? []).some((item, index) => again(item, right.prefixItems?.[index]));
  }
  if (left.type === "object" && right.type === "object") {
    for (const [name, property] of Object.entries(left.properties ?? {})) {
      if (again(property, right.properties?.[name])) return true;
    }
    return again(left.additionalProperties, right.additionalProperties);
  }
  return false;
}
/** How much a shape says beyond the JSON types: trimming, brands, defaults, unions told apart. */
function detailOf(schema, olderDefs, seen = new Set()) {
  if (Array.isArray(schema)) return schema.reduce((sum, item) => sum + detailOf(item, olderDefs, seen), 0);
  if (schema === null || typeof schema !== "object") return 0;
  let score = 0;
  if (typeof schema.$ref === "string") {
    const name = schema.$ref.slice("#/$defs/".length);
    // A definition upstream exports by name says more than an inline copy.
    if (exportsByName.has(name)) score += 1;
    if (!seen.has(name)) {
      seen.add(name);
      score += detailOf(defs[name], olderDefs, seen);
    }
  }
  // Trimming and defaults change what is written back, so a side that lost them
  // must not win on names and brands.
  if ("x-talia-string" in schema) score += schema["x-talia-string"].trim ? 1000 : 2;
  if ("x-talia-brand" in schema) score += 2;
  if ("default" in schema) score += 100;
  for (const value of Object.values(schema)) score += detailOf(value, olderDefs, seen);
  return score;
}

/** Whether every value `a` describes also fits `b`. Conservative: false when unsure. */
function isSubschema(a, b, defsA, defsB, seen) {
  const deref = (schema, table) => {
    let out = schema;
    while (typeof out.$ref === "string") out = table[out.$ref.slice("#/$defs/".length)] ?? {};
    return out;
  };
  if (typeof a.$ref === "string" && typeof b.$ref === "string") {
    const key = `${a.$ref}<${b.$ref}`;
    if (seen.has(key)) return true;
    seen.add(key);
    if (a.$ref === b.$ref && defsA[a.$ref.slice(8)] === defsB[b.$ref.slice(8)]) return true;
  }
  const left = deref(a, defsA);
  const right = deref(b, defsB);
  const free = (schema) => schema.type === undefined && !("const" in schema) && !("enum" in schema) && !("anyOf" in schema) && !("not" in schema);
  if (free(right)) return true;
  if (free(left)) return false;
  if (Array.isArray(left.anyOf)) return left.anyOf.every((member) => isSubschema(member, right, defsA, defsB, seen));
  if (Array.isArray(right.anyOf)) return right.anyOf.some((member) => isSubschema(left, member, defsA, defsB, seen));
  const values = (schema) => ("const" in schema ? [schema.const] : schema.enum);
  const typeOfValue = (value) => (value === null ? "null" : Number.isInteger(value) ? "integer" : typeof value);
  if (values(left) !== undefined) {
    if (values(right) !== undefined) return values(left).every((value) => values(right).includes(value));
    return values(left).every((value) => typeOfValue(value) === right.type || (typeOfValue(value) === "integer" && right.type === "number"));
  }
  if (values(right) !== undefined) return false;
  if (left.type !== right.type && !(left.type === "integer" && right.type === "number")) return false;
  if (left.type === "array") {
    if (left.prefixItems !== undefined || right.prefixItems !== undefined) return JSON.stringify(left) === JSON.stringify(right);
    return isSubschema(left.items ?? {}, right.items ?? {}, defsA, defsB, seen);
  }
  if (left.type === "object") {
    const leftProperties = left.properties ?? {};
    const rightProperties = right.properties ?? {};
    for (const name of right.required ?? []) if (!(left.required ?? []).includes(name)) return false;
    for (const [name, property] of Object.entries(leftProperties)) {
      const other = rightProperties[name] ?? (right.additionalProperties === false ? undefined : (right.additionalProperties ?? {}));
      if (other === undefined || !isSubschema(property, other, defsA, defsB, seen)) return false;
    }
    if (left.additionalProperties !== false && left.additionalProperties !== undefined) {
      if (right.additionalProperties === false) return false;
      return isSubschema(left.additionalProperties, right.additionalProperties ?? {}, defsA, defsB, seen);
    }
    return true;
  }
  return true;
}

/** The tag of a `ForwardCompatibleUnion`, when the node is one. */
function placeholderTag(ast) {
  if (ast._tag !== "Union") return undefined;
  for (const type of ast.types) {
    const encoded = lastEncoding(type);
    if (type._tag !== "Declaration" || encoded._tag !== "Objects") continue;
    const [only, ...others] = encoded.propertySignatures;
    if (only !== undefined && others.length === 0 && encoded.indexSignatures.length === 0 && lastEncoding(only.type)._tag === "String") return only.name;
  }
  return undefined;
}
/**
 * An array that upstream filters after decoding (`ForwardCompatibleUnionArray`
 * and the arrays of rows like it): the wire side knows an unknown member, and
 * the decoded side does not. Says where in an element the tag sits.
 */
function droppedMembers(ast) {
  if (ast._tag !== "Arrays" || ast.encoding === undefined) return undefined;
  const wire = lastEncoding(ast);
  if (wire._tag !== "Arrays" || wire.rest.length !== 1) return undefined;
  let element = wire.rest[0];
  while (element._tag === "Suspend") element = element.thunk();
  const direct = placeholderTag(element);
  if (direct !== undefined) return { path: [], tag: direct };
  for (const property of lastEncoding(element).propertySignatures ?? []) {
    const tag = placeholderTag(property.type);
    if (tag !== undefined) return { path: [property.name], tag };
  }
  return undefined;
}

/** JSON Schema for what a codec node looks like on the wire. */
function shape(ast, context) {
  const dropped = droppedMembers(ast);
  const out = plainShape(ast, context);
  return dropped === undefined ? out : { ...out, "x-talia-drops-unknown": dropped };
}

function plainShape(ast, context) {
  const hints = { ...brandKeywords(ast) };
  if (ast._tag === "Declaration") {
    const id = ast.annotations?.representation?.id;
    if (typeof id === "string") hints["x-talia-effect"] = id;
  }
  // A typed schema whose wire side is `unknown` is one of upstream's
  // forward-compatible wrappers: it reads anything and keeps what it can decode.
  // Describe the typed side, which is what a well-formed peer sends.
  if (ast._tag !== "Unknown" && ast._tag !== "Any" && ast._tag !== "Undefined" && passesThroughUnknown(ast)) {
    const typed = codecOf(SchemaAST.getContextOwner(ast));
    return { ...shape(typed, context), ...hints, "x-talia-lenient": true };
  }
  const encoded = lastEncoding(ast);
  // `ParsedJson.pipe(decodeTo(codec, ...))`: a typed schema behind an opaque
  // declaration. The transformation only rewrites values that opt in to a
  // compact form (`idTable`, `compactShell`, `sparseWire`), so the typed side is
  // the plain wire form. The compact forms are not described here.
  if (ast._tag !== "Declaration" && encoded._tag === "Declaration" && !isJsonDeclaration(encoded)) {
    const typed = codecOf(SchemaAST.getContextOwner(ast));
    return { ...shape(typed, context), ...hints, "x-talia-compact-wire": true };
  }
  if (ast._tag === "Undefined" || ast._tag === "Void") return { type: "null", "x-talia-undefined": true };
  if (hints["x-talia-effect"] === "effect/schema/Option" && encoded._tag === "Union") {
    // `{"_tag":"Some","value":x}` or `{"_tag":"None"}`. Kept inline so that the
    // value schema is visible where the Option is used.
    const hasValue = (member) => member.propertySignatures?.some((property) => property.name === "value");
    // Prefer the member as declared: its last encoding has lost the value's trimming.
    const some = encoded.types.find(hasValue) ?? encoded.types.map(lastEncoding).find(hasValue);
    const declared = ast.typeParameters?.[0];
    const valueAst = declared === undefined ? some.propertySignatures.find((property) => property.name === "value").type : codecOf(declared);
    const value = nodeSchema(valueAst, child(context, "Value"));
    const tag = (literal) => ({ const: literal });
    return {
      anyOf: [
        { type: "object", properties: { _tag: tag("Some"), value }, required: ["_tag", "value"], additionalProperties: false },
        { type: "object", properties: { _tag: tag("None") }, required: ["_tag"], additionalProperties: false },
      ],
      "x-talia-option": value,
    };
  }
  // A number with no finite check: a JSON number, or "NaN", "Infinity", "-Infinity".
  if (encoded._tag === "Union" && beforeLastEncoding(ast)?._tag === "Number") {
    return { type: "number", "x-talia-non-finite": true, ...hints };
  }
  const string = stringKeywords(ast);
  if (string !== undefined && encoded._tag === "String") hints["x-talia-string"] = string;
  // The checks of a trimmed string sit on the decoded side of its
  // transformation, not on the encoded node that `encodedShape` reads.
  if (encoded._tag === "String" && ast.encoding !== undefined) Object.assign(hints, decodedStringChecks(ast));
  // `catchEncoding`, `catchDecoding` and the other middlewares wrap the parser
  // and leave the shape alone, but the codec still records them as an encoding
  // whose far side is the fully encoded form. Following it would skip the node's
  // own children, and with them their trimming, brands, defaults and names.
  if (ast.encoding !== undefined && ast.encoding.every((link) => link.transformation?._tag === "Middleware")) {
    return { ...encodedShape(ast, context), ...hints };
  }
  // A structural schema decoded from a looser one, as in
  // `Source.pipe(Schema.decodeTo(Wire, ...))` where Source has `unknown` fields
  // so that old data still reads. When the loose side says `unknown` where the
  // typed side knows a type, and everything the typed side can encode to also
  // fits the loose side, the typed side is what upstream sends, so describe
  // that. Upstream's decoder accepts more than the result says.
  //
  // The wire side stays the answer whenever it hides nothing: the typed side of
  // `ForwardCompatibleArray(X)` is `Schema.toType(X)`, which has lost X's
  // trimming, brands and decoding defaults.
  if (ast.encoding !== undefined && ["Objects", "Arrays", "Union"].includes(ast._tag)) {
    const before = snapshot();
    // `withDecodingDefault` and its like link a node to a plain copy of its own
    // wire form, without the trimming, brands, defaults and names of what is
    // inside. Where both sides put the same thing on the wire, keep the one
    // that says more about it.
    const plain = encodedShape(encoded, context);
    const plainDefs = { ...defs };
    const plainScore = detailOf(plain, before.defs);
    restore(before);
    const own = encodedShape(ast, context);
    const ownDefs = { ...defs };
    const ownScore = detailOf(own, before.defs);
    restore(before);
    // Behind two transformations, the wire form between them says more than
    // either end: the far one is often `unknown`, the near one is `toType`.
    for (let index = ast.encoding.length - 2; index >= 0; index--) {
      const middle = encodedShape(ast.encoding[index].to, context);
      if (detailOf(middle, before.defs) >= ownScore && !hidesTypes(middle, own, defs, ownDefs, new Set())) {
        return { ...middle, ...hints };
      }
      restore(before);
    }
    const [ownValue, plainValue] = [stripUndefined(own) ?? own, stripUndefined(plain) ?? plain];
    if (
      ownScore > plainScore &&
      isSubschema(ownValue, plainValue, ownDefs, plainDefs, new Set()) &&
      isSubschema(plainValue, ownValue, plainDefs, ownDefs, new Set())
    ) {
      // Shaped again, so that its definitions are the ones kept.
      const kept = encodedShape(ast, context);
      // An `undefined` the plain side allows stays allowed.
      const optional = stripUndefined(plain) !== undefined && stripUndefined(own) === undefined;
      return optional ? { anyOf: [kept, { type: "null", "x-talia-undefined": true }], ...hints } : { ...kept, ...hints };
    }
    const loose = encodedShape(encoded, context);
    if (!containsUnknown(loose, before.defs)) return { ...loose, ...hints };
    const looseDefs = { ...defs };
    restore(before);
    const typed = nodeSchema(codecOf(SchemaAST.getContextOwner(ast)), context);
    // An optional key wraps either side in `| undefined`; compare what is inside.
    const [looseValue, typedValue] = [stripUndefined(loose) ?? loose, stripUndefined(typed) ?? typed];
    if (hidesTypes(looseValue, typedValue, looseDefs, defs, new Set()) && isSubschema(typedValue, looseValue, defs, looseDefs, new Set())) {
      const optional = stripUndefined(loose) !== undefined && stripUndefined(typed) === undefined;
      const value = optional ? { anyOf: [typed, { type: "null", "x-talia-undefined": true }] } : typed;
      return { ...value, ...hints, "x-talia-decode-lenient": true };
    }
    restore(before);
  }
  return { ...encodedShape(encoded, context), ...hints };
}

function encodedShape(ast, context) {
  switch (ast._tag) {
    case "String":
      return { type: "string", ...checkKeywords(ast, "string") };
    case "TemplateLiteral":
      return { type: "string", "x-talia-template-literal": true };
    case "Number": {
      const keywords = checkKeywords(ast, "number");
      return { type: "number", ...keywords };
    }
    case "Boolean":
      return { type: "boolean" };
    case "Null":
      return { type: "null" };
    case "Undefined":
    case "Void":
      return { type: "null", "x-talia-undefined": true };
    case "Literal":
      return { const: ast.literal };
    case "Enum":
      return hoist(ast, context, () => ({ enum: ast.enums.map(([, value]) => value) }));
    case "Unknown":
    case "Any":
      return {};
    case "ObjectKeyword":
      return { type: ["object", "array"] };
    case "Never":
      return { not: {} };
    case "Declaration": {
      const id = ast.annotations?.representation?.id;
      // The JSON side of `Schema.Unknown`: any JSON value.
      if (!isJsonDeclaration(ast)) {
        warn(`declaration without a JSON form at ${context.def}.${context.words.join(".")}: ${id ?? ast.annotations?.expected ?? "?"}`);
      }
      return {};
    }
    case "Suspend":
      return nodeSchema(ast.thunk(), context);
    case "Arrays":
      return arrayShape(ast, context);
    case "Objects":
      return hoist(ast, context, (inner) => objectShape(ast, inner));
    case "Union":
      return unionShape(ast, context);
    default:
      warn(`unhandled node ${ast._tag} at ${context.def}.${context.words.join(".")}`);
      return {};
  }
}

function arrayShape(ast, context) {
  const out = { type: "array", ...checkKeywords(ast, "array") };
  if (ast.elements.length > 0) {
    out.prefixItems = ast.elements.map((element, index) => nodeSchema(element, child(context, `Item${index}`)));
    const required = ast.elements.filter((element) => !SchemaAST.isOptional(lastEncoding(element))).length;
    if (required > 0) out.minItems = required;
  }
  if (ast.rest.length === 0) {
    out.items = false;
  } else {
    if (ast.rest.length > 1) warn(`array with ${ast.rest.length} rest elements at ${context.def}`);
    const item = nodeSchema(ast.rest[0], child(context, "Item", { arrayItem: true }));
    // ForwardCompatibleArray: unknown elements are dropped on decode.
    if (item["x-talia-forward-compatible-element"] === true) {
      delete item["x-talia-forward-compatible-element"];
      out["x-talia-forward-compatible"] = "array";
    }
    out.items = item;
    // `Array(UndefinedOr(X))` is the decoded side of a ForwardCompatibleArray
    // that sits behind another transformation: undecodable elements go.
    if (Array.isArray(item.anyOf) && item.anyOf.length === 2 && item.anyOf[1]["x-talia-undefined"] === true) {
      out.items = item.anyOf[0];
      out["x-talia-forward-compatible"] = "array";
    }
  }
  return out;
}

function objectShape(ast, context) {
  const out = { type: "object" };
  const properties = {};
  const required = [];
  for (const property of ast.propertySignatures) {
    if (typeof property.name !== "string") {
      warn(`non-string property name at ${context.def}`);
      continue;
    }
    const encoded = lastEncoding(property.type);
    const encodedOptional = SchemaAST.isOptional(encoded);
    const schema = { ...nodeSchema(property.type, child(context, property.name)) };
    // `Schema.optional(X)` is `X | undefined` under an optional key. The codec
    // writes an explicit `undefined` as null, so keep that apart from a real
    // `NullOr`.
    const stripped = stripUndefined(schema);
    const final = stripped ?? schema;
    if (stripped !== undefined) final["x-talia-undefined-or"] = true;
    if (!encodedOptional) {
      required.push(property.name);
    } else {
      const probed = probeAbsent(property, context);
      Object.assign(final, probed);
      // Whoever builds the value may leave such a key unset, and the encoder
      // then writes no key; after any decode it holds the default.
      if ("default" in probed && SchemaAST.toType(property.type).context?.isOptional === true) {
        final["x-talia-may-be-unset"] = true;
      }
    }
    properties[property.name] = final;
  }
  if (ast.propertySignatures.length > 0) out.properties = properties;
  if (required.length > 0) out.required = required;
  if (ast.indexSignatures.length === 0) {
    out.additionalProperties = false;
  } else {
    if (ast.indexSignatures.length > 1) warn(`object with ${ast.indexSignatures.length} index signatures at ${context.def}`);
    const [signature] = ast.indexSignatures;
    const key = nodeSchema(signature.parameter, child(context, "Key"));
    if (key.type !== "string" || Object.keys(key).some((keyword) => keyword !== "type")) out.propertyNames = key;
    out.additionalProperties = nodeSchema(signature.type, child(context, "Value"));
  }
  return out;
}

/** Removes the `undefined` member of a union; undefined when there is none. */
function stripUndefined(schema) {
  if (schema["x-talia-undefined"] === true || !Array.isArray(schema.anyOf)) return undefined;
  const rest = schema.anyOf.filter((member) => member["x-talia-undefined"] !== true);
  if (rest.length === schema.anyOf.length) return undefined;
  const { anyOf: _, ...others } = schema;
  return rest.length === 1 ? { ...others, ...rest[0] } : { ...others, anyOf: rest };
}

/**
 * What an absent key decodes to, for a key that is optional on the wire but
 * always present after decoding. Found by running upstream's decoder.
 */
function probeAbsent(property, context) {
  try {
    const struct = Schema.Struct({ key: Schema.make(property.type) });
    const decoded = Schema.decodeUnknownSync(struct)({});
    const encoded = Schema.encodeUnknownSync(struct)(decoded);
    if (!("key" in decoded) || decoded.key === undefined) return nullReadsAsValue(struct);
    if ("key" in encoded) {
      const fallback = JSON.stringify(encoded.key);
      return { default: JSON.parse(fallback), ...(nullReadsAs(struct, fallback) ? { "x-talia-null-as-default": true } : {}) };
    }
    if (decoded.key === null) return { "x-talia-omitted-when-null": true };
    warn(`absent key decodes to a value that encodes as absent at ${context.def}.${property.name}`);
    return {};
  } catch (cause) {
    warn(`could not find the decoding default at ${context.def}.${property.name}: ${String(cause?.message ?? cause).split("\n")[0]}`);
    return {};
  }
}

/** What upstream's decoder makes of `{"key": null}` when that is a value and not null or nothing. */
function nullReadsAsValue(struct) {
  try {
    const codec = Schema.toCodecJson(struct);
    const encoded = Schema.encodeUnknownSync(codec)(Schema.decodeUnknownSync(codec)({ key: null }));
    return encoded.key === null || encoded.key === undefined ? {} : { "x-talia-null-reads": JSON.parse(JSON.stringify(encoded.key)) };
  } catch {
    return {};
  }
}

/** Whether upstream's decoder reads `{"key": null}` as it reads an absent key. */
function nullReadsAs(struct, fallback) {
  try {
    const codec = Schema.toCodecJson(struct);
    const encoded = Schema.encodeUnknownSync(codec)(Schema.decodeUnknownSync(codec)({ key: null }));
    return fallback !== "null" && JSON.stringify(encoded.key) === fallback;
  } catch {
    return false;
  }
}

function unionShape(ast, context) {
  const members = [];
  let forwardCompatibleElement = false;
  let forwardCompatibleTag;
  for (const [index, type] of ast.types.entries()) {
    const encoded = lastEncoding(type);
    // ForwardCompatibleArray's catch-all element. On the wire side the union is
    // `element | unknown`; decoding turns anything that is not an element into
    // undefined and then drops it.
    if (context.arrayItem === true && ast.types.length === 2 && (type._tag === "Unknown" || (type._tag === "Undefined" && passesThroughUnknown(type)))) {
      forwardCompatibleElement = true;
      continue;
    }
    // ForwardCompatibleUnion's catch-all member: an `instanceOf` declaration
    // whose wire side is an object holding only the tag, as a free string.
    if (type._tag === "Declaration" && encoded._tag === "Objects" && ast.types.length > 1) {
      const [only, ...others] = encoded.propertySignatures;
      if (only !== undefined && others.length === 0 && encoded.indexSignatures.length === 0 && lastEncoding(only.type)._tag === "String") {
        forwardCompatibleTag = only.name;
        continue;
      }
    }
    if (encoded._tag === "Never") continue;
    members.push({ type, index });
  }
  const isNullish = (type) => ["Null", "Undefined", "Void"].includes(type._tag);
  const real = members.filter(({ type }) => !isNullish(type));
  const build = (inner) => {
    const schemas = members.map(({ type, index }) => {
      // A union that only adds null or undefined to one thing, and a member that
      // is itself a union, add no word of their own to the names below them.
      const encodedMember = lastEncoding(type);
      if (isNullish(type)) return nodeSchema(type, inner);
      const nested = encodedMember._tag === "Union" || encodedMember._tag === "Suspend";
      // At the top of a definition a member needs a word, or it would have no name.
      if (inner.words.length === 0 && inner.root !== true && (nested || real.length <= 1)) {
        return nodeSchema(type, child(inner, real.length <= 1 ? "Value" : memberWord(type, index)));
      }
      return nodeSchema(type, real.length <= 1 || nested ? inner : child(inner, memberWord(type, index)));
    });
    const out = {};
    if (forwardCompatibleTag !== undefined) out["x-talia-forward-compatible"] = { union: forwardCompatibleTag };
    if (forwardCompatibleElement) out["x-talia-forward-compatible-element"] = true;
    if (schemas.length === 1) return { ...schemas[0], ...out };
    if (schemas.every((schema) => "const" in schema && Object.keys(schema).length === 1)) {
      return { enum: schemas.map((schema) => schema.const), ...out };
    }
    // A member that is itself a plain union adds nothing of its own.
    const flat = [];
    for (const schema of schemas.flatMap((member) =>
      Array.isArray(member.anyOf) && Object.keys(member).length === 1 ? member.anyOf : [member],
    )) {
      // The same schema can arrive twice, for one through an error union and its middleware.
      if (!flat.some((seen) => JSON.stringify(seen) === JSON.stringify(schema))) flat.push(schema);
    }
    return flat.length === 1 ? { ...flat[0], ...out } : { anyOf: flat, ...out };
  };
  // Unions get a name of their own unless they only add null or undefined to
  // one thing.
  if (real.length <= 1) return build(context);
  return hoist(ast, context, build);
}

function memberWord(type, index) {
  const encoded = lastEncoding(type);
  if (encoded._tag === "Objects") {
    for (const tag of ["type", "kind", "_tag"]) {
      const property = encoded.propertySignatures.find((candidate) => candidate.name === tag);
      const literal = property === undefined ? undefined : lastEncoding(property.type);
      if (literal?._tag === "Literal" && typeof literal.literal === "string") return literal.literal;
    }
  }
  if (["Null", "Undefined", "Void"].includes(type._tag)) return "Null";
  return `Variant${index}`;
}

// --- Roots ----------------------------------------------------------------------
const extraRoots = JSON.parse(fs.readFileSync(path.join(here, "roots.json"), "utf8")).roots;
const rootContext = (name, file) => ({ def: name, file, words: [] });

function rootSchema(schema, wantedName, file) {
  const codec = codecOf(schema.ast);
  const identity = identityOf(codec);
  if (namesByIdentity.has(identity)) return nodeSchema(codec, rootContext(wantedName, file));
  const encoded = lastEncoding(codec);
  // Only objects and unions need a name of their own; scalars stay inline.
  if (encoded._tag !== "Objects" && encoded._tag !== "Union" && encoded._tag !== "Enum") {
    return shape(codec, rootContext(wantedName, file));
  }
  return shape(codec, { def: wantedName, file, words: [], root: true });
}

for (const name of extraRoots) {
  const entry = exportsByName.get(name);
  if (entry === undefined) throw new Error(`contracts-export: roots.json names ${name}, which contracts does not export`);
  if (entry.codec === undefined) throw new Error(`contracts-export: ${name} has no JSON form: ${entry.unsupported}`);
  if (builtinAliases.has(name)) continue;
  nodeSchema(entry.codec, rootContext(name, entry.file));
}

const methods = [];
for (const rpc of WsRpcGroup.requests.values()) {
  const method = rpc._tag;
  const key = methodKeys.get(method);
  if (key === undefined) throw new Error(`contracts-export: no WS_METHODS key for ${method}`);
  const orchestration = method.startsWith("orchestration.");
  const base = (orchestration ? "Orchestration" : "") + pascal(key);
  const file = orchestration ? "orchestrationV2.ts" : "rpc.ts";
  const stream = RpcSchema.isStreamSchema(rpc.successSchema);
  // What `Rpc.exitSchema` puts in a failed Exit: the method's own error, the
  // stream's error and the errors of the middleware on the group.
  const failures = new Set([rpc.errorSchema]);
  if (stream) failures.add(rpc.successSchema.error);
  for (const middleware of rpc.middlewares) failures.add(middleware.error);
  const entry = { method, key, name: base, stream };
  entry.payload = rootSchema(rpc.payloadSchema, `${base}Payload`, file);
  entry.success = stream
    ? rootSchema(rpc.successSchema.success, `${base}Item`, file)
    : rootSchema(rpc.successSchema, `${base}Success`, file);
  entry.error = rootSchema(Schema.Union([...failures]), `${base}Error`, file);
  methods.push(entry);
}

// Comparing candidate shapes can leave definitions nothing refers to.
{
  const reachable = new Set();
  const visit = (value) => {
    if (Array.isArray(value)) return value.forEach(visit);
    if (value === null || typeof value !== "object") return;
    if (typeof value.$ref === "string") {
      const name = value.$ref.slice("#/$defs/".length);
      if (!reachable.has(name)) {
        reachable.add(name);
        visit(defs[name]);
      }
    }
    Object.values(value).forEach(visit);
  };
  visit(methods);
  for (const name of extraRoots) if (name in defs) visit({ $ref: `#/$defs/${name}` });
  for (const name of Object.keys(defs)) if (!reachable.has(name)) delete defs[name];
}

// --- The surface list -------------------------------------------------------------
//
// Everything upstream's server takes and stores, by name, for tools that count
// what talia serves (`surface.json`).

/** The `type` literals of a union of tagged structs, in upstream's order. */
function typeLiterals(ast, where) {
  if (ast._tag === "Suspend") return typeLiterals(ast.thunk(), where);
  if (ast._tag === "Union") return ast.types.flatMap((member) => typeLiterals(member, where));
  const property = ast._tag === "Objects" ? ast.propertySignatures.find(({ name }) => name === "type") : undefined;
  const literals = property && (property.type._tag === "Union" ? property.type.types : [property.type]);
  if (!literals?.every(({ _tag }) => _tag === "Literal")) {
    throw new Error(`contracts-export: a member of ${where} has no literal type`);
  }
  return literals.map(({ literal }) => literal);
}

const tagged = (unions) =>
  unions.flatMap(([union, schema]) => {
    if (schema === undefined) throw new Error(`contracts-export: ${union} was not found`);
    return [...new Set(typeLiterals(SchemaAST.toType(schema.ast), union))].map((type) => ({ type, union }));
  });
const exportedUnion = (name) => [name, exportsByName.get(name)?.schema];

/** A method's payload, success or error as a type name. */
function typeName(node) {
  if (node.$ref !== undefined) return node.$ref.slice("#/$defs/".length);
  if (node.anyOf !== undefined) return node.anyOf.map(typeName).join(" | ");
  if (node.const !== undefined) return JSON.stringify(node.const);
  if (node.type === "array") {
    const item = typeName(node.items);
    return item.includes(" | ") ? `(${item})[]` : `${item}[]`;
  }
  if (typeof node.type === "string") return node.type;
  throw new Error(`contracts-export: no type name for ${JSON.stringify(node)}`);
}

const { CLIENT_GUARDED_RPC_SCOPES: scopes } = await import(
  pathToFileURL(path.join(contractsDir, "src/clientRpcPermissions.ts")).href
);
for (const method of Object.keys(scopes)) {
  if (!methods.some((entry) => entry.method === method)) {
    throw new Error(`contracts-export: a scope is named for ${method}, which is no method`);
  }
}

const surface = {
  methods: methods.map(({ method, stream, payload, success, error }) => ({
    method,
    stream,
    payload: typeName(payload),
    success: typeName(success),
    error: typeName(error),
    scope: scopes[method] ?? null,
  })),
  commands: tagged([
    exportedUnion("OrchestrationV2Command"),
    [INTERNAL_COMMANDS, globalThis.__taliaInternalCommands],
    exportedUnion("ProjectMutation"),
  ]),
  events: tagged([exportedUnion("OrchestrationV2DomainEvent"), exportedUnion("ApplicationProjectEvent")]),
};

// --- Output -----------------------------------------------------------------------
const sortKeys = (value) =>
  Array.isArray(value)
    ? value.map(sortKeys)
    : value !== null && typeof value === "object"
      ? Object.fromEntries(Object.keys(value).map((key) => [key, sortKeys(value[key])]))
      : value;
const sortedDefs = Object.fromEntries(Object.keys(defs).sort().map((name) => [name, sortKeys(defs[name])]));
const commit = fs.existsSync(path.join(upstream, ".git"))
  ? (await import("node:child_process")).execFileSync("git", ["-C", upstream, "rev-parse", "HEAD"], { encoding: "utf8" }).trim()
  : "unknown";

fs.mkdirSync(outDir, { recursive: true });
const write = (file, value) => fs.writeFileSync(path.join(outDir, file), `${JSON.stringify(value, null, 1)}\n`);
write("contracts.schema.json", {
  $schema: "https://json-schema.org/draft/2020-12/schema",
  $comment: "Generated by tools/contracts-export/export.mjs from upstream's Effect schemas. Do not edit.",
  $defs: sortedDefs,
});
write("rpc.json", { methods });
// One row per line, so that a new pin reads as a list of what changed.
const rows = (list) => list.map((row) => `  ${JSON.stringify(row)}`).join(",\n");
fs.writeFileSync(
  path.join(outDir, "surface.json"),
  `{\n "$comment": "Generated by tools/contracts-export/export.mjs from upstream's contracts. Do not edit.",\n "commit": ${JSON.stringify(commit)},\n${Object.entries(
    surface,
  )
    .map(([name, list]) => ` "${name}": [\n${rows(list)}\n ]`)
    .join(",\n")}\n}\n`,
);
write("aliases.json", {
  $comment: "Exports that are one of Effect's own schemas under another name; they have no definition of their own.",
  aliases: Object.fromEntries(
    [...builtinAliases].map(([name, entry]) => [name, shape(entry.codec, rootContext(name, entry.file))]),
  ),
});
write("upstream.json", {
  repository: "pingdotgg/t3code",
  commit,
  effect: effectVersion,
  node: process.version,
  definitions: Object.keys(sortedDefs).length,
  methods: methods.length,
  contractsExports: exportsByName.size,
});
fs.writeFileSync(path.join(outDir, "export-warnings.txt"), warnings.length === 0 ? "" : `${warnings.join("\n")}\n`);

// Schemas upstream exports that neither an RPC nor a root reaches, so that what is
// missing is written down and not just absent.
const exported = new Set([...Object.keys(sortedDefs), ...builtinAliases.keys()]);
for (const def of Object.values(sortedDefs)) for (const alias of def["x-talia-aliases"] ?? []) exported.add(alias);
const unreachedByFile = new Map();
for (const [name, entry] of exportsByName) {
  if (exported.has(name)) continue;
  if (!unreachedByFile.has(entry.file)) unreachedByFile.set(entry.file, []);
  unreachedByFile.get(entry.file).push(name);
}
const unreachedCount = [...unreachedByFile.values()].reduce((sum, names) => sum + names.length, 0);
fs.writeFileSync(
  path.join(outDir, "not-exported.txt"),
  [
    `# ${unreachedCount} of the ${exportsByName.size} schemas that packages/contracts exports are not in contracts.schema.json:`,
    "# no WebSocket RPC and no root in tools/contracts-export/roots.json reaches them. Add a root to export one.",
    ...[...unreachedByFile.keys()].sort().flatMap((file) => ["", `## ${file}`, ...unreachedByFile.get(file).sort()]),
    "",
  ].join("\n"),
);
console.error(
  `contracts-export: ${Object.keys(sortedDefs).length} definitions, ${methods.length} methods, ${surface.commands.length} commands, ${surface.events.length} events, ${warnings.length} warnings`,
);

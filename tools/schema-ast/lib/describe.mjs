// Turns the Effect ASTs talia needs into one table of nodes. The format is read
// by `crates/talia-schema/src/ast.rs` and documented in `../README.md`.
import * as fs from "node:fs";
import * as path from "node:path";

import { captures } from "./closures.mjs";
import { getters, pinned, pinnedFiles, predicates, sourceHash } from "./functions.mjs";

/** A JavaScript value as JSON. `{"$": ...}` stands for what JSON cannot say. */
export function makeLiteral(up) {
  const { Option, DateTime, Duration } = up;
  const literal = (value) => {
    if (value === undefined) return { $: "undefined" };
    if (value === null || typeof value === "boolean" || typeof value === "string") return value;
    if (typeof value === "number") {
      return Number.isFinite(value) && !Object.is(value, -0) ? value : { $: "number", v: Object.is(value, -0) ? "-0" : String(value) };
    }
    if (Array.isArray(value)) return value.map(literal);
    if (Option.isOption(value)) return Option.isSome(value) ? { $: "some", v: literal(value.value) } : { $: "none" };
    if (DateTime.isDateTime(value)) return { $: "dateTime", v: DateTime.toEpochMillis(value) };
    if (Duration.isDuration(value)) return { $: "duration", v: Duration.toMillis(value) };
    if (typeof value !== "object") throw new Error(`schema-ast: cannot write the value ${String(value)}`);
    const out = {};
    for (const [key, entry] of Object.entries(value)) {
      if (key === "$") throw new Error('schema-ast: a value has a "$" key');
      out[key] = literal(entry);
    }
    return out;
  };
  return literal;
}

const builtInChecks = {
  "effect/schema/isMaxLength": (p) => ({ k: "maxLength", n: p.maxLength }),
  "effect/schema/isMinLength": (p) => ({ k: "minLength", n: p.minLength }),
  "effect/schema/isMaxCodePoints": (p) => ({ k: "maxCodePoints", n: p.maxCodePoints }),
  "effect/schema/isMinCodePoints": (p) => ({ k: "minCodePoints", n: p.minCodePoints }),
  "effect/schema/isInt": () => ({ k: "int" }),
  "effect/schema/isFinite": () => ({ k: "finite" }),
  "effect/schema/isTrimmed": () => ({ k: "trimmed" }),
  "effect/schema/isPattern": (p) => ({ k: "pattern", source: p.source, flags: p.flags }),
  "effect/schema/isMaxProperties": (p) => ({ k: "maxProperties", n: p.maxProperties }),
  "effect/schema/isBetween": (p) => ({
    k: "between",
    min: p.minimum,
    max: p.maximum,
    xmin: p.exclusiveMinimum ? true : undefined,
    xmax: p.exclusiveMaximum ? true : undefined,
  }),
  "effect/schema/isGreaterThan": (p) => ({ k: "greaterThan", n: p.exclusiveMinimum }),
  "effect/schema/isGreaterThanOrEqualTo": (p) => ({ k: "atLeast", n: p.minimum }),
  "effect/schema/isLessThan": (p) => ({ k: "lessThan", n: p.exclusiveMaximum }),
  "effect/schema/isLessThanOrEqualTo": (p) => ({ k: "atMost", n: p.maximum }),
};

/** The built-in checks whose pattern is only in their closure. */
const closurePatterns = new Set(["effect/schema/isUUID", "effect/schema/isGUID"]);

const declarations = {
  "effect/schema/Json": "json",
  "effect/schema/Option": "option",
  "effect/schema/Redacted": "redacted",
  "effect/schema/DateTimeUtc": "dateTime",
  "effect/schema/Duration": "duration",
  "effect/schema/Uint8Array": "bytes",
};

export async function describe(up, upstreamDir) {
  const { SchemaAST, Schema, getExpected } = up;
  const literal = makeLiteral(up);

  const nodes = [];
  const ids = new Map();
  const queue = [];
  const pins = new Map();
  const usage = new Map();
  const count = (kind) => usage.set(kind, (usage.get(kind) ?? 0) + 1);

  /** The id of `ast`; its node is filled in when the queue reaches it. */
  const visit = (ast) => {
    let id = ids.get(ast);
    if (id === undefined) {
      id = nodes.length;
      ids.set(ast, id);
      nodes.push(undefined);
      queue.push(ast);
    }
    return id;
  };

  const ctx = {
    up,
    visit,
    literal,
    pin: (name, fn) => {
      const hash = sourceHash(fn);
      const previous = pins.get(name);
      if (previous !== undefined && previous.hash !== hash) throw new Error(`schema-ast: two helpers are called ${name}`);
      pins.set(name, { hash, fn });
    },
  };

  const functionSpec = async (table, fn, what, where) => {
    const hash = sourceHash(fn);
    const make = table[hash];
    if (make === undefined) {
      throw new Error(`schema-ast: a new ${what} in ${where} (hash ${hash}); port it and name it:\n${fn}`);
    }
    return make(fn, ctx);
  };

  const describeCheck = async (check, ast) => {
    const annotations = check.annotations ?? {};
    const expected = (c) =>
      typeof c.annotations?.expected === "string"
        ? c.annotations.expected
        : c._tag === "Filter"
          ? "<filter>"
          : c.checks.map(expected).join(" & ");
    const common = {
      e: expected(check),
      m: typeof annotations.message === "string" ? annotations.message : undefined,
      a: check.aborted ? 1 : undefined,
    };
    if (check._tag === "FilterGroup") {
      const of = [];
      for (const inner of check.checks) of.push(await describeCheck(inner, ast));
      return { k: "group", of, ...common };
    }
    const id = annotations.representation?.id;
    if (id !== undefined) {
      count(`check ${id}`);
      if (builtInChecks[id] !== undefined) return { ...builtInChecks[id](annotations.representation.payload), ...common };
      if (closurePatterns.has(id)) {
        const { filter } = await captures(check.run, ["filter"]);
        const { copy } = await captures(filter, ["copy"]);
        return { k: "pattern", source: copy.source, flags: copy.flags, ...common };
      }
      throw new Error(`schema-ast: the built-in check ${id} is not covered`);
    }
    const { filter } = await captures(check.run, ["filter"]);
    const spec = await functionSpec(predicates, filter, "check", getExpected(ast));
    count(`predicate ${spec.f}`);
    return { k: "custom", ...spec, ...common };
  };

  const describeChecks = async (checks, ast) => {
    if (checks === undefined) return undefined;
    const out = [];
    for (const check of checks) out.push(await describeCheck(check, ast));
    return out;
  };

  // `catchDecoding` and `catchEncoding` are told apart by what they answer.
  const describeMiddleware = (decode) => {
    const { Effect, Option, Exit, SchemaIssue } = up;
    const run = (effect) => {
      const exit = Effect.runSyncExit(decode(effect, {}));
      if (!Exit.isSuccess(exit)) return "fails";
      return Option.isSome(exit.value) ? { some: literal(exit.value.value) } : "none";
    };
    const passed = run(Effect.succeed(Option.some("passed")));
    const failed = run(Effect.fail(new SchemaIssue.InvalidValue(undefined)));
    if (passed?.some !== "passed") throw new Error(`schema-ast: a middleware changes what it is given: ${decode}`);
    if (failed === "fails") return null;
    return failed === "none" ? { f: "catch", m: 1 } : { f: "catch", v: failed.some, m: 1 };
  };

  const describeGetter = async (transformation, where) => {
    if (transformation._tag === "Middleware") return describeMiddleware(transformation.decode);
    const getter = transformation.decode;
    if (getter._tag === "Passthrough") return null;
    const spec = await functionSpec(getters, getter.transform, "transformation", where);
    if (spec === null) return null;
    count(`transformation ${spec.f}`);
    // These see a missing value; the others pass it on untouched.
    if (getter._tag === "TransformOptional" || getter._tag === "TransformOptionalEffect") spec.m = 1;
    return spec;
  };

  const describeDeclaration = (ast) => {
    const annotations = ast.annotations ?? {};
    const node = { t: "declaration" };
    if (annotations["~constructor"] !== undefined) {
      node.d = "class";
      const sentinels = annotations["~sentinels"];
      if (sentinels !== undefined) node.s = sentinels.map((s) => [s.key, s.literal]);
    } else if (annotations.representation !== undefined) {
      node.d = declarations[annotations.representation.id];
      if (node.d === undefined) throw new Error(`schema-ast: declaration ${annotations.representation.id} is not covered`);
    } else if (annotations.toCodecJson !== undefined) {
      // `ParsedJson`: it takes anything.
      if (!Schema.is(Schema.make(ast))(Symbol.for("anything"))) throw new Error("schema-ast: unknown declaration");
      node.d = "anything";
    } else {
      const { UnknownUnionMember } = up.contracts;
      if (!Schema.is(Schema.make(ast))(new UnknownUnionMember("tag", "value"))) {
        throw new Error("schema-ast: unknown declaration");
      }
      node.d = "unknownMember";
    }
    if (node.d === "option" || node.d === "redacted") node.tp = ast.typeParameters.map(visit);
    count(`declaration ${node.d}`);
    return node;
  };

  const describeNode = async (ast) => {
    const context = ast.context;
    const node = {
      t: ast._tag.toLowerCase(),
      e: getExpected(ast),
      m: typeof ast.annotations?.message === "string" ? ast.annotations.message : undefined,
      o: context?.isOptional ? 1 : undefined,
      mk: context?.annotations?.messageMissingKey,
    };
    count(`node ${ast._tag}`);
    if (ast.annotations?.messageUnexpectedKey !== undefined) throw new Error("schema-ast: messageUnexpectedKey is not covered");

    // The template literal parser is a whole parser of its own.
    switch (ast._tag) {
      case "String":
      case "Number":
      case "Boolean":
      case "Null":
      case "Undefined":
      case "Void":
      case "Never":
      case "Unknown":
      case "Any":
        break;
      case "Literal":
        node.v = literal(ast.literal);
        break;
      case "Objects":
        node.p = ast.propertySignatures.map((p) => {
          if (typeof p.name !== "string") throw new Error("schema-ast: a property name is not a string");
          return [p.name, visit(p.type)];
        });
        node.x = ast.indexSignatures.map((index) => {
          if (index.merge !== undefined) throw new Error("schema-ast: a key merge is not covered");
          if (index.parameter === SchemaAST.string) return { v: visit(index.type) };
          const key = SchemaAST.parameterFromPropertyKey(index.parameter);
          const filter = SchemaAST.parameterFromPropertyKey(SchemaAST.toEncoded(index.parameter));
          for (const part of [key, filter]) {
            if (part._tag !== "String") throw new Error(`schema-ast: a ${part._tag} record key is not covered`);
          }
          return { k: visit(key), f: visit(filter), v: visit(index.type) };
        });
        break;
      case "Arrays":
        if (ast.rest.length > 1) throw new Error("schema-ast: elements after a rest element are not covered");
        node.el = ast.elements.map(visit);
        node.r = ast.rest.map(visit);
        break;
      case "Union":
        node.u = ast.types.map(visit);
        node.one = ast.options?.mode === "oneOf" ? 1 : undefined;
        break;
      case "Suspend":
        node.to = visit(ast.thunk());
        break;
      case "TemplateLiteral":
        node.t = "template";
        node.parts = ast.encodedParts.map((part) => {
          if (part._tag === "Literal") return { l: String(part.literal) };
          if (part._tag !== "String") throw new Error(`schema-ast: a ${part._tag} template part is not covered`);
          return { n: visit(part) };
        });
        break;
      case "Declaration":
        Object.assign(node, describeDeclaration(ast));
        break;
      default:
        throw new Error(`schema-ast: the AST node ${ast._tag} is not covered`);
    }

    node.c = await describeChecks(ast.checks, ast);
    node.ec = await describeChecks(ast.encodingChecks, ast);
    if (ast.encoding !== undefined) {
      node.n = [];
      for (const link of ast.encoding) {
        node.n.push([await describeGetter(link.transformation, getExpected(ast)), visit(link.to)]);
      }
    }
    return node;
  };

  const roots = new Map();
  for (const root of up.roots) {
    const options =
      root.options === undefined
        ? undefined
        : {
            a: root.options.errors === "all" ? 1 : undefined,
            x: root.options.onExcessProperty === "error" ? 1 : undefined,
          };
    roots.set(root.name, [visit(root.ast), visit(SchemaAST.flip(root.ast)), options]);
  }
  for (let i = 0; i < queue.length; i++) {
    nodes[ids.get(queue[i])] = await describeNode(queue[i]);
  }

  // Helpers no function hash covers.
  for (const name of Object.keys(pinned)) {
    const seen = pins.get(name);
    if (seen === undefined) throw new Error(`schema-ast: the helper ${name} was not seen`);
    if (seen.hash !== pinned[name]) {
      throw new Error(`schema-ast: ${name} changed (hash ${seen.hash}); port it and update its hash:\n${seen.fn}`);
    }
  }
  for (const [file, hash] of Object.entries(pinnedFiles)) {
    const found = sourceHash(fs.readFileSync(path.join(upstreamDir, file), "utf8"));
    if (found !== hash) throw new Error(`schema-ast: ${file} changed (hash ${found}); port it and update its hash`);
  }

  return { ...compact(nodes, roots), usage };
}

const childKeys = (node) => {
  const slots = [];
  const slot = (object, key) => slots.push([object, key]);
  node.p?.forEach((property) => slot(property, 1));
  node.x?.forEach((index) => {
    for (const key of ["k", "f", "v"]) if (index[key] !== undefined) slot(index, key);
  });
  for (const list of [node.el, node.r, node.u, node.tp]) list?.forEach((_, i) => slot(list, i));
  if (node.to !== undefined) slot(node, "to");
  node.parts?.forEach((part) => {
    if (part.n !== undefined) slot(part, "n");
  });
  node.n?.forEach((link) => {
    slot(link, 1);
    if (link[0]?.s !== undefined) slot(link[0], "s");
  });
  return slots;
};

/**
 * Merges nodes that behave the same (partition refinement, so recursive schemas
 * merge too) and numbers them in the order the sorted roots reach them.
 */
function compact(nodes, roots) {
  const shape = nodes.map((node) => {
    const copy = structuredClone(node);
    for (const [object, key] of childKeys(copy)) object[key] = -1;
    return JSON.stringify(copy);
  });
  const children = nodes.map((node) => childKeys(node).map(([object, key]) => object[key]));
  const numbered = (signatures) => {
    const seen = new Map();
    return signatures.map((signature) => {
      let id = seen.get(signature);
      if (id === undefined) seen.set(signature, (id = seen.size));
      return id;
    });
  };
  let classes = numbered(shape);
  for (;;) {
    const next = numbered(classes.map((own, i) => `${own}:${children[i].map((child) => classes[child]).join(",")}`));
    const done = new Set(next).size === new Set(classes).size;
    classes = next;
    if (done) break;
  }

  const representative = new Map();
  classes.forEach((id, i) => {
    if (!representative.has(id)) representative.set(id, i);
  });
  const order = new Map();
  const queue = [];
  const place = (old) => {
    const id = classes[old];
    let position = order.get(id);
    if (position === undefined) {
      order.set(id, (position = queue.length));
      queue.push(representative.get(id));
    }
    return position;
  };
  const table = {};
  for (const name of [...roots.keys()].sort()) {
    const [decode, encode, options] = roots.get(name);
    table[name] = options === undefined ? [place(decode), place(encode)] : [place(decode), place(encode), options];
  }
  const out = [];
  for (let i = 0; i < queue.length; i++) {
    const node = structuredClone(nodes[queue[i]]);
    for (const [object, key] of childKeys(node)) object[key] = place(object[key]);
    out.push(node);
  }
  return { nodes: out, roots: table };
}

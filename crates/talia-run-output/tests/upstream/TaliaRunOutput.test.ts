// Records what upstream's runOutput.ts makes of schemas, messages and submitted values, for
// `cargo test` to compare with: a set written by hand, and a set made by chance from a fixed seed.
import { it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as Result from "effect/Result";
import * as NodeFS from "node:fs";

import { checkOutput, outputRequestProblem, rejectionText } from "./runOutput.ts";

type Schema = Record<string, unknown>;

const string = { type: "string" };
const integer = { type: "integer" };
const object = (properties: Schema, more: Schema = {}): Schema => ({
  type: "object",
  properties,
  required: Object.keys(properties),
  additionalProperties: false,
  ...more,
});

const tree = {
  $ref: "#/$defs/Node",
  $defs: {
    Node: object({ name: string, children: { type: "array", items: { $ref: "#/$defs/Node" } } }),
  },
};

const shape = (kind: string, more: Schema) => object({ kind: { const: kind }, ...more });

/** Schemas and the values submitted to each. */
const written: Array<[Schema, Array<unknown>]> = [
  [{}, [1, "a", null, [], {}]],
  [string, ["a", 1, null, {}]],
  [integer, [1, 1.5, "1", 9007199254740993, -3]],
  [{ type: "number", minimum: 0, exclusiveMaximum: 10 }, [-1, 0, 10, 11, "x"]],
  [{ type: "integer", minimum: 2, maximum: 4, multipleOf: 3 }, [1, 2.5, 3, 7]],
  [{ type: "number", multipleOf: 0.1 }, [0.3, 0.35, 1e21, 12.3456]],
  [{ type: "number", multipleOf: 1e-7 }, [3e-7, 3.5e-7, 100]],
  [{ type: "number", multipleOf: -2.5 }, [5, 6]],
  [{ type: "number", multipleOf: 0 }, [1]],
  [{ type: ["string", "null"] }, ["a", null, 1]],
  [{ type: ["string", "integer"], minLength: 2, minimum: 3 }, ["a", "ab", 1, 4, null]],
  [{ type: [] }, [1]],
  [{ type: "wrong" }, [1]],
  [{ minLength: 2 }, ["a", "ab", 1, null, [], {}]],
  [{ required: ["a"] }, [{}, { a: 1 }, 1, [], "x"]],
  [{ items: integer }, [[1, "a"], {}, "a"]],
  [{ type: "string", minLength: 1 }, ["", "a"]],
  [{ type: "string", minLength: 3, maxLength: 4 }, ["ab", "abc", "abcde", "😀😀", "😀😀😀"]],
  [{ type: "string", minLength: 2.7, maxLength: -1 }, ["", "ab", "abc"]],
  [{ type: "string", pattern: "a+" }, ["a"]],
  [{ type: "string", format: "date-time", title: "When" }, ["x", 1]],
  [{ enum: ["a", "b"] }, ["a", "c", 1, null]],
  [{ type: "string", enum: ["a", "b", 1] }, ["a", "b", 1, 2]],
  [{ enum: ["a", null, 1, true] }, ["a", null, 1, true, false, "b", {}]],
  [{ enum: ["only"] }, ["only", "other"]],
  [{ enum: [] }, [1]],
  [{ const: "a" }, ["a", "b", 1]],
  [{ const: null }, [null, 1]],
  [{ const: { a: 1 } }, [{ a: 1 }]],
  [{ type: "integer", const: "a" }, ["a", 1]],
  [false, [1]] as never,
  [{ not: {} }, [1, null]],
  [{ not: { type: "string" } }, [1]],
  [{ if: { type: "string" } }, [1]],
  [{ if: { type: "string" }, then: {} }, [1]],
  [{ dependentRequired: {} }, [1]],
  [object({}), [{}, { a: 1 }, [], null, 1]],
  [{ type: "object" }, [{}, { a: 1 }, [], null]],
  [{ type: "object", additionalProperties: integer }, [{ a: 1 }, { a: "x", b: "y" }, []]],
  [object({ a: string, b: integer }), [{ a: "x", b: 1 }, {}, { a: 1, b: "x", c: 1, d: 2 }]],
  [{ type: "object", properties: { a: string } }, [{ a: "x", b: 1 }, { a: 1 }]],
  [
    { type: "object", properties: { a: integer }, additionalProperties: integer },
    [{ a: "x" }, { a: 1, b: "y" }],
  ],
  [
    { type: "object", properties: { a: string }, additionalProperties: integer },
    [{ a: "x" }],
  ],
  [object({ "2": string, b: string, "1": string }), ['{"b":1,"2":2,"z":3,"1":4,"0":5}', {}]],
  [object({ "a b": string, "q\"uote": string }), [{}]],
  [object({ toString: string }), [{}, { toString: "x" }]],
  [object({ a: { type: "array", items: object({ b: integer }) } }), [{ a: [{ b: 1 }, { b: "x" }, {}, 3] }]],
  [{ type: "object", minProperties: 1, maxProperties: 2 }, [{}, { a: 1 }, { a: 1, b: 2, c: 3 }]],
  [{ type: "object", minProperties: 2 }, [{}]],
  [
    { type: "object", propertyNames: { maxLength: 2, enum: ["a", "bb", "ccc"] } },
    [{ a: 1 }, { ccc: 1, zz: 2 }],
  ],
  [{ type: "object", propertyNames: { minLength: 2 }, minProperties: 3 }, [{ a: 1 }]],
  [{ type: "object", patternProperties: { "^a": string } }, [{ a: "x" }]],
  [{ type: "object", patternProperties: {} }, [{ a: "x" }]],
  [{ type: "array" }, [[], [1, "a"], {}]],
  [{ type: "array", items: false }, [[], [1, 2]]],
  [{ type: "array", items: string, minItems: 1, maxItems: 2 }, [[], ["a"], ["a", "b", "c"], [1, 2, 3]]],
  [{ type: "array", prefixItems: [string, integer] }, [[], ["a"], [1, "a", true], ["a", 1, 2]]],
  [
    { type: "array", prefixItems: [string, integer], minItems: 2, items: false },
    [[], ["a"], ["a", 1, 2], ["a", 1]],
  ],
  [{ type: "array", prefixItems: [string], maxItems: 1 }, [["a", "b"]]],
  [{ type: "array", prefixItems: [string], items: integer, minItems: 3 }, [["a"], ["a", "b"]]],
  [{ type: "array", uniqueItems: true }, [[1, 1], [1, 2], [{ a: 1, b: 2 }, { b: 2, a: 1 }], [0, -0], [1, "1"]]],
  [{ anyOf: [string, integer] }, ["a", 1, 1.5, null]],
  [{ oneOf: [{ type: "number" }, integer] }, [1, 1.5, "a"]],
  [{ anyOf: [{ type: "string", minLength: 3 }, { type: "string", maxLength: 1 }] }, ["ab"]],
  [{ anyOf: [] }, [1]],
  [{ anyOf: [string] }, [1]],
  [{ allOf: [string, { minLength: 2 }] }, ["a", 1]],
  [{ allOf: [string, integer] }, ["a", 1]],
  [{ allOf: [integer, { type: "number", minimum: 2 }] }, [1.5, 1, 3]],
  [{ allOf: [{ type: "number", title: "x" }, integer, { type: "number", title: "y" }] }, [1.5]],
  [{ allOf: [object({ a: string }), object({ b: string })] }, [{ a: "x" }, { a: "x", b: "y" }]],
  [
    { allOf: [{ type: "object", properties: { a: string } }, { type: "object", required: ["a"] }] },
    [{}, { a: 1 }],
  ],
  [{ type: "string", allOf: [{ enum: ["a", "b"] }, { enum: ["b", "c"] }] }, ["a", "b"]],
  [{ anyOf: [string, integer], allOf: [{ anyOf: [string, { type: "null" }] }] }, ["a", 1, null]],
  [{ type: "string", anyOf: [{ minLength: 2 }, { const: "z" }] }, ["a", "z", "ab", 1]],
  [
    { anyOf: [shape("circle", { r: integer }), shape("square", { side: integer })] },
    [{ kind: "circle", r: "x" }, { kind: "square" }, { kind: "oval" }, {}, 1, null, []],
  ],
  [
    {
      oneOf: [
        shape("a", { b: integer }),
        shape("b", { b: string }),
        { type: "object", properties: { other: string } },
        { type: "null" },
      ],
    },
    [{ kind: "a", b: "x" }, { kind: "c" }, { other: 1 }, null, "s"],
  ],
  [
    {
      anyOf: [
        object({ k: { const: "a" }, l: { enum: ["x", "y"] } }, { required: ["k"] }),
        object({ k: { const: "b" }, l: { const: "x" } }),
      ],
    },
    [{ k: "z" }, { l: "x" }, { k: "a", l: "q" }, {}],
  ],
  [
    { anyOf: [{ type: "array", prefixItems: [{ const: "a" }, { const: 1 }], minItems: 1 }, string] },
    [["b"], ["a", 2], 1],
  ],
  [{ anyOf: [{ enum: ["a", "b"] }, { const: "c" }] }, ["d", 1]],
  [{ anyOf: [string, { type: "object" }, { type: "array" }] }, [1, null]],
  [{ $ref: "#/$defs/Name", $defs: { Name: string } }, ["a", 1]],
  [{ $ref: "#/$defs/Name", $defs: { Name: { type: "string", minLength: 2 } } }, ["a", 1]],
  [{ $ref: "#/$defs/Name", description: "a name", $defs: { Name: string } }, [1]],
  [object({ a: { $ref: "#/$defs/S" }, b: { $ref: "#/$defs/S" } }, { $defs: { S: object({ c: string }) } }), [{ a: 1, b: { c: 1 } }]],
  [{ anyOf: [{ $ref: "#/$defs/A" }, { $ref: "#/$defs/B" }], $defs: { A: string, B: integer } }, [null, true]],
  [{ $ref: "#/$defs/A", $defs: { A: { $ref: "#/$defs/B" }, B: integer } }, ["x"]],
  [{ $ref: "#/$defs/A", $defs: { A: { $ref: "#/$defs/A" } } }, [1]],
  [{ $ref: "#/$defs/A", $defs: { A: { anyOf: [{ $ref: "#/$defs/A" }, string] } } }, [1]],
  [{ $ref: "#/$defs/A", $defs: { A: { $ref: "#/$defs/B" }, B: { $ref: "#/$defs/A" } } }, [1]],
  [{ $ref: "#/$defs/A", type: "string", $defs: { A: { minLength: 2 } } }, ["a", 1]],
  [{ $ref: "#/$defs/A", type: "string", $defs: { A: { $ref: "#/$defs/A" } } }, ["a"]],
  [{ $ref: "#/$defs/Missing" }, [1]],
  [{ $ref: "#" }, [1]],
  [{ $ref: "https://example.com/x" }, [1]],
  [{ $ref: "#/$defs/A%20b", $defs: { "A b": string } }, [1]],
  [{ $ref: "#/$defs/A b", $defs: { "A b": string } }, [1]],
  [{ $ref: "#/$defs/a~1b", $defs: { "a/b": string } }, [1]],
  [{ $ref: "#/$defs/O/properties/v", $defs: { O: { type: "object", properties: { v: integer } } } }, ["x"]],
  [{ $ref: "#/$defs/O/properties/w", $defs: { O: { type: "object", properties: { v: integer } } } }, ["x"]],
  [{ properties: { a: { $id: "x", $ref: "#/$defs/A" } }, $defs: { A: string } }, [{ a: 1 }]],
  [{ $defs: { Bad: { not: { type: "string" } } } }, [1]],
  [
    tree,
    [
      { name: "a", children: [] },
      { name: "a", children: [{ name: 1, children: [{}] }] },
      { name: "a", children: [3] },
      1,
    ],
  ],
  [
    object({ next: { anyOf: [{ $ref: "#/$defs/L" }, { type: "null" }] } }, {
      $defs: { L: object({ v: integer, next: { anyOf: [{ $ref: "#/$defs/L" }, { type: "null" }] } }) },
    }),
    [{ next: { v: 1, next: { v: "x", next: 5 } } }, { next: 1 }],
  ],
  [
    {
      $ref: "#/$defs/E",
      $defs: {
        E: {
          anyOf: [
            object({ op: { const: "+" }, args: { type: "array", items: { $ref: "#/$defs/E" } } }),
            object({ op: { const: "n" }, value: integer }),
          ],
        },
      },
    },
    [{ op: "+", args: [{ op: "n", value: "1" }, { op: "-" }] }, { op: "?" }, 1],
  ],
  [{ title: "t", default: 1, examples: [1], readOnly: true, contentSchema: { type: "string" } }, [1]],
  [{ type: "array", items: { enum: ["a"] } }, [Array.from({ length: 400 }, () => "b")]],
  [object({ ["😀".repeat(1100)]: string }), [{}]],
  [{ type: "string", description: "x".repeat(32000) }, [1]],
];

let seed = Number(process.env.TALIA_SEED ?? 20261222);
const random = (below: number) => {
  seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
  return Math.floor((seed / 2 ** 32) * below);
};
const pick = <A>(values: ReadonlyArray<A>): A => values[random(values.length)]!;
const chance = (percent: number) => random(100) < percent;

const scalars = [null, true, false, 0, 1, 2, 3, -1, 2.5, "", "a", "b", "c", "ab", "abc", "😀"];
const names = ["a", "b", "c", "kind", "2"];

const makeSchema = (depth: number, defs: ReadonlyArray<string>): Schema => {
  const out: Schema = {};
  const deep = depth < 3;
  const form = random(deep ? 12 : 6);
  if (form === 0) out.type = pick(["string", "integer", "number", "boolean", "null"]);
  else if (form === 1) out.enum = Array.from({ length: random(3) + 1 }, () => pick(scalars));
  else if (form === 2) out.const = pick(scalars);
  else if (form === 3 && defs.length > 0) out.$ref = `#/$defs/${pick(defs)}`;
  else if (form === 4) out.type = [pick(["string", "integer"]), pick(["null", "boolean", "object"])];
  else if (form === 5) {
    // No type: the keywords alone decide.
  } else if (form === 6 || form === 7 || form === 11) {
    if (chance(85)) out.type = "object";
    if (chance(80)) {
      const properties: Schema = {};
      for (let i = random(3); i >= 0; i--) {
        const name = pick(names);
        properties[name] =
          name === "kind" && chance(70) ? { const: pick(["a", "b", "c"]) } : makeSchema(depth + 1, defs);
      }
      out.properties = properties;
      if (chance(70)) out.required = Object.keys(properties).filter(() => chance(75));
    } else if (chance(40)) out.required = [pick(names)];
    if (chance(45)) out.additionalProperties = false;
    else if (chance(15)) out.additionalProperties = makeSchema(depth + 1, defs);
    if (chance(8)) out.minProperties = random(3);
    if (chance(8)) out.maxProperties = random(3);
    if (chance(8)) out.propertyNames = makeSchema(depth + 2, defs);
  } else if (form === 8) {
    out.type = "array";
    if (chance(30)) {
      out.prefixItems = Array.from({ length: random(2) + 1 }, () => makeSchema(depth + 1, defs));
    }
    if (chance(70)) out.items = chance(15) ? false : makeSchema(depth + 1, defs);
    if (chance(20)) out.minItems = random(3);
    if (chance(20)) out.maxItems = random(3);
    if (chance(12)) out.uniqueItems = true;
  } else if (form === 9) {
    out[pick(["anyOf", "oneOf"])] = Array.from({ length: random(3) + 1 }, () =>
      makeSchema(depth + 1, defs),
    );
    if (chance(20)) out.type = pick(["object", "string"]);
  } else {
    out.allOf = Array.from({ length: random(2) + 1 }, () => makeSchema(depth + 1, defs));
    if (chance(30)) out.type = pick(["object", "string", "integer"]);
  }
  if (chance(12)) out.minLength = random(3);
  if (chance(8)) out.maxLength = random(3);
  if (chance(10)) out.minimum = random(3);
  if (chance(6)) out.maximum = random(3);
  if (chance(4)) out.exclusiveMinimum = random(3);
  if (chance(4)) out.multipleOf = pick([2, 0.5, 3]);
  if (chance(8)) out.description = "d";
  if (chance(4)) out.title = "t";
  if (chance(3)) out.examples = [1];
  return out;
};

const anyValue = (depth: number): unknown => {
  const form = depth < 2 ? random(5) : 0;
  if (form === 3) return Array.from({ length: random(3) }, () => anyValue(depth + 1));
  if (form === 4) {
    return Object.fromEntries(
      Array.from({ length: random(3) }, () => [pick(names), anyValue(depth + 1)]),
    );
  }
  return pick(scalars);
};

/** A value that is often what the schema asks for. */
const likely = (schema: any, defs: any, depth: number): unknown => {
  if (depth > 5 || schema === false || schema === true || chance(12)) return anyValue(depth);
  if (schema.$ref !== undefined) return likely(defs[schema.$ref.slice(8)] ?? {}, defs, depth + 1);
  if (schema.const !== undefined) return schema.const;
  if (schema.enum !== undefined && schema.enum.length > 0) return pick(schema.enum);
  const members = schema.anyOf ?? schema.oneOf ?? schema.allOf;
  if (members !== undefined && members.length > 0) return likely(pick(members), defs, depth + 1);
  const type = Array.isArray(schema.type) ? pick(schema.type) : schema.type;
  if (type === "object" || schema.properties !== undefined) {
    const out: Record<string, unknown> = {};
    for (const [name, property] of Object.entries(schema.properties ?? {})) {
      if (chance(80)) out[name] = likely(property, defs, depth + 1);
    }
    for (const name of schema.required ?? []) {
      if (!(name in out) && chance(70)) out[name] = anyValue(depth + 1);
    }
    if (chance(25)) out[pick(names)] = likely(schema.additionalProperties ?? {}, defs, depth + 1);
    return out;
  }
  if (type === "array") {
    const prefix = schema.prefixItems ?? [];
    const items: Array<unknown> = prefix.map((item: unknown) => likely(item, defs, depth + 1));
    for (let i = random(3); i > 0; i--) items.push(likely(schema.items ?? {}, defs, depth + 1));
    if (chance(15)) items.pop();
    return items;
  }
  if (type === "string") return pick(["", "a", "ab", "abc", "😀"]);
  if (type === "integer") return random(6) - 1;
  if (type === "number") return pick([0, 1, 2, 2.5, -1, 4.5]);
  if (type === "boolean") return chance(50);
  if (type === "null") return null;
  return anyValue(depth);
};

const made = (): Array<[Schema, Array<unknown>]> =>
  Array.from({ length: Number(process.env.TALIA_CASES ?? 1500) }, () => {
    const defNames = chance(35) ? (chance(50) ? ["D"] : ["D", "E"]) : [];
    const defs = Object.fromEntries(defNames.map((name) => [name, makeSchema(1, defNames)]));
    const schema = makeSchema(0, defNames);
    if (defNames.length > 0) schema.$defs = defs;
    return [schema, Array.from({ length: 6 }, () => likely(schema, defs, 0))];
  });

const messages = [
  "do it",
  "/compact",
  " /Compact ",
  "/logout",
  "/goal",
  "/goal ship it",
  "/goals",
  "/review",
  "compact",
  "\u00a0/compact\ufeff",
  "/compact now",
];

const record = Effect.fn(function* (cases: Array<[Schema, Array<unknown>]>) {
  const out = [];
  for (const [schema, values] of cases) {
    const problem = outputRequestProblem(schema, { text: "do it" });
    const results: Array<[string, string | null]> = [];
    for (const value of values) {
      const json = typeof value === "string" && value.startsWith("{") ? value : JSON.stringify(value);
      const checked = yield* checkOutput(schema, json);
      results.push([json, Result.isFailure(checked) ? rejectionText(checked.failure) : null]);
    }
    out.push({ schema, problem, results });
  }
  return out;
});

it.effect("records what runOutput makes of schemas and values", () =>
  Effect.gen(function* () {
    const dump = process.env.TALIA_DUMP_DIR!;
    const invalid = yield* checkOutput(string, "{nope");
    const commands = messages.flatMap((text) =>
      [[], [{}]].map((attachments) => ({
        text,
        attachments: attachments.length > 0,
        problem: outputRequestProblem(string, { text, attachments }),
      })),
    );
    const hand = yield* record(written);
    const chances = yield* record(made());
    // One case a line, so that a change reads in a diff.
    const lines = (cases: ReadonlyArray<unknown>) =>
      `[\n${cases.map((one) => JSON.stringify(one)).join(",\n")}\n]\n`;
    NodeFS.writeFileSync(`${dump}/written.json`, lines(hand));
    NodeFS.writeFileSync(`${dump}/made.json`, lines(chances));
    NodeFS.writeFileSync(
      `${dump}/messages.json`,
      lines([...commands, { invalid: Result.isFailure(invalid) && rejectionText(invalid.failure) }]),
    );
  }),
);

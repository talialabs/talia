// Makes wire values for a schema of `contracts.schema.json`.
//
// The values are candidates: expect.mjs gives each one to upstream's decoder and
// keeps what it accepts. The sampler steers by coverage, so that across all the
// samples every union member, every optional key present and absent, and every
// nullable key null and not null is tried at least once.

/** Deeper than this many definitions, only what is required is filled in. */
const MAX_DEPTH = 9;

const DATE = "2026-01-02T03:04:05.006Z";

/** Keys that ask upstream's encoder for a compact form, which talia does not write. */
const COMPACT_MARKERS = new Set(["idTable", "compactShell", "sparseWire"]);

/** Strings to try where the schema has a pattern. The first that matches is used. */
const PATTERN_CANDIDATES = [
  "a",
  "a-b_1",
  "abc",
  "1",
  "A1",
  "#aabbcc",
  "#abc",
  "image/png",
  "text/plain",
  "file.png",
  "https://example.com/a",
  "http://localhost:3000/",
  "wss://example.com/a",
  "/api/assets/token/file.png",
  "/api/attachments/upload/token",
  "/tmp/a",
  "a/b",
  "a.b",
  "owner/name",
  "key.name",
  "mod+k",
  "script.a.run",
  "custom",
  "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
  "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
  "0123456789abcdef0123456789abcdef01234567",
  "--a-b", "gpu:0",
  "00000000-0000-4000-8000-000000000000",
  "2026-01-02",
  "03:04",
  "en-US",
  "1.2.3",
  "",
];

export function createSampler(defs) {
  const covered = new Set();
  const resolve = (schema) => {
    let out = schema;
    while (typeof out.$ref === "string") out = defs[out.$ref.slice("#/$defs/".length)];
    return out;
  };

  /**
   * One candidate. `attempt` varies the choices that coverage does not decide.
   * Returns the value and what it touched; `commit` the latter if the value is kept.
   */
  function sample(root, attempt) {
    const touched = new Set();
    let counter = attempt;
    const fresh = (key) => !covered.has(key) && !touched.has(key);
    /** Picks one of `count` options, preferring one nobody has tried. */
    const choose = (key, count, fallback) => {
      for (let step = 0; step < count; step++) {
        const index = (step + attempt) % count;
        if (fresh(`${key}#${index}`)) {
          touched.add(`${key}#${index}`);
          return index;
        }
      }
      const index = fallback ?? Math.abs(counter++ * 7 + attempt) % count;
      touched.add(`${key}#${index}`);
      return index;
    };
    const stack = new Map();

    function value(schema, where, depth, field) {
      if (typeof schema.$ref === "string") {
        const name = schema.$ref.slice("#/$defs/".length);
        const seen = stack.get(name) ?? 0;
        stack.set(name, seen + 1);
        // The keywords beside a $ref belong to the field, not the definition.
        const out = value(defs[name], name, depth + 1, field);
        stack.set(name, seen);
        return out;
      }
      const deep = depth > MAX_DEPTH || [...stack.values()].some((count) => count > 2);
      if (schema["x-talia-option"] !== undefined) {
        const none = deep || choose(`${where}:option`, 2) === 1;
        return none ? { _tag: "None" } : { _tag: "Some", value: value(schema["x-talia-option"], where, depth + 1, field) };
      }
      if (Array.isArray(schema.anyOf)) {
        const members = schema.anyOf;
        let index;
        const nul = members.findIndex((member) => member.type === "null");
        if (deep) {
          index = nul >= 0 ? nul : simplest(members);
          touched.add(`${where}#${index}`);
        } else {
          index = choose(where, members.length);
        }
        return value(members[index], `${where}|${index}`, depth, field);
      }
      if ("const" in schema) return schema.const;
      if (Array.isArray(schema.enum)) return schema.enum[choose(`${where}:enum`, schema.enum.length)];
      switch (schema.type) {
        case "null":
          return null;
        case "boolean":
          return choose(`${where}:bool`, 2) === 0;
        case "integer":
        case "number":
          return number(schema, where);
        case "string":
          return string(schema, where, field);
        case "array":
          return array(schema, where, depth, field, deep);
        case "object":
          return object(schema, where, depth, field, deep);
        default: {
          if ("not" in schema) return null;
          // Free-form JSON; the keys are out of order on purpose.
          const options = [{ z: 1, a: [true, null, "s", 1.5] }, "text", 3, {}];
          return options[choose(`${where}:any`, options.length)];
        }
      }
    }

    function simplest(members) {
      const weight = (member) => {
        const target = resolve(member);
        if ("const" in target || Array.isArray(target.enum) || target.type === "null") return 0;
        if (target.type === "object") return 2 + (target.required?.length ?? 0);
        if (Array.isArray(target.anyOf)) return 8;
        return 1;
      };
      let best = 0;
      for (let index = 1; index < members.length; index++) if (weight(members[index]) < weight(members[best])) best = index;
      return best;
    }

    function number(schema, where) {
      const minimum = schema.minimum ?? (schema.exclusiveMinimum === undefined ? undefined : schema.exclusiveMinimum + 1);
      const maximum = schema.maximum ?? (schema.exclusiveMaximum === undefined ? undefined : schema.exclusiveMaximum - 1);
      const inRange = (n) => (minimum === undefined || n >= minimum) && (maximum === undefined || n <= maximum);
      const options = (schema.type === "integer" ? [1, 0, 7, 1000000, -3] : [1.5, 0, 2, -0.25, 1e21, 1e-7]).filter(inRange);
      if (options.length === 0) options.push(minimum ?? maximum ?? 1);
      if (schema["x-talia-non-finite"] === true) options.push("NaN", "Infinity", "-Infinity");
      return options[choose(`${where}:number`, options.length)];
    }

    function string(schema, where, field) {
      if (schema["x-talia-effect"] === "effect/schema/DateTimeUtc") return DATE;
      const min = schema.minLength ?? (schema["x-talia-string"]?.nonBlank ? 1 : 0);
      const max = schema.maxLength ?? Infinity;
      const fits = (text) => text.length >= min && text.length <= max && (schema.pattern === undefined || new RegExp(schema.pattern, schema["x-talia-pattern-flags"] ?? "").test(text));
      let out;
      if (/(At|Until|Since)$/.test(field) && fits(DATE)) out = DATE;
      else if (schema.pattern !== undefined || schema["x-talia-template-literal"] === true) out = PATTERN_CANDIDATES.find(fits) ?? "a";
      else {
        const options = ["a", "é ✓ \"q\"\n", "https://example.com/a", "feature/a"].filter(fits);
        if (min === 0) options.push("");
        out = options.length === 0 ? "a".repeat(Math.max(min, 1)) : options[choose(`${where}:${field}:string`, options.length, 0)];
      }
      // Upstream trims on the way through, so padding must come out the same.
      if (schema["x-talia-string"]?.trim !== undefined && fits(` ${out}\n`) && choose(`${where}:${field}:pad`, 2, 0) === 1) out = ` ${out}\n`;
      return out;
    }

    function array(schema, where, depth, field, deep) {
      if (schema.prefixItems !== undefined && schema.items === false) {
        return schema.prefixItems.map((item, index) => value(item, `${where}[${index}]`, depth + 1, field));
      }
      if (schema.items === false) return [];
      const min = schema.minItems ?? 0;
      const max = schema.maxItems ?? Infinity;
      let length = deep ? min : [1, 0, 2][choose(`${where}:${field}:length`, 3, 0)];
      length = Math.min(Math.max(length, min), max);
      return Array.from({ length }, () => value(schema.items ?? {}, `${where}[]`, depth + 1, field));
    }

    function object(schema, where, depth, field, deep) {
      const out = {};
      const required = new Set(schema.required ?? []);
      for (const [name, property] of Object.entries(schema.properties ?? {})) {
        const key = `${where}.${name}`;
        if (COMPACT_MARKERS.has(name)) continue;
        const nullOnWire = property["x-talia-undefined-or"] === true;
        if (!required.has(name)) {
          // 0: present, 1: absent, 2: null where the wire allows it.
          const states = nullOnWire ? 3 : 2;
          const state = deep ? 1 : choose(`${key}:key`, states, attempt % 3 === 1 ? 1 : 0);
          if (state === 1) continue;
          if (state === 2) {
            out[name] = null;
            continue;
          }
        } else if (nullOnWire && !deep && choose(`${key}:key`, 2, 0) === 1) {
          out[name] = null;
          continue;
        }
        out[name] = value(property, key, depth + 1, name);
      }
      if (schema.additionalProperties !== false && schema.additionalProperties !== undefined) {
        const count = deep ? 0 : [1, 0, 2][choose(`${where}:entries`, 3, 0)];
        const names = schema.propertyNames;
        for (let index = 0; index < count; index++) {
          let key;
          if (names === undefined) key = ["zeta", "alpha"][index];
          else {
            const target = resolve(names);
            key = Array.isArray(target.enum) ? target.enum[(attempt + index) % target.enum.length] : String(value(names, `${where}:key`, depth + 1, field)).trim() + (index > 0 ? "b" : "");
          }
          out[key] = value(schema.additionalProperties, `${where}{}`, depth + 1, field);
        }
      }
      return out;
    }

    return { value: value(root, root.$ref?.slice("#/$defs/".length) ?? "root", 0, ""), touched };
  }

  /** Records what a kept sample covered; true when it covered something new. */
  function commit(touched) {
    let added = false;
    for (const key of touched) {
      if (!covered.has(key)) added = true;
      covered.add(key);
    }
    return added;
  }

  return { sample, commit };
}

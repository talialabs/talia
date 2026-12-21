// What a case file needs: upstream's modules (with their unexported functions),
// its schemas, a seeded random source, and the record the cases are written to.
//
// To prove one more function: add a case to the file of its group in cases/,
// and an arm with the same name to the Rust test of that group. A function
// upstream does not export is named in the `upstream(...)` call of the group.
import { registerHooks } from "node:module";
import { pathToFileURL } from "node:url";

export const root = process.env.TALIA_UPSTREAM;
if (root === undefined) throw new Error("source scripts/upstream-env.sh first");

const extraExports = new Map();
registerHooks({
  load(url, context, next) {
    const loaded = next(url, context);
    const names = extraExports.get(url);
    if (names === undefined) return loaded;
    const source = String(loaded.source);
    const missing = names.filter(
      (name) => !new RegExp(`^export (async )?(function|const) ${name}\\b`, "m").test(source),
    );
    return { ...loaded, source: `${source}\nexport { ${missing.join(", ")} };\n` };
  },
});

const address = (path) => pathToFileURL(`${root}/${path}`).href;

/**
 * Asks for the named private functions of a file of the checkout. Every call
 * must come before the first import that loads the file, also indirectly.
 */
export function expose(path, names) {
  extraExports.set(address(path), names);
}

/** Imports a file of the checkout. */
export const upstream = (path) => import(address(path));

export const effect = (name) =>
  import(pathToFileURL(`${root}/apps/server/node_modules/effect/dist/${name}.js`).href);

export const Schema = await effect("Schema");
export const DateTime = await effect("DateTime");
export const Effect = await effect("Effect");
export const contracts = await upstream("packages/contracts/src/index.ts");

const codecs = new Map();
const codec = (name) => {
  let found = codecs.get(name);
  if (found === undefined) codecs.set(name, (found = Schema.toCodecJson(contracts[name])));
  return found;
};
/** JSON as stored to the value upstream's functions take; throws on a bad record. */
export function decode(name, json) {
  try {
    return Schema.decodeUnknownSync(codec(name))(json);
  } catch (error) {
    // The schema's own error prints its whole tree.
    throw new Error(`${name}: ${String(error.message).slice(0, 600)}\n${JSON.stringify(json)}`);
  }
}
/** A value of upstream's back to the JSON it stores. */
export const encode = (name, value) =>
  JSON.parse(JSON.stringify(Schema.encodeSync(codec(name))(value)));

let state = 0x7a11a;
export function random() {
  state = (state + 0x6d2b79f5) | 0;
  let t = Math.imul(state ^ (state >>> 15), 1 | state);
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
}
/** Restarts the sequence, so that one group's cases do not move another's. */
export function seed(text) {
  state = 0x7a11a;
  for (const char of text) state = (Math.imul(state, 31) + char.codePointAt(0)) | 0;
}
export const below = (n) => Math.floor(random() * n);
export const pick = (list) => list[below(list.length)];
export const chance = (p) => random() < p;
export const many = (min, max, make) =>
  Array.from({ length: min + below(max - min + 1) }, (_, index) => make(index));

/** Threads that case files build for themselves, stored after the shared ones. */
export const ownThreads = [];

export class Group {
  cases = [];
  constructor(shared) {
    this.shared = shared;
  }
  /** Stores a thread once, for several cases to read; gives its index. */
  thread(json) {
    ownThreads.push(json);
    return this.shared + ownThreads.length - 1;
  }
  /** `scenario` is the index of the thread records the case reads, if any. */
  add(fn, scenario, args, out) {
    this.cases.push([fn, scenario, args, out === undefined ? null : out]);
  }
  /** One case per scenario. `make` returns `[args, out]`, or a list of those. */
  each(scenarios, fn, make) {
    scenarios.forEach((scenario, index) => {
      const made = make(scenario.records, scenario.json, index);
      if (made === null) return;
      for (const [args, out] of Array.isArray(made[0]) ? made : [made]) {
        this.add(fn, index, args, out);
      }
    });
  }
}

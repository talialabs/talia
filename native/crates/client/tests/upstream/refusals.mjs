// Writes expected/refusals.json: what upstream's error classes say (`message`) of each error a call
// may end with whose schema has no `message`. They are the classes of the contract's rpc.json, with
// every word of their enums, with all members and with only the required ones.
// Needs `. scripts/upstream-env.sh`, then `node refusals.mjs`.
import { readFileSync, writeFileSync } from "node:fs";

const schema = (name) =>
  JSON.parse(readFileSync(new URL(`../../../../../crates/talia-contracts/schema/${name}`, import.meta.url), "utf8"));
const contracts = await import(`${process.env.TALIA_UPSTREAM}/packages/contracts/src/index.ts`);
const file = schema("contracts.schema.json");
const defs = file.$defs ?? file;
const { methods } = schema("rpc.json");

const nameOf = (one) => one.$ref?.split("/").at(-1);
const resolve = (one) => (one.$ref ? resolve(defs[nameOf(one)]) : one);
const variants = (one) => resolve(one).anyOf ?? [one];
const told = (one) => variants(one).filter((each) => resolve(each).type !== "null");

const classes = new Map();
const collect = (one) => {
  const whole = resolve(one);
  if (whole.anyOf) return whole.anyOf.forEach(collect);
  if (whole.properties?._tag && !whole.required.includes("message")) classes.set(nameOf(one), whole);
};
for (const method of Object.values(methods)) if (method.error) collect(method.error);

const value = (name, one) => {
  const whole = resolve(told(one)[0] ?? one);
  if (whole.anyOf) return value(name, whole);
  if (whole.const !== undefined) return whole.const;
  if (whole.enum) return whole.enum[0];
  if (whole.type === "integer" || whole.type === "number") return 3;
  if (whole.type === "boolean") return true;
  if (whole.type === "array") return [];
  if (whole.type === "object") return whole.properties?._tag ? { _tag: value("_tag", whole.properties._tag) } : {};
  return `the ${name}`;
};
/** The other values of a member that has a list of them: words, or kinds of object. */
const others = (name, one) =>
  told(one).flatMap((each) => {
    const whole = resolve(each);
    if (whole.anyOf) return others(name, whole);
    return whole.enum ?? (whole.type === "object" ? [value(name, each)] : whole.const ? [whole.const] : []);
  });

const out = [];
for (const [name, whole] of [...classes].sort(([a], [b]) => (a < b ? -1 : 1))) {
  const say = (error) => {
    const { message } = Object.assign(Object.create(contracts[name].prototype), error);
    out.push({ error, message });
  };
  const members = Object.entries(whole.properties).filter(([key]) => key !== "cause");
  const full = Object.fromEntries(members.map(([key, one]) => [key, value(key, one)]));
  const least = Object.fromEntries(Object.entries(full).filter(([key]) => whole.required.includes(key)));
  for (const base of [full, least]) {
    say(base);
    for (const [key, one] of members) {
      if (key === "_tag" || !(key in base)) continue;
      for (const other of others(key, one).slice(1)) say({ ...base, [key]: other });
    }
  }
}
const seen = new Set();
const once = out.filter((one) => !seen.has(JSON.stringify(one)) && seen.add(JSON.stringify(one)));
writeFileSync(new URL("expected/refusals.json", import.meta.url), `${JSON.stringify(once, null, 1)}\n`);

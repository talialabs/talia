// Records what Node's JSON.parse and JSON.stringify, and upstream's
// fromLenientJson, give for generated inputs. Run through regenerate.sh.
import * as fs from "node:fs";
import * as path from "node:path";

const out = process.argv[2];
const upstream = process.env.TALIA_UPSTREAM;
const { fromLenientJson } = await import(`${upstream}/packages/shared/src/schemaJson.ts`);
const effect = `${upstream}/packages/shared/node_modules/effect/dist`;
const Schema = await import(`${effect}/Schema.js`);
const Exit = await import(`${effect}/Exit.js`);

let state = 0x7a11a;
const random = () => {
  state = (state + 0x6d2b79f5) | 0;
  let t = Math.imul(state ^ (state >>> 15), 1 | state);
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
};
const below = (n) => Math.floor(random() * n);
const pick = (list) => list[below(list.length)];
const many = (max, make) => Array.from({ length: below(max + 1) }, make);
const write = (name, rows) =>
  fs.writeFileSync(path.join(out, name), rows.map((row) => JSON.stringify(row)).join("\n") + "\n");

// Numbers: [bits as hex, String(number)].
const view = new DataView(new ArrayBuffer(8));
const hex = (x) => (view.setFloat64(0, x), view.getBigUint64(0).toString(16));
const fromBits = (bits) => (view.setBigUint64(0, BigInt.asUintN(64, bits)), view.getFloat64(0));
const bits = () => (BigInt(below(2 ** 32)) << 32n) | BigInt(below(2 ** 32));
const floats = [0, -0, 1, -1, NaN, Infinity, -Infinity, 1e21, 1e20, 1e-6, 1e-7, 5e-324,
  Number.MAX_VALUE, Number.MIN_VALUE, 2 ** 53, 2 ** 53 + 2, 2 ** 63, 2 ** 64, 1945985939102815.25,
  123456789012345680000, 0.1, 0.3, 100, 1.5e300];
for (let e = -30; e <= 30; e++) floats.push(10 ** e, -1.5 * 10 ** e, 10 ** e * (1 + Number.EPSILON));
while (floats.length < 6000) {
  const kind = below(6);
  const exponent = (lo, span) => (bits() & 0x800fffffffffffffn) | (BigInt(lo + below(span)) << 52n);
  if (kind === 0) floats.push(fromBits(bits()));
  else if (kind === 1) floats.push(fromBits(bits() & 0x800fffffffffffffn));
  else if (kind === 2) floats.push(fromBits(exponent(993, 110)));
  else if (kind === 3) floats.push(below(100000) * 10 ** (below(60) - 30));
  else if (kind === 4) floats.push(fromBits(exponent(1073, 25)));
  else floats.push((random() - 0.5) * 2 ** below(60));
}
write("numbers.jsonl", floats.map((x) => [hex(x), String(x)]));

// Strings: [UTF-16 code units, JSON.stringify of the string].
// No character from U+10F800 on: those stand for lone surrogates.
const unit = () => [pick([
  () => below(0x20), () => 32 + below(96), () => pick([34, 92, 47, 0x7f, 0x2028, 0x2029, 0xfeff]),
  () => 0xd800 + below(0x800), () => 0xd800 + below(0x400), () => 0xdc00 + below(0x400),
  () => below(0xd800), () => 0xe000 + below(0x2000),
])()].map((u) => (u === 0xdbfe || u === 0xdbff ? u - 0x200 : u))[0];
write("strings.jsonl", Array.from({ length: 700 }, () => {
  const units = many(below(5) === 0 ? 60 : 12, unit);
  return [units, JSON.stringify(String.fromCharCode(...units))];
}));

// Documents: [text, stringify(parse(text)), the same indented or null].
const space = () => (below(8) === 0 ? pick([" ", "\n", "\t", "\r\n", "  "]) : "");
const numberText = () => pick([
  () => String(below(1000)), () => String(-below(1000)), () => "-0", () => "-0.0",
  () => `${below(100)}.0`, () => `${below(10)}e${below(30)}`, () => `${below(10)}.${below(1000)}E-${below(30)}`,
  () => String((random() - 0.5) * 10 ** (below(50) - 25)),
  () => pick(["9007199254740992", "9007199254740993", "-9007199254740993", "12345678901234567890",
    "18446744073709551616", "100000000000000000000000", "1e400", "-1e400", "1e-400", "0.1000000000000000055511151231257827", "4294967295"]),
])();
const character = () => pick([
  () => pick(["a", "b", " ", "é", "中", "😀", "/", "{", "}", "[", ",", ":"]),
  () => pick(['\\"', "\\\\", "\\/", "\\b", "\\f", "\\n", "\\r", "\\t"]),
  () => `\\u${(below(2) ? 0xd800 + below(0x800) : below(0x10000)).toString(16).padStart(4, "0")}`,
  () => pick(["\\ud83d\\ude00", "\\ud800\\ud800", "\\udc00\\ud800", "\\uD800"]),
])();
const stringText = () => `"${many(6, character).join("")}"`;
const keyText = () => pick([
  () => pick(['"a"', '"b"', '"c"', '"0"', '"1"', '"2"', '"10"', '"01"', '"-1"', '"1.5"',
    '"4294967294"', '"4294967295"', '"__proto__"', '""', '"\\u0031"']),
  () => `"${below(30)}"`,
  stringText,
])();
const document = (depth) => {
  const kind = below(depth > 3 ? 4 : 7);
  let body;
  if (kind === 0) body = numberText();
  else if (kind === 1) body = stringText();
  else if (kind === 2) body = pick(["true", "false", "null"]);
  else if (kind === 3) body = numberText();
  else if (kind === 4) body = `[${many(4, () => document(depth + 1)).join(",")}${space()}]`;
  else body = `{${many(6, () => `${space()}${keyText()}${space()}:${document(depth + 1)}`).join(",")}${space()}}`;
  return space() + body + space();
};
const documents = ['{"b":1,"10":2,"a":{"x":1,"2":3},"1":4,"b":5}', '{"2":[{"b":{},"0":[]}],"a":"},{\\"","1":{"z":1,"3":2}}'];
while (documents.length < 800) documents.push(document(0));
write("values.jsonl", documents.map((text, i) => {
  const value = JSON.parse(text);
  return [text, JSON.stringify(value), i < 250 ? JSON.stringify(value, null, 2) : null];
}));

// Failures: [text, stringify(message)] or [text, null] when it parses.
const noise = ["{", "}", "[", "]", ",", ":", '"', "\\", "x", "t", "n", "u", "0", "1", "-", "+", ".",
  "e", " ", "\n", "\r", "\u0001", "😀", "é", "'", "/", "true", "NaN"];
const broken = () => {
  // By code points, so that no pair is split in the text itself.
  let text = [...(below(3) === 0 ? document(0) : `[${document(1)},${document(1)}]`)];
  if (below(6) === 0) text = many(40, () => pick(noise)).join("").split("");
  text = [...text.join("")];
  for (let edits = 1 + below(2); edits > 0; edits--) {
    const at = below(text.length + 1);
    const kind = below(4);
    if (kind === 0) text.splice(at, 1);
    else if (kind === 1) text.splice(at, 0, pick(noise));
    else if (kind === 2) text.splice(at, 1, pick(noise));
    else text.length = at;
  }
  return text.join("");
};
const fixed = ["", " ", "{", "[", '"', "NaN", "Infinity", "undefined", "[object Object]", " NaN",
  "tru", "tru1", 'tru"', "tru ", "tru-", "-", "-x", "01", "-01", "1.", "1e+", '"\\', '"\\u', '"\\u12',
  '{"a":1,}', "[1,]", "😀", "[1,2,3,4,5,6,7,8,9,😀1234567890123]", "1\r\nx", "1\n\rx", "\ufeff{}"];
for (let length = 1; length <= 34; length++)
  for (const at of [0, 1, 9, 10, 11, length - 11, length - 10, length - 9, length - 1])
    if (at >= 0 && at < length) fixed.push(" ".repeat(at) + "x" + "a".repeat(length - at - 1));
const failures = [...fixed];
while (failures.length < 3200) failures.push(broken());
write("errors.jsonl", failures.map((text) => {
  try {
    JSON.parse(text);
    return [text, null];
  } catch (error) {
    return [text, JSON.stringify(error.message)];
  }
}));

// Lenient JSON: [text, stringify(decoded)] or [text, null] when it fails.
const lenient = Schema.decodeExit(fromLenientJson(Schema.Unknown));
const pieces = ["{", "}", "[", "]", ",", ",", ",", ":", '"a"', '"//"', '"/*"', '",}"', '"', "\\",
  "1", "true", "//", "/*", "*/", "*", "/", " ", "\n", "\r", "\u2028", "\u00a0", "\ufeff", "// c\n", "/* c */"];
const lenientText = () => {
  if (below(3) === 0) return many(14, () => pick(pieces)).join("");
  let text = [...document(0)];
  for (let edits = below(5); edits > 0; edits--) {
    const at = below(text.length + 1);
    text.splice(at, 0, pick([",", ",", "// c\n", "/* , */", " ", "\n", "/*", "\ufeff"]));
  }
  return (below(10) === 0 ? "\ufeff" : "") + text.join("").replace(/([\]}])/g, (m) => (below(2) ? `,${pick(["", " ", "\n"])}${m}` : m));
};
write("lenient.jsonl", Array.from({ length: 900 }, () => {
  const text = lenientText();
  const result = lenient(text);
  return [text, Exit.isSuccess(result) ? JSON.stringify(result.value) : null];
}));

// Digests: [text, canonicalJsonDigest(value)].
const { canonicalJsonDigest } = await import(`${upstream}/packages/contracts/src/canonicalDigest.ts`);
const digested = [[], ["runtime-request:a"], { b: 1, a: [null, { "\u{10000}": 1, "\uffff": 2 }] }, "\u{1f600}é"];
while (digested.length < 200) {
  try {
    digested.push(JSON.parse(document(0)));
  } catch {}
}
write("digests.jsonl", digested.map((value) => [JSON.stringify(value), canonicalJsonDigest(value)]));

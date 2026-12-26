// The body of a function in the page's own world, around what `prepare` of `page.js` made of an
// agent's script. It answers with JSON: what the script is worth, or what it threw.
const run = async () => {
  __BODY__
};
const plain = (value, depth = 0) => {
  if (depth > 300) throw new RangeError("Object reference chain is too long");
  if (value === null || typeof value !== "object")
    return ["bigint", "symbol", "function"].includes(typeof value) ? undefined : value;
  if (Array.isArray(value)) return value.map((one) => plain(one, depth + 1) ?? null);
  const copy = {};
  for (const key of Object.keys(value)) copy[key] = plain(value[key], depth + 1);
  return copy;
};
const worth = (value) => {
  const type = typeof value;
  if (value === undefined) return { type };
  if (value === null) return { type, subtype: "null", value };
  if (type === "symbol") return { type, description: String(value) };
  if (type === "bigint") return { type, description: `${value}n` };
  if (type === "number" && !(Number.isFinite(value) && !Object.is(value, -0)))
    return { type, description: Object.is(value, -0) ? "-0" : String(value) };
  return { type, value: type === "object" || type === "function" ? (plain(value) ?? {}) : value };
};
try {
  const all = await run();
  const text = JSON.stringify({ result: worth(__AWAITS__ ? await all[0] : all[0]) });
  if (text.length > 8_000_000) throw new RangeError("The result is too large");
  return text;
} catch (error) {
  const is = error !== null && typeof error === "object";
  const description = is ? String(error.stack && error.name ? `${error.name}: ${error.message}` : error) : String(error);
  return JSON.stringify({
    exceptionDetails: { text: "Uncaught", exception: { type: typeof error, className: is ? String(error.name) : "", description } },
  });
}

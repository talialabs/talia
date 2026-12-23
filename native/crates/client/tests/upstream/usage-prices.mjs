// Writes expected/usage-prices.json: what the redesigned web app's own code (`usagePriceForm.ts`,
// `usagePriceTable.ts`) makes of made-up fields and rows. Needs `. scripts/upstream-env.sh`, then
// `node usage-prices.mjs`.
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], { encoding: "utf8" });
const web = "apps/web/src/components/usage";

const folder = mkdtempSync(join(tmpdir(), "usage-prices-"));
// The translation library, as far as these files use it, for English.
writeFileSync(
  join(folder, "gt.mjs"),
  `const fill = (strings, values) =>
  strings.reduce((out, one, at) => out + one + (at < values.length ? (typeof values[at] === "string" ? values[at] : Object.values(values[at])[0]) : ""), "");
export const msg = (first, ...values) =>
  Array.isArray(first) ? fill(first, values) : typeof first === "string" ? first : (s, ...v) => fill(s, v);
export const part = (strings, ...values) => fill(strings, values);
export const plural = ({ count }, forms) => (count === 1 ? forms["=1"] : forms.other);
export const mSource = (words) => words;
`,
);
const rewrite = (source) =>
  source
    .replace(/from "gt-(react|i18n)"/g, 'from "./gt.mjs"')
    .replace(/from "@t3tools\/client-runtime\/list-format"/, 'from "./listFormat.ts"')
    .replace(/from "\.\/usagePriceForm"/, 'from "./usagePriceForm.ts"');
for (const [name, path] of [
  ["usagePriceForm.ts", `${web}/usagePriceForm.ts`],
  ["usagePriceTable.ts", `${web}/usagePriceTable.ts`],
  ["listFormat.ts", "packages/client-runtime/src/listFormat.ts"],
]) {
  writeFileSync(join(folder, name), rewrite(read(path)));
}
const form = await import(join(folder, "usagePriceForm.ts"));
const table = await import(join(folder, "usagePriceTable.ts"));
rmSync(folder, { recursive: true });

const texts = [
  "", " ", "0", "1", "12", "1.5", "1,5", ".5", ",5", "5.", "5,", ".", ",", "-1", "+1", "1e3",
  "1E-3", "1e+2", "1e", "1e+", "e3", ".e3", "1.2.3", "1,2,3", "abc", "1a", "0.0000001",
  "0.000001", "1e-7", "1e21", "1e400", "1e-400", "0e-400", "0.0", "00.10", "  2  ", "1 2",
  "Infinity", "NaN", "0x10", "15.000", "123456789012345678901234",
];
const rates = texts.map((text) => {
  const value = form.parseUsagePriceRate(text);
  return [text, value === undefined ? "blank" : value === null ? null : value.toString()];
});
const edits = [];
for (const from of ["", "1", "12.5", "-1x", "abc", "1.2.3"]) {
  for (const to of [...texts, "-1", "bc", "ac", "ab", "-x", "1.23", "1..3", "12.", "2.5"]) {
    edits.push([from, to, form.isUsagePriceEdit(from, to)]);
  }
}

// A made-up and repeatable choice of rows and servers.
let seed = 7;
const next = (below) => {
  seed = (Math.imul(seed, 1103515245) + 12345) >>> 0;
  return (seed >>> 16) % below;
};
const pick = (list) => list[next(list.length)];
const some = (list, at) => list.filter(() => next(at) === 0);
const MODELS = ["alpha", "beta", "gamma"];
const FIELDS = form.USAGE_PRICE_FIELDS.map((field) => field.key);
const price = () => ({
  inputCostPerMillionTokens: pick([0, 1, 2.5]),
  outputCostPerMillionTokens: pick([0, 8]),
  ...(next(2) ? { cacheReadCostPerMillionTokens: pick([0, 0.1]) } : {}),
  ...(next(3) ? {} : { cacheWriteCostPerMillionTokens: 3 }),
});
const target = (label) => {
  const prices = {};
  const aliases = {};
  for (const model of MODELS) {
    if (next(3) === 0) prices[model] = price();
    else if (next(4) === 0) aliases[model] = pick(MODELS.filter((one) => one !== model).concat("delta"));
  }
  return {
    environmentId: label,
    label,
    prices: next(12) === 0 ? null : prices,
    aliases: next(5) === 0 ? null : aliases,
    unavailable: next(10) === 0 ? "Offline" : null,
  };
};
const draft = (at) => {
  const isNew = next(2) === 0;
  const values = {};
  for (const field of some(FIELDS, pick([2, 2, 4]))) {
    values[field] = pick(["", "0", "1", "2.5", "8", "3", "x", "1,5", " 4 "]);
  }
  const alias = next(4) === 0 ? pick(["", "alpha", "beta", "gamma", "delta", " beta "]) : undefined;
  return {
    id: `row${at}`,
    model: pick(isNew ? [...MODELS, "", "delta", " alpha "] : MODELS),
    isNew,
    values,
    ...(alias === undefined ? {} : { alias }),
    ...(next(8) === 0 ? { removed: true } : {}),
  };
};

const tables = [];
for (let at = 0; at < 320; at++) {
  const targets = ["Desk", "Attic", "Shed"].slice(0, pick([1, 1, 2, 3])).map(target);
  const drafts = [draft(0), draft(1), draft(2)].slice(0, pick([1, 1, 2, 3]));
  const models = [pick(MODELS), "delta"];
  tables.push({
    targets,
    drafts,
    models,
    cells: models.map((model) => {
      const alias = table.usageAliasCell(targets, model);
      return [
        [alias.value, alias.placeholder],
        ...FIELDS.map((field) => {
          const cell = table.usagePriceCell(targets, model, field);
          return [cell.value, cell.placeholder];
        }),
      ];
    }),
    changes: targets.map((one) => {
      const { changes, errors } = table.usagePriceTableChanges(one, drafts);
      // As `writeUsagePrices` makes the patch of them.
      const prices = changes.flatMap((change) => ("price" in change ? [[change.model, change.price]] : []));
      const aliases = changes.flatMap((change) => ("alias" in change ? [[change.model, change.alias]] : []));
      const patch = {
        ...(prices.length > 0 ? { usagePriceOverrides: Object.fromEntries(prices) } : {}),
        ...(aliases.length > 0 ? { usageModelAliases: Object.fromEntries(aliases) } : {}),
      };
      return { wrong: [...errors.keys()].sort(), patch: changes.length === 0 ? null : patch };
    }),
    errors: Object.fromEntries(
      [...table.usagePriceTableErrors(targets, drafts, "en-US")].map(([id, error]) => [
        id,
        [error.message, error.incomplete],
      ]),
    ),
  });
}
const out = join(import.meta.dirname, "expected/usage-prices.json");
writeFileSync(out, `${JSON.stringify({ rates, edits, tables })}\n`);
console.log(out);

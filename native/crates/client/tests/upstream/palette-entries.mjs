// Writes expected/palette-entries.json: every action the web app's command palette can list, in its
// order, with the words it is found by and the command whose keys stand beside it, read from the web
// app's own sources with TypeScript's parser; and what "Layout…" and "Open beside…" hold. Needs `. scripts/upstream-env.sh`, then
// `node palette-entries.mjs`.
import { execFileSync } from "node:child_process";
import { readdirSync, mkdirSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], {
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
  });
const store = join(process.env.TALIA_UPSTREAM, "node_modules/.pnpm");
const found = readdirSync(store).find((name) => /^typescript@6\./.test(name));
const ts = createRequire(import.meta.url)(join(store, found, "node_modules/typescript"));

const parse = (path) =>
  ts.createSourceFile(path, read(path), ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX);
const walk = (node, visit) => {
  visit(node);
  ts.forEachChild(node, (child) => walk(child, visit));
};
const property = (object, name) =>
  object.properties.find((one) => one.name?.getText() === name)?.initializer;
// A string, or the words of a `gt` or `msg` template or call.
const words = (node) => {
  if (!node) return null;
  if (ts.isStringLiteralLike(node)) return node.text;
  if (ts.isTaggedTemplateExpression(node)) return node.template.getText().slice(1, -1);
  if (ts.isCallExpression(node)) return words(node.arguments[0]);
  return null;
};
const strings = (node) =>
  node && ts.isArrayLiteralExpression(node)
    ? node.elements.filter((one) => ts.isStringLiteralLike(one)).map((one) => one.text)
    : [];

const actions = [];
walk(parse("apps/web/src/components/CommandPalette.tsx"), (node) => {
  if (!ts.isObjectLiteralExpression(node)) return;
  const value = property(node, "value");
  if (!value || !(ts.isStringLiteralLike(value) || ts.isTemplateExpression(value))) return;
  const id = ts.isStringLiteralLike(value) ? value.text : value.getText().slice(1, -1);
  if (!/^(action:|find-)/.test(id)) return;
  const shortcut = property(node, "shortcutCommand");
  actions.push({
    value: id,
    title: words(property(node, "title")),
    terms: strings(property(node, "searchTerms")),
    keys: shortcut && ts.isStringLiteralLike(shortcut) ? shortcut.text : null,
  });
});

const pages = {};
walk(parse("apps/web/src/layout/pageRegistry.ts"), (node) => {
  if (!ts.isPropertyAssignment(node) || !ts.isObjectLiteralExpression(node.initializer)) return;
  const title = words(property(node.initializer, "openLabel"));
  if (!title) return;
  const name = node.name.getText().replaceAll('"', "");
  pages[name] = { title, terms: strings(property(node.initializer, "searchTerms")) };
});

// The pull request entry is also found by every host's words, in the registry's order.
const registry = read("packages/source-control-definitions/src/registry.ts");
const list = registry.slice(registry.indexOf("["), registry.indexOf("]"));
const order = [...list.matchAll(/(\w+)\.definition/g)].map((one) => one[1]);
const packages = Object.fromEntries(
  [...registry.matchAll(/import \* as (\w+) from "@t3tools\/(source-control-[a-z-]+)\/shared/g)].map(
    (one) => [one[1], one[2]],
  ),
);
const hosts = order.flatMap((name) => {
  const text = read(`packages/${packages[name]}/src/shared/definition.ts`);
  const label = /^  label: "([^"]+)"/m.exec(text)[1];
  const request = text.slice(text.indexOf("changeRequest: {"));
  const short = /shortLabel: "([^"]+)"/.exec(request)[1].toLowerCase();
  const plural = /plural: "([^"]+)"/.exec(request)[1];
  return [plural, `${short}s`, short, ...label.toLowerCase().split(/[^a-z0-9]+/u)].filter(Boolean);
});
pages["pull-requests"].terms = [...new Set([...hosts, ...pages["pull-requests"].terms])];

// "Open beside…" and "Layout…": what each holds, and what the lists themselves are found by.
const lists = { layout: [], beside: [] };
walk(parse("apps/web/src/layout/layoutPaletteItems.tsx"), (node) => {
  if (!ts.isObjectLiteralExpression(node)) return;
  const command = property(node, "command");
  const value = property(node, "value");
  if (command && ts.isStringLiteralLike(command)) {
    lists.layout.push({
      command: command.text,
      title: words(property(node, "title")),
      terms: strings(property(node, "searchTerms")),
    });
  } else if (value && ts.isStringLiteralLike(value) && property(node, "addonIcon")) {
    lists[`${value.text.replace("action:", "")}List`] = {
      title: words(property(node, "title")),
      terms: strings(property(node, "searchTerms")),
    };
  }
});
walk(parse("apps/web/src/components/SurfaceLauncher.tsx"), (node) => {
  if (!ts.isObjectLiteralExpression(node)) return;
  const [kind, label, shortcut] = ["kind", "label", "shortcut"].map((name) => property(node, name));
  if (!kind || !shortcut || !ts.isStringLiteralLike(shortcut)) return;
  lists.beside.push({ kind: kind.text, title: words(label), letter: shortcut.text.toLowerCase() });
});

mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(
  new URL("expected/palette-entries.json", import.meta.url),
  `${JSON.stringify({ actions, pages, lists }, null, 1)}\n`,
);

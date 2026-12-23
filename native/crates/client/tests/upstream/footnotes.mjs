// Writes expected/footnotes.json: how the web app's Markdown pipeline (remark-parse, remark-gfm,
// remark-rehype, as react-markdown runs them) numbers footnote references and which notes it lists.
// Needs `. scripts/upstream-env.sh`, then `node footnotes.mjs`.
import { mkdirSync, readdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const store = join(process.env.TALIA_UPSTREAM, "node_modules/.pnpm");
const from = async (name, version) => {
  const folder = readdirSync(store).find((one) => one === `${name}@${version}` || one.startsWith(`${name}@${version}_`));
  const at = join(store, folder, "node_modules", name);
  const entry = name === "unified" || name === "remark-rehype" ? "index.js" : "lib/index.js";
  return (await import(pathToFileURL(join(at, entry)).href)).default;
};
const unified = (await import(pathToFileURL(join(store, "unified@11.0.5/node_modules/unified/index.js")).href)).unified;
const parse = await from("remark-parse", "11.0.0");
const gfm = await from("remark-gfm", "4.0.1");
const rehype = await from("remark-rehype", "11.1.2");

const TEXTS = [
  "Footnote here[^1].\n\n[^1]: The footnote.",
  "b[^b] a[^a] again[^b]\n\n[^a]: first written\n[^b]: second written",
  "x[^1]\n\n[^1]: used\n\n[^2]: never referred to",
  "no definition[^9] here",
  "half[^1] and[^2]\n\n[^2]: only the second",
  "in `code[^1]` not\n\n[^1]: unused then",
  "a[^Note]\n\n[^note]: the case does not matter",
  "a[^1]\n\n[^1]: the first holds\n[^1]: not this one",
  "a[^a]\n\n[^a]: refers on[^b]\n\n[^b]: only from a note",
  "two[^1][^2]\n\n[^1]: one\n[^2]: two",
  "[^1]: defined before\n\nused after[^1]",
  "- item[^l]\n\n> quoted[^q]\n\n[^l]: from a list\n[^q]: from a quote",
  "| a[^t] |\n| --- |\n| b |\n\n[^t]: from a table",
  "1 2 3 4 5 6 7 8 9 10 11: a[^1] b[^2] c[^3] d[^4] e[^5] f[^6] g[^7] h[^8] i[^9] j[^10]\n\n" +
    Array.from({ length: 10 }, (_, at) => `[^${at + 1}]: note ${at + 1}`).join("\n"),
];

const text = (node) => node.value ?? (node.children ?? []).map(text).join("");
const all = (node, test, found = []) => {
  if (test(node)) found.push(node);
  for (const child of node.children ?? []) all(child, test, found);
  return found;
};

const processor = unified().use(parse).use(gfm).use(rehype);
const answers = TEXTS.map((source) => {
  const tree = processor.runSync(processor.parse(source));
  const section = all(tree, (node) => node.properties?.dataFootnotes !== undefined)[0];
  const inSection = new Set(section ? all(section, () => true) : []);
  const references = all(tree, (node) => node.properties?.dataFootnoteRef !== undefined);
  const notes = section ? all(section, (node) => node.tagName === "li") : [];
  return {
    text: source,
    numbers: references.filter((node) => !inSection.has(node)).map((node) => Number(text(node))),
    // The words of each note, without the arrow back and without its own references.
    notes: notes.map((note) =>
      text({
        children: all(note, (node) => node.tagName === "p")[0].children.filter(
          (node) => node.tagName !== "a" && node.tagName !== "sup",
        ),
      }).trim(),
    ),
  };
});
mkdirSync("expected", { recursive: true });
writeFileSync("expected/footnotes.json", `${JSON.stringify(answers, null, 2)}\n`);

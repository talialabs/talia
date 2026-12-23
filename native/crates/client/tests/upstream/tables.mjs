// Writes expected/tables.json: the forms the redesigned web app copies a table in, from its own
// serializers, for tables drawn from Markdown as the web app draws an answer (GFM, raw `<br>` kept,
// no chips for files). Needs `. scripts/upstream-env.sh`, then `node tables.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readdirSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const CASES = [
  "| Reading | Depth |\n|---|---:|\n| first | 912 |\n| second, at night | 884 |",
  "| a | b | c |\n|:--|:-:|--:|\n| left | centre | right |\n| longer left text | x | 1 |",
  "| Name | What it does |\n|---|---|\n| `cargo test -p signal` | runs **all** *fourteen* tests |\n| `a \\| b` | a pipe \\| in words |",
  "| Head |\n|---|\n| ~~old~~ and ~~ new ~~ and ~one~ |",
  "| a | b |\n|---|---|\n| [docs](https://example.com/a?b=1&c=2) | https://example.com/x_y |\n| [ padded ](https://example.com) | <https://example.com/> |",
  "| a | b |\n|---|---|\n| mail@example.com | [write](mailto:mail@example.com) |\n| <mail@example.com> | [^1] is bare |",
  "| a |\n|---|\n| one<br>two<br/>three |",
  "| a |\n|---|\n| [with space](https://example.com/a%20b) and [paren](https://example.com/(x)) |",
  "| a |\n|---|\n| snake_case_name and _emph_ and 2 * 3 * 4 and *real* |",
  "| a |\n|---|\n| 5 < 6 and <tag and a & b &amp; &copy; and [brackets] and `` `tick` `` |",
  "| a |\n|---|\n| $5 and $10 | \n| $x^2$ is math, a lone $ is not |",
  "| a |\n|---|\n| C:\\Users\\me\\file_name.txt and back\\slash and \\*escaped\\* |",
  "| a | b |\n|---|---|\n| #not a heading | - not a list |\n| 1. not ordered | > not a quote |",
  '| a | b |\n|---|---|\n| say "hi", twice | `  spaced  ` |\n| trailing\\ | ![alt text](https://example.com/i.png) |',
  "| 名前 | ✅ ok | ⚠️ |\n|---|---|---|\n| 灯台 | ❌ no | é 👨‍👩‍👧 🇫🇷 |",
  "| a | b | c |\n|---|---|---|\n| only one |\n| 1 | 2 | 3 | 4 |",
  "| Command | Output |\n|---|---|\n| `echo \"```\"` | a fence |",
  "| a |\n|---|",
  "| **bold with `code`** | x |\n|---|---|\n| wow![link](https://example.com) | *[inside](https://example.com/z)* |",
  "| a |\n|---|\n| www.example.com and see https://example.com. |",
  "| a |\n|---|\n| [#12](#section) and [^note] |",
];

const scratch = mkdtempSync(join(tmpdir(), "talia-tables-"));
const archive = join(scratch, "shared.tar");
execFileSync("git", ["-C", upstream, "archive", `--output=${archive}`, WEB, "packages/shared/src"]);
execFileSync("tar", ["-xf", archive, "-C", scratch, "--strip-components=3"]);
symlinkSync(join(upstream, "packages/shared/node_modules"), join(scratch, "node_modules"));

const store = join(upstream, "node_modules/.pnpm");
const load = async (name, entry = "index.js") => {
  const folder = readdirSync(store)
    .filter((found) => found.startsWith(`${name}@`))
    .sort()
    .at(-1);
  return import(join(store, folder, "node_modules", name, entry));
};
const { unified } = await load("unified");
const remarkParse = (await load("remark-parse")).default;
const remarkGfm = (await load("remark-gfm")).default;
const remarkRehype = (await load("remark-rehype")).default;
const rehypeRaw = (await load("rehype-raw")).default;
const { toHtml } = await load("hast-util-to-html");
const { JSDOM } = await load("jsdom", "lib/api.js");

const window = new JSDOM("").window;
for (const name of ["Node", "Element", "HTMLElement", "SVGElement", "Text", "document", "NodeFilter"]) {
  globalThis[name] = window[name];
}
const clipboard = await import(join(scratch, "markdownClipboard.ts"));

const processor = unified()
  .use(remarkParse)
  .use(remarkGfm)
  .use(remarkRehype, { allowDangerousHtml: true })
  .use(rehypeRaw);

const out = [];
for (const source of CASES) {
  const tree = await processor.run(processor.parse(source));
  const host = window.document.createElement("div");
  host.innerHTML = toHtml(tree);
  const table = host.querySelector("table");
  const chat = clipboard.serializeTableElementForChat(table);
  out.push({
    source,
    markdown: clipboard.serializeTableElementToMarkdown(table),
    csv: clipboard.serializeTableElementToCsv(table),
    html: clipboard.serializeTableElementToHtml(table),
    chat: chat.text,
    chatHtml: chat.html,
  });
}
mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(new URL("expected/tables.json", import.meta.url), `${JSON.stringify(out, null, 1)}\n`);
rmSync(scratch, { recursive: true });

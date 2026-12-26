// Writes expected/directives.json: what the web app shows in place of Codex's inline directives in
// made-up answers, and expected/citation_names.json: what it names cited files. Needs `. scripts/upstream-env.sh`, then `node directives.mjs`.
import { mkdirSync, writeFileSync } from "node:fs";
import { load, close } from "./words.mjs";

const { renderCodexInlineDirectivesAsMarkdown: shown } = await load("/src/markdown/markdownText.ts");
const { resolveCodexFileCitationLink } = await load(
  `/@fs${process.env.TALIA_UPSTREAM}/packages/shared/src/codexFileCitations.ts`);

const cite = (attributes) => `:codex-file-citation{${attributes}}`;
const cases = [
  `See ${cite('path="src/tide.rs" line_range_start="12" line_range_end="20"')}.`,
  cite('path="/home/keeper/log.txt"'),
  cite("path='notes/two words.md'"),
  cite("path=src/lamp.rs"),
  cite('path="C:\\\\boats\\\\list.txt" line_range_start="3"'),
  cite('path="file:///tmp/a%20b.txt"'),
  cite('path="sandbox:/mnt/data/out.csv"'),
  cite('path="docs/100%#1?.md"'),
  cite('path="a:b/c.rs"'),
  cite('path="Makefile"'),
  cite('path="/etc/hosts"'),
  cite('path="src/[id]/a_b*.ts"'),
  cite('path="a&amp;b.txt"'),
  cite('path="x.rs" line_range_start="0"'),
  cite('path="x.rs" line_range_start="one"'),
  cite('path="https://example.invalid/a"'),
  cite('path="//box/share/file.txt"'),
  cite('line_range_start="2"'),
  cite('path="  "'),
  `:codex-file-citation[named]{path="src/a.rs"}`,
  `:codex-file-citation and words`,
  `:codex-file-citations{path="a"}`,
  `::codex-file-citation{path="a"}`,
  `\\${cite('path="a.rs"')}`,
  `\`${cite('path="a.rs"')}\``,
  `\`\`\`\n${cite('path="a.rs"')}\n\`\`\``,
  `    ${cite('path="a.rs"')}`,
  `[in ${cite('path="a.rs"')}](https://example.invalid)`,
  `- ${cite('path="a.rs"')}\n> ${cite('path="b.rs"')}`,
  `| file |\n|---|\n| ${cite('path="a|b.rs"')} |`,
  `${cite('path="a.rs"')}${cite('path="b.rs"')}`,
  cite('path="a.rs"\nline_range_start="4"'),
  `:codex-file-citation{path="a.rs"`,
  `Then :codex-followup[Run the tests]{prompt="Run all the tests"}`,
  `:codex-followup[**Bold** one]{prompt="p"}`,
  `:codex-followup[]{prompt="p"}`,
  `:codex-followup[No prompt]`,
  `:codex-followup[Blank]{prompt=" "}`,
  `:codex-followup[a [nested] one]{prompt="p"}`,
  `:codex-followup[see ${cite('path="a.rs"')}]{prompt="p"}`,
  `::artifact-template{skill_name="x"}`,
];

mkdirSync(new URL("expected", import.meta.url), { recursive: true });
writeFileSync(new URL("expected/directives.json", import.meta.url),
  `${JSON.stringify(cases.map((words) => ({ words, shown: shown(words) })), null, 1)}\n`);
const paths = ["app/[id].ts", "app/[...slug].tsx", "app/[[id]].ts", "a[1].ts", "src/a_b*.ts", "x^$1.md"];
const names = paths.map((path) => ({ words: `See ${cite(`path="${path}"`)}.`, name: resolveCodexFileCitationLink({ path }).label }));
writeFileSync(new URL("expected/citation_names.json", import.meta.url), `${JSON.stringify(names, null, 1)}\n`);
await close();

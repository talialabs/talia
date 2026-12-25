// Writes expected/math.json: what the web app takes for math in made-up answers. Needs
// `. scripts/upstream-env.sh`, then `node math.mjs`.
import { mkdirSync, writeFileSync } from "node:fs";
import { tree, close } from "./words.mjs";

const cases = [
  "Euler: $e^{i\\pi} + 1 = 0$.",
  "It costs $5.", "From $5 to $10 a month.", "$0.60 to $12.50 per million", "$5.00/$6.00",
  "Pay $5, get $x$ back.", "echo $HOME and $PATH", "$HOME/bin:$PATH", "a $ b $ c",
  "$ x $", "$x $", "$ x$", "$x$y", "$x$1", "$x$th", "a$x$", "5$x$", "$(2+1)$D", "\\$x$", "$x\\$y$",
  "$$\nx^2\n$$", "$$x^2$$", "text $$x^2$$ text", "$$\nx^2", "\\(a+b\\)", "so \\(a+b\\) holds", "\\[a+b\\]", "\\[\na+b\n\\]",
  "`$x$`", "```\n$x$\n```", "```math\nx^2\n```", "```latex\nx^2\n```", "$$", "$$$", "$a$ and $b$",
  "($x$)", "\"$x$\"", "$x$.", "**$x$**", "[$x$](https://example.com)", "| $a$ | b |\n|---|---|\n| 1 | $c$ |",
  "$a\nb$", "cost: $1,000 and $2,000", "US$5 and CA$6", "$10^6$", "$-1$", "$1$", "$100", "$5$",
  "the $5-$10 range", "$5 - $10", "`a` costs $3 `b` $4",
  "So it is \\[1\\].", "\\[1\\]", "So \\[1, 2\\] and \\[3\\].", "\\[1\\]: note", "- \\[1\\] one", "\\[ 12 \\]",
  "**\\[1\\]**", "| a \\[1\\] | b |\n|---|---|\n| 1 | c \\[2\\] |", "\\[1.5\\]", "\\[\n1\n\\]", "see \\[x\\] now",
];
const text = (node) => (node.type === "text" ? node.value : (node.children ?? []).map(text).join(""));
const found = (node, all) => {
  const kind = node.properties?.dataMarkdownMath;
  if (kind) all.push({ kind, tex: text(node).trim() });
  else for (const child of node.children ?? []) found(child, all);
  return all;
};
mkdirSync(new URL("expected", import.meta.url), { recursive: true });
writeFileSync(new URL("expected/math.json", import.meta.url),
  `${JSON.stringify(cases.map((words) => ({ words, math: found(tree(words), []) })), null, 1)}\n`);
await close();

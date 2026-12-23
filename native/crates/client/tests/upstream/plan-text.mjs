// Writes expected/plan-text.json: what the web app's plan card makes of a plan, from its own code.
// Needs `. scripts/upstream-env.sh`, then `node plan-text.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const FILES = ["apps/web/src/proposedPlan.ts", "packages/shared/src/proposedPlanText.ts"];
const upstream = process.env.TALIA_UPSTREAM;
// The files are run from the checkout, so that they find what they import; they have to be the
// spec's.
execFileSync("git", ["-C", upstream, "diff", "--quiet", WEB, "--", ...FILES]);
const load = (path) => import(pathToFileURL(join(upstream, path)).href);
const web = await load(FILES[0]);
const shared = await load(FILES[1]);

const long = (title) => `# ${title}\n\n## Summary\n\n${Array.from({ length: 30 }, (_, i) => `${i + 1}. Step ${i + 1}`).join("\n")}\n`;
const CASES = [
  "# Move the signal\n\nStart it at once.",
  "Move the signal without a heading.",
  "\n\n## Summary\n\nTwo steps.\n\n- one\n- two",
  "# A `code` *title* with **strong** words ##\n\nBody",
  "# [Link](https://example.com) and \\* stars &amp; more\n\nBody",
  "Setext title\n============\n\nSummary\n-------\n\nBody text",
  "<!-- internal note -->\n\n# Titled\n\nBody",
  "<!-- one --> kept words\n# Titled\nBody",
  "Intro line.\n\n# The title\n\nThe body.",
  "```md\n# not a title\n```\n\n# Real title\n\ntext",
  "# snake_case_name stays\n\nx",
  "#\n\n## Second\n\nx",
  "",
  long("A long plan"),
  `# Fenced\n\n\`\`\`sh\n${Array.from({ length: 20 }, (_, i) => `echo ${i}`).join("\n")}\n\`\`\`\n\nDone`,
  `- item\n\n  ~~~\n${Array.from({ length: 20 }, (_, i) => `  line ${i}`).join("\n")}\n  ~~~\n`,
  "# Äpfel & Öl: ça va?\n\nx",
  "# CON\n\nx",
  `# ${"long ".repeat(80)}\n\nx`,
];

const results = CASES.map((plan) => ({
  plan,
  title: shared.proposedPlanTitle(plan),
  shown: shared.stripDisplayedPlanMarkdown(plan),
  preview: web.buildCollapsedProposedPlanPreviewMarkdown(plan, { maxLines: 10 }, () => "Plan preview unavailable."),
  filename: web.buildProposedPlanMarkdownFilename(plan),
}));
mkdirSync(join(import.meta.dirname, "expected"), { recursive: true });
writeFileSync(join(import.meta.dirname, "expected/plan-text.json"), `${JSON.stringify(results, null, 1)}\n`);

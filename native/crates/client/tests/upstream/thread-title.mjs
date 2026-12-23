// Writes expected/thread-title.json: the title the web app gives a thread from its first message
// (its own `deriveThreadTitleSeed`), for made-up messages with chips.
// Needs `. scripts/upstream-env.sh`, then `node thread-title.mjs`.
import { execFileSync } from "node:child_process";
import { writeFileSync } from "node:fs";
import { close, load } from "./words.mjs";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
execFileSync("git", ["-C", upstream, "diff", "--quiet", "HEAD", WEB, "--",
  "packages/client-runtime/src/operations/threadTitle.ts",
  "packages/client-runtime/src/composerModelMentions.ts",
  ...["composerContextReferences", "composerInlineTokens", "assistantCitations", "speech", "String"]
    .map((name) => `packages/shared/src/${name}.ts`)]);
const { deriveThreadTitleSeed } = await load(
  `/@fs${upstream}/packages/client-runtime/src/operations/threadTitle.ts`);

const chip = (label, kind, id = "a1") => `[${label}](t3-context://v1/${kind}/${id})`;
const quote = "[Assistant quote](t3-citation://v1/env/thread/message?text=the+lamp+is+lit"
  + "&start=0&end=15&prefix=&suffix=)";
const CASES = [
  ["Fix the\n\n lamp ", 0], ["", 0], ["", 1], ["  \n", 2],
  [`Look at ${chip("#7", "pull-request")} please`, 0],
  [chip("#7", "pull-request"), 0], [chip("Terminal 1", "terminal"), 0],
  [`${chip("shot.png", "image")} why is it dark?`, 0], [chip("shot.png", "image"), 0],
  [chip("shot.png", "image"), 1],
  [`${chip("one.png", "image", "a")} ${chip("two.png", "image", "b")}`, 0],
  [`${chip("one.png", "image", "a")} ${chip("one.png", "image", "a")}`, 0],
  [`See ${chip("tide  table", "file")}, then [lamp.rs](src/lamp.rs)`, 0],
  ["Mend [lamp.rs](src/lamp.rs) and [a site](https://example.com/lamp)", 0],
  ["Mend [lamp.rs](src/lamp.rs)", 0], ["Read @src/lamp.rs", 0],
  [`${quote} is that so?`, 0], [quote, 0],
  ["Ask model:codex/gpt-6 and (model:claude/opus[1m]).", 0],
  ["supermodel:codex/gpt model:9/x model:codex/... model:codex/a,b", 0],
  ["model:open/anthropic/opus! then model:codex/x(y)z) end", 0],
  [`Use ${chip("review", "skill")} on ${chip("the whole of the harbour", "diff")} now, please`, 0],
  [`\`\`\`\n${chip("#7", "pull-request")}\n\`\`\``, 0],
  ["Make the harbour map zoom to the keeper's cottage when asked", 0],
];
const image = { type: "image", name: "shot.png", sizeBytes: 1, mimeType: "image/png" };
const kept = CASES.map(([text, pictures]) => ({ text, pictures,
  // None of these has a placeholder, so a message is its own words.
  title: deriveThreadTitleSeed({ text, attachments: Array(pictures).fill(image) }, String) }));
writeFileSync(new URL("expected/thread-title.json", import.meta.url),
  `${JSON.stringify(kept, null, 1)}\n`);
await close();

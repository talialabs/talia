// Writes expected/task-templates.json: the examples upstream offers while there is no scheduled
// task. Needs `. scripts/upstream-env.sh`, then `node task_templates.mjs`.
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { join } from "node:path";

const file = "packages/client-runtime/src/scheduledTaskTemplates.ts";
const source = stripTypeScriptTypes(readFileSync(join(process.env.TALIA_UPSTREAM, file), "utf8"))
  // The words of the source language are the ones shown.
  .replace('import { msg } from "gt-i18n";', "const msg = (words) => words;");
const url = `data:text/javascript,${encodeURIComponent(source)}`;
const { SCHEDULED_TASK_TEMPLATES } = await import(url);

const here = new URL(".", import.meta.url).pathname;
mkdirSync(join(here, "expected"), { recursive: true });
writeFileSync(
  join(here, "expected/task-templates.json"),
  `${JSON.stringify(SCHEDULED_TASK_TEMPLATES, null, 1)}\n`,
);

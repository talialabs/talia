// Records what upstream's functions give for generated inputs, one file per
// group in cases/. Run through ../regenerate.sh.
import * as fs from "node:fs";
import * as path from "node:path";

import { Group, ownThreads, seed } from "./harness.mjs";
import { capabilities, scenarios } from "./scenarios.mjs";

const out = process.argv[2];
const here = import.meta.dirname;
const write = (name, rows) =>
  fs.writeFileSync(path.join(out, name), rows.map((row) => JSON.stringify(row)).join("\n") + "\n");

write("capabilities.jsonl", capabilities);
const files = fs.readdirSync(path.join(here, "cases")).sort();
for (const file of files) {
  const name = file.replace(/\.mjs$/, "");
  const module = await import(`./cases/${file}`);
  const group = new Group(scenarios.length);
  seed(name);
  await module.default(group, scenarios);
  write(`cases_${name}.jsonl`, group.cases);

  // A function that answers one thing for every input proves little.
  const answers = new Map();
  for (const [fn, , , answer] of group.cases) {
    if (!answers.has(fn)) answers.set(fn, new Map());
    const key = JSON.stringify(answer);
    answers.get(fn).set(key, (answers.get(fn).get(key) ?? 0) + 1);
  }
  for (const [fn, seen] of answers) {
    const total = [...seen.values()].reduce((a, b) => a + b, 0);
    const most = Math.max(...seen.values());
    const note = seen.size === 1 ? "  <- always the same" : most / total > 0.97 ? "  <- almost always the same" : "";
    console.log(`${name}.${fn}: ${total} cases, ${seen.size} answers${note}`);
  }
}

write("scenarios.jsonl", [...scenarios.map((scenario) => scenario.json), ...ownThreads]);

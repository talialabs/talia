// Asks upstream's server about folders made from trees/ and writes what it
// answers into expected/. tests/it asks talia the same and compares.
import { createHash } from "node:crypto";
import { writeFileSync } from "node:fs";

import { withUpstream } from "../../../talia-web/tests/upstream/upstream.mjs";
import { setTimeout as delay } from "node:timers/promises";

import { browseCases } from "./cases/browse.mjs";
import { ignoredCases } from "./cases/ignored.mjs";
import { listCases } from "./cases/list.mjs";
import { metadataCases } from "./cases/metadata.mjs";
import { readCases } from "./cases/read.mjs";
import { recentCases } from "./cases/recent.mjs";
import { searchCases, walkerCases } from "./cases/search.mjs";
import { makeTree, readTree, unlockTree } from "./tree.mjs";

const SECTIONS = [
  { name: "read", tree: "read", method: "projects.readFile", cases: readCases },
  { name: "browse", tree: "browse", method: "filesystem.browse", cases: browseCases },
  { name: "metadata", tree: "metadata", method: "filesystem.getMetadata", cases: metadataCases },
  { name: "search", tree: "ranked", method: "projects.searchEntries", cases: searchCases },
  { name: "walkers", tree: "find", method: "projects.searchEntries", cases: walkerCases },
  { name: "list", tree: "find", method: "projects.listEntries", cases: listCases },
  { name: "ignored", tree: "find", method: "projects.listIgnoredFiles", cases: ignoredCases },
  // The engine reads git's status behind the first search: `settle` waits.
  {
    name: "recent",
    tree: "recent",
    method: "projects.searchEntries",
    cases: recentCases,
    settle: 3000,
  },
];

/** Long file contents and listings are kept as their length and hash. */
const short = (value) => {
  if (typeof value === "string" && value.length > 2000) {
    return { sha256: createHash("sha256").update(value).digest("hex"), length: value.length };
  }
  if (Array.isArray(value)) {
    if (value.length > 300) {
      const text = JSON.stringify(value);
      return { sha256: createHash("sha256").update(text).digest("hex"), items: value.length };
    }
    return value.map(short);
  }
  if (value && typeof value === "object") {
    return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, short(item)]));
  }
  return value;
};

const wanted = process.argv.slice(2);
for (const section of SECTIONS) {
  if (wanted.length && !wanted.includes(section.name)) continue;
  await withUpstream(async ({ connect, sandbox, scrub }) => {
    const tree = readTree(section.tree);
    makeTree(sandbox.root, tree);
    const client = await connect();
    const answers = [];
    if (section.settle) {
      const [, first] = section.cases[0];
      const text = JSON.stringify(first).replaceAll("<root>", sandbox.root);
      await client.call(section.method, JSON.parse(text));
      await delay(section.settle);
    }
    for (const [name, payload] of section.cases) {
      const text = JSON.stringify(payload).replaceAll("<root>", sandbox.root);
      const exit = await client.call(section.method, JSON.parse(text));
      answers.push({ name, payload, exit: scrub(short(exit)) });
    }
    writeFileSync(
      new URL(`expected/${section.name}.json`, import.meta.url),
      `${JSON.stringify(answers, null, 1)}\n`,
    );
    console.log(`${section.name}: ${answers.length} answers`);
    unlockTree(sandbox.root, tree);
  });
}

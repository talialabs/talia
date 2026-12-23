// Asks upstream's server about folders made from trees/ and writes what it
// answers into expected/. tests/it asks talia the same and compares.
import { createHash } from "node:crypto";
import { readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { withUpstream } from "../../../talia-web/tests/upstream/upstream.mjs";
import { setTimeout as delay } from "node:timers/promises";

import { browseCases } from "./cases/browse.mjs";
import { contentsCases } from "./cases/contents.mjs";
import { faviconCases, faviconSetup } from "./cases/favicon.mjs";
import { ignoredCases } from "./cases/ignored.mjs";
import { listCases } from "./cases/list.mjs";
import { metadataCases } from "./cases/metadata.mjs";
import { readCases } from "./cases/read.mjs";
import { recentCases } from "./cases/recent.mjs";
import { searchCases, walkerCases } from "./cases/search.mjs";
import { writeCases, writeSettings, writeSetup } from "./cases/write.mjs";
import { makeTree, readTree, unlockTree } from "./tree.mjs";

const SECTIONS = [
  { name: "read", tree: "read", method: "projects.readFile", cases: readCases },
  { name: "browse", tree: "browse", method: "filesystem.browse", cases: browseCases },
  { name: "metadata", tree: "metadata", method: "filesystem.getMetadata", cases: metadataCases },
  {
    name: "search",
    tree: "ranked",
    method: "projects.searchEntries",
    cases: searchCases,
    perCpu: true,
  },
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
  // Content search, once from the engine's index and once as while it is still
  // being built, which needs the upstream of never-ready.sh.
  {
    name: "contents",
    tree: "grep",
    method: "projects.searchContents",
    cases: contentsCases,
    warm: true,
    settle: 3000,
  },
  {
    name: "gitgrep",
    tree: "grep",
    method: "projects.searchContents",
    cases: contentsCases,
    patched: true,
  },
  {
    name: "favicon",
    tree: "favicon",
    method: "assets.createUrl",
    cases: faviconCases,
    setup: faviconSetup,
    // The URL holds a signature and a time: its name stays, and what it serves.
    answer: (value) => ({
      name: decodeURIComponent(value.relativeUrl.split("/").at(-1)),
      ...(value.sourcePath === undefined ? {} : { sourcePath: value.sourcePath }),
    }),
    after: async (payload, value, origin) => {
      const response = await fetch(`${origin}${value.relativeUrl}`);
      const body = Buffer.from(await response.arrayBuffer());
      return response.status === 200
        ? `${response.headers.get("content-type")} ${createHash("sha256").update(body).digest("hex")}`
        : String(response.status);
    },
  },
  {
    name: "write",
    tree: "write",
    method: "projects.writeFile",
    cases: writeCases,
    setup: writeSetup,
    settings: writeSettings,
    // What a save left in the file.
    after: (payload, value) =>
      readFileSync(join(payload.cwd, value.relativePath)).toString("base64"),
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
const patched = process.env.TALIA_NEVER_READY === "1";
for (const section of SECTIONS) {
  if (wanted.length && !wanted.includes(section.name)) continue;
  if (Boolean(section.patched) !== patched) continue;
  const options = section.settings ? { settings: section.settings } : undefined;
  await withUpstream(async ({ connect, sandbox, scrub, origin }) => {
    const tree = readTree(section.tree);
    makeTree(sandbox.root, tree);
    const client = await connect();
    const answers = [];
    const here = (payload) => JSON.parse(JSON.stringify(payload).replaceAll("<root>", sandbox.root));
    for (const [method, payload] of section.setup ?? []) {
      if (method === "rm") {
        rmSync(here(payload), { recursive: true });
        continue;
      }
      const exit = await client.call(method, here(payload));
      if (exit._tag !== "Success") throw new Error(`${method}: ${JSON.stringify(exit)}`);
    }
    if (section.settle) {
      // One request per folder where each has its own index to build.
      const first = section.warm
        ? [...new Map(section.cases.map(([, payload]) => [payload.cwd, payload])).values()]
        : [section.cases[0][1]];
      for (const payload of first) await client.call(section.method, here(payload));
      await delay(section.settle);
    }
    for (const [name, payload] of section.cases) {
      const exit = await client.call(section.method, here(payload));
      const shown =
        section.answer && exit._tag === "Success"
          ? { _tag: "Success", value: section.answer(exit.value) }
          : exit;
      const answer = { name, payload, exit: scrub(short(shown)) };
      if (section.after && exit._tag === "Success") {
        answer.after = await section.after(here(payload), exit.value, origin);
      }
      answers.push(answer);
    }
    let file = section.name;
    let kept = answers;
    // The engine's matcher scores some paths otherwise on ARM: what an ARM
    // machine answers differently from the x86-64 recording gets a file of its
    // own. Record on x86-64 first.
    if (section.perCpu && process.arch === "arm64") {
      const x86 = JSON.parse(readFileSync(new URL(`expected/${file}.json`, import.meta.url), "utf8"));
      kept = answers.filter(
        (answer) =>
          JSON.stringify(answer) !== JSON.stringify(x86.find((other) => other.name === answer.name)),
      );
      file = `${file}.arm64`;
    }
    // The content searches are large: one answer a line.
    const text = section.method.endsWith("searchContents")
      ? `[\n${kept.map((answer) => JSON.stringify(answer)).join(",\n")}\n]`
      : JSON.stringify(kept, null, 1);
    writeFileSync(new URL(`expected/${file}.json`, import.meta.url), `${text}\n`);
    console.log(`${section.name}: ${answers.length} answers`);
    unlockTree(sandbox.root, tree);
  }, options);
}

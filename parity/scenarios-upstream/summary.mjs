#!/usr/bin/env node
// One page about one or more result folders (`summary.mjs <folder>...`): how many pass, why the
// others do not, and how the pictures compare. Printed as Markdown.
import { existsSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const folders = process.argv.slice(2);
const causes = new Map();
const listed = join(dirname(fileURLToPath(import.meta.url)), "expected-failures.tsv");
if (existsSync(listed)) {
  for (const line of readFileSync(listed, "utf8").split("\n")) {
    const [name, cause] = line.split("\t");
    if (name && !name.startsWith("#") && cause) causes.set(name, cause);
  }
}

/** The rows of a table of every folder, as objects named by its first line. */
function rows(file) {
  return folders.flatMap((folder) => {
    const path = join(folder, file);
    if (!existsSync(path)) return [];
    const [head, ...lines] = readFileSync(path, "utf8").split("\n").filter(Boolean);
    const names = head.split("\t");
    return lines.map((line) => Object.fromEntries(line.split("\t").map((v, i) => [names[i], v])));
  });
}

const results = rows("results.tsv");
const servers = [...new Set(results.map((row) => row.server))];
console.log("## Upstream's scenarios\n");
console.log("| server | pass | fail | not applicable | seconds a scenario | MB at most |");
console.log("| --- | ---: | ---: | ---: | ---: | ---: |");
for (const server of servers) {
  const own = results.filter((row) => row.server === server);
  const ran = own.filter((row) => row.status !== "na");
  const count = (status) => own.filter((row) => row.status === status).length;
  const mean = ran.reduce((sum, row) => sum + Number(row.seconds), 0) / (ran.length || 1);
  const peak = Math.max(0, ...ran.map((row) => Number(row.peakMB)));
  console.log(
    `| ${server} | ${count("pass")} | ${count("fail")} | ${count("na")} | ${mean.toFixed(0)} | ${peak} |`,
  );
}

const failedOnUpstream = new Set(
  results.filter((row) => row.server === "upstream" && row.status === "fail").map((r) => r.scenario),
);
const failed = results.filter((row) => row.server === "talia" && row.status === "fail");
if (failed.length > 0) {
  const groups = new Map();
  for (const row of failed) {
    const cause = failedOnUpstream.has(row.scenario)
      ? "fails on upstream's server too"
      : (causes.get(row.scenario) ?? "not listed");
    groups.set(cause, [...(groups.get(cause) ?? []), row]);
  }
  console.log("\n## Failing on talia, by cause\n");
  for (const [cause, group] of [...groups].sort((a, b) => b[1].length - a[1].length)) {
    console.log(`<details><summary>${group.length} × ${cause}</summary>\n`);
    for (const row of group) console.log(`- \`${row.scenario}\`: ${row.reason}`);
    console.log("\n</details>\n");
  }
}

// talia names in its log each call it has no answer for.
const lacking = new Map();
for (const row of failed) {
  const called = new Set();
  for (const folder of folders) {
    const log = join(folder, "failures", "talia", `${row.scenario}.app.log`);
    if (!existsSync(log)) continue;
    for (const match of readFileSync(log, "utf8").matchAll(/methods: missing\s+(\S+)/g)) {
      called.add(match[1]);
    }
  }
  for (const method of called) lacking.set(method, [...(lacking.get(method) ?? []), row.scenario]);
}
if (lacking.size > 0) {
  console.log("\n## Calls talia lacks that failing scenarios made\n");
  console.log("| failing scenarios | call | for example |\n| ---: | --- | --- |");
  for (const [method, scenarios] of [...lacking].sort((a, b) => b[1].length - a[1].length)) {
    console.log(`| ${scenarios.length} | \`${method}\` | ${scenarios[0]} |`);
  }
}

const pictures = rows("pictures.tsv");
const compared = pictures.filter((row) => row.share !== "");
if (pictures.length > 0) {
  const same = compared.filter((row) => Number(row.share) === 0).length;
  const near = compared.filter((row) => Number(row.share) > 0 && Number(row.share) <= 0.001).length;
  console.log("\n## Pictures\n");
  console.log(
    `${compared.length} compared: ${same} identical, ${near} with at most 0.1% of pixels ` +
      `different, ${compared.length - same - near} more. ` +
      `${pictures.length - compared.length} taken by one server only.\n`,
  );
  const worst = compared
    .filter((row) => Number(row.share) > 0.001)
    .sort((a, b) => Number(b.share) - Number(a.share))
    .slice(0, 40);
  if (worst.length > 0) {
    console.log("| differing pixels | scenario | picture |\n| ---: | --- | --- |");
    for (const row of worst) {
      console.log(`| ${(Number(row.share) * 100).toFixed(2)}% | ${row.scenario} | ${row.picture} |`);
    }
  }
}

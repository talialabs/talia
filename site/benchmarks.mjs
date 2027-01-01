// Takes a run of bench/apps for the pages: every value of every round, and one recording that explains "shown".
//   node site/benchmarks.mjs <folder> <run>     # the artifacts of the run, one folder each; needs ffmpeg
// It writes benchmarks.json, src/app/bench-*.webp and the table in the README of the repository, and says in which rows the
// better app is another than before. `site/refresh take` does it with the newest run, and builds the pages.
import { execFileSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { better, summary, wheelNote } from "../bench/apps/report.mjs";
import { standing } from "./standing.mjs";

const [folder, run] = process.argv.slice(2);
const json = (file) => JSON.parse(readFileSync(file, "utf8"));
const lines = (file) => readFileSync(file, "utf8").trim().split("\n").map((line) => JSON.parse(line));
const short = (n) => +n.toPrecision(4);
const APPS = ["T3 Code", "talia"];
const files = (app) => app.replace(" ", "");
const parts = (where) => readdirSync(folder).filter((name) => /^bench-part-\d+-/.test(name) && name.replace(/^bench-part-\d+-/, "") === where).sort().map((name) => join(folder, name));
const RECEIVED = {
  "Received from the other machine until those in sight are whole, first time": "Received for 20 screenshots, first time, until those in sight are whole",
  "Received after ten seconds more, in which nobody scrolls": "Received for 20 screenshots, first time, ten seconds after those in sight are whole",
  "Received from the other machine, first time": "Received for 20 screenshots, first time, at the end of the step",
  "Received, again": "Received for 20 screenshots, again",
  "Received when it is opened after such a start": "Received for 20 screenshots, after the app was quit and started",
  "Received, the video, first time": "Received for a video, first time",
};

const setups = {};
let about;
for (const where of ["mac", "linux", "linux-remote"]) {
  const from = join(folder, `bench-apps-${where}`);
  const machines = [json(join(from, "machine.json"))].flat();
  // The pages say "in most rounds" and compare machines: a trial with a single round is not for them.
  const rounds = machines.reduce((all, one) => all + one.rounds, 0);
  if (machines.length < 2 || rounds < 8) throw new Error(`${where}: ${machines.length} machines with ${rounds} rounds are not a whole run`);
  const [t3, talia] = APPS.map((name) => machines[0].apps.find((app) => app.name === name));
  about ??= { t3: t3.version, talia: talia.version, date: machines[0].date };
  for (const machine of machines) for (const app of machine.apps) if (app.version !== about[app.name === "talia" ? "talia" : "t3"]) throw new Error(`${where}: other versions than the first`);
  const left = [];
  const results = lines(join(from, "results.ndjson"));
  // The scroll rows of such a run were taken off the pages (bench/apps/README.md, "What was wrong with scrolling").
  if (!results.some((r) => "turns" in r)) throw new Error(`${where}: it scrolled with the wheel that did not keep time`);
  // The pages explain the rules of the newer test when `stricter` is in benchmarks.json (build.mjs). An older run does not have them.
  if (!results.some((r) => r.test === "new-thread" && "fine_ms" in r)) throw new Error(`${where}: its clock stopped at a new thread before all of it was there`);
  const groups = summary(results, APPS).map(({ heading, rows }) => {
    let of = "";
    const note = wheelNote(rows, APPS);
    return { heading, ...(note && { note }), rows: rows.flatMap((row) => {
      // Each row has to say by itself what it is of.
      if (!/^(The same|Received)/.test(row.label)) of = row.label.split(",")[0];
      const label = RECEIVED[row.label] ?? row.label.replace(/^The same/, of);
      const nobody = APPS.filter((_, i) => !row.cells[i].good.length);
      if (nobody.length) {
        // What this setup does not have has not failed.
        if (row.cells.some(({ good, failed }) => good.length || failed)) left.push([`${heading.replace(/ \(.*/, "")}: ${label}`, nobody]);
        return [];
      }
      const said = better(row, APPS);
      const [, name, by, range] = said.match(/^(talia|T3 Code)(?: \*\*(.+?)\*\*)?(?: \((.+)\))?$/) ?? [];
      return [{
        label, ...(row.more && { more: true }),
        shown: row.cells.map(({ middle }) => row.write(middle)), middle: row.cells.map(({ middle }) => short(middle)),
        all: row.cells.map(({ good }) => good.map(short)), failed: row.cells.map(({ failed }) => failed),
        ...(name ? { better: name, by, range } : { said }),
      }];
    }) };
  }).filter(({ rows }) => rows.length);
  // A machine that broke down has a part, but no place in the results.
  const lost = parts(where).length - machines.length;
  setups[where] = {
    machines: machines.map(({ chip, cores, memory_gb, system, rounds }) => ({ chip, cores, memory_gb, system, rounds })),
    sizes: [["Download", "download_mb"], ["Installed", "installed_mb"], ["Download of the server", "server_download_mb"], ["Installed server", "server_installed_mb"]].filter(([, key]) => t3[key] && talia[key]).map(([label, key]) => [label, t3[key], talia[key]]),
    groups, ...(left.length && { left }), ...(lost > 0 && { lost }),
  };
}

// Which app is better, row by row, against the run before. All of this is before anything is written.
const target = join(import.meta.dirname, "benchmarks.json");
const winners = (all) => new Map(Object.entries(all).flatMap(([where, { groups }]) => groups.flatMap(({ heading, rows }) => rows.map((one) => [`${where}, ${heading.replace(/ \(.*/, "")}: ${one.label}`, `${one.better ?? "nobody"} (talia ${one.shown[1]}, T3 Code ${one.shown[0]})`]))));
const before = winners(json(target).setups);
const now = winners(setups);
for (const [row, who] of now) if (before.get(row)?.split(" (")[0] !== who.split(" (")[0]) console.log(`CHANGED ${row}: ${before.get(row) ?? "not there"} -> ${who}`);
// A row in which an app has no good round is named on the page. One that is not in the run at all: only some groups were measured.
const named = new Set(Object.entries(setups).flatMap(([where, { left = [] }]) => left.map(([label]) => `${where}, ${label}`)));
const gone = [...before.keys()].filter((row) => !now.has(row));
for (const row of gone) console.log(`GONE ${row}`);
if (gone.some((row) => !named.has(row)) && !process.env.ROWS_GONE) throw new Error("rows are missing, so this is not a whole run. If they were renamed or taken out on purpose: ROWS_GONE=1");

// One step, in the round of all machines that is nearest to the middle of its app.
const STEP = "open-600";
const middles = setups.mac.groups.flatMap(({ rows }) => rows).find(({ label }) => label === "600 items, first time").middle;
const whole = parts("mac").filter((at) => ["machine.json", "results.ndjson", "results.md"].every((file) => existsSync(join(at, file))));
const example = {};
for (const [i, app] of APPS.entries()) {
  const far = (r) => Math.abs(r.shown_ms - middles[i]);
  const one = whole.flatMap((part) => lines(join(part, "results.ndjson")).map((r) => ({ part, ...r }))).filter((r) => r.app === app && r.test === STEP && r.ok !== false && !r.error && r.shown_ms).toSorted((a, b) => far(a) - far(b))[0];
  // The recorder keeps the first forty pictures and then every eighth. The moment that counts may be one that it left out;
  // from it on the screen was as the next kept one says.
  const curve = one.curve.map(([ms, left]) => [ms, left]);
  const after = curve.find(([ms]) => ms >= one.shown_ms);
  if (after) curve.push([one.shown_ms, after[1]]);
  curve.sort((a, b) => a[0] - b[0]);
  example[app] = { round: one.round, shown: Math.round(one.shown_ms), changed: one.changed, curve: curve.filter(([, left], i) => i === 0 || left !== curve[i - 1][1]).map(([ms, left]) => [Math.round(ms), left]) };
  for (const when of ["before", "shown"]) execFileSync("ffmpeg", ["-y", "-loglevel", "error", "-i", join(one.part, "pictures", files(app), `r${one.round}-${STEP}-${when}.png`), "-c:v", "libwebp", "-quality", "82", join(import.meta.dirname, "src/app", `bench-${files(app).toLowerCase()}-${when}.webp`)]);
}
const text = JSON.stringify({ run: Number(run), ...about, stricter: true, setups, example }, null, 1).replace(/\[\s+([^[\]{}]*?)\s+\]/g, (_, inside) => `[${inside.replace(/\s*\n\s*/g, " ")}]`);
writeFileSync(target, `${text}\n`);

// The table in the README, between its two marks
const README = join(import.meta.dirname, "../README.md");
const FROM_EIGHT = ["eight", "nine", "ten", "eleven", "twelve", "thirteen", "fourteen", "fifteen", "sixteen"];
const day = new Date(`${about.date}T00:00:00Z`).toLocaleDateString("en-GB", { day: "numeric", month: "long", year: "numeric", timeZone: "UTC" });
const { machines, groups } = setups.mac;
const table = [
  ["Memory at most, four at once", "Memory while four agents answer"], ["Started again, until the list and the first page show", "Start, until the list and a page show"],
  ["Started again, until nothing changes any more", "Start, until nothing changes any more"], ["30,000 items, first time", "Open a thread of 30,000 items"],
  ["Processor at rest, after all of it", "Processor at rest"], ["Words found in the thread of 30,000 items", "Words found in a thread of 30,000 items"],
].map(([label, words]) => {
  const one = groups.flatMap(({ rows }) => rows).find((row) => row.label === label);
  if (!one) throw new Error(`mac has no row "${label}"`);
  const cell = (i) => (one.better === APPS[i] ? `**${one.shown[i]}**` : one.shown[i]);
  return `| ${words} | ${cell(1)} | ${cell(0)} |`;
}).join("\n");
const all = machines.reduce((sum, one) => sum + one.rounds, 0);
const part = `<!-- benchmarks: site/benchmarks.mjs writes this -->
| Both apps on the same Macs, ${day} | talia | T3 Code |
| --- | ---: | ---: |
${table}

${standing(setups)} We promise: everything in talia will become faster and smoother than in T3 Code.

<sub>The middle of ${FROM_EIGHT[all - 8] ?? all} rounds with invented data, on ${["two", "three", "four", "five"][machines.length - 2]} virtual Macs of GitHub’s (M1, ${machines[0].cores} cores): talia ${about.talia} and T3 Code ${about.t3}. The agents are played by a script, and their own memory is not counted. [Every number, and how it is taken](https://talialabs.dev/benchmarks). [How to repeat it](bench/apps/README.md).</sub>
<!-- /benchmarks -->`;
const readme = readFileSync(README, "utf8");
const marks = /<!-- benchmarks: [\s\S]*?<!-- \/benchmarks -->/;
if (!marks.test(readme)) throw new Error("the README has lost the marks around its table");
writeFileSync(README, readme.replace(marks, () => part));
console.log(`${about.talia} and ${about.t3}, ${Object.entries(setups).map(([where, { machines, groups }]) => `${where}: ${machines.length} machines, ${groups.flatMap(({ rows }) => rows).length} rows`).join("; ")}`);

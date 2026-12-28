// Takes a run of bench/apps for the pages: every value of every round, and one recording that explains "shown".
//   gh run download <run> -R talialabs/talia -D <folder>      # after `gh workflow run bench-apps.yml`, about two hours
//   node site/benchmarks.mjs <folder> <run>                   # writes benchmarks.json and src/app/bench-*.webp, needs ffmpeg
//   node site/build.mjs                                       # the bars, the tables and the page of the benchmarks
import { execFileSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { better, summary } from "../bench/apps/report.mjs";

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
  const [t3, talia] = APPS.map((name) => machines[0].apps.find((app) => app.name === name));
  about ??= { t3: t3.version, talia: talia.version, date: machines[0].date };
  for (const machine of machines) for (const app of machine.apps) if (app.version !== about[app.name === "talia" ? "talia" : "t3"]) throw new Error(`${where}: other versions than the first`);
  const left = [];
  const groups = summary(lines(join(from, "results.ndjson")), APPS).map(({ heading, rows }) => {
    let of = "";
    return { heading, rows: rows.flatMap((row) => {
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
const text = JSON.stringify({ run: Number(run), ...about, setups, example }, null, 1).replace(/\[\s+([^[\]{}]*?)\s+\]/g, (_, inside) => `[${inside.replace(/\s*\n\s*/g, " ")}]`);
writeFileSync(join(import.meta.dirname, "benchmarks.json"), `${text}\n`);
console.log(`${about.talia} and ${about.t3}, ${Object.entries(setups).map(([where, { machines, groups }]) => `${where}: ${machines.length} machines, ${groups.flatMap(({ rows }) => rows).length} rows`).join("; ")}`);

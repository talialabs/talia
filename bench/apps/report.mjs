// The table of a measuring: node report.mjs <results.ndjson> <machine.json>. The middle of the rounds, and in brackets
// the smallest and the largest. A round whose picture lacked the expected words counts as failed and is left out.
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const second = (ms) => (ms >= 1000 ? `${(ms / 1000).toFixed(2)} s` : `${Math.round(ms)} ms`);
const mb = (n) => `${Math.round(n)} MB`;
const percent = (n) => `${n.toFixed(1)} %`;
const count = (n) => String(Math.round(n));
const middle = (all) => {
  const sorted = all.toSorted((a, b) => a - b);
  const half = sorted.length >> 1;
  return sorted.length % 2 ? sorted[half] : (sorted[half - 1] + sorted[half]) / 2;
};
const shown = (r) => r.shown_ms;
/** Until nothing changes any more, for what is written line by line. */
const still = (r) => r.still_ms;
const cpuShare = (r) => r.cpu_ms / (r.seconds * 10);
const peak = (r) => r.mb_peak;
const quantile = (all, part) => all.toSorted((a, b) => a - b)[Math.min(all.length - 1, Math.floor(all.length * part))];

/** Heading, then [what a person reads, test, value of one round, how it is written]. Less is better in every row. */
export const TABLE = [
  ["Start", [
    ["With an empty disk cache, until the list and the first page show", "start-cold", shown, second],
    ["Started again, until the list and the first page show", "start-again", shown, second],
    ["Processor time of a start (first 10 s)", "start-again", (r) => r.cpu_ms, second],
  ]],
  ["Opening a thread", [
    ["31 items, first time", "open-small", shown, second],
    ["600 items, first time", "open-600", shown, second],
    ["5,000 items, first time", "open-5000", shown, second],
    ["30,000 items, first time", "open-30000", shown, second],
    ["31 items, again", "again-small", shown, second],
    ["600 items, again", "again-600", shown, second],
    ["5,000 items, again", "again-5000", shown, second],
    ["30,000 items, again", "again-30000", shown, second],
    ["Processor time, 30,000 items, first time", "open-30000", (r) => r.cpu_ms, second],
  ]],
  ["Scrolling 5 s in 30,000 items", [
    ["Pauses longer than 50 ms", "scroll", (r) => r.stutters, count],
    ["Longest pause", "scroll", (r) => r.gap_ms, second],
    ["Processor time", "scroll", (r) => r.cpu_ms, second],
  ]],
  ["Typing in the thread of 30,000 items", [
    ["From key to letter, middle", "type", (r) => (r.letters_ms?.length ? middle(r.letters_ms) : undefined), second],
    ["From key to letter, slowest of twenty", "type", (r) => (r.letters_ms?.length ? quantile(r.letters_ms, 0.95) : undefined), second],
  ]],
  ["Everyday steps", [
    ["Command palette opens", "palette", shown, second],
    ["Command palette finds a thread", "palette-search", shown, second],
    ["File found among 10,000", "files", shown, second],
    ["Words found in the thread of 30,000 items", "find", shown, second],
    ["Changes of 60 files show", "diff", shown, second],
    ["Terminal opens, until it can be typed in", "terminal", still, second],
    ["Terminal prints 300,000 lines", "terminal-flood", still, second],
    ["New thread", "new-thread", shown, second],
    ["Message sent, until it stands in the thread", "send", shown, second],
  ]],
  ["While agents answer", [
    ["Processor, one answer streams", "stream", cpuShare, percent],
    ["Memory at most, one answer", "stream", peak, mb],
    ["Processor, four at once", "many", cpuShare, percent],
    ["Memory at most, four at once", "many", peak, mb],
  ]],
  ["Memory and rest", [
    ["Memory after the start", "rest", (r) => r.mb_after, mb],
    ["Memory at most while the thread of 30,000 items opens", "open-30000", peak, mb],
    ["Memory at rest after all of it", "rest-after", (r) => r.mb_after, mb],
    ["Processor at rest, after the start", "rest", cpuShare, percent],
    ["Processor at rest, after all of it", "rest-after", cpuShare, percent],
    ["Times it wakes the processor, a second, at rest", "rest-after", (r) => r.wakes / r.seconds, count],
  ]],
];

export function summary(results, apps) {
  return TABLE.map(([heading, rows]) => ({
    heading,
    rows: rows.map(([label, test, value, write]) => ({
      label, write,
      cells: apps.map((app) => {
        const all = results.filter((r) => r.app === app && r.test === test);
        const good = all.filter((r) => !r.error && r.ok !== false).map(value).filter((v) => typeof v === "number" && Number.isFinite(v));
        return { good, failed: all.length - good.length, middle: good.length ? middle(good) : undefined };
      }),
    })),
  }));
}

export function report(machine, results) {
  const names = machine.apps.map(({ name }) => name);
  const lines = [
    `# ${machine.apps.map(({ name, version }) => `${name} ${version}`).join(" and ")}`, "",
    `${machine.date}, ${machine.machine}, ${machine.chip}, ${machine.cores} cores, ${machine.memory_gb} GB, macOS ${machine.macos}, ${machine.screen}. ${machine.rounds} round${machine.rounds === 1 ? "" : "s"}; the middle value, and in brackets the smallest and largest. Less is better in every row.`, "",
  ];
  const row = (cells) => lines.push(`| ${cells.join(" | ")} |`);
  const head = (title) => { row([title, ...names]); row(["---", ...names.map(() => "---:")]); };
  head("Size");
  row(["Download", ...machine.apps.map((app) => (app.download_mb ? mb(app.download_mb) : "-"))]);
  row(["Installed", ...machine.apps.map((app) => mb(app.installed_mb))]);
  for (const { heading, rows } of summary(results, names)) {
    if (rows.every(({ cells }) => cells.every(({ good, failed }) => !good.length && !failed))) continue;
    lines.push("");
    head(heading);
    for (const { label, write, cells } of rows)
      row([label, ...cells.map(({ good, failed, middle: value }) => {
        const lost = failed ? ` ${failed} failed` : "";
        return value === undefined ? `-${lost}` : `**${write(value)}** (${write(Math.min(...good))} to ${write(Math.max(...good))})${lost}`;
      })]);
  }
  return `${lines.join("\n")}\n`;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const [results, machine] = process.argv.slice(2);
  console.log(report(JSON.parse(readFileSync(machine, "utf8")), readFileSync(results, "utf8").trim().split("\n").map((line) => JSON.parse(line))));
}

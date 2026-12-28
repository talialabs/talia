// The table of a measuring: node report.mjs <results.ndjson> <machine.json>. The middle of the rounds, and in brackets
// the smallest and the largest. A round whose picture lacked the expected words counts as failed and is left out.
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const second = (ms) => (ms >= 1000 ? `${(ms / 1000).toFixed(2)} s` : `${Math.round(ms)} ms`);
const mb = (n) => `${Math.round(n)} MB`;
const tenth = (n) => `${n.toFixed(1)} MB`;
const percent = (n) => `${n.toFixed(1)} %`;
const count = (n) => String(Math.round(n));
const middle = (all) => {
  const sorted = all.toSorted((a, b) => a - b);
  const half = sorted.length >> 1;
  return sorted.length % 2 ? sorted[half] : (sorted[half - 1] + sorted[half]) / 2;
};
// `null` is a value that is missing, and the round has failed; `undefined` is one that this setup does not tell.
const shown = (r) => r.shown_ms ?? null;
/** Until nothing changes any more, for what is written line by line. */
const still = (r) => r.still_ms ?? null;
/** What had come from the other machine when nothing changed any more, or so many ms later, if the step was that long. */
const receivedAt = (later) => (r) => (r.received ? (still(r) === null || r.still_ms + later > r.seconds * 1000 ? null : (r.received.findLast(([ms]) => ms <= r.still_ms + later)?.[1] ?? 0)) : undefined);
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
    ["Pauses longer than 50 ms", "scroll", (r) => r.stutters ?? null, count],
    ["Longest pause", "scroll", (r) => r.gap_ms ?? null, second],
    ["Processor time", "scroll", (r) => r.cpu_ms, second],
  ]],
  ["Typing in the thread of 30,000 items", [
    ["From key to letter, middle", "type", (r) => (r.letters_ms?.length ? middle(r.letters_ms) : null), second],
    ["From key to letter, slowest of twenty", "type", (r) => (r.letters_ms?.length ? quantile(r.letters_ms, 0.95) : null), second],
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
  ["Pictures and a video (a server on another machine is 62 ms away there and back, at 20 Mbit/s)", [
    ["Thread of 20 screenshots, first time, until those in sight are whole", "pictures-first", still, second],
    ["The same, again", "pictures-again", still, second],
    ["The same, after the app was quit and started", "pictures-restarted", still, second],
    ["The same, first time, after the app was left alone for more than a minute", "pictures-quiet", still, second],
    ["Received from the other machine until those in sight are whole, first time", "pictures-first", receivedAt(0), tenth],
    ["Received after ten seconds more, in which nobody scrolls", "pictures-first", receivedAt(10_000), tenth],
    ["Received from the other machine, first time", "pictures-first", (r) => r.received_mb, tenth],
    ["Received, again", "pictures-again", (r) => r.received_mb, tenth],
    ["Received when it is opened after such a start", "pictures-restarted", (r) => r.received_mb, tenth],
    ["Thread with a video, first time, until its first picture stands", "video-first", still, second],
    ["The same, again", "video-again", still, second],
    ["Received, the video, first time", "video-first", (r) => r.received_mb, tenth],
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
    ["Times it wakes the processor, a second, at rest", "rest-after", (r) => r.wakes && r.wakes / r.seconds, count],
  ]],
];

/** What the app's server used, and what is left for the app itself. */
const own = (key) => (r) => r.server?.[key];
const rest = (key) => (r) => r.server && r[key] - r.server[key];
const share = (used) => (r) => (used(r) === undefined ? undefined : used(r) / (r.seconds * 10));
const part = (of) => [
  ["Memory after the start", "rest", of("mb_after"), mb],
  ["Memory at most while the thread of 30,000 items opens", "open-30000", of("mb_peak"), mb],
  ["Memory at most, four answers at once", "many", of("mb_peak"), mb],
  ["Memory at rest after all of it", "rest-after", of("mb_after"), mb],
  ["Processor, four answers at once", "many", share(of("cpu_ms")), percent],
  ["Processor at rest, after all of it", "rest-after", share(of("cpu_ms")), percent],
];
TABLE.push(
  ["The server by itself", [
    ["Started with an empty disk cache, until it answers", "server", (r) => r.ready_ms, second],
    ["Memory before anybody is connected", "server", (r) => r.mb_after, mb],
    ["Processor before anybody is connected", "server", cpuShare, percent],
    ...part(own),
  ]],
  ["The app without that server", part(rest)],
);

export function summary(results, apps) {
  return TABLE.map(([heading, rows]) => ({
    heading,
    rows: rows.map(([label, test, value, write]) => ({
      label, write,
      cells: apps.map((app) => {
        const all = results.filter((r) => r.app === app && r.test === test);
        const good = all.filter((r) => !r.error && r.ok !== false).map(value).filter((v) => typeof v === "number" && Number.isFinite(v));
        // What this machine or this setup does not tell has not failed.
        const without = all.filter((r) => !r.error && r.ok !== false && value(r) === undefined).length;
        return { good, failed: all.length - good.length - without, middle: good.length ? middle(good) : undefined };
      }),
    })),
  }));
}

export function report(machine, results) {
  const names = machine.apps.map(({ name }) => name);
  const lines = [
    `# ${machine.apps.map(({ name, version }) => `${name} ${version}`).join(" and ")}`, "",
    `${machine.date}, ${machine.machine}, ${machine.chip}, ${machine.cores} cores, ${machine.memory_gb} GB, ${machine.system}, ${machine.screen}. ${machine.rounds} round${machine.rounds === 1 ? "" : "s"}; the middle value, and in brackets the smallest and largest. Less is better in every row. 100 % is one core.`, "",
  ];
  if (machine.way) lines.push(`The server is behind a network of its own, as on another machine: ${machine.way}. Memory and processor are those of the app and the server together, but where it says otherwise. The app also has the server that it starts for its own machine, which counts for the app.`, "");
  const row = (cells) => lines.push(`| ${cells.join(" | ")} |`);
  const head = (title) => { row([title, ...names]); row(["---", ...names.map(() => "---:")]); };
  head("Size");
  for (const [label, key] of [["Download", "download_mb"], ["Installed", "installed_mb"], ["Download of the server", "server_download_mb"], ["Installed server", "server_installed_mb"]])
    if (machine.apps.some((app) => app[key])) row([label, ...machine.apps.map((app) => (app[key] ? mb(app[key]) : "-"))]);
  for (const { heading, rows } of summary(results, names)) {
    const told = rows.filter(({ cells }) => cells.some(({ good, failed }) => good.length || failed));
    if (!told.length) continue;
    lines.push("");
    head(heading);
    for (const { label, write, cells } of told)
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

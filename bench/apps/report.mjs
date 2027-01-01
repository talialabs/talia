// The table of a measuring: node report.mjs <results.ndjson> <machine.json>. The middle of the rounds, and in brackets
// the smallest and the largest. A round whose picture lacked the expected words counts as failed and is left out.
// Several machines that measured the same become one: node report.mjs --join <out> <how many should be there> <folder> <folder> ...
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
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
/** The same, and stricter: also a small word, such as the name of the branch, has to be there. Null when it came too late to be the end. */
const fine = (r) => (r.fine_ms === undefined ? undefined : r.fine_ms === null || r.fine_ms > r.seconds * 1000 - 500 ? null : r.fine_ms);
/** What an earlier version of the recorder did not tell. */
const told = (key) => (r) => (key in r ? r[key] : undefined);
/** Only with the wheel that keeps time: with the one before it, the same names meant something else. */
const evenly = (key) => (r) => ("turns" in r ? r[key] : undefined);
/** A round in which a turn of the wheel came too late. The app's own load can be the cause. */
const wheelLate = (r) => r.test === "scroll" && !!r.error?.startsWith("the wheel did not keep time");
/** In place of MORE, for what is of the test and not of the apps. */
const NOBODY = null;
/** While the wheel turns. */
const aSecond = (key) => (r) => (key in r ? (r[key] * 1000) / r.wheel_ms : undefined);
/** What had come from the other machine when nothing changed any more, or so many ms later, if the step was that long. */
const receivedAt = (later) => (r) => (r.received ? (still(r) === null || r.still_ms + later > r.seconds * 1000 ? null : (r.received.findLast(([ms]) => ms <= r.still_ms + later)?.[1] ?? 0)) : undefined);
const cpuShare = (r) => r.cpu_ms / (r.seconds * 10);
const peak = (r) => r.mb_peak;
const quantile = (all, part) => all.toSorted((a, b) => a - b)[Math.min(all.length - 1, Math.floor(all.length * part))];

/** Heading, then [what a person reads, test, value of one round, how it is written, and MORE where more is better]. */
const MORE = true;
export const TABLE = [
  ["Start", [
    ["With an empty disk cache, until the list and the first page show", "start-cold", shown, second],
    ["Started again, until the list and the first page show", "start-again", shown, second],
    ["With an empty disk cache, until nothing changes any more", "start-cold", told("whole_ms"), second],
    ["Started again, until nothing changes any more", "start-again", told("whole_ms"), second],
    ["Processor time of a start (first 10 s)", "start-again", (r) => r.cpu_ms, second],
  ]],
  ["From the start of the app to the messages of a thread that you press in the list", [
    ["With an empty disk cache, never opened before: the list is there", "chat-cold", told("came_ms"), second],
    ["With an empty disk cache, never opened before: its messages are there", "chat-cold", shown, second],
    ["Started again, opened before: the list is there", "chat-again", told("came_ms"), second],
    ["Started again, opened before: its messages are there", "chat-again", shown, second],
  ]],
  ["Opening a thread", [
    ["31 items, first time", "open-small", shown, second],
    ["600 items, first time", "open-600", shown, second],
    ["5,000 items, first time", "open-5000", shown, second],
    ["30,000 items, first time", "open-30000", shown, second],
    ["600 items, ninth in the list, first time", "open-ninth", shown, second],
    ["31 items, again", "again-small", shown, second],
    ["600 items, again", "again-600", shown, second],
    ["5,000 items, again", "again-5000", shown, second],
    ["30,000 items, again", "again-30000", shown, second],
    ["Processor time, 30,000 items, first time", "open-30000", (r) => r.cpu_ms, second],
  ]],
  ["Scrolling 5 s in 30,000 items", [
    ["From the first turn of the wheel until the page moves", "scroll", told("page_first_ms"), second],
    ["Latest turn of the wheel", "scroll", evenly("turn_late_ms"), second, NOBODY],
    ["Times the page moves, a second (more is better)", "scroll", aSecond("page_moves"), count, MORE],
    ["Times the page stands still for more than 50 ms", "scroll", told("page_stops"), count],
    ["All this standing still together", "scroll", told("page_stood_ms"), second],
    ["Longest time the page stands still", "scroll", told("page_gap_ms"), second],
    ["Half of the page or more was empty, together", "scroll", evenly("bare_ms"), second],
    ["Processor time while it scrolls", "scroll", evenly("cpu_ms"), second],
  ]],
  ["Typing in the thread of 30,000 items", [
    ["From key to letter, middle", "type", (r) => (r.letters_ms?.length ? middle(r.letters_ms) : null), second],
    ["From key to letter, slowest but one of 25", "type", (r) => (r.letters_ms?.length ? quantile(r.letters_ms, 0.95) : null), second],
  ]],
  ["Everyday steps", [
    ["Command palette opens", "palette", still, second],
    ["Command palette finds a thread", "palette-search", shown, second],
    ["File found among 10,000", "files", shown, second],
    ["Words found in the thread of 30,000 items", "find", shown, second],
    ["Changes of 60 files show", "diff", shown, second],
    ["Terminal opens, until it can be typed in", "terminal", still, second],
    ["Terminal prints 300,000 lines", "terminal-flood", still, second],
    ["New thread", "new-thread", fine, second],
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
    ["The same, after the app was quit and started", "video-restarted", still, second],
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
    ["Processor at rest, after all of it", "rest-after", cpuShare, percent],
    ["Processor in the half minute after the start, while an app may still be busy with it", "rest", cpuShare, percent],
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
    rows: rows.map(([label, test, value, write, more]) => ({
      label, write, more,
      // What the rounds that the wheel spoiled had here, on each machine
      wheel: apps.map((app) => new Map([...Map.groupBy(results.filter((r) => r.app === app && r.test === test && wheelLate(r)), (r) => r.on ?? 1)].map(([on, all]) => [on, all.map(value)]))),
      cells: apps.map((app) => {
        const all = results.filter((r) => r.app === app && r.test === test);
        const right = all.filter((r) => !r.error && r.ok !== false).map((r) => [r.on ?? 1, value(r)]).filter(([, v]) => typeof v === "number" && Number.isFinite(v));
        const good = right.map(([, v]) => v);
        // What this machine or this setup does not tell has not failed.
        const without = all.filter((r) => !r.error && r.ok !== false && value(r) === undefined).length;
        return { good, failed: all.length - good.length - without, middle: good.length ? middle(good) : undefined, on: Map.groupBy(right, ([machine]) => machine) };
      }),
    })),
  }));
}

/**
 * Which of two apps is better in a row, and how many times. Only values of one machine are compared with each other. It counts
 * as clear when on every machine the same app is better by at least 5 %, and in at least 8 of 10 pairs of rounds too.
 *
 * An app that keeps the machine so busy that the wheel is late would lose its own worst rounds. So where one lost more of them
 * than the other, each round more counts as its worst there, the spoiled ones looked at too. An app is then named only if it is
 * better with and without that, and with the smaller of the two differences.
 */
export function better(row, names) {
  const { cells, more, wheel } = row;
  if (more === NOBODY) return "not of the apps";
  const plain = compare(row, names);
  const lost = (i, machine) => wheel[i].get(machine) ?? [];
  const harder = cells.map((cell, i) => ({ ...cell, on: new Map([...cell.on].map(([machine, all]) => {
    const values = [...all.map(([, v]) => v), ...lost(i, machine).filter(Number.isFinite)];
    const worst = more ? Math.min(...values) : Math.max(...values);
    return [machine, [...all, ...Array(Math.max(0, lost(i, machine).length - lost(1 - i, machine).length)).fill([machine, worst])]];
  })) }));
  if (harder.every((cell, i) => [...cell.on].every(([machine, all]) => all.length === cells[i].on.get(machine).length))) return plain.said;
  const strict = compare({ ...row, cells: harder }, names);
  // What cannot be compared at all says so itself.
  if (!plain.middles) return plain.said;
  if (!plain.name || plain.name !== strict.name) return "not told: the wheel failed unequally";
  return (strict.by ?? Infinity) < (plain.by ?? Infinity) ? strict.said : plain.said;
}

/** `middles` are there when the rounds could be compared, and `name` when an app is better. */
function compare({ cells: [one, two], more, write }, names) {
  if (!one.good.length || !two.good.length) return { said: "-" };
  // An app that failed on a whole machine does not win on those that are left.
  if (one.on.size !== two.on.size || [...one.on.keys()].some((machine) => !two.on.has(machine))) return { said: "not on every machine" };
  if (Math.min(one.good.length, two.good.length) < 4) return { said: "too few rounds" };
  const middles = [];
  let pairs = 0, won = 0;
  for (const [machine, a] of one.on) {
    const b = two.on.get(machine);
    const [x, y] = [a, b].map((all) => middle(all.map(([, v]) => v)));
    middles.push(more ? [y, x] : [x, y]);
    for (const [, v] of a) for (const [, w] of b) { pairs++; won += v === w ? 0.5 : (more ? w > v : w < v) ? 1 : 0; }
  }
  const none = { said: "no clear difference", middles };
  if (middles.every(([x, y]) => x === y)) return { said: "the same", middles };
  const second = middles.every(([x, y]) => x > y);
  if ((!second && !middles.every(([x, y]) => x < y)) || (second ? won : pairs - won) < pairs * 0.8) return none;
  // A reader sees the same number twice.
  if (write(one.middle) === write(two.middle)) return none;
  const by = middles.map(([x, y]) => (second ? x / y : y / x));
  const name = names[second ? 1 : 0];
  if (Math.min(...by) < 1.05) return none;
  // Nothing at all is better than something, but not so many times.
  if (!by.every(Number.isFinite)) return { said: name, middles, name };
  const written = (t) => `${t.toFixed(1)}×`;
  const range = [Math.min(...by), Math.max(...by)].map(written);
  return { said: `${name} **${written(middle(by))}**${range[0] === range[1] ? "" : ` (${range.join(" to ")})`}`, middles, name, by: middle(by) };
}

/** What has to stand at the rows of a scrolling in which the wheel was late in some rounds. */
export function wheelNote(rows, names) {
  const spoiled = rows.find(({ wheel }) => wheel.some((on) => on.size))?.wheel;
  if (!spoiled) return "";
  const rounds = spoiled.map((on, i) => `${[...on.values()].flat().length} of ${names[i]}`).join(" and ");
  return `Rounds left out because a turn of the wheel came too late: ${rounds}. The app's own load can be the cause, so the rounds that are left may be the calmer ones. Where one app lost more of them on a machine, each one more counts as its worst there when the two are compared; the values shown are those of the good rounds.`;
}

/** `machine` is one, or all that measured the same two versions in the same setup. */
export function report(given, results) {
  const machines = [given].flat();
  const machine = machines[0];
  const names = machine.apps.map(({ name }) => name);
  const pair = names.length === 2;
  const rounds = machines.reduce((sum, one) => sum + one.rounds, 0);
  const chips = [...new Set(machines.map(({ chip }) => chip))].join(" and ");
  const lines = [
    `# ${machine.apps.map(({ name, version }) => `${name} ${version}`).join(" and ")}`, "",
    `${machine.date}, ${machines.length > 1 ? `${machines.length} machines of this kind: ` : ""}${machine.machine}, ${chips}, ${machine.cores} cores, ${machine.memory_gb} GB, ${machine.system}, ${machine.screen}. ${rounds} round${rounds === 1 ? "" : "s"}${machines.length > 1 ? " together" : ""}; the middle value, and in brackets the smallest and largest. Less is better where nothing else is said. 100 % is one core.`, "",
    ...(pair ? [`"Better" says which app and how many times, compared on each machine by itself${machines.length > 1 ? ", and in brackets what the machines say" : ""}. A difference that not every machine has, or that is as large between the rounds, is not clear.`, ""] : []),
  ];
  if (machine.way) lines.push(`The server is behind a network of its own, as on another machine: ${machine.way}. Memory and processor are those of the app and the server together, but where it says otherwise. The app also has the server that it starts for its own machine, which counts for the app.`, "");
  const row = (cells) => lines.push(`| ${cells.join(" | ")} |`);
  const head = (title, last) => { row([title, ...names, ...(last ? [last] : [])]); row(["---", ...names.map(() => "---:"), ...(last ? ["---"] : [])]); };
  head("Size");
  for (const [label, key] of [["Download", "download_mb"], ["Installed", "installed_mb"], ["Download of the server", "server_download_mb"], ["Installed server", "server_installed_mb"]])
    if (machine.apps.some((app) => app[key])) row([label, ...machine.apps.map((app) => (app[key] ? mb(app[key]) : "-"))]);
  for (const { heading, rows } of summary(results, names)) {
    const measured = rows.filter(({ cells }) => cells.some(({ good, failed }) => good.length || failed));
    if (!measured.length) continue;
    lines.push("");
    head(heading, pair && "Better");
    for (const { label, write, cells, more, wheel } of measured)
      row([label, ...cells.map(({ good, failed, middle: value }) => {
        const lost = failed ? ` ${failed} failed` : "";
        return value === undefined ? `-${lost}` : `**${write(value)}** (${write(Math.min(...good))} to ${write(Math.max(...good))})${lost}`;
      }), ...(pair ? [better({ cells, more, write, wheel }, names)] : [])]);
    if (wheelNote(measured, names)) lines.push("", wheelNote(measured, names));
  }
  return `${lines.join("\n")}\n`;
}

const lines = (file) => readFileSync(file, "utf8").trim().split("\n").map((line) => JSON.parse(line));
if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const words = process.argv.slice(2);
  if (words[0] === "--join") {
    const [, out, wanted, ...folders] = words;
    // One that broke down before its table has no part in it, and the table says how many have.
    const whole = folders.filter((folder) => ["machine.json", "results.ndjson", "results.md"].every((file) => existsSync(join(folder, file))));
    if (!whole.length) throw new Error(`no results in ${folders.join(", ")}`);
    const machines = whole.map((folder) => JSON.parse(readFileSync(join(folder, "machine.json"), "utf8")));
    const results = whole.flatMap((folder, i) => lines(join(folder, "results.ndjson")).map((r) => ({ on: i + 1, ...r })));
    mkdirSync(out, { recursive: true });
    writeFileSync(join(out, "machine.json"), `${JSON.stringify(machines, null, 2)}\n`);
    writeFileSync(join(out, "results.ndjson"), results.map((r) => `${JSON.stringify(r)}\n`).join(""));
    writeFileSync(join(out, "results.md"), `${report(machines, results)}${whole.length < Number(wanted) ? `\n${Number(wanted) - whole.length} of ${wanted} machines did not come to the end and are left out.\n` : ""}`);
    console.log(readFileSync(join(out, "results.md"), "utf8"));
  } else console.log(report(JSON.parse(readFileSync(words[1], "utf8")), lines(words[0])));
}

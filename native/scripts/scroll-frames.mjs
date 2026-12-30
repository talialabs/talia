// Plays the same scrolling into one or two builds of the app, without a window, and says what each frame cost and what on, and
// whether both stood at the same place in every frame. Nothing of the user's is read: the home is a new folder.
//
//   node native/scripts/scroll-frames.mjs <build> [<other build>] [--cases flick,back] [--runs 5] [--fps 120] [--out <folder>] [--places only|no]
//   node native/scripts/scroll-frames.mjs <build> --cases flick --write-input <folder>      for a profiler: only the input and the command
//
// A build is the path of `talia-native`, a release build: `gh run download`, or a version's. Two of them take turns. The input goes by the
// app's own clock, so frame 212 shows the same in every run: its cost is the middle one of the runs, which leaves out what else the machine did.
// It says nothing of the graphics chip and of the screen. Without a chip, or in a window, the numbers are others: `bench/apps`.
import { execFile } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { parseArgs, promisify } from "node:util";

const run = promisify(execFile);
const { values, positionals } = parseArgs({
  allowPositionals: true,
  options: { cases: { type: "string", default: "flick,back,slow,open" }, runs: { type: "string", default: "5" }, fps: { type: "string", default: "120" }, out: { type: "string" }, places: { type: "string", default: "yes" }, "write-input": { type: "string" } },
});
if (positionals.length < 1 || positionals.length > 2) { console.error("scroll-frames.mjs <build> [<other build>]"); process.exit(2); }
const builds = positionals.map((path) => resolve(path));
const hz = Number(values.fps);

/** Wheel events, one each 120th of a second. `dy` above 0 goes back in the thread. */
const events = (key, start, steps) => steps.map((dy, n) => ({ t: +(start + n / 120).toFixed(5), type: "wheel", key, dy: +dy.toFixed(3) }));
/** The same at a place of the window, where the list has no key of its own. */
const over = (x, y, start, steps) => events("", start, steps).map(({ key, ...event }) => ({ ...event, x, y }));
/** Fingers for a tenth of a second, then a glide that gets slower as macOS's does. */
const flick = (fast, count = 260) => [...Array(12)].map((_, n) => fast * (n + 1) / 12).concat([...Array(count)].map((_, n) => fast * 0.985 ** n));
const steady = (by, count) => Array(count).fill(by);
const minus = (steps) => steps.map((by) => -by);

const CASES = {
  // Up over messages that were never laid out.
  flick: { scene: "scroll", input: events("timeline", 0.4, flick(90)), seconds: 2.8 },
  // The same way down again, over messages that were.
  back: { scene: "scroll", input: [...events("timeline", 0.4, flick(90)), ...events("timeline", 3, minus(flick(90)))], from: 2.95, seconds: 5.4 },
  slow: { scene: "scroll", input: events("timeline", 0.4, steady(7, 300)), seconds: 3 },
  hard: { scene: "scroll", input: events("timeline", 0.4, flick(260)), seconds: 2.8 },
  open: { scene: "scroll-open", input: events("timeline", 0.4, flick(90)), seconds: 2.8 },
  writes: { scene: "scroll-writes", input: events("timeline", 0.4, steady(12, 240)), seconds: 2.5, env: { TALIA_WRITES: "1" } },
  dark: { scene: "scroll-dark", input: events("timeline", 0.4, flick(90)), seconds: 2.8 },
  diff: { scene: "diff-long", input: over(1000, 500, 0.4, minus(flick(40))), seconds: 2.8 },
  // The pane without the keyboard; the list of threads; and nothing at all, which says what the app costs at rest.
  panes: { scene: "scroll-panes", input: over(1000, 400, 0.4, flick(90)), seconds: 2.8 },
  // At the edge, not over a thread: its card would open by the clock on the wall, in another frame each time.
  list: { scene: "scroll-list", input: over(9, 500, 0.4, minus(flick(60))), seconds: 2.8 },
  rest: { scene: "scroll", input: [], seconds: 3 },
  // The page with the older messages comes in the middle of a flick, in frame 96 (0.8 s).
  page: { scene: "scroll-page", input: events("timeline", 0.4, flick(90)), seconds: 2.8, env: { TALIA_PAGE: "96" }, comes: 96 },
  plain: { scene: "very-long", input: events("timeline", 0.4, flick(90)), seconds: 2.8 },
};
const cases = values.cases.split(",");
for (const name of cases) if (!CASES[name]) { console.error(`no case ${name}: ${Object.keys(CASES).join(", ")}`); process.exit(2); }

// For a profiler: the input of the first case and the command that plays it, and nothing is run.
if (values["write-input"]) {
  const { scene, input, seconds } = CASES[cases[0]], script = resolve(values["write-input"], "input.json");
  writeFileSync(script, JSON.stringify(input));
  writeFileSync(resolve(values["write-input"], "command.txt"), [builds[0], "--scene", scene, "--script", script, "--fps", hz, "--frames", Math.round(seconds * hz), "--snap", resolve(values["write-input"], "end.png")].join(" "));
  process.exit(0);
}

const work = mkdtempSync(join(values.out ? (mkdirSync(values.out, { recursive: true }), values.out) : tmpdir(), "scroll-"));
const lines = (path) => readFileSync(path, "utf8").trim().split("\n").map((line) => JSON.parse(line));
async function play(build, name, more, env = {}) {
  const { scene, input, seconds } = CASES[name];
  const script = join(work, `${name}.json`);
  writeFileSync(script, JSON.stringify(input));
  const home = mkdtempSync(join(work, "home-"));
  const used = join(home, "used"), mac = process.platform === "darwin";
  await run("/usr/bin/time", [mac ? "-l" : "-v", "-o", used, build, "--scene", scene, "--script", script, "--fps", String(hz), "--frames", String(Math.round(seconds * hz)), ...more], {
    env: { HOME: home, PATH: "/usr/bin:/bin", TZ: "UTC", LANG: "C.UTF-8", ...CASES[name].env, ...env }, maxBuffer: 1e8, timeout: 120_000,
  });
  // Processor time of all threads with the start of the app in it, and the most memory it had.
  const said = readFileSync(used, "utf8"), read = (words) => Number(words.exec(said)?.[1] ?? NaN);
  const cpu = mac ? read(/([\d.]+) user/) + read(/([\d.]+) sys/) : read(/User time.*: ([\d.]+)/) + read(/System time.*: ([\d.]+)/);
  rmSync(home, { recursive: true, force: true });
  return { cpu, mb: mac ? read(/(\d+)\s+maximum resident/) / 2 ** 20 : read(/Maximum resident.*: (\d+)/) / 1024 };
}

const middle = (all) => { const sorted = [...all].sort((a, b) => a - b); return sorted[sorted.length >> 1]; };
const part = (sorted, share) => sorted[Math.min(sorted.length - 1, Math.round((sorted.length - 1) * share))];
const ms = (us) => (us / 1000).toFixed(2).padStart(6);

/** The frames of one case: for each build a list of runs, each a list of frames. */
async function costs(name) {
  const all = builds.map(() => []), used = builds.map(() => []);
  for (let at = 0; at < Number(values.runs); at += 1) {
    const order = builds.map((_, n) => (n + at) % builds.length);
    for (const n of order) {
      const file = join(work, `${name}-${n}-${at}.jsonl`);
      used[n].push(await play(builds[n], name, ["--snap", join(work, `${name}-${n}-${at}.png`)], { TALIA_FRAMES: file }));
      all[n].push(lines(file));
    }
  }
  const from = Math.round((CASES[name].from ?? CASES[name].input[0]?.t ?? 0.4) * hz);
  return all.map((runs, n) => {
    const count = Math.min(...runs.map((one) => one.length));
    const sum = ({ frame, views, ...stages }) => Object.values(stages).reduce((a, b) => a + b, 0);
    const frames = [];
    for (let at = from; at < count; at += 1) {
      const same = runs.map((one) => one[at]);
      const stages = {};
      for (const stage of new Set(same.flatMap((one) => Object.keys(one)))) if (stage !== "frame" && stage !== "views") stages[stage] = middle(same.map((one) => one[stage] ?? 0));
      frames.push({ at, us: middle(same.map(sum)), views: middle(same.map((one) => one.views ?? 0)), stages });
    }
    // The middle frame of each run by itself: how far the runs are apart is the noise.
    const each = runs.map((one) => middle(one.slice(from).map(sum)));
    const tail = runs.map((one) => part(one.slice(from).map(sum).sort((a, b) => a - b), 0.95));
    return { frames, each, tail, cpu: middle(used[n].map((one) => one.cpu)), mb: middle(used[n].map((one) => one.mb)) };
  });
}

function say(name, results) {
  results.forEach(({ frames, each, tail, cpu, mb }, n) => {
    const sorted = frames.map((frame) => frame.us).sort((a, b) => a - b);
    const over = (limit) => sorted.filter((us) => us > limit).length;
    const spread = (all) => `${ms(Math.min(...all)).trim()}-${ms(Math.max(...all)).trim()}`;
    console.log(`${name.padEnd(7)} ${builds.length > 1 ? "AB"[n] : " "} middle${ms(part(sorted, 0.5))}  95%${ms(part(sorted, 0.95))}  99%${ms(part(sorted, 0.99))}  longest${ms(sorted.at(-1))}` +
      `  over 8.3 ms ${over(8333)}, 16.7 ms ${over(16667)} of ${sorted.length}  (single runs: middle ${spread(each)}, 95% ${spread(tail)})`);
    const slow = [...frames].sort((a, b) => b.us - a.us).slice(0, Math.ceil(frames.length / 20));
    const shares = (some) => {
      const sums = {};
      for (const { stages } of some) for (const [stage, us] of Object.entries(stages)) sums[stage] = (sums[stage] ?? 0) + us / some.length;
      return Object.entries(sums).sort((a, b) => b[1] - a[1]).filter(([, us]) => us > 30).map(([stage, us]) => `${stage} ${ms(us).trim()}`).join(", ");
    };
    console.log(`          all frames: ${shares(frames)}\n          slowest 5%: ${shares(slow)}\n          the whole run: processor ${cpu.toFixed(2)} s, most memory ${mb.toFixed(0)} MB`);
    // The frame that lays in the page, and the longest of the twenty after it.
    const { comes } = CASES[name];
    if (comes === undefined) return;
    const near = frames.filter(({ at }) => at >= comes - 1 && at <= comes + 22);
    const laid = near.reduce((a, b) => ((b.stages.Poll ?? 0) > (a.stages.Poll ?? 0) ? b : a));
    const next = near.filter(({ at }) => at > laid.at).reduce((a, b) => (b.us > a.us ? b : a));
    for (const [words, one] of [["the page's frame", laid], ["longest after it", next]]) console.log(`          ${words} (${one.at}):${ms(one.us)}, the view made ${one.views} times: ${shares([one])}`);
  });
}

/** How far the element that went furthest is from where it first stood, in points. */
function moved(frames) {
  const first = {};
  let most = 0;
  for (const line of frames) for (const [id, , y] of JSON.parse(line).e ?? []) most = Math.max(most, Math.abs(y - (first[id] ??= y)));
  return most;
}

/** Where everything stands in every frame, without what a frame cost. */
async function places(name) {
  const [one, two] = await Promise.all(builds.map(async (build, n) => {
    const file = join(work, `${name}-${n}.trace`);
    // With the frames written down too: without that the agent does not write in `writes`.
    await play(build, name, ["--trace", file], { TALIA_FRAMES: `${file}.jsonl` });
    return readFileSync(file, "utf8").trim().split("\n").map((line) => { const { quality, ...rest } = JSON.parse(line); return JSON.stringify(rest); });
  }));
  if (CASES[name].input.length && moved(one) < 200) { process.exitCode = 1; return `${name}: NOTHING scrolled, so this says nothing`; }
  if (!two) return `${name}: ${one.length} frames written down`;
  let other = one.length === two.length ? 0 : Math.abs(one.length - two.length), first;
  for (let at = 0; at < Math.min(one.length, two.length); at += 1) if (one[at] !== two[at]) { other += 1; first ??= at; }
  if (other) process.exitCode = 1;
  return `${name}: ${other ? `NOT the same place in ${other} of ${one.length} frames, first in ${first}` : `the same place in all ${one.length} frames`}`;
}

// One case after the other, its two builds beside each other: a build uses every core it finds.
if (values.places !== "no") for (const name of cases) console.log(await places(name));
if (values.places !== "only") for (const name of cases) {
  const results = await costs(name);
  say(name, results);
  if (values.out) writeFileSync(join(values.out, `${name}.json`), JSON.stringify(results));
}
rmSync(work, { recursive: true, force: true });

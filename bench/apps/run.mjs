// Measures released apps side by side on one machine: the same invented home, the same keys, the same clock.
//   node run.mjs --app <name>=<paths> --app ... [--rounds 4] [--only open,scroll] --out <folder>
// Which paths: mac.mjs and linux.mjs, which know how an app is started, sized and ended there.
// It presses keys for the whole system and takes the place of the apps' own data in the home folder, so it runs on
// GitHub's machines only. What each number means: README.md.
import { appendFileSync, chmodSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { FAR, makeHome, NEEDLE, NINTH, THREADS } from "./home.mjs";
import { PICTURES, VIDEO } from "./media.mjs";
import { FOLDER, saying, sleep } from "./tools.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const args = { app: [], rounds: "4" };
for (let i = 2; i < process.argv.length; i += 2) {
  const name = process.argv[i].slice(2);
  if (name === "app") args.app.push(process.argv[i + 1]);
  else args[name] = process.argv[i + 1];
}
const rounds = Number(args.rounds);
const only = args.only ? new Set(args.only.split(",")) : null;
const out = resolve(args.out ?? "results");
const said = saying(out);
const tools = join(out, ".tools");
const project = join(homedir(), "bench-home");
const given = args.app.map((one) => {
  const [who, paths] = one.split("=");
  const [name, version] = who.split("@");
  if (!FOLDER[name]) throw new Error(`unknown app ${name}: it is one of ${Object.keys(FOLDER).join(", ")}`);
  return { name, version, paths: paths.split(",").map((path) => resolve(path)) };
});
mkdirSync(tools, { recursive: true });
const { place } = await import(process.platform === "darwin" ? "./mac.mjs" : "./linux.mjs");
const at = place({ given, out, here, tools, said, project });
const { apps } = at;
at.known = {};

// The scripted stand-in for an agent, where both apps look for the real one.
const claude = join(tools, "claude");
// It thinks for two seconds before it answers, so that a sent message is seen by itself.
writeFileSync(claude, `#!/bin/sh\nexport PARITY_BEAT_MS=1000\nexec "${process.execPath}" "${resolve(here, "../../parity/fake-claude/claude.mjs")}" "$@"\n`);
chmodSync(claude, 0o755);
said("sudo", ["ln", "-sf", claude, "/usr/local/bin/claude"]);
const results = join(out, "results.ndjson");
function watch(app, name, spec) {
  const task = { name, ...at.counted(app), pictures: join(out, "pictures", app.name.replaceAll(" ", "")), ...spec };
  const line = said(join(tools, "watch"), [JSON.stringify(task)]);
  let result;
  try { result = JSON.parse(line); } catch { result = { name, error: "no answer" }; }
  return result;
}

// The thread of the warming up is the newest and has cmd+1; the measured ones follow in their order.
const OPENED = THREADS.map(({ title, last }, i) => ({ key: `cmd+${i + 2}`, name: title.split(" ").at(-1).replace("thread", "small"), last }));
const longest = OPENED.at(-1).key;
// The two after them have pictures and a video at their end.
const [pictured, filmed] = [PICTURES, VIDEO].map(({ last }, i) => ({ key: `cmd+${THREADS.length + 2 + i}`, last }));
/** A page full of text that is not measured. */
const NEUTRAL = `cmd+${THREADS.length + 4}`;
/** The last one that has a key in both apps. */
const ninth = `cmd+${THREADS.length + 5}`;
const press = (key) => ({ key });
const type = (words) => ({ type: words });
const pause = (ms) => ({ wait: ms });
const send = (words) => [press("cmd+n"), pause(1500), type(words), pause(500), press("return")];

const closed = [press("escape"), pause(700), press("escape"), pause(700)];
/** Groups of which no moment is timed, or of which the pauses between two pictures are. */
const UNSEEN = new Set(["rest", "scroll", "stream", "many", "half"]);
/** Where the terminal stands in both windows: the default is the conversation. */
const TERMINAL = [0.2, 0.72, 0.75, 0.25];
/** Where a new thread's first message stands in both windows. All else that changes with it is larger. */
const MESSAGE = [0.6, 0.07, 0.2, 0.09];
/** What a thread has at its end, between what stands beside it, in both windows. */
const MEDIA = [0.22, 0.08, 0.56, 0.7];
/** The list and the page in a window, for what waits until their text is there. */
const LIST = [0.01, 0.12, 0.16, 0.7];
const PAGE = [0.3, 0.1, 0.45, 0.62];
/**
 * A person starts the app, sees the list, presses a thread that was not open and reads its end. The key is pressed as soon as
 * the list stands there, and again every 0.7 s if the app does not take it. `at.known` has what both look like there.
 */
const CHAT = { key: "cmd+4", last: THREADS[2].last };
const chat = (name, seconds, more) => ({
  group: "chat", name, seconds, expect: [CHAT.last], look: (app) => at.known[app.name].page, ...more,
  do: (app) => {
    const { picture, list, page } = at.known[app.name];
    return [at.launch(app), { until: picture, look: list, most: (seconds - 5) * 1000 }, { ...press(CHAT.key), unless: picture, look: page, every: 700 }];
  },
});
/** A home far away, where pictures take their time. */
const FAR_AWAY = { delay: "31ms", rate: "20mbit" };
/** Longer than talia keeps a connection that nobody uses, which is a minute. */
const QUIET = 75_000;
const media = (name, seconds, { key, last }, more) => ({ group: "media", name, seconds, way: FAR_AWAY, look: MEDIA, before: [press("cmd+1"), pause(3000)], do: () => [press(key)], expect: [last], ...more });

/** What came from the other machine with a thread that an app had fetched before: 0.001 MB. One of 600 items is 0.07 MB. */
const FETCHED_BEFORE = 0.02;

/**
 * One round: every step has a group (what `--only` names), a name and what to do. The order is the same for both apps.
 * `before` and `after` are not timed; a group leaves the window as it found it, so that each can run without the others.
 */
const STEPS = [
  { group: "start", name: "start-cold", fresh: true, seconds: 15, do: (app) => [at.launch(app)], expect: ["Thread of 30000"] },
  { group: "rest", name: "rest", seconds: 30 },
  { group: "start", name: "start-again", quit: true, seconds: 10, do: (app) => [at.launch(app)], expect: ["Thread of 30000"] },
  ...OPENED.map(({ key, name, last }) => ({ group: "open", name: `open-${name}`, seconds: 7, do: () => [press(key)], expect: [last] })),
  ...OPENED.map(({ key, name, last }) => ({ group: "open", name: `again-${name}`, seconds: 4, do: () => [press(key)], expect: [last] })),
  { group: "scroll", name: "scroll", seconds: 6, before: [press(longest), pause(2000)], do: () => [{ scroll: 90, for: 5 }] },
  { group: "type", name: "type", seconds: 11, before: [press("cmd+1"), pause(1000), press(longest), pause(2500)], crop: [0.25, 0.7, 0.75, 0.3], width: 1080, do: () => [{ keys: "the quick brown fox jumps", every: 400 }], expect: ["fox jumps"], after: [press("cmd+a"), press("delete"), pause(800)] },
  { group: "palette", name: "palette", seconds: 3, do: () => [press("cmd+k")] },
  { group: "palette", name: "palette-search", seconds: 4, do: () => [type(FAR.typed)], expect: [FAR.found], after: closed },
  { group: "files", name: "files", seconds: 5, before: [press("cmd+p"), pause(2500)], do: () => [type(NEEDLE.slice(0, 5))], expect: [NEEDLE], after: closed },
  { group: "find", name: "find", seconds: 15, before: [press("cmd+1"), pause(1000), press(longest), pause(2500), { scroll: 90, for: 2 }, pause(1000), press("cmd+f"), pause(1500)], do: () => [type("ends here")], expect: [at.unmarked ?? OPENED.at(-1).last], after: closed },
  { group: "diff", name: "diff", seconds: 8, before: [press(longest), pause(2500)], do: () => [press("cmd+d")], after: [press("cmd+d"), pause(1500)] },
  { group: "terminal", name: "terminal", seconds: 5, look: TERMINAL, before: [press(longest), pause(2500)], do: () => [press("cmd+j")], ...at.prompt },
  { group: "terminal", name: "terminal-flood", seconds: 15, look: TERMINAL, before: [type("seq 1 300000; echo everything is printed"), pause(500)], do: () => [press("return")], expect: ["everything is printed"], after: [press("cmd+j"), pause(1500)] },
  { group: "send", name: "new-thread", seconds: 4, fine: true, before: [press("cmd+1"), pause(1500)], do: () => [press("cmd+n")] },
  // Without the h: a Mac has read it as "nello there", four rounds of four on one machine, with the message in plain sight.
  { group: "send", name: "send", seconds: 1.8, look: MESSAGE, before: [type("hello there"), pause(600)], do: () => [press("return")], expect: ["ello there", "Working"] },
  { group: "stream", name: "stream", seconds: 20, before: send("PARITY STREAM 4000").concat(pause(3000)), do: () => [] },
  { group: "many", name: "many", seconds: 20, before: [pause(22_000), ...[1, 2, 3, 4].flatMap(() => send("PARITY STREAM 4000").concat(pause(1500)))], do: () => [] },
  { group: "half", name: "half as fast", seconds: 20, before: [pause(30_000), ...send("PARITY STREAM 4000 HALF"), pause(3000)], do: () => [] },
  { group: "rest", name: "rest-after", seconds: 30, before: [pause(30_000), press("cmd+1"), pause(3000)] },
  // Never opened by this app before and with an empty disk cache, as after the computer was started; then once more, as on any day.
  // From the kept home, because the new threads of the steps before stand above it in the list.
  // Another thread is open when the app is quit: talia shows the last one by itself, and nobody would have to press it.
  chat("chat-cold", 30, { anew: true, fresh: true, after: [press(NEUTRAL), pause(2500)] }),
  chat("chat-again", 20, { quit: true }),
  // talia fetches the newest threads of another machine while nobody touches it, and all the measured ones are among them. This
  // one is not. It has the time for that here too. On the same machine nothing is fetched ahead: it would be the row of 600 items again.
  // Here, because the home is the kept one, and what the steps before count stays as it was. Without the group before it, it is put back.
  ...(at.remote ? [{ group: "open", name: "open-ninth", seconds: 7, anew: !!only && !only.has("chat"), unfetched: true, before: [press("cmd+1"), pause(3000)], do: () => [press(ninth)], expect: [NINTH.last] }] : []),
  // After what the memory is counted for: pictures need much of it. From the kept home: the new threads of the steps before
  // stand above these, and the digits would open others.
  media("pictures-first", 15, pictured, { anew: true }),
  media("pictures-again", 8, pictured),
  media("video-first", 15, filmed),
  media("video-again", 8, filmed),
  media("pictures-restarted", 15, pictured, { quit: true }),
  // After the pictures: talia shows the thread that was open last by itself, and that must not be the one with the video.
  media("video-restarted", 15, filmed, { quit: true }),
  // For the first time again, but after the app was left alone. To a server on the same machine a connection takes no time.
  ...(at.remote ? [media("pictures-quiet", 15, pictured, { anew: true, before: [press("cmd+1"), pause(QUIET)] })] : []),
].filter(({ group }) => !only || only.has(group));

console.log("the invented home:", JSON.stringify(makeHome(project)));
const machine = {
  ...at.machine(), rounds, date: new Date().toISOString().slice(0, 10),
  apps: apps.map((app) => Object.fromEntries(["name", "version", "download_mb", "installed_mb", "server_download_mb", "server_installed_mb"].map((key) => [key, app[key]]))),
};
writeFileSync(join(out, "machine.json"), `${JSON.stringify(machine, null, 2)}\n`);

// Once, not measured: each app takes the home over, gets its window's size, and asks what it asks a new person.
for (const app of apps) {
  const snap = (when) => at.snap(join(out, `${when}-${app.name.replaceAll(" ", "")}.png`));
  at.first(app, join(project, "userdata"));
  watch(app, "warm", { seconds: 35, do: [at.launch(app)] });
  snap("first");
  at.allow();
  at.size(app);
  sleep(3000);
  if (at.remote) {
    // The link opens the app's question whether to add that server; the person presses its button.
    watch(app, "warm-pair", { seconds: 8, do: [at.launch(app, at.pairing(app))] });
    snap("pair");
    at.pairs[app.name].forEach((place, i) => watch(app, `warm-paired-${i + 1}`, { seconds: 8, do: [{ click: place }] }));
    snap("paired");
  }
  watch(app, "warm-open", { seconds: 10, do: [press("cmd+1")] });
  watch(app, "warm-send", { seconds: 10, before: send("hello"), do: [] });
  at.allow();
  // The thread that is open last: a page full of text, and none of the measured ones.
  watch(app, "warm-back", { seconds: 5, do: [press(NEUTRAL)] });
  snap("warm");
  (at.stop ?? at.quit)(app);
  at.keep(app);
  if (!only || only.has("chat")) {
    // What the list and that thread look like after a start, for the steps that wait for them.
    at.again(app);
    const picture = join(tools, `${app.name.replaceAll(" ", "")}.grey`);
    const { place, ok } = watch(app, "warm-known", { seconds: 24, do: [at.launch(app), pause(15_000), press(CHAT.key)], expect: [CHAT.last], keep: picture });
    if (!place || !ok) throw new Error(`${app.name} did not show the thread after a start`);
    const inside = ([x, y, w, h]) => [place[0] + x * place[2], place[1] + y * place[3], w * place[2], h * place[3]];
    at.known[app.name] = { picture, list: inside(LIST), page: inside(PAGE) };
    at.allow();
    (at.stop ?? at.quit)(app);
  }
}
rmSync(results, { force: true });

for (let round = 1; round <= rounds; round++) {
  // Trial: every app has every place equally often in as many rounds as there are apps.
  const turned = apps.map((_, i) => apps[(i + round - 1) % apps.length]);
  for (const app of turned) {
    const note = (test, result) => appendFileSync(results, `${JSON.stringify({ app: app.name, version: app.version, round, test, ...result })}\n`);
    // The start of a server is timed over the usual way.
    const again = () => { at.way?.(); return at.again(app); };
    const alone = again();
    // The server of the other machine, before anybody is connected.
    if (alone) note("server", { ...watch(app, `r${round}-server`, { seconds: 30, hidden: true }), ...alone });
    let started = false;
    for (const step of STEPS) {
      const launches = step.group === "start" || step.group === "chat";
      if (step.anew && started) {
        (at.stop ?? at.quit)(app);
        again();
        started = false;
      }
      if (step.fresh || step.quit) at.quit(app);
      if (step.fresh) at.purge();
      if (step.fresh || step.quit) sleep(3000);
      if (step.quit && !launches) started = false;
      at.way?.(step.way);
      if (!started && !launches) watch(app, "unmeasured", { seconds: 15, do: [at.launch(app)] });
      if (!started || launches) at.allow();
      started = true;
      const received = at.received?.();
      const result = watch(app, `r${round}-${step.name}`, { seconds: step.seconds, ...(step.before && { before: step.before }), do: step.do?.(app) ?? [], ...(step.after && { after: step.after }), ...(step.expect && { expect: step.expect }), ...(step.look && { look: typeof step.look === "function" ? step.look(app) : step.look }), dot: !UNSEEN.has(step.group), ...(step.fine && { fine: true }), ...(step.crop && { crop: step.crop, width: step.width }), ...(step.group === "media" && at.counter && { counter: at.counter }) });
      if (launches) { at.allow(); at.front(app); sleep(1500); }
      if (received !== undefined) result.received_mb = (at.received() - received) / 1e6;
      if (step.unfetched && !result.error && result.received_mb < FETCHED_BEFORE) result.error = "it was fetched before the press";
      note(step.name, result);
      console.log(app.name, round, step.name, result.error ?? `${result.ok === false ? `NOT THERE: ${result.missing} ` : ""}shown ${result.shown_ms ?? "-"} ms${result.presses > 1 ? ` after ${result.presses} presses` : ""}, cpu ${result.cpu_ms} ms, ${result.mb_peak} MB${result.received_mb === undefined ? "" : `, received ${result.received_mb.toFixed(2)} MB`}`);
    }
    if (round === 1) at.snap(join(out, `end-${app.name.replaceAll(" ", "")}.png`));
    (at.stop ?? at.quit)(app);
  }
}
for (const app of apps) at.end(app);
rmSync(tools, { recursive: true, force: true });
said("sudo", ["rm", "-f", "/usr/local/bin/claude"]);
const median = (all) => { const s = all.toSorted((a, b) => a - b); return s.length ? (s[(s.length - 1) >> 1] + s[s.length >> 1]) / 2 : NaN; };
const all_said = readFileSync(results, "utf8").trim().split("\n").map((line) => JSON.parse(line));
const lines = ["| step | app | processor, middle | each round |", "| --- | --- | ---: | --- |"];
for (const test of new Set(all_said.map((r) => r.test))) for (const app of apps) {
  const good = all_said.filter((r) => r.test === test && r.app === app.name && !r.error).map((r) => r.cpu_ms / (r.seconds * 10));
  lines.push(`| ${test} | ${app.name} | ${median(good).toFixed(1)} % | ${good.map((one) => one.toFixed(1)).join(" ")} |`);
}
writeFileSync(join(out, "results.md"), `${lines.join("\n")}\n`);
console.log(lines.join("\n"));
console.log(readFileSync(join(out, "results.md"), "utf8"));

// Writes expected/file_saves.json: what the redesigned web app's own save sessions
// (files/fileSaveSessions.ts over files/fileSaveCoordinator.ts) do for made-up runs of typing,
// leaving, coming back, failing and losing the right to write, with a clock and writes that are
// answered by hand. Needs `. scripts/upstream-env.sh`, then `node file_saves.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const FILES = "apps/web/src/components/files";
const DEBOUNCE = 500;

const show = (path) =>
  execFileSync("git", ["-C", upstream, "show", `${WEB}:${path}`], {
    encoding: "utf8",
    maxBuffer: 1 << 24,
  });
const pnpm = join(upstream, "node_modules/.pnpm");
const found = readdirSync(pnpm).find((name) => name.startsWith("typescript@"));
const ts = createRequire(join(pnpm, found, "node_modules/"))("typescript");
const dir = mkdtempSync(join(tmpdir(), "talia-file-saves-"));
const build = (name, source) => {
  const out = ts.transpileModule(source, {
    compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.ESNext },
  }).outputText;
  writeFileSync(join(dir, name), out);
};

build("coordinator.mjs", show(`${FILES}/fileSaveCoordinator.ts`));
const sessions = show(`${FILES}/fileSaveSessions.ts`);
const factory = sessions.slice(
  sessions.indexOf("export interface FileSaveTarget"),
  sessions.indexOf("const fileSaveSessions = createFileSaveSessions({"),
);
build("sessions.mjs", `import { FileSaveCoordinator } from "./coordinator.mjs";\n${factory}`);

// A clock that only moves when told to.
let now = 0;
let timers = [];
let next = 1;
Date.now = () => now;
globalThis.setTimeout = (run, delay) => {
  const id = next++;
  timers.push({ id, at: now + delay, run });
  return id;
};
globalThis.clearTimeout = (id) => {
  timers = timers.filter((timer) => timer.id !== id);
};
const settled = () => new Promise((done) => setImmediate(done));

const { createFileSaveSessions } = await import(join(dir, "sessions.mjs"));

/** One file, one listener, a connection whose writes are answered by hand. */
async function run(steps) {
  now = 0;
  timers = [];
  const trace = [];
  let writable = true;
  let unsaved = null;
  let regained = () => {};
  const writes = [];
  const all = createFileSaveSessions({
    debounceMs: DEBOUNCE,
    canPersist: () => writable,
    subscribeWritable: (_target, onWritable) => {
      regained = onWritable;
      return () => {
        regained = () => {};
        trace.push("closed");
      };
    },
    persist: (_target, contents) => {
      trace.push(`write ${contents}`);
      return new Promise((answer) => writes.push(answer));
    },
    confirm: (_target, contents) => {
      if (unsaved !== contents) return false;
      unsaved = null;
      trace.push(`saved ${contents}`);
      return true;
    },
    reportFailure: () => {
      trace.push("failure shown");
      return () => trace.push("failure gone");
    },
    readUnsaved: () => unsaved,
  });
  const target = { environmentId: "e", cwd: "/work", relativePath: "a.txt" };
  const listener = (_path, pending) => trace.push(`pending ${pending}`);
  let release = null;
  for (const [step, value] of steps) {
    trace.push(`> ${step} ${value ?? ""}`.trim());
    if (step === "open") release = all.acquire(target, listener);
    if (step === "leave") release?.();
    if (step === "type") {
      unsaved = value;
      all.change(target, value);
    }
    if (step === "wait") {
      const until = now + value;
      for (;;) {
        const due = timers.filter((timer) => timer.at <= until).sort((a, b) => a.at - b.at)[0];
        if (!due) break;
        timers = timers.filter((timer) => timer !== due);
        now = due.at;
        due.run();
        await settled();
      }
      now = until;
    }
    if (step === "answer") {
      const answer = writes.shift();
      answer?.(value === "ok" ? { _tag: "Success" } : { _tag: "Failure" });
    }
    if (step === "writable") {
      writable = value;
      if (value) regained();
    }
    await settled();
  }
  return { steps, trace };
}

const O = ["open"];
const L = ["leave"];
const type = (text) => ["type", text];
const wait = (ms) => ["wait", ms];
const ok = ["answer", "ok"];
const fail = ["answer", "fail"];
const offline = ["writable", false];
const online = ["writable", true];

const CASES = {
  "a pause saves": [O, type("a"), wait(499), wait(1), ok],
  "typing puts the write off": [O, type("a"), wait(300), type("ab"), wait(300), wait(200), ok],
  "typing during a write": [O, type("a"), wait(500), type("ab"), ok, wait(499), wait(1), ok],
  "typing long before the answer": [O, type("a"), wait(500), type("ab"), wait(900), ok, wait(0), ok],
  "a failed write waits for the next letter": [O, type("a"), wait(500), fail, wait(5000), type("ab"), wait(500), ok],
  "two failures are shown once": [O, type("a"), wait(500), fail, type("ab"), wait(500), fail, type("abc"), wait(500), ok],
  "leaving writes at once": [O, type("a"), L, ok],
  "leaving with nothing typed": [O, L],
  "leaving during a write": [O, type("a"), wait(500), L, ok],
  "leaving during a write that fails": [O, type("a"), wait(500), L, fail, ok],
  "leaving during a write with newer text": [O, type("a"), wait(500), type("ab"), L, ok, ok],
  "a write that fails after leaving": [O, type("a"), L, fail, wait(5000)],
  "coming back before the flush answers": [O, type("a"), L, O, ok],
  "coming back and the flush fails": [O, type("a"), L, O, fail, wait(500), ok],
  "coming back after a failed flush": [O, type("a"), L, fail, O, wait(500), ok],
  "typing where nobody holds the file": [O, L, type("a"), wait(1000)],
  "no right to write": [O, offline, type("a"), wait(1000), online, wait(500), ok],
  "no right to write and leaving": [O, type("a"), offline, L, online, O, wait(500), ok],
  "the right back with nothing unsaved": [O, type("a"), wait(500), ok, offline, online, wait(1000)],
  "the right back while writing": [O, type("a"), wait(500), offline, online, wait(500), ok, wait(500), ok],
};

const answers = {};
for (const [name, steps] of Object.entries(CASES)) answers[name] = await run(steps);
rmSync(dir, { recursive: true, force: true });
mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(new URL("expected/file_saves.json", import.meta.url), `${JSON.stringify(answers, null, 1)}\n`);

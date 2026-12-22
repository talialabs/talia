// What upstream's tail of a command's output file sends while the file changes,
// and where it looks for that file. Each step changes the file and waits until
// upstream looked again; `stop` is the end of the command. Bytes are base64 because some are
// no whole characters; `repeat` keeps long ones short here.
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { adapters, bare, crate, load } from "./upstream.mjs";

const Deferred = await bare("effect/Deferred");
const Effect = await bare("effect/Effect");
const FileSystem = await bare("effect/FileSystem");
const NodePath = await bare("effect/Path");
const NodeServices = await bare("@effect/platform-node/NodeServices");
const { claudeTaskOutputRoot, tailClaudeTaskOutput } = await load(
  `${adapters}/ClaudeTaskOutputTail.ts`,
);

const b64 = (it) => Buffer.from(it).toString("base64");
const say = (text, more) => ({ add: b64(text), ...more });
const cases = [
  { name: "grows", steps: [say("one\n"), say("two\n"), {}, { stop: true, ...say("three\n") }] },
  { name: "appears later", steps: [{}, {}, say("late\n"), { stop: true }] },
  { name: "never appears", steps: [{}, { stop: true }] },
  { name: "appears with the end", steps: [{}, { stop: true, ...say("too late\n") }] },
  { name: "over before the first look", steps: [{ stop: true, ...say("quick\n") }] },
  { name: "of another session", steps: [say("not mine\n", { session: "other" }), { stop: true }] },
  { name: "a character in two parts", steps: [{ add: b64([99, 0xc3]) }, { add: b64([0xa9, 10]) }, { stop: true }] },
  { name: "ends inside a character", steps: [{ add: b64([99, 0xe2, 0x82]) }, { stop: true }] },
  { name: "no text", steps: [{ add: b64([0xff, 97, 0xe2, 0x28, 0xf0, 0x9f, 98]) }, { stop: true }] },
  { name: "a mark at the start", steps: [{ add: b64([0xef, 0xbb]) }, { add: b64([0xbf, 97]) }, say("\ufeffb"), { stop: true }] },
  { name: "starts over", steps: [say("a long line\n"), { replace: true, ...say("new\n") }, { stop: true }] },
  { name: "is emptied", steps: [say("a long line\n"), { replace: true, add: "" }, say("new\n"), { stop: true }] },
  { name: "is removed", steps: [say("one\n"), { remove: true }, say("one\ntwo\n"), { stop: true }] },
  {
    name: "faster than it is read",
    steps: [say("start\n"), say("é\n", { repeat: 100_000 }), say("end.\n"), { stop: true }],
  },
  { name: "long from the start", steps: [say("0123456789\n", { repeat: 40_000 }), { stop: true }] },
];

const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "talia-tail-")));
const fixture = { tails: [], roots: [] };
const wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
/** Long output as its length and both ends. */
const short = (chunk) =>
  chunk.length <= 100 ? chunk : { length: chunk.length, start: chunk.slice(0, 20), end: chunk.slice(-20) };
try {
  for (const { name, steps } of cases) {
    const dir = path.join(root, name.replaceAll(" ", "-"));
    fs.mkdirSync(dir);
    const chunks = [];
    const stop = Effect.runSync(Deferred.make());
    let done;
    const played = [];
    // A look asks for the size, or lists the folders until the file is found.
    let looks = 0;
    const counted = Effect.map(FileSystem.FileSystem, (real) => ({
      ...real,
      stat: (it) => Effect.suspend(() => ((looks += 1), real.stat(it))),
      readDirectoryEntries: (it) => Effect.suspend(() => ((looks += 1), real.readDirectoryEntries(it))),
    }));
    for (const step of steps) {
      const folder = path.join(dir, "-work", step.session ?? "session-1", "tasks");
      const file = path.join(folder, "task-1.output");
      if (step.remove) fs.rmSync(file);
      if (step.add !== undefined) {
        fs.mkdirSync(folder, { recursive: true });
        const bytes = Buffer.from(step.add, "base64");
        const all = Buffer.concat(Array.from({ length: step.repeat ?? 1 }, () => bytes));
        // In one write, so that no look comes in between.
        if (step.replace) fs.writeFileSync(file, all);
        else fs.appendFileSync(file, all);
      }
      const before = looks;
      if (step.stop) Effect.runSync(Deferred.succeed(stop, undefined));
      done ??= Effect.runPromise(
        tailClaudeTaskOutput({
          root: dir,
          sessionId: "session-1",
          taskId: "task-1",
          stop,
          onChunk: (chunk) => Effect.sync(() => chunks.push(chunk)),
        }).pipe(
          Effect.provideServiceEffect(FileSystem.FileSystem, counted),
          Effect.provide(NodeServices.layer),
        ),
      );
      if (step.stop) await done;
      while (!step.stop && looks === before) await wait(5);
      // It reads, and the next look is still far.
      if (!step.stop) await wait(80);
      played.push({ ...step, chunks: chunks.splice(0).map(short) });
    }
    fixture.tails.push({ name, steps: played });
  }
} finally {
  fs.rmSync(root, { recursive: true });
}

const nodePath = Effect.runSync(NodePath.Path.pipe(Effect.provide(NodeServices.layer)));
for (const [env, cwd = "/work/project"] of [
  [{}],
  [{ TMPDIR: "/var/x/T/" }],
  [{ TMPDIR: "", TMP: "/tmp/user" }],
  [{ TEMP: "/temp", TMP: "" }],
  [{ TMPDIR: "tmp" }],
  [{ TMPDIR: "../tmp/./a" }],
  [{ CLAUDE_CODE_TMPDIR: " /srv/claude ", TMPDIR: "/x" }],
  [{ CLAUDE_CODE_TMPDIR: "  ", TMPDIR: "/x" }],
  [{ CLAUDE_CODE_TMPDIR: "../claude" }],
  [{ TMPDIR: "/x" }, null],
]) {
  const at = (platform) =>
    claudeTaskOutputRoot(env, nodePath, cwd, platform).replace(/-\d+$/, "-<uid>");
  fixture.roots.push({ env, cwd, linux: at("linux"), darwin: at("darwin") });
}
fs.writeFileSync(`${crate}tests/fixtures/tail.json`, `${JSON.stringify(fixture, null, 1)}\n`);
process.exit(0);

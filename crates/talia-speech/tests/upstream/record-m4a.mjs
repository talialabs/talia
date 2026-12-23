// Runs upstream's voice decoder (`packages/shared/src/m4a.ts`) under Node with
// the made-up `ffmpeg` of tests/it/ffmpeg.sh on `PATH`, and records into
// m4a.json what it asked the program and what it made of the answers.
//
//   . scripts/upstream-env.sh && node crates/talia-speech/tests/upstream/record-m4a.mjs "$TALIA_UPSTREAM"
//
// It reaches no network and writes only to a temporary folder.
import { chmodSync, copyFileSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { registerHooks } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const upstream = process.argv[2];
const here = import.meta.dirname;
const work = mkdtempSync(join(tmpdir(), "talia-m4a-"));
copyFileSync(join(here, "../it/ffmpeg.sh"), join(work, "ffmpeg"));
chmodSync(join(work, "ffmpeg"), 0o700);
process.env.PATH = `${work}:/usr/bin:/bin`;

// This script's packages are the server's.
const server = pathToFileURL(`${upstream}/apps/server/src/bin.ts`).href;
registerHooks({
  resolve: (specifier, context, next) =>
    next(specifier, context.parentURL === import.meta.url && !/^(node|file):/.test(specifier) ? { ...context, parentURL: server } : context),
});
const load = (name) => import(name);
const Effect = await load("effect/Effect");
const Option = await load("effect/Option");
const NodeServices = await load("@effect/platform-node/NodeServices");
const { makeVoiceDecoder } = await import(pathToFileURL(`${upstream}/packages/shared/src/m4a.ts`).href);

const header = Buffer.from("\0\0\0\x18ftypM4A ", "latin1");
const inputs = [
  ...["words", "fails", "odd", "empty"].map((text) => Buffer.concat([header, Buffer.from(text)])),
  Buffer.from("no header at all"),
  Buffer.from("ftyp"),
];
const program = Effect.gen(function* () {
  const decode = yield* makeVoiceDecoder;
  const cases = [];
  for (const audio of inputs) {
    const made = yield* decode(audio, 512 * 1024 * 1024);
    const samples = Option.isSome(made) ? Buffer.from(made.value).toString("base64") : null;
    cases.push({ audio: audio.toString("base64"), samples });
  }
  return cases;
});
const cases = await Effect.runPromise(Effect.provide(program, NodeServices.layer));
const asked = readFileSync(join(work, "ffmpeg.args"), "utf8").trimEnd().split("\n");
const recorded = { arguments: asked.map((one) => (one.endsWith(".m4a") ? "<input>" : one)), cases };
rmSync(work, { recursive: true, force: true });
writeFileSync(join(here, "m4a.json"), `${JSON.stringify(recorded, null, 1)}\n`);

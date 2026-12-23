// Runs upstream's reading aloud with a local model (`LocalSpeechSynthesis.ts`
// with its worker, `synthesisStreams.ts` and `SpeechAligner.ts`) under Node,
// with the made-up engine binding of tests/it/audio_binding.js in place of
// `koffi`, and records what it answers and what it asked the engine, into
// reading.json. The pins of the library are recorded from `runtime.ts`.
//
//   . scripts/upstream-env.sh && node crates/talia-speech/tests/upstream/record-reading.mjs "$TALIA_UPSTREAM"
//
// It reaches no network and writes only to a temporary folder.
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { registerHooks } from "node:module";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";
import { pathToFileURL } from "node:url";

const upstream = process.argv[2];
const here = import.meta.dirname;
const cases = JSON.parse(readFileSync(join(here, "reading-cases.json"), "utf8"));
const listed = JSON.parse(readFileSync(join(here, "../../src/local_files.json"), "utf8"));

// This script's packages are the server's.
const server = pathToFileURL(`${upstream}/apps/server/src/bin.ts`).href;
registerHooks({
  resolve: (specifier, context, next) =>
    next(specifier, context.parentURL === import.meta.url && !/^(node|file):/.test(specifier) ? { ...context, parentURL: server } : context),
});
const load = (name) => import(name);
const source = (path) => import(pathToFileURL(`${upstream}/apps/server/src/${path}`).href);

const work = mkdtempSync(join(tmpdir(), "talia-reading-"));
const state = join(work, "state");
const models = join(work, "models");
mkdirSync(models, { recursive: true });
const runtimeModule = await import(pathToFileURL(`${upstream}/packages/audio-cpp/src/runtime.ts`).href);
const engine = join(state, "speech/runtime", `audio-cpp-${runtimeModule.AUDIO_CPP_VERSION}-${process.platform}-${process.arch}`);
mkdirSync(join(engine, "libs"), { recursive: true });
writeFileSync(join(engine, runtimeModule.audioCppRuntime(process.platform, process.arch).library), "not a library");
writeFileSync(join(engine, ".t3-complete"), "made up");

// The worker's `koffi` is the made-up one, in every process it starts.
const hook = join(work, "hook.cjs");
writeFileSync(
  hook,
  `const Module = require("node:module");
const load = Module._load;
Module._load = function (request, ...rest) {
  if (/[\\\\/]node_modules[\\\\/]koffi$/.test(request)) return require(${JSON.stringify(join(here, "../it/audio_binding.js"))});
  return load.call(this, request, ...rest);
};
`,
);
process.env.NODE_OPTIONS = `--require ${hook}`;

/** The files of a model, written as the test writes them. */
const install = (id) => {
  const script = JSON.stringify(cases.scripts[id]);
  if (id === "word-timing") return writeFileSync(join(models, basename(listed.aligner.filename)), script);
  const model = listed.models.find((entry) => entry.id === id);
  writeFileSync(join(models, basename(model.file.filename)), script);
  for (const voice of model.voices) {
    if (voice.file) writeFileSync(join(models, basename(voice.file.filename)), "made up");
    if (voice.clip) writeFileSync(join(models, basename(voice.clip.file.filename)), Buffer.from(cases.clip, "base64"));
  }
  if (model.espeakData) writeFileSync(join(models, basename(model.espeakData.filename)), "made up");
};
for (const id of Object.keys(cases.scripts)) if (id !== "word-timing") install(id);

const Effect = await load("effect/Effect");
const Layer = await load("effect/Layer");
const Stream = await load("effect/Stream");
const Exit = await load("effect/Exit");
const Cause = await load("effect/Cause");
const NodeServices = await load("@effect/platform-node/NodeServices");
const NodeCrypto = await load("@effect/platform-node/NodeCrypto");
const Local = await source("speech/LocalSpeechSynthesis.ts");
const Streams = await source("speech/synthesisStreams.ts");
const Aligner = await source("speech/SpeechAligner.ts");
const Store = await source("speech/SpeechModelStore.ts");
const Cloud = await source("speech/CloudSpeech.ts");
const ServerConfig = await source("config.ts");

const at = (file) => join(models, basename(file.filename));
const layers = Streams.layer.pipe(
  Layer.provide(Aligner.layer),
  Layer.provideMerge(Local.layer),
  Layer.provide(
    Layer.mergeAll(
      Layer.succeed(Cloud.CloudSpeech, {}),
      Layer.succeed(Store.SpeechModelStore, {
        installedPath: (file) => Effect.sync(() => (existsSync(at(file)) ? at(file) : undefined)),
        isReady: (file) => Effect.sync(() => existsSync(at(file))),
        linkedFrom: () => Effect.succeed(undefined),
        // Named when the service is built, and never run here.
        remove: () => Effect.die("nothing is removed"),
        download: () => Effect.die("nothing is downloaded"),
        link: () => Effect.die("nothing is linked"),
      }),
      Layer.succeed(ServerConfig.ServerConfig, { stateDir: state }),
    ),
  ),
  Layer.provide(Layer.mergeAll(NodeServices.layer, NodeCrypto.layerSecureRandom)),
);

/** The calls the engine got since the last look. */
const seen = {};
const calls = (role) => {
  const path = join(engine, `${role}.log`);
  const lines = existsSync(path) ? readFileSync(path, "utf8").split("\n").filter(Boolean) : [];
  const fresh = lines.slice(seen[role] ?? 0).map((line) => JSON.parse(line));
  seen[role] = lines.length;
  return fresh;
};

const recorded = [];
const program = Effect.gen(function* () {
  const streams = yield* Streams.SpeechSynthesisStreams;
  for (const step of cases.steps) {
    if (step.install) {
      install(step.install);
      continue;
    }
    const answer = { name: step.name };
    const started = yield* Effect.exit(streams.start("local", step.read));
    if (Exit.isFailure(started)) {
      answer.error = Cause.squash(started.cause).reason;
    } else {
      const words = [];
      const levels = [];
      for (;;) {
        const timings = yield* streams.timings(started.value, words.length, levels.length);
        words.push(...timings.words);
        levels.push(...timings.levels);
        if (timings.done) {
          answer.durationSeconds = timings.durationSeconds;
          break;
        }
      }
      Object.assign(answer, { words, levels });
    }
    // What the last of the processes wrote is on disk by now.
    yield* Effect.sleep("100 millis");
    Object.assign(answer, { speak: calls("speak"), align: calls("align") });
    recorded.push(answer);
  }
});
try {
  await Effect.runPromise(program.pipe(Effect.provide(layers), Effect.scoped));
  const pins = ["linux-x64", "linux-arm64", "darwin-arm64", "darwin-x64"].map((key) => {
    const [platform, arch] = key.split("-");
    const { url, size, sha256, library, backend, minimumGlibc } = runtimeModule.audioCppRuntime(platform, arch);
    return { platform, arch, url, size, sha256, library, backend, minimumGlibc: minimumGlibc ?? null };
  });
  writeFileSync(join(here, "reading.json"), `${JSON.stringify({ pins, steps: recorded }, null, 1)}\n`);
} finally {
  rmSync(work, { recursive: true, force: true });
}

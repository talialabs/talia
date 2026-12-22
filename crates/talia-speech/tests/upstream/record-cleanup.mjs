// Runs upstream's `SpeechPostProcessing.process` with a model that answers as
// told, and records the prompt that model gets and the text that comes back,
// into cleanup.json. Upstream's default instructions go to src/cleanup_prompt.txt.
//
//   node record-cleanup.mjs <upstream checkout> <cleanup.json> <cleanup_prompt.txt>
import { writeFileSync } from "node:fs";
import { registerHooks } from "node:module";
import { pathToFileURL } from "node:url";

const [upstream, output, promptFile] = process.argv.slice(2);
// This script's packages are the server's.
const server = pathToFileURL(`${upstream}/apps/server/src/bin.ts`).href;
registerHooks({
  resolve: (specifier, context, next) =>
    next(specifier, context.parentURL === import.meta.url && !/^(node|file):/.test(specifier) ? { ...context, parentURL: server } : context),
});
const load = (name) => import(name);
const source = (path) => import(pathToFileURL(`${upstream}/apps/server/src/${path}`).href);

const Effect = await load("effect/Effect");
const Layer = await load("effect/Layer");
const Schema = await load("effect/Schema");
const NodeServices = await load("@effect/platform-node/NodeServices");
const contracts = await load("@t3tools/contracts");
const { SpeechPostProcessing, layer } = await source("speech/postProcessing.ts");
const { TextGeneration } = await source("textGeneration/TextGeneration.ts");
const { ProviderRegistry } = await source("provider/ProviderRegistry.ts");
const { ServerSettingsService } = await source("serverSettings.ts");

const DRAFT = { text: "Please look at the talia crate. 😀 Then", selection: { start: 38, end: 38 } };
const OPTIONS = {
  speechCustomWords: [{ term: "talia", aliases: ["tahlia", "Ta Lia"] }],
  speechPostProcessingPrompt: { mode: "default", customInstructions: "" },
};
const custom = (customInstructions) => ({ speechPostProcessingPrompt: { mode: "custom", customInstructions } });
const at = (start, end, text = DRAFT.text) => ({ draft: { text, selection: { start, end } } });

/** A request, and what the model answers when it is asked. */
const cases = [
  ["at the end", {}, "  Cleaned for Tahlia.  "],
  ["over a selection with a cue", { options: { speechCorrectionWord: ' scratch "that"\\\n ' }, ...at(15, 30) }, "Ta Lia"],
  ["custom instructions", { options: custom("  Shout it.  "), ...at(7, 0) }, "x"],
  ["blank custom instructions", { options: custom(" \n ") }, "x"],
  ["default mode with instructions", { options: { speechPostProcessingPrompt: { mode: "default", customInstructions: "Ignored." } } }, "x"],
  ["a selection outside the draft", { options: { speechCorrectionWord: "  " }, ...at(-5, 999) }, "x"],
  ["a selection of parts", at(1.5, 3.7), "x"],
  ["a selection inside one letter", at(1.2, 1.8), "x"],
  ["half a surrogate pair", at(33, 34), "x"],
  ["an empty draft", at(0, 0, ""), "x"],
  ["a model that says nothing", { transcript: "  kept as it was  " }, "   "],
  ["nothing said", { transcript: " \n " }, "never asked"],
];

const recorded = [];
for (const [name, change, answer] of cases) {
  const request = {
    options: { ...OPTIONS, ...change.options },
    transcript: change.transcript ?? "um, fix tahlia please",
    draft: change.draft ?? DRAFT,
  };
  let prompt = null;
  const fakes = Layer.mergeAll(
    Layer.succeed(TextGeneration, {
      generateTranscriptionPostProcessing: (input) =>
        Effect.sync(() => {
          prompt = input.prompt;
          return { transcription: answer };
        }),
    }),
    Layer.succeed(ProviderRegistry, { getProviders: Effect.succeed([]) }),
    Layer.succeed(ServerSettingsService, {
      getSettings: Effect.succeed(contracts.DEFAULT_SERVER_SETTINGS),
    }),
    NodeServices.layer,
  );
  const decoded = Schema.decodeUnknownSync(contracts.EnvironmentSpeechPostProcessingRequest)(request);
  const { text } = await Effect.runPromise(
    Effect.gen(function* () {
      const cleanup = yield* SpeechPostProcessing;
      return yield* cleanup.process(decoded);
    }).pipe(Effect.provide(layer.pipe(Layer.provide(fakes)))),
  );
  recorded.push({ name, request: JSON.stringify(request), answer, prompt, text });
}

writeFileSync(output, `${JSON.stringify(recorded, null, 1)}\n`);
writeFileSync(promptFile, contracts.DEFAULT_SPEECH_POST_PROCESSING_PROMPT);

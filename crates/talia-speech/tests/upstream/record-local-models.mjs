// Takes upstream's local speech models, with every file they are made of and
// its digest, out of `LocalSpeechSynthesis.ts`. The list is private to that
// module, so it is loaded with one export added; nothing is written there.
//
//   node record-local-models.mjs <upstream checkout> <output>
import { writeFileSync } from "node:fs";
import { registerHooks } from "node:module";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const [upstream, output] = process.argv.slice(2);
const module = pathToFileURL(
  join(upstream, "apps/server/src/speech/LocalSpeechSynthesis.ts"),
).href;
registerHooks({
  load(url, context, next) {
    const loaded = next(url, context);
    if (url !== module) return loaded;
    const source = `${loaded.source}\nexport { LOCAL_SYNTHESIS_MODELS, SPEECH_ALIGNER_FILE };\n`;
    return { ...loaded, source };
  },
});
const { LOCAL_SYNTHESIS_MODELS, SPEECH_ALIGNER_FILE } = await import(module);

const data = {
  aligner: SPEECH_ALIGNER_FILE,
  models: LOCAL_SYNTHESIS_MODELS.map(
    ({ name: _name, description: _description, speakable, ...model }) => ({
      ...model,
      ...(speakable ? { speakable: true } : {}),
    }),
  ),
};
writeFileSync(output, `${JSON.stringify(data, null, 1)}\n`);

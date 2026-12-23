// Runs upstream's cleanup tagger (`cleanup/runtime.ts`, with its worker) under
// Node over the made-up model of tests/it/onnx.js, then finishes each text as
// `SpeechService.finalizeTranscript` does, with upstream's `countCue` and filler
// word list, and records the texts into tagger.json with the made-up files of
// the model.
//
//   . scripts/upstream-env.sh && node crates/talia-speech/tests/upstream/record-tagger.mjs "$TALIA_UPSTREAM"
//
// It reaches no network and writes only to a temporary folder.
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const upstream = process.argv[2];
const here = import.meta.dirname;
const cases = JSON.parse(readFileSync(join(here, "tagger-cases.json"), "utf8"));
const source = (path) => pathToFileURL(`${upstream}/apps/server/src/speech/${path}`).href;

// GPT-2's byte alphabet, one token each, and no merges.
let next = 256;
const vocab = {};
for (let byte = 0; byte < 256; byte++) {
  const printable = (byte >= 0x21 && byte <= 0x7e) || (byte >= 0xa1 && byte <= 0xac) || byte >= 0xae;
  vocab[String.fromCodePoint(printable ? byte : next++)] = byte;
}
const added = ["[CLS]", "[SEP]", "<asr:qwen3>", "<asr:parakeet>", "<asr:apple>", "<style:prose>", "<style:casual>"];
const tokenizer = {
  added_tokens: added.map((content, index) => ({ id: 256 + index, content })),
  normalizer: { type: "NFC" },
  pre_tokenizer: { type: "ByteLevel" },
  model: { type: "BPE", vocab, merges: [] },
};
const zeros = (length) => Array.from({ length }, () => 0);
const labels = (text) => text.split(" ");
const runtime = {
  schema_version: 3,
  max_seq_len: 64,
  expected_folded_matmuls: 0,
  action_crf: { start: zeros(15), end: zeros(15), trans: Array.from({ length: 15 }, () => zeros(15)) },
  // Every mark stays as it was heard.
  punct_pair: { weight: Array.from({ length: 9 }, () => zeros(131)), bias: [20, ...zeros(8)] },
  prefix_tokens: true,
  schema: {
    heads: {
      action: labels(
        "KEEP B_OPENER I_OPENER S_FILLER B_FILLER I_FILLER E_FILLER S_RESTART B_RESTART I_RESTART E_RESTART B_REPARANDUM I_REPARANDUM B_CUE I_CUE",
      ),
      punct_edit: labels(
        "KEEP_RAW STRIP_PUNCT SET_COMMA SET_PERIOD SET_QUESTION SET_EXCLAMATION SET_COLON SET_NEWLINE SET_BULLET",
      ),
      case_edit: labels("KEEP_RAW CAP_FIRST LOWER_FIRST ALL_CAPS"),
      span: labels("O B_NUMBER I_NUMBER B_EMAIL I_EMAIL B_URL I_URL B_CODE I_CODE B_UNIT I_UNIT"),
    },
  },
};

const work = mkdtempSync(join(tmpdir(), "talia-tagger-"));
const onnx = join(work, "node_modules/onnxruntime-node");
mkdirSync(onnx, { recursive: true });
writeFileSync(join(onnx, "package.json"), "{}");
copyFileSync(join(here, "../it/onnx.js"), join(onnx, "index.js"));
writeFileSync(join(work, "tokenizer.json"), JSON.stringify(tokenizer));
writeFileSync(join(work, "runtime.json"), JSON.stringify(runtime));

const { loadCleanupTagger } = await import(source("cleanup/runtime.ts"));
const { removeSpeechFillerWords } = await import(source("fillerWords.ts"));
const service = readFileSync(`${upstream}/apps/server/src/speech/SpeechService.ts`, "utf8");
const counting = service.slice(service.indexOf("const countCue"), service.indexOf("const UNLOAD_MILLISECONDS"));
const countCue = new Function(`${stripTypeScriptTypes(counting)}; return countCue;`)();

const tagger = await loadCleanupTagger(work, pathToFileURL(join(work, "package.json")).href);
const recorded = [];
for (const one of cases) {
  const { text, language } = one;
  const cue = one.cue?.trim() ?? "";
  let expected;
  if (language.split(/[-_]/, 1)[0]?.toLowerCase() === "en") {
    const cleaned = await tagger.clean(text, {
      asr: /parakeet/i.test(one.model) ? "parakeet" : "qwen3",
      terms: [...(one.hints ?? []), cue],
    });
    if (cleaned === undefined) throw new Error(`upstream's tagger failed on ${one.name}`);
    if (countCue(cleaned, cue) === countCue(text, cue)) expected = cleaned.trim();
  }
  expected ??= removeSpeechFillerWords(text, language === "auto" ? undefined : language, one.cue).trim();
  recorded.push({ name: one.name, expected });
}
await tagger.dispose();
rmSync(work, { recursive: true, force: true });
writeFileSync(join(here, "tagger.json"), `${JSON.stringify({ tokenizer, runtime, cases: recorded }, null, 1)}\n`);

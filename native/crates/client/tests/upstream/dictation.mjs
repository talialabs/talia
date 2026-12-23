// Writes expected/dictation.json: what the redesigned web app's own code does with a recording and
// its words. Needs `. scripts/upstream-env.sh`, then `node dictation.mjs`.
//
// Run from the web app's sources: the audio worklet with its resampler (under stand-ins for the
// browser's globals), where a transcript goes in the draft, the words hinted to the server and the
// body of an upload.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], { encoding: "utf8" });

/** A top-level declaration of a source file, up to the brace that closes it. */
const taken = (source, start) => {
  const from = source.indexOf(start);
  if (from < 0) throw new Error(`${start} is gone`);
  // A brace alone on its line: a parameter's type closes with more behind it.
  const to = source.indexOf("\n}\n", from);
  return source.slice(from, to + 2).replace(/^export /, "") + "\n";
};
const line = (source, start) => source.split("\n").find((one) => one.startsWith(start)) + "\n";

const controller = read("packages/client-runtime/src/voice-input/controller.ts");
const trigger = read("packages/shared/src/composerTrigger.ts");
const speech = read("packages/shared/src/speech.ts");
const code = [
  taken(trigger, "export function replaceTextRange"),
  line(controller, "const WORD_SPACELESS_LANGUAGES"),
  line(controller, "const isHighSurrogate"),
  line(controller, "const isLowSurrogate"),
  taken(controller, "function mapPosition"),
  taken(controller, "export function resolveTranscriptCommit"),
  line(speech, "const vocabularyKey"),
  taken(speech, "export function resolveSpeechVocabulary"),
  taken(speech, "export function encodeSpeechPcm16"),
  // The options go as JSON; their schema only checks them.
  "const encodeOptions = JSON.stringify;\nconst textEncoder = new TextEncoder();\n",
  "const M4A_FLAG = 0x4000_0000;\nconst PCM16_FLAG = 0x8000_0000;\nconst SPEECH_MAX_OPTIONS_BYTES = 300_000;\n",
  taken(speech, "export function encodeSpeechPcmRequest"),
  "export { resolveTranscriptCommit, resolveSpeechVocabulary, encodeSpeechPcm16, encodeSpeechPcmRequest };\n",
].join("\n");

const folder = mkdtempSync(join(tmpdir(), "talia-dictation-"));
const load = async (name, source) => {
  const path = join(folder, name);
  writeFileSync(path, source);
  return import(path);
};
const web = await load("web.ts", code);
writeFileSync(join(folder, "pcmResampler.ts"), read("apps/web/src/speech/pcmResampler.ts"));

// The worklet, one processor per recording.
let Processor;
globalThis.AudioWorkletProcessor = class {
  constructor() {
    this.sent = [];
    this.port = { postMessage: (data) => this.sent.push(data) };
  }
};
globalThis.registerProcessor = (_, processor) => (Processor = processor);
globalThis.sampleRate = 48_000;
await load("pcmWorklet.ts", read("apps/web/src/speech/pcmWorklet.ts").replace('"./pcmResampler"', '"./pcmResampler.ts"'));

// Numbers both sides make alike: a fraction of a 32-bit generator, in ±1.2.
const noise = (seed) => {
  let state = seed;
  return () => {
    state = (Math.imul(state, 1_664_525) + 1_013_904_223) >>> 0;
    return Math.fround(((state >>> 8) / 2 ** 24 - 0.5) * 2.4);
  };
};
const hash = (chunks) => {
  let value = 0x811c9dc5;
  for (const chunk of chunks) {
    for (const byte of new Uint8Array(chunk.buffer, chunk.byteOffset, chunk.byteLength)) {
      value = Math.imul(value ^ byte, 0x01000193) >>> 0;
    }
  }
  return value;
};

const captured = [
  [48_000, 1, 9_600, 1],
  [48_000, 2, 9_600, 2],
  [44_100, 1, 12_000, 3],
  [16_000, 1, 4_000, 4],
  [8_000, 1, 2_000, 5],
  [96_000, 2, 20_000, 6],
].map(([rate, channels, frames, seed]) => {
  globalThis.sampleRate = rate;
  const processor = new Processor();
  const next = noise(seed);
  processor.port.onmessage({ data: "start" });
  for (let done = 0; done < frames; done += 128) {
    const block = Array.from({ length: channels }, () => new Float32Array(Math.min(128, frames - done)));
    for (let i = 0; i < block[0].length; i++) for (const channel of block) channel[i] = next();
    processor.process([block]);
  }
  processor.port.onmessage({ data: "stop" });
  const chunks = processor.sent.filter((one) => one instanceof Float32Array);
  return {
    rate,
    channels,
    frames,
    seed,
    levels: processor.sent.filter((one) => typeof one === "number"),
    lengths: chunks.map((chunk) => chunk.length),
    first: Array.from(chunks[0].slice(0, 6)),
    hash: hash(chunks),
  };
});

// Positions are UTF-16 units there and bytes here.
const bytes = (text, at) => Buffer.byteLength(text.slice(0, at));
const draft = (text, start = text.length, end = start) => ({ text, start, end });
const inBytes = ({ text, start, end }) => ({ text, start: bytes(text, start), end: bytes(text, end) });

const commits = [];
const commit = (before, transcript, locale = "auto", after = before) => {
  const snapshot = ({ text, start, end }) => ({ ownerKey: "t", text, selection: { start, end } });
  const result = web.resolveTranscriptCommit(snapshot(before), snapshot(after), transcript, locale);
  commits.push({
    captured: inBytes(before),
    current: inBytes(after),
    transcript,
    locale,
    result:
      result.kind === "commit"
        ? inBytes({ text: result.text, ...result.selection })
        : null,
  });
};

const DRAFTS = [
  "", "Fix", "Fix ", "Fix the bug.", "(see", "say \"", "wait…", "Привет", "שלום־", "こんにちは", "éclair", "e\u0301",
  "a\u00a0", "emoji 🎉", "x=", "Hello,", "»word", "Il dit «\u00a0", "end\n", "  ",
];
const SPOKEN = [
  "it", " and more ", "\u201cquoted\u201d", "(yes)", ".", ", then", "世界", "Ещё", "«bonjour»", "🎉", "", "   ", "don't",
];
for (const text of DRAFTS) for (const spoken of SPOKEN) commit(draft(text), spoken);
for (const locale of ["en", "en-US", "fr", "ja", "zh_CN", "de", "th"]) {
  for (const [text, at] of [["ab cd", 0], ["ab cd", 2], ["ab cd", 3], ["«", 1], ["", 0], ["wort«", 5]]) {
    commit(draft(text, at), "mot", locale);
  }
}
// Text at the caret, a selection, a select-all, and edits made while recording.
commit(draft("one two three", 4, 7), "2");
commit(draft("one two three", 0, 13), "all anew");
commit(draft("one two three", 13), "four", "auto", draft("zero one two three", 18));
commit(draft("one two three", 7), "and a half", "auto", draft("one two, three", 0, 3));
commit(draft("one two three", 7), "x", "auto", draft("", 0));
commit(draft("abc", 3), "tail", "auto", draft("abc def", 7));
commit(draft("abcabc", 3), "mid", "auto", draft("abcabcabc", 0));
commit(draft("🎉🎉", 2), "party", "auto", draft("🎉🎊🎉", 6));
commit(draft("héllo wörld", 5), "there", "auto", draft("héllo, wörld", 2, 4));
commit(draft("same", 0, 4), "replaced", "auto", draft("same", 0, 4));
commit(draft("same", 2), "kept", "auto", draft("same", 0, 4));

const word = (term, ...aliases) => ({ term, aliases });
const vocabularies = [
  [[], "talia"],
  [[word("Talia")], "talia"],
  [[word("x", "My  Project")], "My Project"],
  [[], "  a   spaced\tname "],
  [[], "x".repeat(51)],
  [[], "x".repeat(50)],
  [[], ""],
  [[word("Zoë")], "ZOË"],
].map(([words, project]) => ({
  words,
  project,
  hints: web.resolveSpeechVocabulary({ personal: [], project: words, hints: [project] }).speechHints,
}));

const next = noise(9);
const samples = [1, -1, 0, 1.2, -1.2, 0.5, -0.5, ...Array.from({ length: 25 }, next)].map(Math.fround);
const options = {
  speechLanguage: "auto",
  speechTranslateToEnglish: false,
  speechCustomWords: [word("Talia", "Talya")],
  speechHints: ["lighthouse"],
  speechRemoveFillerWords: true,
  speechSilenceFiltering: true,
};
const floats = new Uint8Array(new Float32Array(samples).buffer);
const base64 = (data) => Buffer.from(data).toString("base64");
const uploads = {
  samples,
  words: options.speechCustomWords,
  hints: options.speechHints,
  pcm16: base64(web.encodeSpeechPcmRequest({ s16le: web.encodeSpeechPcm16(new Float32Array(samples)) }, options)),
  float32: base64(web.encodeSpeechPcmRequest(floats, options)),
};

mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(
  new URL("expected/dictation.json", import.meta.url),
  `${JSON.stringify({ captured, commits, vocabularies, uploads }, null, 1)}\n`,
);
rmSync(folder, { recursive: true });

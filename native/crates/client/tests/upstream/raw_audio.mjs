// Writes expected/raw_audio.json: the file the web app makes of a recording that is attached as it
// is ("Raw audio"), which files it shows as voice messages, and their waveforms. Needs `. scripts/upstream-env.sh`, then `node raw_audio.mjs`.
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], { encoding: "utf8" });
const taken = (source, start) => {
  const from = source.indexOf(start);
  if (from < 0) throw new Error(`${start} is gone`);
  const to = source.indexOf("\n}\n", from);
  return source.slice(from, to + 2).replace(/^export /, "") + "\n";
};
const speech = read("packages/shared/src/speech.ts");
const tags = speech.split("\n").filter((one) => one.startsWith("const WAV_TAG_")).join("\n");
const waveform = read("apps/web/src/components/files/voiceWaveform.ts");
const code = [
  tags,
  waveform.split("\n").find((one) => one.startsWith("export const waveformBars")).replace("export ", ""),
  taken(waveform, "function recordingPeaks"),
  taken(speech, "export function voiceMessageDuration"),
  taken(speech, "export function encodeSpeechPcm16"),
  taken(speech, "export function encodeSpeechWav"),
  "export { encodeSpeechWav, recordingPeaks, voiceMessageDuration };",
].join("\n");

const folder = mkdtempSync(join(tmpdir(), "talia-raw-audio-"));
const path = join(folder, "wav.ts");
writeFileSync(path, code);
const { encodeSpeechWav, recordingPeaks, voiceMessageDuration } = await import(path);

const cases = [[], [0], [1, -1, 0.5, -0.5, 1.5, -2, 0.000015, -0.000015]].map((samples) => ({
  samples,
  wav: Buffer.from(encodeSpeechWav(Float32Array.from(samples))).toString("hex"),
}));
const files = [
  ["recording-1700000000000.wav", "audio/wav", 32044],
  ["recording-1700000000000.wav", "", 48044],
  ["recording-1700000000000.wav", "audio/x-wav", 32044],
  ["recording-1700000000000.wav", "audio/wav", 44],
  ["recording-1700000000000.wav", "audio/wav", 32045],
  ["recording-170000000000.wav", "audio/wav", 32044],
  ["recording-17000000000000.wav", "audio/wav", 32044],
  ["Voice.wav", "audio/wav", 3244],
  ["Voice 2.wav", "audio/wav", 3244],
  ["Voice 02.wav", "audio/wav", 3244],
  ["Voice 0.wav", "audio/wav", 3244],
  ["voice.wav", "audio/wav", 3244],
  ["song.wav", "audio/wav", 3244],
  ["recording-1700000000000-1500ms.m4a", "audio/mp4", 10],
  ["recording-1700000000000-1500ms.m4a", "audio/mp4", 0],
  ["recording-1700000000000-1500ms.m4a", "audio/aac", 10],
  ["recording-1700000000000-0ms.m4a", "audio/mp4", 10],
  ["recording-1700000000000-1234567890ms.m4a", "audio/mp4", 10],
  ["recording-1700000000000.m4a", "audio/mp4", 10],
  ["recording-1700000000000-1500ms.mp3", "audio/mpeg", 10],
].map(([name, mimeType, sizeBytes]) => ({
  name,
  mimeType,
  sizeBytes,
  seconds: voiceMessageDuration({ name, mimeType, sizeBytes }),
}));
// Sounds of many lengths, among them shorter than the bars are many, and silence.
const sounds = [0, 1, 35, 36, 100, 997].map((count) =>
  Array.from({ length: count }, (_, i) => Math.sin(i * 0.37) * ((i % 90) / 90)),
);
sounds.push(Array.from({ length: 72 }, () => 0));
const waveforms = sounds.map((samples) => {
  const wav = new Uint8Array(encodeSpeechWav(Float32Array.from(samples)));
  return { samples, peaks: recordingPeaks(wav.buffer, wav.byteOffset, wav.byteLength) };
});
writeFileSync(
  new URL("expected/raw_audio.json", import.meta.url),
  JSON.stringify({ cases, files, waveforms }, null, 2) + "\n",
);
rmSync(folder, { recursive: true });

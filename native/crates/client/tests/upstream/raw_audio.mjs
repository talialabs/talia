// Writes expected/raw_audio.json: the file the web app makes of a recording that is attached as it
// is ("Raw audio"). Needs `. scripts/upstream-env.sh`, then `node raw_audio.mjs`.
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
const code = [
  tags,
  taken(speech, "export function encodeSpeechPcm16"),
  taken(speech, "export function encodeSpeechWav"),
  "export { encodeSpeechWav };",
].join("\n");

const folder = mkdtempSync(join(tmpdir(), "talia-raw-audio-"));
const path = join(folder, "wav.ts");
writeFileSync(path, code);
const { encodeSpeechWav } = await import(path);

const cases = [[], [0], [1, -1, 0.5, -0.5, 1.5, -2, 0.000015, -0.000015]].map((samples) => ({
  samples,
  wav: Buffer.from(encodeSpeechWav(Float32Array.from(samples))).toString("hex"),
}));
writeFileSync(
  new URL("expected/raw_audio.json", import.meta.url),
  JSON.stringify({ cases }, null, 2) + "\n",
);
rmSync(folder, { recursive: true });

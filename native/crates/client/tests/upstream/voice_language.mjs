// Writes expected/voice_language.json: which language the web app takes a preference to mean for a
// model, and what it calls each one. Needs `. scripts/upstream-env.sh`, then
// `node voice_language.mjs`.
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const speech = execFileSync(
  "git",
  ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:packages/shared/src/speech.ts`],
  { encoding: "utf8" },
);
const taken = (start, end) => {
  const from = speech.indexOf(start);
  if (from < 0) throw new Error(`${start} is gone`);
  return speech.slice(from, speech.indexOf(end, from) + end.length) + "\n";
};

const folder = mkdtempSync(join(tmpdir(), "voice-language-"));
const file = join(folder, "speech.ts");
writeFileSync(
  file,
  taken("export const cloudSpeechLanguages", "\n};\n") + taken("export function effectiveSpeechLanguage", "\n}\n"),
);
const { cloudSpeechLanguages, effectiveSpeechLanguage } = await import(file);
rmSync(folder, { recursive: true });

const names = new Intl.DisplayNames(["en"], { type: "language" });
const cases = [];
for (const languages of [[], ["de"], ["fr", "en"], ["fr", "de"]]) {
  for (const supportsLanguageDetection of [false, true]) {
    for (const intent of ["auto", "de", "en", "ja"]) {
      const model = { languages, supportsLanguageDetection };
      cases.push({ ...model, intent, means: effectiveSpeechLanguage(model, intent) });
    }
  }
}
const cloud = cloudSpeechLanguages.languages.map((code) => [code, names.of(code)]);
writeFileSync(
  join(import.meta.dirname, "expected/voice_language.json"),
  JSON.stringify({ cloud, cases }, null, 1) + "\n",
);

// Runs upstream's device discovery (`discoverSpeech.raw.mjs` after its loader)
// under Node over the made-up binding of tests/it/binding.js, and records what
// it sends into devices.json.
//
//   . scripts/upstream-env.sh && node crates/talia-speech/tests/upstream/record-devices.mjs "$TALIA_UPSTREAM"
//
// It reaches no network and writes only to a temporary folder.
import { copyFileSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const upstream = process.argv[2];
const here = import.meta.dirname;
const read = (name) => readFileSync(`${upstream}/apps/server/src/speech/${name}`, "utf8");

const work = mkdtempSync(join(tmpdir(), "talia-devices-"));
copyFileSync(join(here, "../it/binding.js"), join(work, "index.mjs"));
copyFileSync(join(here, "device-cases.json"), join(work, "devices.json"));

let sent;
process.send = (message) => (sent = message);
const run = new Function("baseUrl", "moduleUrl", `return (async () => {${read("loadSpeech.raw.mjs")}${read("discoverSpeech.raw.mjs")}})();`);
await run(import.meta.url, pathToFileURL(join(work, "index.mjs")).href);
rmSync(work, { recursive: true, force: true });
writeFileSync(join(here, "devices.json"), `${JSON.stringify(sent, null, 1)}\n`);

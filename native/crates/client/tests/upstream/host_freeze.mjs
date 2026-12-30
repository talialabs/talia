// Writes expected/host_freeze.json: what upstream's own code says of a server that was frozen.
// Needs `. scripts/upstream-env.sh`, then `node host_freeze.mjs`.
// Its modules are imported from the checkout, where nothing is written.
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const upstream = process.env.TALIA_UPSTREAM;
const file = (path) => import(pathToFileURL(join(upstream, path)).href);

await file("packages/shared/src/testing/i18n.ts");
const { hostFreezeNotice } = await file("packages/client-runtime/src/connection/hostFreeze.ts");

const detectedAt = "2026-06-01T12:04:00.000Z";
const cases = [
  { durationMs: 5000, cpuCount: 8 },
  { durationMs: 7499, cpuCount: 8, loadAverage: 3.3 },
  { durationMs: 7500, cpuCount: 8, loadAverage: 8 },
  { durationMs: 13000, cpuCount: 8, loadAverage: 8.4 },
  { durationMs: 65000, cpuCount: 4, loadAverage: 21.5 },
  { durationMs: 6000, cpuCount: 1, loadAverage: 2.5 },
].map((stall) => ({ detectedAt, ...stall }));

const said = cases.map((stall) => ({ stall, ...hostFreezeNotice("Workshop", stall) }));
const folder = join(import.meta.dirname, "expected");
mkdirSync(folder, { recursive: true });
writeFileSync(join(folder, "host_freeze.json"), `${JSON.stringify(said, null, 2)}\n`);

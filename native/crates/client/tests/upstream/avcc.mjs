// Writes expected/avcc.json: how the web app's `AvccDemuxer` cuts a made-up `stream.avcc` into
// parts. An `end` part is given as its reason, as the app reads it. Needs
// `. scripts/upstream-env.sh`, then `node avcc.mjs`.
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const source = execFileSync(
  "git",
  ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:packages/client-runtime/src/device/stream.ts`],
  { encoding: "utf8", maxBuffer: 1 << 26 },
);
const pick = (pattern) => {
  const found = source.match(pattern);
  if (!found) throw new Error(`upstream has no ${pattern}`);
  return found[0].replace(/^export /, "");
};

const program = [
  pick(/^const AVCC_TAGS[\s\S]*?\n};\n/m),
  pick(/^export class AvccDemuxer[\s\S]*?\n}\n/m),
  `
const part = (tag, payload) => {
  const length = payload.length + 1;
  return [length >>> 24, (length >>> 16) & 255, (length >>> 8) & 255, length & 255, tag, ...payload];
};
const text = (words) => [...new TextEncoder().encode(words)];
const stream = [
  ...part(1, [1, 66, 0, 30]),
  ...part(4, [255, 216, 1]),
  ...part(2, [0, 0, 0, 1, 101]),
  ...part(9, [5, 5]),
  0, 0, 0, 0,
  ...part(3, Array.from({ length: 300 }, (_, at) => at % 251)),
  ...part(3, []),
  ...part(7, text('{"reason":"the lease ran out"}')),
  0, 0, 0, 9, 3,
];
const chunks = new AvccDemuxer().push(new Uint8Array(stream)).map(({ type, payload }) => ({
  type,
  payload: type === "end" ? text(JSON.parse(new TextDecoder().decode(payload)).reason) : [...payload],
}));
process.stdout.write(JSON.stringify({ stream, chunks }) + "\\n");
`,
].join("\n");

const folder = mkdtempSync(join(tmpdir(), "talia-avcc-"));
try {
  writeFileSync(join(folder, "run.ts"), program);
  const out = execFileSync("node", [join(folder, "run.ts")], {
    encoding: "utf8",
  });
  writeFileSync(new URL("expected/avcc.json", import.meta.url), out);
} finally {
  rmSync(folder, { recursive: true });
}

// The end of a long name or path that the web app keeps in sight, for `src/middle.rs`.
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { source } from "./web.mjs";

const VALUES = [
  "", "a", "/", "~", "~/", "~/a", "~/beacon", "/srv/beacon", "~/work/beacon", "~/work/beacon/",
  "~/restart/run/looks-a1/harbour-map", "~/restart/run/looks-a1/lighthouse", "~/restart/run/looks-a1/keeper-log",
  "~/restart/run/.s/shared", "~/code/a", "/a-very-long-folder-of-its-own", "~/code/sixteen-letters1",
  "~/code/seventeen-letters", "~/code/a-rather-long-repository-name", "~/code/arepositorywithoutanywords",
  "~/code/arepositorywithoutanywords-ab", "~/code/arepositorywithoutany-word", "~/code/longname-withalongsecond",
  "~/code/longnam-withalongsecondone", "feature/keeper-second-machine", "fix/lamp", "abcdefghijklmn", "abcdefghijklmno",
  "abcd-fghijklmnop", "ab-defghijklmnop", "a.b.c.d.e.f.g.h.i.j", "C:\\work\\beacon\\harbour", "~/Leuchttürme/hafen-süd",
  "~/work/灯台の地図と潮の表の古い写し", "/data/checkouts/one/two/three/four/five",
];

const code = source("apps/web/src/components/ui/middle-truncate.tsx");
const rules = code.slice(code.indexOf("const DEFAULT_TAIL"));
if (!rules.includes("export function splitForMiddleTruncate")) throw new Error("the rules have moved");
const dir = mkdtempSync(join(tmpdir(), "middle-"));
try {
  writeFileSync(join(dir, "middle.ts"), rules);
  const web = await import(pathToFileURL(join(dir, "middle.ts")).href);
  const lines = VALUES.map((value) => `  ${JSON.stringify({ value, tail: web.splitForMiddleTruncate(value)?.tail ?? null })}`);
  writeFileSync(new URL("expected/middle.json", import.meta.url), `[\n${lines.join(",\n")}\n]\n`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}

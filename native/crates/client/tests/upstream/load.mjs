// Writes expected/load.json: what the web app makes of a machine's disks and sizes, from its own
// code, for made-up snapshots. Needs `. scripts/upstream-env.sh`, then `node load.mjs`.
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const read = (path) => readFileSync(join(process.env.TALIA_UPSTREAM, path), "utf8");
const body = (source) => source.replaceAll(/^import .*\n/gm, "");

// The locale is the only thing the formats take from the app.
const locale = `const getFormattingLocale = () => "en-US";\n`;

const GB = 1024 ** 3;
const disk = (mount, free, total, more = {}) => ({
  mount,
  freeBytes: free * GB,
  totalBytes: total * GB,
  ...more,
});
const SIZES = [
  0, 1, 512, 1023, 1024, 1152, 1_311_744, 1536, 10_239, 10_240, 102_400, 1_048_063, 1_048_575, 1_048_576,
  16.8 * GB, 62.8 * GB, 99.96 * GB, 100 * GB, 1023.6 * GB, 1024 * GB, 3000 * 1024 * GB,
].map(Math.floor);
const CASES = [
  ["nothing told", {}],
  ["the server's volume only", { diskFreeBytes: 40 * GB, diskTotalBytes: 100 * GB }],
  [
    "the server's volume and two disks",
    {
      diskFreeBytes: 40 * GB,
      diskTotalBytes: 100 * GB,
      disks: [disk("/", 40, 100, { isT3Storage: true }), disk("/work", 900, 1000, { label: "Work" })],
    },
  ],
  ["disks without the server's", { diskFreeBytes: null, diskTotalBytes: null, disks: [disk("/", 1, 3), disk("/b", 2, 3)] }],
  ["an empty disk", { disks: [disk("/none", 0, 0)] }],
  ["more free than there is", { diskFreeBytes: 200 * GB, diskTotalBytes: 100 * GB, disks: [disk("/", 5, 4)] }],
  [
    "Windows drives",
    { disks: [disk("c:\\", 10, 20, { label: "Windows" }), disk("D:", 5, 50)] },
  ],
  [
    "a drive that may hold the other",
    { disks: [disk("/", 10, 100), disk("/mnt/c", 30, 200, { isWslDrive: true })] },
  ],
  ["only mounted drives", { disks: [disk("/mnt/c", 30, 200, { isWslDrive: true })] }],
];

const dir = mkdtempSync(join(tmpdir(), "load-"));
try {
  writeFileSync(join(dir, "storage.ts"), body(read("packages/client-runtime/src/hostStorage.ts")));
  writeFileSync(join(dir, "bytes.ts"), locale + body(read("apps/web/src/lib/formatBytes.ts")));
  const { summarizeHostStorage } = await import(join(dir, "storage.ts"));
  const { formatBytes } = await import(join(dir, "bytes.ts"));
  const expected = {
    bytes: SIZES.map((size) => [size, formatBytes(size)]),
    storage: CASES.map(([name, snapshot]) => ({
      name,
      snapshot,
      summary: summarizeHostStorage(snapshot),
    })),
  };
  mkdirSync(new URL("expected", import.meta.url), { recursive: true });
  writeFileSync(new URL("expected/load.json", import.meta.url), `${JSON.stringify(expected, null, 1)}\n`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}

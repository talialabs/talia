// Writes expected/usage-sources.json: the ids the web app's own `sourceIdFromUrl` gives made-up
// addresses. Needs `. scripts/upstream-env.sh`, then `node usage-sources.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const source = execFileSync(
  "git",
  [
    "-C",
    process.env.TALIA_UPSTREAM,
    "show",
    `${WEB}:apps/web/src/components/settings/AddUsageLimitSourceDialog.logic.ts`,
  ],
  { encoding: "utf8" },
).replace(/^import .*$/m, "const UsageLimitSourceId = { make: (id: string) => id };");

const dir = mkdtempSync(join(tmpdir(), "usage-sources-"));
writeFileSync(join(dir, "logic.ts"), source);
const { sourceIdFromUrl } = await import(join(dir, "logic.ts"));
rmSync(dir, { recursive: true });

const URLS = [
  "https://hub.example.ts.net:8318",
  "https://HUB.Example.com/v0/management",
  "http://hub.example:80",
  "https://hub.example:443/x",
  "http://[::1]:8318",
  "http://127.0.0.1:9000/quota",
  "hub.example:8318",
  "localhost:8318",
  "just some words!",
  "___",
  "https://bücher.example",
  "file:///tmp/quota",
];
const saved = (entries) => ({ usageLimitSources: Object.fromEntries(entries) });
const SETTINGS = [
  saved([]),
  saved([["cliproxy-hub.example.ts.net-8318", { kind: "cliproxy", url: "https://other.example" }]]),
  saved([
    ["mine", { kind: "cliproxy", url: "https://hub.example.ts.net:8318" }],
    ["http-hub.example.ts.net-8318", { kind: "http", url: "https://other.example" }],
    ["http-hub.example.ts.net-8318-2", { kind: "http", url: "https://more.example" }],
  ]),
];
const cases = [];
for (const settings of SETTINGS)
  for (const url of URLS)
    for (const kind of ["cliproxy", "http"])
      cases.push({
        settings,
        url,
        kind,
        id: sourceIdFromUrl(url, settings.usageLimitSources, kind),
      });

mkdirSync(new URL("expected", import.meta.url), { recursive: true });
writeFileSync(new URL("expected/usage-sources.json", import.meta.url), `${JSON.stringify(cases)}\n`);
console.log(`${cases.length} cases`);

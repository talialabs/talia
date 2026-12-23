// Writes expected/handoff_request.json: what the web app's own code says about a request to move a
// thread: what the card reads, and which machine it starts on.
// Needs `. scripts/upstream-env.sh`, then `node handoff_request.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const git = (...args) => execFileSync("git", ["-C", upstream, ...args], { maxBuffer: 1 << 28 });
const source = git("show", `${WEB}:packages/client-runtime/src/handoffRequest.ts`).toString("utf8");

const ITEMS = [];
for (const handoffStatus of ["pending", "accepted", "declined", "cancelled"])
  for (const acceptedLabel of [undefined, "Studio"])
    for (const visibility of ["local", "inherited"])
      ITEMS.push({ item: { handoffStatus, acceptedLabel }, visibility });

const OPTIONS = [
  { environmentId: "a", reason: null },
  { environmentId: "b", reason: "It is offline." },
  { environmentId: "c", reason: "No project here.", projectSelectionRequired: true },
];
const WANTED = ["a", "b", "c", "d", null, undefined];

const dir = mkdtempSync(join(tmpdir(), "handoff-"));
try {
  const start = source.indexOf("export function handoffRequestDisplay");
  const code = [
    'const msg = (words, ...values) => typeof words === "string" ? words',
    '  : words.reduce((out, part, at) => out + Object.values(values[at - 1]).join("") + part);',
    "const mSource = (words) => words;",
    source.slice(start),
  ].join("\n");
  writeFileSync(join(dir, "handoff.ts"), code);
  const { handoffRequestDisplay, handoffRequestTarget } = await import(join(dir, "handoff.ts"));
  mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
  writeFileSync(new URL("expected/handoff_request.json", import.meta.url), `${JSON.stringify({
    cards: ITEMS.map(({ item, visibility }) => ({
      item, local: visibility === "local", shown: handoffRequestDisplay(item, visibility),
    })),
    options: OPTIONS,
    targets: WANTED.map((wanted) => [
      wanted ?? null, handoffRequestTarget(OPTIONS, wanted)?.environmentId ?? null,
    ]),
  }, null, 1)}\n`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}

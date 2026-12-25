// Writes expected/handoff_request.json: what the web app's own code says about a request to move a
// thread: what the card reads, which machine it starts on, and which projects there it can go into
// (also from the thread's menu).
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

const hook = git("show", `${WEB}:apps/web/src/components/chat/useHandoffProject.tsx`).toString("utf8");
const project = (id, canonicalKey, environmentId = "c") => ({
  id, environmentId, title: id, workspaceRoot: `/work/${id}`,
  repositoryIdentity: canonicalKey === undefined ? null : { canonicalKey },
});
const choice = (id) => ({ id, title: id, workspaceRoot: `/work/${id}` });
const THERE = [
  project("tides", "harbour/tides"), project("notes"), project("charts", "harbour/charts"),
  project("chart-copy", "harbour/charts"), project("elsewhere", "harbour/tides", "a"),
];
const GOING = [];
for (const key of [undefined, "harbour/tides", "harbour/charts", "harbour/new"])
  for (const projectChoices of [undefined, [choice("notes"), choice("unknown")]])
    for (const picked of [undefined, "notes", "unknown", "elsewhere"])
      for (const known of [true, false]) GOING.push({ key, projectChoices, picked, known });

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
  const body = hook.slice(hook.indexOf("  const synced ="), hook.indexOf("  const clone ="));
  writeFileSync(join(dir, "project.ts"), [
    "export function going({ key: canonicalKey, projectChoices, picked: projectId, projects }) {",
    '  const [needsProject, targetId] = [true, "c"];',
    "  const source = { repositoryIdentity: canonicalKey && { canonicalKey } };",
    "  const picked = projectId && { environmentId: targetId, projectId };",
    body,
    "  return { offered: candidates.map((one) => one.id), project: project?.id ?? null };",
    "}",
  ].join("\n"));
  const { going } = await import(join(dir, "project.ts"));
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
    there: THERE.filter((one) => one.environmentId === "c"),
    // A line each. `known`: this app is connected to the machine.
    projects: GOING.map((one) =>
      JSON.stringify({ ...one, shown: going({ ...one, projects: one.known ? THERE : [] }) })),
  }, null, 1)}\n`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}

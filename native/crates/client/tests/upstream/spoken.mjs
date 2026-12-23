// Writes expected/spoken.json: what the web app says to a screen reader of made-up threads as they
// change, the open one and the others, and the window's title, run from its own code.
// Needs `. scripts/upstream-env.sh`, then `node spoken.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], { encoding: "utf8" });

const pick = (source, names) =>
  names
    .map((name) => {
      const found =
        source.match(new RegExp(`^(?:export )?function ${name}\\b[\\s\\S]*?\\n}\\n`, "m")) ??
        source.match(new RegExp(`^(?:export )?const ${name}\\b[\\s\\S]*?;\\n(?=\\n|$)`, "m"));
      if (!found) throw new Error(`upstream has no ${name}`);
      return found[0].replace(/^export /, "");
    })
    .join("\n");

const announce = read("packages/client-runtime/src/state/threadActivityAnnouncement.ts");
const background = read("apps/web/src/components/backgroundThreadAnnouncement.ts");
const branding = read("apps/web/src/branding.logic.ts");

// The translations' two functions, as they are with English.
const program = `
function msg(strings: any, ...values: any[]): string {
  if (typeof strings === "string") return strings;
  return strings.reduce((all: string, part: string, i: number) =>
    all + part + (i < values.length ? Object.values(values[i])[0] : ""), "");
}
const mSource = (text: string) => text;
type M = any; type MessageResolver = any; type RunId = string;
type OrchestrationV2RunStatus = string;
${pick(announce, ["THREAD_STATUS_TEXT", "ACTIVE_RUN_STATUSES", "STARTING_RUN_STATUSES", "runOutcomeText", "nextThreadAnnouncement"])}
${pick(background, ["nextBackgroundThreadAnnouncement"])}
${pick(branding, ["resolveWindowTitle"])}
export { nextThreadAnnouncement, nextBackgroundThreadAnnouncement, resolveWindowTitle };
`;

const dir = mkdtempSync(join(tmpdir(), "spoken-"));
try {
  writeFileSync(join(dir, "upstream.ts"), program);
  const { nextThreadAnnouncement, nextBackgroundThreadAnnouncement, resolveWindowTitle } = await import(
    join(dir, "upstream.ts")
  );

  let seed = 7;
  const random = () => (seed = (seed * 48271) % 2147483647) / 2147483647;
  const one = (...of) => of[Math.floor(random() * of.length)];
  const statuses = ["queued", "preparing", "starting", "running", "waiting", "completed", "failed", "interrupted", "cancelled", "rolled_back", null];
  const runs = ["r1", "r2", "r3", null];

  const open = Array.from({ length: 60 }, () => {
    let memory = null;
    return Array.from({ length: 2 + Math.floor(random() * 10) }, () => {
      const turn = {
        status: one("working", "approval", "input", "idle", "idle"),
        requestId: one("q1", "q2", null),
        runId: one(...runs),
        runStatus: one(...statuses),
      };
      const next = nextThreadAnnouncement(memory, turn);
      memory = next.memory;
      return { turn, said: next.announcement };
    });
  });

  const others = Array.from({ length: 60 }, () => {
    let memory = new Map();
    return Array.from({ length: 2 + Math.floor(random() * 8) }, () => {
      const threads = ["a", "b", "c"].filter(() => random() < 0.8).map((key) => ({
        key,
        title: `thread ${key}`,
        request: one("approval", "input", null, null),
        requestId: one("q1", "q2", null),
        runId: one(...runs),
        runStatus: one(...statuses),
        activeRunId: one(null, null, "r1", "r2"),
        snoozed: random() < 0.1,
      }));
      const openKey = one("a", "b", null);
      const next = nextBackgroundThreadAnnouncement(memory, threads, openKey);
      memory = next.memory;
      return { threads, open: openKey, said: next.announcement };
    });
  });

  const titles = [];
  for (const thread of [null, "", "  ", "Fix the lamp", " Fix "]) {
    for (const project of [null, "", " ", "lighthouse"]) {
      const title = resolveWindowTitle({ appDisplayName: "talia", projectTitle: project, threadTitle: thread, desktop: true });
      titles.push({ project, thread, title });
    }
  }

  const expected = join(import.meta.dirname, "expected");
  mkdirSync(expected, { recursive: true });
  writeFileSync(join(expected, "spoken.json"), `${JSON.stringify({ open, others, titles })}\n`);
  const said = [...open.flat(), ...others.flat()].map((step) => step.said).filter(Boolean);
  console.log(open.length, "open,", others.length, "others,", said.length, "said");
} finally {
  rmSync(dir, { recursive: true, force: true });
}

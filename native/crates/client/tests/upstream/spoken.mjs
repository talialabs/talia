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
const detail = read("apps/web/src/components/chat/turnDetailAnnouncement.ts");
const turns = read("apps/web/src/components/chat/MessagesTimeline.turns.ts");
const logic = read("apps/web/src/components/chat/MessagesTimeline.logic.ts");
const announcer = read("apps/web/src/components/chat/ThreadActivityAnnouncer.tsx");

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
// A step's words are what its row says, which is this app's own: the entry gives them.
const stepLabel = (work: any) => (work.itemType === "reasoning" ? "Thinking" : work.label);
// Markdown is turned into words elsewhere; the messages here have none.
const markdownPlainText = (text: string) => text.replace(/\\s+/g, " ").trim();
type TimelineEntry = any; type WorkLogEntry = any; type TurnMessage = any; type TurnDetail = any;
type TurnDetailMemory = any; type TurnDetailSnapshot = any;
${pick(turns, ["timelineEntryIsSteer", "timelineEntryStartsResponse"])}
${pick(logic, ["timelineEntryRunId"])}
${pick(detail, ["NO_TURN_DETAIL", "MESSAGE_MAX_LENGTH", "cutText", "completedBeforeSuperseded", "turnDetail", "MESSAGE_AUTHOR", "nextTurnDetailAnnouncement"])}
${pick(announcer, ["ACTIVITY_GAP_MS", "holdAfter", "asOneAnnouncement"])}
export { nextThreadAnnouncement, nextBackgroundThreadAnnouncement, resolveWindowTitle };
export { turnDetail, nextTurnDetailAnnouncement, holdAfter, asOneAnnouncement };
`;

const dir = mkdtempSync(join(tmpdir(), "spoken-"));
try {
  writeFileSync(join(dir, "upstream.ts"), program);
  const {
    nextThreadAnnouncement,
    nextBackgroundThreadAnnouncement,
    resolveWindowTitle,
    turnDetail,
    nextTurnDetailAnnouncement,
    holdAfter,
    asOneAnnouncement,
  } = await import(join(dir, "upstream.ts"));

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
      for (const screenReader of [undefined, { threadStatus: null }, { threadStatus: "Needs approval" }]) {
        const title = resolveWindowTitle({
          appDisplayName: "talia",
          projectTitle: project,
          threadTitle: thread,
          screenReader,
          desktop: true,
        });
        titles.push({ project, thread, screenReader, title });
      }
    }
  }

  // A thread that grows: prompts, steps, answers that stream, a word in between, history loaded
  // above, and the reader's level changed under way.
  const details = Array.from({ length: 40 }, () => {
    let number = 0;
    let older = 0;
    let run = 1;
    const id = () => `i${++number}`;
    const items = [{ id: id(), kind: "user", run: "r1" }];
    let level = one("messages", "everything", "everything");
    let previous = null;
    return Array.from({ length: 4 + Math.floor(random() * 14) }, () => {
      for (let change = 0; change < 1 + Math.floor(random() * 3); change++) {
        const last = items[items.length - 1];
        const streaming = items.filter((item) => item.streaming);
        const what = one("step", "step", "answer", "answer", "grow", "grow", "done", "prompt", "steer", "wake", "older", "compact", "note", "think");
        if (streaming.length > 0 && (what === "grow" || what === "done")) {
          const item = one(...streaming);
          if (what === "grow") item.text += ` more ${++number}`;
          else item.streaming = false;
          continue;
        }
        // The agent stops writing before it does anything else.
        if (["step", "answer", "think", "compact", "prompt", "wake"].includes(what)) {
          for (const item of streaming) item.streaming = false;
        }
        if (what === "step") items.push({ id: id(), kind: "work", run: `r${run}`, label: `step ${number}` });
        if (what === "think") items.push({ id: id(), kind: "think", run: `r${run}` });
        if (what === "answer")
          items.push({ id: id(), kind: "message", run: `r${run}`, text: one("Looking.", "I found it", `answer ${number}`), streaming: random() < 0.6 });
        if (what === "prompt") items.push({ id: id(), kind: "user", run: `r${++run}` });
        if (what === "steer" && last.run === `r${run}`) items.push({ id: id(), kind: "steer", run: `r${run}` });
        if (what === "wake") items.push({ id: id(), kind: "wake", run: `r${++run}` });
        if (what === "compact")
          items.push({ id: id(), kind: "compact", run: `r${run}`, label: "Compacting context", running: random() < 0.5 });
        if (what === "note") items.push({ id: id(), kind: "note", run: `r${run}` });
        if (what === "older" && older < 2) {
          older++;
          items.unshift({ id: `o${older}a`, kind: "user", run: `o${older}` }, { id: `o${older}b`, kind: "message", run: `o${older}`, text: `old ${older}`, streaming: false }, { id: `o${older}c`, kind: "work", run: `o${older}`, label: `old step ${older}` });
        }
      }
      if (random() < 0.08) level = one("status", "messages", "everything");
      const status = one("working", "working", "working", "approval", "input", "idle");
      const entries = items.map((item) => {
        if (item.kind === "user" || item.kind === "steer")
          return { id: item.id, kind: "message", message: { id: item.id, role: "user", runId: item.run, ...(item.kind === "steer" && { inputIntent: "steer" }) } };
        if (item.kind === "message")
          return { id: item.id, kind: "message", message: { id: item.id, role: "assistant", runId: item.run, text: item.text, streaming: item.streaming } };
        if (item.kind === "note") return { id: item.id, kind: "event" };
        const entry = {
          runId: item.run,
          tone: item.kind === "compact" ? "info" : "tool",
          itemType: item.kind === "think" ? "reasoning" : item.kind === "wake" ? "notification" : "command_execution",
          label: item.label,
          ...(item.kind === "compact" && { sourceActivityKind: "context-compaction", toolLifecycleStatus: item.running ? "inProgress" : "completed" }),
        };
        return { id: item.id, kind: "work", entry };
      });
      const keep = previous?.level === level ? previous.memory : null;
      const seen = level === "status" ? { activity: null, messages: [], tailId: null } : turnDetail(entries, undefined, keep?.tailId ?? null);
      const next = nextTurnDetailAnnouncement(keep, { ...seen, level, status });
      previous = { level, memory: next.memory };
      return { items: structuredClone(items), level, status, messages: next.messages, activity: next.activity };
    });
  });

  const texts = ["Done.", "Looking", "x".repeat(100), "y".repeat(400), "z".repeat(5000)];
  const holds = texts.map((text) => ({ text, hold: holdAfter(text) }));
  const joined = [["a", "b."], ["Working?", "Done", "Needs approval"], ["one:", "two…", "three"]].map((parts) => ({ parts, one: asOneAnnouncement(parts) }));
  const cuts = ["a".repeat(2001), "é".repeat(2003), "b".repeat(1999) + "👩‍👩‍👧 end"].map((text) => {
    const next = { messages: [{ id: "m", text, finished: true, fresh: true }], activity: null, tailId: "m", level: "messages", status: "working" };
    const previous = { activity: null, messages: new Map(), tailId: null };
    return { text, said: nextTurnDetailAnnouncement(previous, next).messages };
  });

  const expected = join(import.meta.dirname, "expected");
  mkdirSync(expected, { recursive: true });
  writeFileSync(join(expected, "spoken.json"), `${JSON.stringify({ open, others, titles, details, holds, joined, cuts })}\n`);
  const said = [...open.flat(), ...others.flat()].map((step) => step.said).filter(Boolean);
  const read = details.flat().flatMap((step) => step.messages).length;
  const steps = details.flat().filter((step) => step.activity).length;
  console.log(open.length, "open,", others.length, "others,", said.length, "said,", read, "messages and", steps, "steps read");
} finally {
  rmSync(dir, { recursive: true, force: true });
}

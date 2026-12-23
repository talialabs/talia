// Runs upstream's McpProviderSessions on seeded runs of what the MCP endpoint
// and an adapter do, and prints each step with what it answered. Regenerate with
// record.sh in this directory.
import * as Effect from "effect/Effect";

import * as Sessions from "../../packages/provider-core/src/server/McpProviderSessions.ts";

// A fixed sequence of numbers, so that the runs are the same on every machine.
let seed = 11;
const next = (below) => {
  seed = (Math.imul(seed, 1103515245) + 12345) >>> 0;
  return (seed >>> 16) % below;
};
const pick = (values) => values[next(values.length)];

const long = `<table>${"<tr><td>row</td></tr>".repeat(600)}</table>`;
const other = `<ul>${"<li>é 𝄞</li>".repeat(1200)}</ul>`;
const cut = "[Earlier output truncated]\n\n";
const HTML = ["<p>a</p>", "<p>b</p>", long, other];
const REPORTED_HTML = [
  ...HTML,
  cut + long.slice(-120),
  cut + other.slice(-7000),
  cut + other.slice(-9001),
  cut + long,
  cut,
  cut + "nowhere",
];
const THREADS = ["thread-1", "thread-2"];
const SESSIONS = ["one", "two"];
const TOOLS = ["send_to_user", "t3_thread_start"];
const INPUTS = [{ message: "a" }, { message: "b" }, { b: 1, a: [2, { z: 1, y: 2 }] }, { a: [2, { y: 2, z: 1 }], b: 1 }, {}];
const OUTPUTS = [{ sentMessage: "a" }, { sentMessage: "a" }, { sentMessage: "b" }, { isError: true }, { threadId: "t", isError: true }];
const TITLES = ["Revenue", "Costs", undefined];
const HEIGHTS = [240, 300.5, undefined];
const PATHS = ["/w/one.html", "/w/two.html"];

const some = (object) => Object.fromEntries(Object.entries(object).filter(([, value]) => value !== undefined));

const run = (length) =>
  Effect.gen(function* () {
    const sessions = yield* Sessions.McpProviderSessions;
    const current = new Map();
    const epochs = [];
    const steps = [];
    let pages = 0;
    for (let index = 0; index < length; index += 1) {
      const thread = pick(THREADS);
      const op = pick([
        "set",
        "clear",
        "record",
        "record",
        "record",
        "record",
        "take",
        "take",
        "take",
        "take",
        "turnOver",
        "page",
        "page",
        "page",
        "takePage",
        "takePage",
        "takePage",
        "takePage",
      ]);
      if (op === "set" || (op === "clear" && !current.has(thread))) {
        const session = pick(SESSIONS);
        current.set(thread, session);
        yield* sessions.set({ threadId: thread, providerSessionId: session, providerInstanceId: "agy" });
        steps.push({ op: "set", thread, session });
      } else if (op === "clear") {
        steps.push({ op, thread, session: current.get(thread) });
        current.delete(thread);
        yield* sessions.clear(thread);
      } else if (op === "record") {
        const session = next(5) === 0 ? pick(SESSIONS) : (current.get(thread) ?? pick(SESSIONS));
        const now = yield* sessions.toolResultEpoch(thread);
        const epoch = next(6) === 0 && epochs.length > 0 ? pick(epochs) : now;
        epochs.push(now);
        const tool = pick(TOOLS);
        const input = pick(INPUTS);
        const output = pick(OUTPUTS);
        yield* sessions.recordToolResult(thread, tool, input, output, { providerSessionId: session, epoch });
        steps.push({ op, thread, session, epoch, tool, input, output });
      } else if (op === "take") {
        const tool = pick(TOOLS);
        const input = pick(INPUTS);
        const reported = next(2) === 0 ? pick(OUTPUTS) : undefined;
        const answer = yield* sessions.takeToolResult(thread, tool, input, reported);
        const epoch = yield* sessions.toolResultEpoch(thread);
        steps.push({ op, thread, tool, input, reported: reported ?? null, answer: answer ?? null, epoch });
      } else if (op === "turnOver") {
        yield* sessions.clearToolResults(thread);
        steps.push({ op, thread });
      } else if (op === "page") {
        const path = next(4) === 0 ? pick(PATHS) : undefined;
        const input = some({ html: path === undefined ? pick(HTML) : undefined, path, title: pick(TITLES), height: pick(HEIGHTS) });
        pages += 1;
        const reference = { attachmentId: `page-${pages}`, title: "shown", height: 240 };
        // What the file held is not what finds a page named by its path.
        yield* sessions.recordHtmlRender(thread, { ...input, html: input.html ?? "<p>file</p>" }, reference);
        steps.push({ op, thread, input, reference });
      } else {
        const path = next(4) === 0 ? pick(PATHS) : undefined;
        const html = path === undefined || next(8) === 0 ? pick(REPORTED_HTML) : undefined;
        const height = pick(HEIGHTS);
        const input = some({
          html,
          path,
          title: pick(TITLES),
          height: next(3) === 0 && height !== undefined ? ` ${height} ` : height,
        });
        const reported = next(6) === 0 ? { attachmentId: `page-${1 + next(Math.max(pages, 1))}` } : undefined;
        const answer = yield* sessions.takeHtmlRender(thread, input, reported);
        steps.push({ op, thread, input, reported: reported ?? null, answer: answer ?? null });
      }
    }
    return steps;
  });

const runs = [];
for (let index = 0; index < 16; index += 1) {
  runs.push(await Effect.runPromise(run(120).pipe(Effect.provide(Sessions.layer))));
}
// The long texts are named, not repeated.
const named = JSON.stringify(runs, (_key, value) => {
  if (typeof value !== "string" || value.length < 200) return value;
  const index = REPORTED_HTML.indexOf(value);
  return index === -1 ? value : `\0html:${index}`;
});
process.stdout.write(`${JSON.stringify({ html: REPORTED_HTML, runs: JSON.parse(named) })}\n`);

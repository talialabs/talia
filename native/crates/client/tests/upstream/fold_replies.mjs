// Writes expected/fold_replies.json: which replies of a finished turn stay beside its line, and in
// what order the rows stand, as the `refurnish` fork of the web app shows made-up threads
// (`deriveMessagesTimelineRows`, with `selectRetainedTurnFoldAssistantIds` of `turnFoldReplies.ts`).
// `node fold_replies.mjs`; what it needs is said in refurnish.mjs.
import { existsSync, mkdirSync, readdirSync, symlinkSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";
import { BUILT, unpack, withPackages } from "./refurnish.mjs";

const esbuildAt = readdirSync(join(BUILT, "node_modules/.pnpm")).find((name) => name.startsWith("esbuild@"));
const esbuild = createRequire(import.meta.url)(join(BUILT, "node_modules/.pnpm", esbuildAt, "node_modules/esbuild"));

const at = (seconds) => new Date(Date.UTC(2026, 11, 21, 9, 0, 0) + seconds * 1000).toISOString();

// --- the made-up threads: one turn each, an item every three seconds -----------------------------

const item = (type, rest) => ({ type, ...rest });
const user = (inputIntent) =>
  item("user_message", {
    text: "Please look at the garden plan.",
    inputIntent,
    createdBy: "user",
    creationSource: "web",
    attachments: [],
  });
const ask = user("turn_start");
const steer = user("steer");
const said = (text, rest = {}) => item("assistant_message", { text, streaming: false, ...rest });
const aside = said("The gate is open now.", { delivery: "async" });
const thought = item("reasoning", { text: "Which bed first?", streaming: false });
const command = item("command_execution", { input: "ls beds", output: "north south", exitCode: 0 });
const tool = (toolName) => item("dynamic_tool", { toolName, input: {}, output: "ok" });
const approval = item("approval_request", { requestKind: "command", prompt: "dig", nativeItemRef: null });
const question = { id: "q", header: "Bed", question: "Which bed?", options: [], multiSelect: false };
const answered = item("user_input_request", {
  questions: [question],
  questionAnswer: { requestId: "asked", answers: { q: "The north one" }, attachmentsByQuestionId: {} },
});
const unanswered = item("user_input_request", { questions: [question] });

const LONG =
  "The north bed gets the tomatoes and the south bed gets the beans, because the north bed keeps " +
  "its warmth longer into the evening and the beans do not mind the shade of the old wall.";
const NARRATION =
  "Let me check the beds behind the old wall once more, because the plan does not say how wide the " +
  "path between them is and the barrow has to fit through it";
const long = (count) => `${LONG} ${"x".repeat(count)}`.slice(0, count);
const DONE = said("Both beds are done.");

const CASES = {
  "a short reply, work, a message sent in": [said("Part one."), command, steer, command, said("Part two.")],
  "a short reply right before a message sent in": [command, said("Part one."), steer, command, said("Part two.")],
  "a long reply right before it": [command, said(LONG), steer, command, said("Part two.")],
  "a long reply, work, a message sent in": [said(LONG), command, steer, command, said("Part two.")],
  "a long reply and a thought before it": [command, said(LONG), thought, steer, command, said("Part two.")],
  "a long reply and an async one before it": [command, said(LONG), aside, steer, command, said("Part two.")],
  "a long commentary before it": [command, said(LONG, { phase: "commentary" }), steer, command, said("Part two.")],
  "a short final answer before it": [command, said("Part one.", { phase: "final_answer" }), steer, command, said("Part two.")],
  "a long narration before it": [command, said(NARRATION), steer, command, said("Part two.")],
  "a narration of two paragraphs before it": [command, said(`${NARRATION}.\n\nThen the wall.`), steer, command, said("Part two.")],
  "a very long narration before it": [command, said(`${NARRATION}. ${long(200)}`), steer, command, said("Part two.")],
  "119 characters before it": [command, said(long(119)), steer, command, said("Part two.")],
  "120 characters before it": [command, said(`  ${long(120)}\n`), steer, command, said("Part two.")],
  "signs of two units before it": [command, said("🌱".repeat(60)), steer, command, said("Part two.")],
  "a short reply and an approval before it": [command, said("Part one."), approval, steer, command, said("Part two.")],
  "a short reply and an open question before it": [command, said("Part one."), unanswered, steer, command, said("Part two.")],
  "a short reply and a secret asked for before it": [command, said("Part one."), tool("mcp__t3-code__request_secret"), steer, command, said("Part two.")],
  "a commentary and an approval before it": [command, said("Part one.", { phase: "commentary" }), approval, steer, command, said("Part two.")],
  "two messages one after the other": [command, said(LONG), steer, steer, command, said("Part two.")],
  "two messages with work between": [command, said("Part one."), steer, command, said("Part two."), steer, command, said("Part three.")],
  "two messages, the reply to the first is long": [command, said("Part one."), steer, command, said(LONG), steer, command, said("Part three.")],
  "a message sent in before any work": [steer, command, said("Part one."), command, said("Part two.")],
  "a message sent in after the answer": [command, said(LONG), steer, command],
  "no work, a message sent in": [said("Part one."), steer, said("Part two.")],
  "no work, a long reply, a message sent in": [said(LONG), steer, said("Part two.")],
  "an async reply in the middle": [command, aside, command, said("Part two.")],
  "a reply before an answered question": [command, said("Which bed do you mean?"), answered, command, said(LONG)],
  "a reply, its question's tool, the answer": [command, said("Which bed do you mean?"), tool("AskUserQuestion"), answered, command, said(LONG)],
  "a reply, work, an answered question": [said("Which bed do you mean?"), command, answered, command, said(LONG)],
  "a commentary before an answered question": [command, said("Which bed?", { phase: "commentary" }), answered, command, said(LONG)],
  "a longer answer before a sign-off": [command, said(LONG), DONE],
  "a longer answer, a thought and a sign-off": [command, said(LONG), thought, DONE],
  "a longer answer and what tidies up": [command, said(LONG), tool("mcp__t3-code__watch_pull_request"), tool("TaskStop"), DONE],
  "a longer answer and too much tidying up": [
    command,
    said(LONG),
    ...["watch_pull_request", "link_issue", "TaskStop", "preview_close", "device_close"].map(tool),
    DONE,
  ],
  "a longer answer, work and a sign-off": [command, said(LONG), command, DONE],
  "a very long answer, work and a sign-off": [command, said(long(600)), command, DONE],
  "a longer answer, a short word and a sign-off": [command, said(LONG), said("One moment."), DONE],
  "a longer answer whose phase is told": [command, said(LONG, { phase: "commentary" }), DONE],
  "a longer narration before a sign-off": [command, said(NARRATION), DONE],
  "an answer hardly longer than the last": [command, said(LONG), said(long(140))],
  "a last reply with a list": [command, said(LONG), said("- the north bed\n- the south bed")],
  "a long reply and an empty one before it": [command, said(LONG), said(" \n"), steer, command, said("Part two.")],
  "a longer answer, an empty one and a sign-off": [command, said(LONG), said(""), DONE],
  "a last reply with a table": [command, said(LONG), said("| bed | plant |\n| --- | --- |")],
};

const thread = (parts) =>
  [ask, ...parts].map((part, index) => {
    const id = `${{ user_message: "u", assistant_message: "a", reasoning: "t" }[part.type] ?? "c"}${index}`;
    const message = part.type.endsWith("_message") ? { messageId: id } : {};
    const request = part.type.endsWith("_request") ? { requestId: id } : {};
    return {
      id,
      threadId: "t",
      runId: "r1",
      nodeId: null,
      ordinal: index,
      status: "completed",
      title: null,
      startedAt: at(index * 3),
      completedAt: at(index * 3 + 2),
      updatedAt: at(index * 3 + 2),
      ...message,
      ...request,
      ...part,
    };
  });

// --- the fork's rows -----------------------------------------------------------------------------

await withPackages(async (dir) => {
  unpack(dir, "apps/web/src");
  const installed = join(BUILT, "apps/web/node_modules");
  const modules = join(dir, "apps/web/node_modules");
  mkdirSync(modules, { recursive: true });
  for (const name of readdirSync(installed)) {
    if (name !== "@t3tools") symlinkSync(join(installed, name), join(modules, name));
  }
  if (!existsSync(join(modules, "@t3tools"))) symlinkSync(join(dir, "node_modules/@t3tools"), join(modules, "@t3tools"));
  const entry = join(dir, "apps/web/entry.ts");
  writeFileSync(
    entry,
    `export { deriveTimelineEntriesFromVisibleTurnItems } from "./src/session-logic";
export { deriveMessagesTimelineRows } from "./src/components/chat/MessagesTimeline.logic";
export * as DateTime from "effect/DateTime";
export { initializeGT } from "gt-react";
`,
  );
  const out = join(dir, "apps/web/bundle.mjs");
  // Drawing code the logic files pull in without using it here.
  const stubbed = {
    name: "stubs",
    setup(build) {
      build.onResolve({ filter: /^@pierre\// }, (args) => ({ path: args.path, namespace: "stub" }));
      build.onLoad({ filter: /.*/, namespace: "stub" }, () => ({
        contents: "module.exports = new Proxy({}, { get: () => () => ({}) });",
      }));
    },
  };
  await esbuild.build({
    plugins: [stubbed],
    entryPoints: [entry],
    bundle: true,
    format: "esm",
    platform: "node",
    outfile: out,
    alias: { "~": join(dir, "apps/web/src") },
    jsx: "automatic",
    loader: { ".css": "empty", ".svg": "text", ".png": "empty", ".wasm": "empty" },
    define: { "import.meta.env": "{}" },
    banner: { js: 'import { createRequire } from "node:module"; const require = createRequire(import.meta.url);' },
    logLevel: "error",
  });
  const { deriveTimelineEntriesFromVisibleTurnItems, deriveMessagesTimelineRows, DateTime, initializeGT } = await import(out);
  initializeGT({ defaultLocale: "en", locales: ["en"] });

  const time = (value) => DateTime.makeUnsafe(value);
  const cases = Object.entries(CASES).map(([name, parts]) => {
    const items = thread(parts);
    const end = items.at(-1).completedAt;
    const run = { id: "r1", ordinal: 1, status: "completed", userMessageId: null, requestedAt: at(0), startedAt: at(0), completedAt: end };
    const timelineEntries = deriveTimelineEntriesFromVisibleTurnItems({
      visibleTurnItems: items.map((one, position) => ({
        visibility: "local",
        sourceThreadId: "t",
        sourceItemId: one.id,
        position,
        item: { ...one, startedAt: time(one.startedAt), completedAt: time(one.completedAt), updatedAt: time(one.updatedAt) },
      })),
      optimisticMessages: [],
      attempts: [],
    });
    const rows = (expanded, toolCallVisibility = "showAll") =>
      deriveMessagesTimelineRows({
        timelineEntries,
        latestRun: { runId: "r1", status: "completed", startedAt: at(0), completedAt: end },
        isWorking: false,
        turnDiffSummaries: [],
        supportsConversationRollback: false,
        toolCallVisibility,
        expandedRunIds: new Set(expanded ? ["r1"] : []),
        expandedWorkGroupIds: new Set(items.map((one) => `work-group:${one.id}`)),
      }).flatMap((row) => {
        switch (row.kind) {
          case "turn-fold":
            return [row.label];
          case "message":
            return [row.message.id];
          case "work":
            return row.groupedEntries.map((one) => one.id);
          default:
            return [];
        }
      });
    return {
      name,
      runs: [run],
      attempts: [],
      items,
      rows: rows(false),
      // With "Tool calls in chat" on something else.
      hideSuccessful: rows(false, "hideSuccessful"),
      hideAll: rows(false, "hideAll"),
      pressed: rows(true),
    };
  });
  writeFileSync(join(import.meta.dirname, "expected/fold_replies.json"), `${JSON.stringify(cases, null, 1)}\n`);
});

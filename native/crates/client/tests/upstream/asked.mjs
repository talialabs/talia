// Writes expected/asked.json: what a row of the short list says that a thread asks for, in the
// request's own words, as the `refurnish` fork of the web app has it (`pendingAskText`).
// Needs `. scripts/upstream-env.sh`, then `node asked.mjs`; see `refurnish.mjs` for where the fork is.
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { read, withPackages } from "./refurnish.mjs";

const source = read("apps/web/src/components/sidebar/useThreadAsk.ts");
const from = source.indexOf("const ASK_LINE_MAX_LENGTH");
const to = source.indexOf("export interface ThreadAsk");
if (from < 0 || to < from) throw new Error("useThreadAsk.ts has another form");
const program = `
import { derivePendingThreadRequests } from "./src/state/threadRequests.ts";
import * as DateTime from "effect/DateTime";
${source.slice(from, to)}
export const words = (asked) => pendingAskText({
  runtimeRequests: asked.flatMap((one, index) => one.kind === "secret" ? [] : [{
    id: "r" + index,
    kind: one.kind === "question" ? "user_input" : "command",
    status: one.pending ? "pending" : "resolved",
    createdAt: DateTime.makeUnsafe(one.at),
    responseCapability: { type: "live" },
  }]),
  turnItems: asked.map((one, index) => one.kind === "secret"
    ? { type: "secret_request", secretStatus: one.pending ? "pending" : "saved", label: one.words }
    : one.kind === "question"
      ? { type: "user_input_request", requestId: "r" + index, questions: [{ question: one.words }] }
      : { type: "approval_request", requestId: "r" + index, prompt: one.words, reason: one.reason }),
});
`;
const command = (words, at, more) => ({ kind: "approval", pending: true, words, reason: "", at, ...more });
const question = (words, at, more) => ({ kind: "question", pending: true, words, at, ...more });
const secret = (words, more) => ({ kind: "secret", pending: true, words, ...more });
const done = { pending: false };
const cases = [
  [],
  [command("npm run build", 1)],
  [command("npm run build", 1, done)],
  [command("", 1, { reason: "It writes outside the folder" })],
  [command("", 1)],
  [command("```sh\nnpm test\n```", 1)],
  [question("Which **chart** library?\nSay one.", 1)],
  [question("", 1)],
  [command("first", 1), command("second", 2)],
  [command("second", 2), command("first", 1)],
  [command("one", 3), command("other", 3)],
  [command("a command", 1), question("a question", 2)],
  [command("a command", 2), question("a question", 1)],
  [command("a command", 2), question("a question", 2)],
  [command("", 2), question("a question", 1)],
  [command("a command", 9, done), question("a question", 1)],
  [secret("Weather key"), command("a command", 9)],
  [secret("Old key"), secret("New key")],
  [secret("Weather key", done), question("a question", 1)],
  [secret("  "), command("a command", 1)],
];
await withPackages(async (dir) => {
  const file = join(dir, "packages/client-runtime/program.ts");
  writeFileSync(file, program);
  const { words } = await import(file);
  const lines = cases.map((asked) => JSON.stringify({ asked, words: words(asked) }));
  writeFileSync(new URL("expected/asked.json", import.meta.url), `[\n${lines.join(",\n")}\n]\n`);
  console.log(cases.map((asked) => words(asked)));
});

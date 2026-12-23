// Writes tests/fixtures/storage.json: which logs of an `agy` that left upstream
// takes to say that the disk is full, and what it then tells the user.
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { bare, crate, load } from "./upstream.mjs";

const Effect = await bare("effect/Effect");
const NodeServices = await bare("@effect/platform-node/NodeServices");
const Errors = await load("packages/effect-acp/src/errors.ts");
const Failure = await load("apps/server/src/provider/acp/AntigravityPromptFailure.ts");

const full = "E0102 15:04:05.000000   1 store.go:12] save: no space left on device";
const database = "W0102 15:04:05.000000   1 a b/db.go:7] turn: step: database or disk is full";
const filler = (length) => `${"x".repeat(99)}\n`.repeat(Math.ceil(length / 100)).slice(0, length);
const logs = [
  ["a full disk", `I0102 start\n${full}\n`],
  ["a full database", `${database}\n`],
  ["no newline at the end", full],
  ["carriage returns", `${full}\r\nmore\r\n`],
  ["nothing", ""],
  ["something else", "E0102 15:04:05 1 store.go:12] save: permission denied\n"],
  ["only an information", full.replace("E0102", "I0102") + "\n"],
  ["not from the code", "save: no space left on device\n"],
  ["words after it", `${full} (retrying)\n`],
  ["said by the model", `model: "${full}"\n`],
  ["before the abort", `${full}\nSIGABRT: abort\n${filler(20_000)}`],
  ["after the abort", `SIGABRT: abort\n\nSIGABRT: abort\n${full}\n`],
  ["between two aborts", `\nSIGABRT: abort\n${full}\n\nSIGABRT: abort\ngoroutine 1\n`],
  ["long before the end", `${full}\n${filler(9_000)}`],
  ["just within reach", `${full}\n${filler(8_000)}`],
  ["far into a long log", `${filler(300_000)}\n${full}\n`],
  ["beyond what is read", `${full}\n\nSIGABRT: abort\n${filler(300_000)}`],
  ["wide characters", `${full}\n${"é".repeat(8_000)}\n`],
  ["pairs", `${full}\n${"😀".repeat(4_100)}\n`],
];

const folder = fs.mkdtempSync(path.join(os.tmpdir(), "storage-"));
const file = path.join(folder, "log");
const diagnose = async (log, code) => {
  const error = new Errors.AcpProcessExitedError({ code });
  const failed = await Effect.runPromise(
    Failure.diagnoseAntigravityExit(error, log).pipe(Effect.flip, Effect.provide(NodeServices.layer)),
  );
  return Failure.antigravityPromptFailure(failed);
};

const cases = [];
let failure;
for (const [name, contents] of logs) {
  fs.writeFileSync(file, contents);
  const told = await diagnose(file, 2);
  failure ??= told;
  // The filler is written as how long it is.
  const parts = contents.split(/((?:x{99}\n){2,}x*)/).map((part) =>
    /^x{99}\n/.test(part) ? { filler: part.length } : part,
  );
  cases.push({ name, parts, full: told !== undefined });
}
fs.writeFileSync(file, full);
if ((await diagnose(file, 1)) !== undefined) throw new Error("status 1 was taken for a full disk");
fs.rmSync(folder, { recursive: true, force: true });
const { class: kind, code, message, retryable } = failure;
fs.writeFileSync(
  path.join(crate, "tests/fixtures/storage.json"),
  `${JSON.stringify({ failure: { class: kind, code, message, retryable }, cases }, null, 1)}\n`,
);

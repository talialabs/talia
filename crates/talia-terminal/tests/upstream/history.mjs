// What upstream keeps of terminal output: the sanitizer, the bounded history
// and the history of a snapshot. Run by regenerate.sh, on stdin, in upstream's
// apps/server.
import {
  retainTerminalSnapshotHistory,
  terminalSequenceEnd,
  terminalSequenceStateAfter,
} from "@t3tools/contracts";
import { BoundedTerminalHistory, sanitizeTerminalHistoryChunk } from "./src/terminal/Manager.ts";

let seed = 7;
const random = (below) => {
  seed = (seed * 48271) % 2147483647;
  return seed % below;
};

// Text, the parts of escape sequences and whole ones that history treats
// differently: queries, replies, strings and their terminators, both C1 forms.
const pieces = [
  "a", "b", " ", "\n", "\r\n", "é", "€", "😀", "1", "2", ";", "?", "$", ">", "=",
  "\u001b", "[", "]", "P", "\\", "_", "^", "X", "c", "n", "R", "h", "l", "m", "p", "q", "t", "u",
  "\u0007", "\u0018", "\u001a", "\u009b", "\u009d", "\u0090", "\u009c", "\u0001", "\u007f",
  "\u001b[", "\u001b]", "\u001bP", "\u001b\\", "\u001b[6n", "\u001b[c", "\u001b[>c",
  "\u001b[?1049h", "\u001b[?1049l", "\u001b[31m", "\u001b[0m", "\u001b]0;title\u0007",
  "\u001b]10;?\u0007", "\u001b]11;rgb:0/0/0\u001b\\", "\u001bP$qm\u001b\\", "\u001b[1;1R",
  "\u001b[?2004h", "\u001b[14t", "\u001b[?u", "\u001b[?6$p", "\u001bZ", "\u001b7", "\u001bc",
  // The marks of a shell's integration.
  "\u001b]133;D;0\u0007", "\u001b]633;D;127\u001b\\", "\u001b]133;D\u0007", "\u001b]133;D;", "\u001b]633;D;-",
  "\u001b]133;A\u0007", "133;D;", "\u001b]133;D;x;y\u0007", "\u001b]133;Dx\u0007", "D;12",
];

const cases = [];
for (let index = 0; index < 400; index += 1) {
  const chunks = [];
  for (let chunk = 1 + random(5); chunk > 0; chunk -= 1) {
    let text = "";
    for (let piece = 1 + random(8); piece > 0; piece -= 1) text += pieces[random(pieces.length)];
    chunks.push(text);
  }
  const maxLines = random(5) === 0 ? random(2) : 1 + random(4);
  const maxBytes = random(8) === 0 ? random(2) : 1 + random(40);
  const history = new BoundedTerminalHistory(maxLines, "", maxBytes);
  const whole = new BoundedTerminalHistory(10_000, "", 1 << 20);
  let pending = "";
  const steps = [];
  for (const chunk of chunks) {
    const omitted = [];
    const result = sanitizeTerminalHistoryChunk(pending, chunk, omitted);
    pending = result.pendingControlSequence;
    history.append(result.visibleText);
    whole.append(result.visibleText);
    steps.push({
      visible: result.visibleText,
      pending: String(pending),
      omitted: omitted.join(""),
      history: history.value(),
      commandExitCode: result.commandExitCode,
    });
  }
  const text = chunks.join("");
  const state = terminalSequenceStateAfter(0, text);
  const retainBytes = random(30);
  const retained = retainTerminalSnapshotHistory(whole.value(), retainBytes);
  cases.push({
    chunks,
    maxLines,
    maxBytes,
    steps,
    state,
    end: Buffer.byteLength(text.slice(0, terminalSequenceEnd(1 + random(6), text))),
    endFrom: (seed % 6) + 1,
    retainBytes,
    retained: retained.history,
    retainedState: retained.historySequenceState ?? null,
  });
  const last = cases.at(-1);
  last.end = Buffer.byteLength(text.slice(0, terminalSequenceEnd(last.endFrom, text)));
}
process.stdout.write(`${JSON.stringify(cases, null, 1)}\n`);

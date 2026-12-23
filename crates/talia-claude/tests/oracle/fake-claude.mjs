#!/usr/bin/env node
// A stand-in for `claude` that plays a scenario of turns.mjs and records how it
// was started and what it was sent. TALIA_FAKE_DIR holds `play.json`: for each
// process, for each prompt it gets, the messages it answers with; `{{prompt}}`
// in them is the uuid of the prompt. `{"exit": n}` or `{"kill": signal}` ends the
// process. `{"ask": request}` asks the client and waits for its answer, unless
// it has `"wait": false`: then only until the question is shown. `{"withdraw": n}`
// takes the nth question back. `{"interrupted": messages}` is what it says after it
// answered an interrupt, and `{"moved": messages}` after it moved a call to the
// background. `{"sleep": ms}` gives a step that writes nothing the time to end.
// `{"output": text, "task": id}` is what a command prints to the file of its task.
// `{"refuse": subtype}` makes it refuse requests of that kind. `{"rows": rows}`
// adds to the transcript of its session, as `/compact` does to a copy's.
import * as fs from "node:fs";
import * as path from "node:path";
import { createInterface } from "node:readline";

const dir = process.env.TALIA_FAKE_DIR;
let number = 0;
for (;;) {
  try {
    fs.writeFileSync(path.join(dir, `run-${number}.json`), "", { flag: "wx" });
    break;
  } catch {
    number += 1;
  }
}
const play = JSON.parse(fs.readFileSync(path.join(dir, "play.json"), "utf8"))[number] ?? [];
const record = {
  argv: process.argv.slice(2),
  env: { ...process.env },
  cwd: process.cwd(),
  lines: [],
};
const save = () =>
  fs.writeFileSync(path.join(dir, `run-${number}.json`), JSON.stringify(record));
save();

const write = (message) => fs.writeSync(1, `${JSON.stringify(message)}\n`);
let prompts = 0;
let latest = "";
const session = () => {
  const at = record.argv.findIndex((word) => word === "--session-id" || word === "--resume");
  if (at !== -1) return record.argv[at + 1];
  const joined = record.argv.find((word) => /^--(session-id|resume)=/.test(word));
  return joined?.split("=")[1];
};
let asked = 0;
const answers = new Map();
let afterInterrupt = [];
let afterMove = [];
const refused = new Set();
/** `precomputeCompactionEnabled`, as `get_settings` tells it once it was set. */
let precompute;
const answered = (id) =>
  new Promise((resolve) => {
    answers.set(id, resolve);
  });
const pause = () => new Promise((resolve) => setTimeout(resolve, 100));
const perform = async (steps, prompt) => {
  for (const step of steps) {
    if ("exit" in step) process.exit(step.exit);
    if ("interrupted" in step) {
      afterInterrupt = step.interrupted;
      continue;
    }
    if ("moved" in step) {
      afterMove = step.moved;
      continue;
    }
    if ("refuse" in step) {
      refused.add(step.refuse);
      continue;
    }
    if ("rows" in step) {
      const project = process.cwd().replace(/[^a-zA-Z0-9]/g, "-");
      const file = path.join(process.env.HOME, ".claude/projects", project, `${session()}.jsonl`);
      const rows = step.rows.map((row) => `${JSON.stringify({ ...row, sessionId: session() })}\n`);
      fs.appendFileSync(file, rows.join(""));
      continue;
    }
    if ("kill" in step) process.kill(process.pid, step.kill);
    if ("sleep" in step) {
      await new Promise((resolve) => setTimeout(resolve, step.sleep));
      // For the test, which waits here for the same lines instead.
      record.lines.push({ type: "woke" });
      save();
      continue;
    }
    if ("output" in step) {
      const user = `claude-${process.getuid()}`;
      const root = path.resolve(process.env.TMPDIR, user, "-work", session(), "tasks");
      fs.mkdirSync(root, { recursive: true });
      fs.writeFileSync(path.join(root, `${step.task}.output`), step.output);
      continue;
    }
    if ("stderr" in step) fs.writeSync(2, step.stderr);
    else if ("ask" in step) {
      const id = `ask-${asked++}`;
      const answer = answered(id);
      // Claude asks some time after the message with the tool. Sent together,
      // upstream may handle the question before that message.
      await pause();
      write({ type: "control_request", request_id: id, request: step.ask });
      await (step.wait === false ? pause() : answer);
    } else if ("withdraw" in step) {
      write({ type: "control_cancel_request", request_id: `ask-${step.withdraw}` });
    } else {
      const text = JSON.stringify({ ...step, session_id: session() });
      write(JSON.parse(text.replaceAll("{{prompt}}", prompt)));
    }
  }
};
createInterface({ input: process.stdin }).on("line", (line) => {
  const message = JSON.parse(line);
  record.lines.push(message);
  save();
  if (message.type === "control_request") {
    const { request_id } = message;
    const { subtype } = message.request;
    precompute = message.request.settings?.precomputeCompactionEnabled ?? precompute;
    const answer =
      subtype === "mcp_set_servers"
        ? { added: Object.keys(message.request.servers), removed: [], errors: {} }
        : subtype === "get_settings"
          ? { effective: { precomputeCompactionEnabled: precompute } }
          : {};
    write({
      type: "control_response",
      response: refused.has(subtype)
        ? { subtype: "error", request_id, error: "Refused" }
        : { subtype: "success", request_id, response: answer },
    });
    if (subtype === "interrupt") perform(afterInterrupt, "");
    if (subtype === "background_tasks") perform(afterMove, latest);
  }
  if (message.type === "control_response") answers.get(message.response.request_id)?.();
  if (message.type === "user") {
    latest = message.uuid;
    void perform(play[prompts++] ?? [], latest);
  }
}).on("close", () => process.exit(0));

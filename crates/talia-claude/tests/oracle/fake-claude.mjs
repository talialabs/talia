#!/usr/bin/env node
// A stand-in for `claude` that plays a scenario of turns.mjs and records how it
// was started and what it was sent. TALIA_FAKE_DIR holds `play.json`: for each
// process, for each prompt it gets, the messages it answers with; `{{prompt}}`
// in them is the uuid of the prompt. `{"exit": n}` or `{"kill": signal}` ends the
// process. `{"ask": request}` asks the client and waits for its answer, unless
// it has `"wait": false`: then only until the question is shown. `{"withdraw": n}`
// takes the nth question back. `{"interrupted": messages}` is what it says after it
// answered an interrupt.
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
const session = () => {
  const at = record.argv.findIndex((word) => word === "--session-id" || word === "--resume");
  if (at !== -1) return record.argv[at + 1];
  const joined = record.argv.find((word) => /^--(session-id|resume)=/.test(word));
  return joined?.split("=")[1];
};
let asked = 0;
const answers = new Map();
let afterInterrupt = [];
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
    if ("kill" in step) process.kill(process.pid, step.kill);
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
    const registers = message.request.subtype === "mcp_set_servers";
    const response = registers
      ? { added: Object.keys(message.request.servers), removed: [], errors: {} }
      : {};
    write({
      type: "control_response",
      response: { subtype: "success", request_id: message.request_id, response },
    });
    if (message.request.subtype === "interrupt") perform(afterInterrupt, "");
  }
  if (message.type === "control_response") answers.get(message.response.request_id)?.();
  if (message.type === "user") void perform(play[prompts++] ?? [], message.uuid);
}).on("close", () => process.exit(0));

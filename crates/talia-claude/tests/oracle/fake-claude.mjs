#!/usr/bin/env node
// A stand-in for `claude` that plays a scenario of turns.mjs and records how it
// was started and what it was sent. TALIA_FAKE_DIR holds `play.json`: for each
// process, for each prompt it gets, the messages it answers with. One of the
// form `{"exit": n}` or `{"kill": signal}` ends the process.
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
  }
  if (message.type !== "user") return;
  for (const step of play[prompts++] ?? []) {
    if ("exit" in step) process.exit(step.exit);
    if ("kill" in step) process.kill(process.pid, step.kill);
    if ("stderr" in step) fs.writeSync(2, step.stderr);
    else write({ ...step, session_id: session() });
  }
}).on("close", () => process.exit(0));

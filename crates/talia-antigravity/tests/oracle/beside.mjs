// Writes tests/fixtures/beside.json: what upstream takes to go on beside a
// silent prompt, and which model it says did a turn's work.
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { bare, crate, load } from "./upstream.mjs";

const Effect = await bare("effect/Effect");
const Child = await load("apps/server/src/provider/acp/AntigravityChildWork.ts");

const root = "root-session";
const START = Date.parse("2026-01-02T12:00:00Z");
const before = "2026-01-02T11:00:00Z";
const after = "2026-01-02T12:30:00Z";

const line = (step) => `${JSON.stringify(step)}\n`;
const planner = (calls, created_at = after) => ({
  step_index: 1,
  type: "PLANNER_RESPONSE",
  created_at,
  tool_calls: calls.map((name) => ({ name, args: {} })),
});
const result = (status, content = "out", created_at = after) => ({
  step_index: 2,
  type: "RUN_COMMAND",
  status,
  content,
  created_at,
});
const started = "Tool is running as a background task with task id: task-1";
const notice = (task, sender = task) => ({
  step_index: 3,
  type: "SYSTEM_MESSAGE",
  content: `[Message] sender=${sender} priority=high content=Task id "${task}" finished with result: ok`,
});
const transcript = (...steps) => steps.map(line).join("");

const member = (wake_mode, extra = {}) => ({ role: "worker", wake_mode, ...extra });
const worker = (name, wake, steps, extra) => ({
  members: { [name]: member(wake, extra) },
  transcripts: { [name]: steps },
});

const cases = [
  { name: "no roster" },
  { name: "a parked worker", ...worker("w1", "mentions", transcript(planner([]))) },
  { name: "a working worker", ...worker("w1", "working", transcript(planner([]))) },
  { name: "a working worker with no transcript", ...worker("w1", "working", undefined) },
  { name: "an open call", ...worker("w1", "working", transcript(planner(["view_file"]))) },
  { name: "a wait on peers", ...worker("w1", "working", transcript(planner(["swarm_wait"]))) },
  { name: "a call of an earlier process", ...worker("w1", "working", transcript(planner(["view_file"], before))) },
  { name: "a running command of a parked worker", ...worker("w1", "mentions", transcript(planner(["run_command"]), result("RUNNING"))) },
  { name: "a running command with no time", ...worker("w1", "mentions", transcript(planner(["run_command"], null), result("running"))) },
  { name: "a background task", ...worker("w1", "mentions", transcript(planner(["run_command"]), result("RUNNING", started), planner([]))) },
  { name: "a background task that ended", ...worker("w1", "mentions", transcript(planner(["run_command"]), result("RUNNING", started), notice("task-1"))) },
  { name: "a notice from somebody else", ...worker("w1", "mentions", transcript(planner(["run_command"]), result("RUNNING", started), notice("task-1", "task-2"))) },
  { name: "a cancelled task", ...worker("w1", "mentions", transcript(planner(["run_command"]), result("RUNNING", started), planner(["manage_task"]), result("DONE", 'Task "task-1" cancelled.\n'))) },
  { name: "a task of an earlier process", ...worker("w1", "mentions", transcript(planner(["run_command"], before), result("RUNNING", started, before), planner([]))) },
  { name: "a killed worker", ...worker("w1", "working", transcript(planner([])), { killed: true }) },
  { name: "a stopped worker", ...worker("w1", "working", transcript(planner([])), { desired_state: "STOPPED" }) },
  { name: "a worker recorded as killed", ...worker("w1", "working", transcript(planner([]))), records: { w1: { state: "SUBAGENT_STATE_KILLED" } } },
  {
    name: "two workers",
    members: { b: member("working"), a: member("working") },
    transcripts: { b: transcript(planner([])), a: transcript(planner(["view_file"])) },
  },
  {
    name: "the model",
    own: transcript({ step_index: 0, type: "USER_INPUT" }, { step_index: 1, type: "PLANNER_RESPONSE", model: " gemini-9 " }, { step_index: 2, type: "TOOL", model: "other" }),
  },
  {
    name: "no reply to the latest message",
    own: transcript({ step_index: 1, type: "PLANNER_RESPONSE", model: "gemini-9" }, { step_index: 2, type: "USER_INPUT" }),
  },
];

const write = (profile, conversation, parts, text) => {
  const file = path.join(profile, "antigravity-acp", "brain", conversation, ".system_generated", ...parts);
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, text);
};

const fixture = [];
for (const test of cases) {
  const profile = fs.mkdtempSync(path.join(os.tmpdir(), "beside-"));
  const files = [];
  const members = Object.entries(test.members ?? {}).map(([id, it]) => [id, { conversation_id: id, ...it }]);
  if (members.length > 0) {
    files.push([root, ["swarm", "members.json"], JSON.stringify({ members: Object.fromEntries(members) })]);
  }
  for (const [id, text] of Object.entries(test.transcripts ?? {})) {
    if (text !== undefined) files.push([id, ["logs", "transcript.jsonl"], text]);
  }
  for (const [id, record] of Object.entries(test.records ?? {})) {
    files.push([root, ["subagents", `${id}.json`], JSON.stringify(record)]);
  }
  if (test.own !== undefined) files.push([root, ["logs", "transcript.jsonl"], test.own]);
  for (const file of files) write(profile, ...file);
  const input = { profileDirectory: profile };
  const activity = await Effect.runPromise(
    Child.readAntigravityPromptBackgroundActivity({ ...input, rootSessionId: root, agentStartedAt: START }),
  );
  const model = await Effect.runPromise(
    Child.readAntigravityExecutedModel({ ...input, sessionId: root }),
  );
  fs.rmSync(profile, { recursive: true, force: true });
  fixture.push({ name: test.name, files, activity: activity ?? null, model: model ?? null });
}
fs.writeFileSync(
  path.join(crate, "tests/fixtures/beside.json"),
  `${JSON.stringify({ started: START, cases: fixture }, null, 1)}\n`,
);

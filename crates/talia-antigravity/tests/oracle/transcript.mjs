// Writes tests/fixtures/transcript.json: what upstream reads out of the record
// `agy` keeps of a subagent, which record it takes for which call, and what it
// says the helpers of that call did. A `read` case is a profile: files below `antigravity-acp/brain` and the rows of
// the parent's database.
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import * as NodeSqlite from "node:sqlite";
import { bare, crate, load } from "./upstream.mjs";

const Effect = await bare("effect/Effect");
const Work = await load("apps/server/src/provider/acp/AntigravityChildWork.ts");

const json = (value) => JSON.stringify(value);
const lines = (...steps) => `${steps.map((it) => (typeof it === "string" ? it : json(it))).join("\n")}\n`;
const at = (second) => `2026-12-06T23:14:${String(second).padStart(2, "0")}Z`;
const step = (step_index, type, more = {}) => ({ step_index, type, created_at: at(step_index % 60), ...more });
const planner = (index, more) => step(index, "PLANNER_RESPONSE", more);
const call = (name, args) => ({ name, ...(args === undefined ? {} : { args }) });
/** Each argument of a call is recorded as JSON text. */
const text = (args) => Object.fromEntries(Object.entries(args).map(([key, value]) => [key, json(value)]));
const result = (index, content, more = {}) => step(index, "GENERIC", { status: "DONE", content, ...more });

const PROMPT = "Read the file and say what it holds.";
const LONG = "a".repeat(100) + " middle " + "b".repeat(100);

const entry = (name, steps, options = {}) => ({ name, contents: lines(...steps), options: { prompt: PROMPT, ...options } });

const tools = [
  call("view_file", text({ AbsolutePath: "/w/a.txt", toolSummary: "Look" })),
  call("list_dir", text({ toolSummary: "List it" })),
  call("replace_file_content", text({ TargetFile: "/w/a.txt", TargetContent: "old", ReplacementContent: "new" })),
  call("write_to_file", { TargetFile: "/w/b.txt", CodeContent: "raw text, not JSON" }),
  call("edit_file", text({ toolSummary: "Edit nothing" })),
  call("run_command", text({ CommandLine: "echo hi", Cwd: "/w", toolSummary: " Say hi " })),
  call("run_command", text({ CommandLine: "ls" })),
  call("grep_search", text({ Query: "needle", SearchPath: "/w" })),
  call("glob", text({ pattern: "*.rs", toolSummary: "Rust files" })),
  call("search_web", text({ query: "rust" })),
  call("read_url_content", text({ Url: "https://example.invalid/" })),
  call("mcp_thing", text({ n: 3, list: [1, 2], deep: { a: "b" } })),
  call("send_message", text({ toolSummary: "Tell the parent" })),
  call("define_subagent"),
  call(" Browser ", [1, 2]),
  call("odd", "a string"),
  call("none", null),
];

const entryCases = [
  entry("nothing", ["not json", "{", "", json({ type: "USER_INPUT" }), json({ step_index: 1.5, type: "USER_INPUT" }), json({ step_index: 1, type: "USER_INPUT", content: null })]),
  entry("the opening envelope", [
    step(0, "SYSTEM_MESSAGE", { content: `You are a subagent. Task: ${PROMPT} Go.` }),
    planner(1, { thinking: " Thinking. ", content: " Done. " }),
  ]),
  entry("an opening of two messages with a checkpoint", [
    step(0, "SYSTEM_MESSAGE", { content: "A board woke you." }),
    step(1, "CHECKPOINT"),
    step(2, "SYSTEM_MESSAGE", { content: "brief here\nand the task one" }),
    planner(3, { content: "Hi" }),
  ], { prompt: "task one\n\nbrief here" }),
  entry("an opening that is not the prompt", [
    step(0, "SYSTEM_MESSAGE", { content: "Something else." }),
    step(1, "USER_INPUT", { content: " Do it. " }),
    step(2, "SYSTEM_MESSAGE", { content: PROMPT }),
  ]),
  entry("no prompt is known", [step(0, "SYSTEM_MESSAGE", { content: "Envelope." }), planner(1, { content: "x" })], { prompt: "" }),
  entry("a cut envelope", [
    step(0, "SYSTEM_MESSAGE", { content: `Task: ${LONG.slice(0, 90)}<truncated 20 bytes>${LONG.slice(-90)}`, truncated_fields: ["content"] }),
    planner(1, { content: "read" }),
  ], { prompt: LONG }),
  entry("a cut that is not said", [
    step(0, "SYSTEM_MESSAGE", { content: `Task: ${LONG.slice(0, 90)}<truncated 20 bytes>${LONG.slice(-90)}` }),
  ], { prompt: LONG }),
  entry("messages between agents", [
    step(1, "SYSTEM_MESSAGE", { content: "<SYSTEM_MESSAGE>\n[Message] sender=x content=From another\nagent. </SYSTEM_MESSAGE> tail" }),
    step(2, "SYSTEM_MESSAGE", { content: "  [Message] content=plain " }),
    step(3, "SYSTEM_MESSAGE", { content: "<SYSTEM_MESSAGE> [Message] content=no newline</SYSTEM_MESSAGE>" }),
    step(4, "SYSTEM_MESSAGE", { content: "<SYSTEM_MESSAGE>\n[Message] no body" }),
    step(5, "SYSTEM_MESSAGE", { content: "a notice" }),
    step(6, "USER_INPUT", { content: "<t3_code_instructions>x</t3_code_instructions>\n<user_request>\nmine\n</user_request>" }),
    step(7, "USER_INPUT", { content: "  " }),
    step(8, "SYSTEM_MESSAGE", {}),
  ]),
  entry("errors", [
    step(1, "ERROR_MESSAGE", { error: " broke " }),
    step(2, "ERROR_MESSAGE", { content: "content only" }),
    step(3, "ERROR_MESSAGE", { error: "", content: "not used" }),
    result(4, "Created At: now\nIt failed.", { status: "error" }),
    result(5, "x", { status: "ERROR", error: "the error" }),
    result(6, "x"),
  ]),
  entry("thinking that goes on", [
    planner(1, { thinking: "one", status: "running" }),
    planner(2, { thinking: "two", status: "IN_PROGRESS" }),
    planner(3, { thinking: "three", status: "DONE" }),
  ]),
  entry("thinking that was cut off", [planner(1, { thinking: "one", status: "PENDING" })], { finalize: true }),
  entry("a child of several", [
    planner(1, { thinking: "hm", content: "Said.", tool_calls: [tools[0]] }),
    result(2, "ok"),
  ], { childPrefix: "c:", childLabel: " Reader " }),
  entry("every tool", [
    planner(1, { tool_calls: tools }),
    ...tools.map((_, index) => result(2 + index, `Created At: x\nCompleted At:  y\nout ${index}`)),
  ]),
  entry("results in every state", [
    planner(1, { tool_calls: [tools[5], tools[6], tools[5], tools[6], tools[5], tools[6], tools[5]] }),
    result(2, "c", { status: "FAILED", error: " why " }),
    result(3, "c", { status: "canceled" }),
    result(4, "Created At: only", { status: "CANCELLED", error: "" }),
    step(5, "CHECKPOINT"),
    result(6, "still", { status: "RUNNING" }),
    result(7, undefined, { error: "said beside" }),
    result(8, "", { status: undefined }),
  ]),
  entry("results in every state, over", [
    planner(1, { tool_calls: [tools[5], tools[6], tools[5]] }),
    result(2, "still", { status: "pending" }),
    result(3, "done"),
  ], { finalize: true }),
  entry("results that another turn cuts short", [
    planner(1, { tool_calls: [tools[0], tools[1], tools[2]] }),
    result(2, "first"),
    planner(3, { content: "next" }),
  ]),
  entry("the head of a tail", [
    result(7, "of a step that was cut off", { status: "ERROR" }),
    result(8, "and another"),
    planner(9, { content: "kept" }),
    result(10, "boom", { status: "ERROR" }),
  ], { truncated: true }),
  entry("long texts", [
    planner(1, { thinking: "t".repeat(16_001), content: "c".repeat(32_001), tool_calls: [call("run_command", text({ CommandLine: "x".repeat(9_000) })), tools[2]] }),
    result(2, "o".repeat(9_000)),
    result(3, "o".repeat(8_000)),
    step(4, "ERROR_MESSAGE", { error: "e".repeat(4_001) }),
    step(5, "USER_INPUT", { content: "é".repeat(32_001) }),
  ]),
  entry("times that are not times", [
    { step_index: 1, type: "USER_INPUT", content: "none" },
    { step_index: 2, type: "USER_INPUT", content: "bad", created_at: "soon" },
    { step_index: 3, type: "USER_INPUT", content: "no zone", created_at: "2026-12-06T23:14:00" },
    { step_index: 4, type: "PLANNER_RESPONSE", created_at: at(1), tool_calls: [tools[0]] },
    { step_index: 5, type: "GENERIC", content: "no time of its own" },
  ]),
];

const plain = (value) => JSON.parse(JSON.stringify(value));
const entries = entryCases.map(({ name, contents, options }) => ({
  name,
  contents,
  options,
  entries: plain(Work.transcriptToSubagentEntries(contents, options)),
}));

// Which record belongs to a call.
const ROOT = "7d40e54d-5977-4239-940b-246cdd81a12b";
const A = "a357bf2720914589dd1ec49f7a816115";
const B = "b468c03831025690ee2fd5a0b8927226";
const system = ".system_generated";
const transcript = (id, ...steps) => ({ [`${id}/${system}/logs/transcript.jsonl`]: lines(...steps) });
const record = (id, more = {}) => ({
  [`${ROOT}/${system}/subagents/${id}.json`]: json({ conversationId: id, subagentDescriptor: { typeName: "self", role: "self" }, ...more }),
});
const launched = (id, { task = "call_child", tool = "invoke_subagent", args = json({ Role: "Reader", Prompt: "Read A" }), content = "Read A" } = {}) => ({
  [`${id}/${system}/messages/launch.json`]: json({
    id: "launch",
    sender: ROOT,
    content,
    sourceMetadata: { tool: { conversationId: ROOT, toolCall: { id: task, name: tool, argumentsJson: args } } },
  }),
});
const says = (who, second, model) => planner(1, { content: who, created_at: at(second), ...(model === undefined ? {} : { model }) });
const later = (who, second, model) => planner(2, { content: `${who} again`, created_at: second === null ? undefined : at(second), ...(model === undefined ? {} : { model }) });

// The steps of the parent's database, as protobuf.
const varint = (value) => {
  const out = [];
  for (; value > 0x7f; value >>>= 7) out.push((value & 0x7f) | 0x80);
  out.push(value);
  return Buffer.from(out);
};
const field = (number, value) => {
  const bytes = Buffer.from(value);
  return Buffer.concat([varint(number * 8 + 2), varint(bytes.length), bytes]);
};
const message = (...fields) => Buffer.concat(fields);
// A row is described, so that the test can encode it with its own folder in the
// addresses: `log` names the child whose transcript the address is of.
const plannerStep = (idx, ...calls) => ({ idx, calls });
const invokeStep = (idx, call, children, format = 0) => ({ idx, call, children, format });
const unreadable = (idx) => ({ idx, bytes: [255, 255] });
const address = (root, id) => `file://${root}/antigravity-acp/brain/${id}/${system}/logs/transcript.jsonl`;
const encoded = (root, row) => {
  if (row.bytes !== undefined) return [row.idx, 127, 0, Buffer.from(row.bytes)];
  if (row.calls !== undefined) {
    const calls = row.calls.map(([id, name]) => field(7, message(field(1, id), field(2, name))));
    return [row.idx, 14, 0, field(20, message(...calls))];
  }
  const specs = row.children.map(([role, prompt]) => field(9, message(field(2, role), field(3, prompt))));
  const results = row.children.map(([, , id, log]) =>
    field(10, message(field(1, id), ...(log === null ? [] : [field(2, address(root, log))]))),
  );
  return [row.idx, 127, row.format, message(field(5, field(4, field(1, row.call))), field(143, message(...specs, ...results)))];
};
const one = [["Reader", "Read A", A, A]];
const two = [["Reader", "Read A", A, A], ["Writer", "Write B", B, B]];
const bothSaid = { ...transcript(A, says("A", 5, "m-1"), later("A", 20, "m-1")), ...transcript(B, says("B", 10, "m-1"), later("B", null)) };

const query = (more = {}) => ({
  rootSessionId: ROOT,
  nativeTaskId: "call_child",
  childSessionId: null,
  launch: { title: "Reader", prompt: "Read A" },
  siblings: [],
  finalize: false,
  ...more,
});
const read = (name, files, more = {}, rows = null) => ({ name, files, rows, query: query(more) });

const both = "Reader, Writer";
const bothPrompt = "Reader\nRead A\n\nWriter\nWrite B";
const auto = { nativeTaskId: `${ROOT}:3` };
const prompted = { nativeTaskId: "permission-1" };

const readCases = [
  read("a child recorded beside its parent", { ...record(A), ...launched(A), ...transcript(A, says("A", 1, "m-2")) }),
  read("a child of another call", { ...record(A), ...launched(A, { task: "other" }), ...transcript(A, says("A", 1)) }),
  read("a child with no record", { ...launched(A), [`${ROOT}/${system}/subagents/${A}.json`]: "{", ...transcript(A, says("A", 1)) }),
  read("swarm workers in the order of their roles", {
    ...record(A, { subagentDescriptor: { role: "Swarm Worker (w-10)" } }),
    ...record(B, { subagentDescriptor: { role: "Swarm Worker (w-2)" } }),
    ...launched(A, { tool: "swarm", args: json({ action: "add", name: "w", n: 10, brief: "Go" }), content: "Go a" }),
    ...launched(B, { tool: "swarm", args: json({ action: "add", name: "w", n: 10, brief: "Go" }), content: "Go b" }),
    ...transcript(A, says("A", 9)),
    ...transcript(B, says("B", 3)),
  }),
  read("a swarm worker that the call did not name", {
    ...record(A, { subagentDescriptor: { role: "Swarm Worker (odd)" } }),
    ...launched(A, { tool: "swarm", args: "not json", content: "Do odd" }),
    ...transcript(A, step(0, "SYSTEM_MESSAGE", { content: "Do odd" }), says("A", 1)),
  }),
  read("two plain children claim one call", {
    ...record(A), ...record(B), ...launched(A), ...launched(B), ...transcript(A, says("A", 1)), ...transcript(B, says("B", 1)),
  }),
  read("a child whose session the call said", transcript(A, says("A", 1)), { childSessionId: A }),
  read("a session that is no id", transcript(A, says("A", 1)), { childSessionId: "../x" }),
  read("an empty transcript", transcript(A), { childSessionId: A }),
  read("the steps of a child", {
    ...record(A),
    ...launched(A),
    ...transcript(
      A,
      step(0, "SYSTEM_MESSAGE", { content: "Read A" }),
      planner(1, { content: "c".repeat(5_000), status: "DONE", tool_calls: [call("run_command", text({ CommandLine: "x".repeat(2_000) })), call("none"), call("odd", "a string")] }),
      step(2, "ERROR_MESSAGE", { error: "boom", status: "ERROR" }),
      step(3, "CHECKPOINT"),
      step(4, "SYSTEM_MESSAGE", { content: "Read A" }),
    ),
  }),
  read("a child with more than is read", {
    ...record(A),
    ...launched(A),
    ...transcript(A, ...Array.from({ length: 300 }, (_, i) => result(i, "r".repeat(1_000)))),
  }),
  read("a child with a record and no transcript", { ...record(A), ...launched(A) }),
  read("a long transcript", transcript(A, ...Array.from({ length: 400 }, (_, i) => result(i, "r".repeat(1_000))), planner(400, { content: "end" })), { childSessionId: A }),
  read("a batch by its planner step", bothSaid, auto, [plannerStep(3, ["p1", "invoke_subagent"], ["x", "other"]), invokeStep(4, "p0", one), invokeStep(5, "p1", two)]),
  read("a planner step with two calls", bothSaid, auto, [plannerStep(3, ["p1", "invoke_subagent"], ["p2", "invoke_subagent"]), invokeStep(5, "p1", two)]),
  read("a planner step of another session", bothSaid, { nativeTaskId: "other:3" }, [plannerStep(3, ["p1", "invoke_subagent"]), invokeStep(5, "p1", two)]),
  read("a record before its planner step", bothSaid, auto, [plannerStep(3, ["p1", "invoke_subagent"]), invokeStep(2, "p1", two)]),
  read("a record with fewer children than launches", bothSaid, auto, [plannerStep(3, ["p1", "invoke_subagent"]), invokeStep(4, "p1", [["Reader", "Read A", A, A], ["Writer", "Write B", "no id!", null]])]),
  read("a child with no log address", bothSaid, auto, [plannerStep(3, ["p1", "invoke_subagent"]), invokeStep(4, "p1", [["Reader", "Read A", A, null]])]),
  read("a log address of another file", bothSaid, auto, [plannerStep(3, ["p1", "invoke_subagent"]), invokeStep(4, "p1", [["Reader", "Read A", A, B]])]),
  read("a permission prompt by its text", bothSaid, { ...prompted, launch: { title: both, prompt: bothPrompt } }, [invokeStep(5, "p1", two), invokeStep(9, "p2", one)]),
  read("two launches with one text", bothSaid, prompted, [invokeStep(5, "p1", one), invokeStep(9, "p2", one)]),
  read("one of them claimed by a sibling", bothSaid, { ...prompted, siblings: [{ nativeTaskId: `${ROOT}:3`, title: "x", prompt: "y" }] }, [plannerStep(3, ["p1", "invoke_subagent"]), invokeStep(5, "p1", one), invokeStep(9, "p2", one)]),
  read("a sibling with the same text", bothSaid, { ...prompted, siblings: [{ nativeTaskId: "permission-2", title: "Reader", prompt: "Read A" }] }, [invokeStep(5, "p1", one)]),
  read("a sibling whose launch is not known", bothSaid, { ...prompted, siblings: [{ nativeTaskId: "permission-2", title: "Antigravity subagent batch", prompt: "?" }] }, [invokeStep(5, "p1", one)]),
  read("a sibling of a batch", bothSaid, { ...prompted, siblings: [{ nativeTaskId: "permission-2", title: "Other", prompt: "Else" }] }, [invokeStep(5, "p1", one)]),
  read("a record in another form", bothSaid, prompted, [invokeStep(5, "p1", one), invokeStep(9, "p2", one, 1)]),
  read("a record that cannot be read", bothSaid, prompted, [invokeStep(5, "p1", one), unreadable(9)]),
];

const answer = async ({ name, files, rows, query }) => {
  const root = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "profile-")));
  const brain = path.join(root, "antigravity-acp/brain");
  for (const [file, content] of Object.entries(files)) {
    fs.mkdirSync(path.dirname(path.join(brain, file)), { recursive: true });
    fs.writeFileSync(path.join(brain, file), content);
  }
  if (rows !== null) {
    const conversations = path.join(root, "antigravity-acp/conversations");
    fs.mkdirSync(conversations, { recursive: true });
    const database = new NodeSqlite.DatabaseSync(path.join(conversations, `${ROOT}.db`));
    database.exec("CREATE TABLE steps (idx INTEGER PRIMARY KEY, step_type INTEGER, step_format INTEGER, step_payload BLOB)");
    const insert = database.prepare("INSERT INTO steps VALUES (?, ?, ?, ?)");
    for (const row of rows) insert.run(...encoded(root, row));
    database.close();
  }
  const found = await Effect.runPromise(Work.readAntigravitySubagentTranscript({ profileDirectory: root, ...query }));
  const children = await Effect.runPromise(Work.readAntigravityChildWork({ profileDirectory: root, ...query }));
  fs.rmSync(root, { recursive: true, force: true });
  return { name, files, rows, query, found: plain(found), children: plain(children) };
};

const out = { entries, reads: [] };
for (const test of readCases) out.reads.push(await answer(test));

// The long texts of the cases are runs of one character, written as their length.
const packed = JSON.stringify(out, null, 1).replace(/([a-zé])\1{199,}/g, (run, char) => `⟦${char}${run.length}⟧`);
fs.writeFileSync(path.join(crate, "tests/fixtures/transcript.json"), `${packed}\n`);
const said = out.reads.filter((it) => it.found.entries.length > 0);
console.log(`${out.entries.length} transcripts, ${out.reads.length} records, of which ${said.length} are read`);

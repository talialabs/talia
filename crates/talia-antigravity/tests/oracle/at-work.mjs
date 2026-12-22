// Writes tests/fixtures/at-work.json: who upstream finds still at work in the
// files `agy` keeps about its subagents, what it says of the calls that
// launched them, and whether it sees a reply that is still to come. Every case
// is a profile: files below `antigravity-acp/brain`, some of them missing, cut
// off or not what they should be.
import * as fs from "node:fs";
import * as path from "node:path";
import * as os from "node:os";
import { bare, crate, load } from "./upstream.mjs";

const Effect = await bare("effect/Effect");
const Work = await load("apps/server/src/provider/acp/AntigravityChildWork.ts");

const ROOT = "7d40e54d-5977-4239-940b-246cdd81a12b";
const A = "a357bf2720914589dd1ec49f7a816115";
const B = "b468c03831025690ee2fd5a0b8927226";
const C = "c579d14942136701ff306ab1c9038337";
const system = ".system_generated";

// Times around a stop that agy reported at STOPPED_AT.
const LAUNCHED = "2026-12-06T23:13:53.264Z";
const BEFORE_STOP = "2026-12-06T23:14:10Z";
const STOPPED_AT = "2026-12-06T23:14:17.452478Z";
const AFTER_STOP = "2026-12-06T23:14:20.000Z";

const json = (value) => JSON.stringify(value);
const record = (id, more = {}, parent = ROOT) => ({
  [`${parent}/${system}/subagents/${id}.json`]: json({
    conversationId: id,
    subagentDescriptor: { typeName: "self", role: "self" },
    state: "SUBAGENT_STATE_ALIVE",
    ...more,
  }),
});
const message = (owner, name, body) => ({ [`${owner}/${system}/messages/${name}.json`]: json(body) });
const CLASSIC = json({ Role: "Reader", Prompt: "Read the file" });
/** The message a child got from the call that launched it. */
const launch = (id, { call = "call_child", tool = "invoke_subagent", args = CLASSIC, sender = ROOT, from = ROOT, content = "Read the file", more = {} } = {}) =>
  message(id, "launch", {
    id: "launch",
    sender,
    recipient: id,
    priority: "MESSAGE_PRIORITY_HIGH",
    timestamp: LAUNCHED,
    content,
    sourceMetadata: {
      tool: {
        ...(from === null ? {} : { conversationId: from }),
        toolCall: { id: call, name: tool, ...(args === null ? {} : { argumentsJson: args }) },
      },
    },
    ...more,
  });
const child = (id, options) => ({ ...record(id), ...launch(id, options) });
/** A child's report to its parent. */
const report = (id, timestamp, more = {}, parent = ROOT) =>
  message(parent, `report-${id}`, { id: `report-${id}`, sender: id, content: "done", ...(timestamp === null ? {} : { timestamp }), ...more });
const idle = (id, timestamp) =>
  message(ROOT, `idle-${id}`, { id: `idle-${id}`, sender: "system", content: "[Notice] Subagent has gone idle", timestamp, sourceMetadata: { conversationId: id } });
const instruct = (id, timestamp, sender = ROOT) =>
  message(id, "again", { id: "again", sender, content: "Go on", ...(timestamp === null ? {} : { timestamp }) });
const stopNotice = (reason = "user force cancellation", more = {}) =>
  message(ROOT, "stop-notice", {
    id: "stop-notice",
    sender: "system",
    priority: "MESSAGE_PRIORITY_LOW",
    timestamp: STOPPED_AT,
    content: `[Notice] All your subagents and background tasks have been stopped due to ${reason}. If you want a subagent to continue working, revive it.`,
    ...more,
  });
const step = (more = {}) => ({ step_index: 1, type: "PLANNER_RESPONSE", status: "DONE", created_at: BEFORE_STOP, ...more });
const lines = (...steps) => steps.map((it) => `${json(it)}\n`).join("");
const transcript = (id, text) => ({ [`${id}/${system}/logs/transcript.jsonl`]: text });
const receipts = (id, value) => ({ [`${id}/${system}/messages/read.json`]: value });
/** A child that has read the message that launched it. */
const read = (id = A, options) => ({ ...child(id, options), ...receipts(id, json({ launch: true })) });
const stopped = (id = A, last = step()) => ({ ...read(id), ...transcript(id, lines(last)), ...stopNotice() });
const members = (value) => ({ [`${ROOT}/${system}/swarm/members.json`]: typeof value === "string" ? value : json({ members: value }) });
const worker = (id, more = {}) => ({ conversation_id: id, phase: "RUNNING", wake_mode: "working", ...more });
const swarm = (id, options = {}) => child(id, { tool: "swarm", args: json({ action: "add", name: "monitor", brief: "Watch" }), ...options });

const cases = [];
const add = (name, files = {}, more = {}) => cases.push({ name, files, ...more });

add("no records at all");
add("no subagents folder", launch(A));
add("an empty subagents folder", launch(A), { folders: [`${ROOT}/${system}/subagents`] });
add("a root that is no id", child(A), { root: "../x" });

add("a child at work", child(A));
add("two children at work", { ...child(B, { call: "call_b" }), ...child(A, { call: "call_a" }) });
add("a child that reported", { ...child(A), ...report(A, BEFORE_STOP) });
add("a child the system says is idle", { ...child(A), ...idle(A, BEFORE_STOP) });
add("one reported and one at work", { ...child(A, { call: "call_a" }), ...child(B, { call: "call_b" }), ...report(A, BEFORE_STOP) });
add("instructed after its report", { ...child(A), ...report(A, BEFORE_STOP), ...instruct(A, AFTER_STOP) });
add("instructed before its report", { ...child(A), ...report(A, AFTER_STOP), ...instruct(A, BEFORE_STOP) });
add("instructed at the time of its report", { ...child(A), ...report(A, BEFORE_STOP), ...instruct(A, BEFORE_STOP) });
add("a report with no time", { ...child(A), ...report(A, null), ...instruct(A, AFTER_STOP) });
add("a report with a time that does not read", { ...child(A), ...report(A, "soon"), ...instruct(A, AFTER_STOP) });
add("an instruction with no time", { ...child(A), ...report(A, BEFORE_STOP), ...instruct(A, null) });
add("an instruction from a stranger", { ...child(A), ...report(A, BEFORE_STOP), ...instruct(A, AFTER_STOP, B) });
add("the latest of two reports counts", { ...child(A), ...report(A, BEFORE_STOP), ...idle(A, AFTER_STOP), ...instruct(A, STOPPED_AT) });

add("a killed child", { ...child(A), ...record(A, { state: "SUBAGENT_STATE_KILLED" }) });
add("a record with no state", { ...record(A, { state: undefined }), ...launch(A) });
add("a record of only braces", { [`${ROOT}/${system}/subagents/${A}.json`]: "{}", ...launch(A) });
add("a record cut off", { [`${ROOT}/${system}/subagents/${A}.json`]: '{"conversationId":"a357', ...launch(A) });
add("an empty record", { [`${ROOT}/${system}/subagents/${A}.json`]: "", ...launch(A) });
add("a record of another child", { ...record(A, { conversationId: B }), ...launch(A) });
add("a record with null where a text goes", { ...record(A, { state: null }), ...launch(A) });
add("a record that is a list", { [`${ROOT}/${system}/subagents/${A}.json`]: "[]", ...launch(A) });
add("a record whose descriptor is a text", { ...record(A, { subagentDescriptor: "self" }), ...launch(A) });
add("a record that is too long", { [`${ROOT}/${system}/subagents/${A}.json`]: { head: "{}", pad: 1024 * 1024 }, ...launch(A) });
add("a record behind a link", { "kept.json": "{}", ...launch(A) }, { links: { [`${ROOT}/${system}/subagents/${A}.json`]: "kept.json" } });
add("a name that is no id", { ...child(A), [`${ROOT}/${system}/subagents/not.an.id.json`]: "{}" });

add("a child with no inbox", record(A));
add("no launch in the inbox", { ...record(A), ...instruct(A, LAUNCHED) });
add("a launch from someone else", { ...record(A), ...launch(A, { sender: B }) });
add("a launch of another tool", { ...record(A), ...launch(A, { tool: "run_command" }) });
add("a launch in another conversation", { ...record(A), ...launch(A, { from: B }) });
add("a launch that names no conversation", { ...record(A), ...launch(A, { from: null }) });
add("a message cut off in the child's inbox", { ...child(A), [`${A}/${system}/messages/late.json`]: '{"sender":"' });
add("an empty message in the child's inbox", { ...child(A), [`${A}/${system}/messages/late.json`]: "" });
add("a message cut off in one child's inbox of two", { ...child(A, { call: "a" }), ...child(B, { call: "b" }), [`${A}/${system}/messages/late.json`]: "{" });
add("a message cut off in the parent's inbox", { ...child(A), [`${ROOT}/${system}/messages/late.json`]: '{"sender":"' });
add("a message with no sender in the parent's inbox", { ...child(A), ...message(ROOT, "odd", { id: "odd" }) });
add("a message with null where a text goes", { ...child(A), ...message(ROOT, "odd", { sender: B, priority: null }) });
add("a message with a number for its time", { ...child(A), ...message(ROOT, "odd", { sender: B, timestamp: 1 }) });
add("a message that is a list", { ...child(A), [`${ROOT}/${system}/messages/odd.json`]: "[]" });
add("metadata that is a list", { ...child(A), ...message(ROOT, "odd", { sender: B, sourceMetadata: [] }) });
add("a tool call with no name", { ...child(A), ...message(ROOT, "odd", { sender: B, sourceMetadata: { tool: { toolCall: { id: "x" } } } }) });
add("a message that begins with a mark", { ...child(A), [`${ROOT}/${system}/messages/odd.json`]: `\ufeff${json({ sender: B })}` });
add("a message with bytes that are no text", { ...child(A), [`${ROOT}/${system}/messages/odd.json`]: { base64: Buffer.concat([Buffer.from('{"sender":"x","content":"'), Buffer.from([0xff, 0xfe, 0xc3]), Buffer.from('"}')]).toString("base64") } });
add("a message with half a pair", { ...child(A), [`${ROOT}/${system}/messages/odd.json`]: '{"sender":"x","content":"\\ud800"}' });
add("a message too long to read", { ...child(A), [`${ROOT}/${system}/messages/odd.json`]: { head: '{"sender":"x"}', pad: 1024 * 1024 } });
add("a message still under another name", { ...child(A), [`${ROOT}/${system}/messages/odd.json.tmp`]: "{" });
add("a message behind a link", { ...child(A), "kept.json": json({ sender: B }) }, { links: { [`${ROOT}/${system}/messages/odd.json`]: "kept.json" } });
add("a folder where a message goes", child(A), { folders: [`${ROOT}/${system}/messages/odd.json`] });
add("an inbox behind a link", { ...record(A), [`elsewhere/launch.json`]: Object.values(launch(A))[0] }, { links: { [`${A}/${system}/messages`]: "elsewhere" } });
add("receipts are no message", { ...child(A), ...receipts(ROOT, "{") });

add("a batch of two", child(A, { args: json({ Subagents: [{ Role: "One", Prompt: "a" }, { Role: "Two", Prompt: "b" }] }) }));
add("an empty batch with a single launch", child(A, { args: json({ Subagents: [], Role: "One", Prompt: "a" }) }));
add("no arguments", child(A, { args: null }));
add("arguments cut off", child(A, { args: '{"Role":"' }));
add("arguments of no known form", child(A, { args: "{}", content: "Do it" }));
add("no arguments and no role", { ...record(A, { subagentDescriptor: undefined }), ...launch(A, { args: null }) });
add("no arguments and no content", child(A, { args: null, more: { content: undefined } }));

add("stopped, waiting on a task the stop killed", {
  ...stopped(),
  ...message(A, "killed", { id: "killed", sender: `${A}/task-2`, priority: "MESSAGE_PRIORITY_LOW", timestamp: "2026-12-06T23:14:17.467040Z", content: "stopped" }),
});
add("stopped in a tool call", stopped(A, step({ type: "GENERIC", status: "CANCELED" })));
add("stopped by a restart", { ...read(A), ...transcript(A, lines(step())), ...stopNotice("server restart") });
add("a notice that gives another reason", { ...read(A), ...transcript(A, lines(step())), ...stopNotice("a mood") });
add("a notice that names a child", { ...read(A), ...transcript(A, lines(step())), ...stopNotice("server restart", { sourceMetadata: { conversationId: B } }) });
add("a notice from a child", { ...read(A), ...transcript(A, lines(step())), ...stopNotice("server restart", { sender: B }) });
add("a notice with no time", { ...read(A), ...transcript(A, lines(step())), ...stopNotice("server restart", { timestamp: undefined }) });
add("a step after the stop", stopped(A, step({ created_at: AFTER_STOP })));
add("a step in the second of the stop", stopped(A, step({ created_at: "2026-12-06T23:14:17Z" })));
add("a step the second before", stopped(A, step({ created_at: "2026-12-06T23:14:16Z" })));
add("a step with no zone", stopped(A, step({ created_at: "2026-12-06T23:14:10" })));
add("a step with no time", stopped(A, step({ created_at: undefined })));
add("a step whose time does not read", stopped(A, step({ created_at: "then" })));
add("a woken child", { ...stopped(), ...instruct(A, AFTER_STOP) });
add("woken in the second of the stop", { ...stopped(), ...instruct(A, "2026-12-06T23:14:17.001Z") });
add("a message from before the stop", { ...stopped(), ...instruct(A, BEFORE_STOP) });
add("a low message after the stop", { ...stopped(), ...message(A, "low", { sender: ROOT, priority: "MESSAGE_PRIORITY_LOW", timestamp: AFTER_STOP }) });
add("a wake that waits unread", { ...stopped(), ...message(A, "wake", { id: "wake", sender: ROOT, priority: "MESSAGE_PRIORITY_HIGH", timestamp: BEFORE_STOP }), ...receipts(A, json({ launch: true })) });
add("a wake that was read", { ...stopped(), ...message(A, "wake", { id: "wake", sender: ROOT, priority: "MESSAGE_PRIORITY_HIGH", timestamp: BEFORE_STOP }), ...receipts(A, json({ launch: true, wake: true })) });
add("a wake read under its own id", { ...stopped(), ...message(A, "file", { id: "wake", sender: ROOT, priority: "MESSAGE_PRIORITY_HIGH", timestamp: BEFORE_STOP }), ...receipts(A, json({ launch: true, wake: true })) });
add("receipts that are cut off", { ...stopped(), ...receipts(A, '{"launch":') });
add("receipts that are not yes and no", { ...stopped(), ...receipts(A, json({ launch: "yes" })) });
add("no transcript", { ...read(A), ...stopNotice() });
add("an empty transcript", { ...read(A), ...transcript(A, ""), ...stopNotice() });
add("a transcript of empty lines", { ...read(A), ...transcript(A, "\n\r\n\n"), ...stopNotice() });
add("a last line cut off", { ...read(A), ...transcript(A, `${lines(step())}{"step_index":2,"type":"PLA`), ...stopNotice() });
add("a last line without its newline", { ...read(A), ...transcript(A, json(step())), ...stopNotice() });
add("a last line with empty lines after it", { ...read(A), ...transcript(A, `${lines(step())}\n\r\n`), ...stopNotice() });
add("a last line that is no step", { ...read(A), ...transcript(A, lines(step(), { note: 1 })), ...stopNotice() });
add("a last line with null content", stopped(A, step({ content: null })));
add("a last line with a broken step index", stopped(A, step({ step_index: -1 })));
add("a long last line", stopped(A, step({ content: "x".repeat(100 * 1024) })));
add("a long last line after others", { ...read(A), ...transcript(A, lines(step({ step_index: 0 }), step({ content: "x".repeat(100 * 1024) }))), ...stopNotice() });
add("a last line longer than what is read", stopped(A, step({ content: "x".repeat(300 * 1024) })));
add("a transcript behind a link", { ...read(A), "kept.jsonl": lines(step()), ...stopNotice() }, { links: { [`${A}/${system}/logs/transcript.jsonl`]: "kept.jsonl" } });

const under = (parent, id, more = {}) => ({ ...record(id, more, parent) });
const reportedA = { ...child(A), ...report(A, BEFORE_STOP) };
add("reported, with its own child at work", { ...reportedA, ...under(A, B) });
add("reported, its own child killed", { ...reportedA, ...under(A, B, { state: "SUBAGENT_STATE_KILLED" }) });
add("reported, its own child reported", { ...reportedA, ...under(A, B), ...report(B, BEFORE_STOP, {}, A) });
add("reported, its own child instructed by the root", { ...reportedA, ...under(A, B), ...report(B, BEFORE_STOP, {}, A), ...instruct(B, AFTER_STOP) });
add("reported, a grandchild at work", { ...reportedA, ...under(A, B), ...report(B, BEFORE_STOP, {}, A), ...under(B, C) });
add("reported, its child's inbox cut off", { ...reportedA, ...under(A, B), [`${B}/${system}/messages/x.json`]: "{" });
add("reported, its own inbox of reports cut off", { ...reportedA, ...under(A, B), [`${A}/${system}/messages/x.json`]: "{" });
add("reported, its own child stopped", { ...reportedA, ...under(A, B), ...transcript(B, lines(step())), ...stopNotice("server restart") });
add("a launch still unread after the stop", { ...child(A), ...transcript(A, lines(step())), ...stopNotice() });
add("descendants too deep", {
  ...reportedA,
  ...under(A, B), ...report(B, BEFORE_STOP, {}, A),
  ...under(B, C), ...report(C, BEFORE_STOP, {}, B),
  ...under(C, "d0"), ...report("d0", BEFORE_STOP, {}, C),
  ...under("d0", "e0"), ...report("e0", BEFORE_STOP, {}, "d0"),
  ...under("e0", "f0"),
});
add("descendants as deep as is looked", {
  ...reportedA,
  ...under(A, B), ...report(B, BEFORE_STOP, {}, A),
  ...under(B, C), ...report(C, BEFORE_STOP, {}, B),
  ...under(C, "d0"), ...report("d0", BEFORE_STOP, {}, C),
  ...under("d0", "e0"),
});

add("a worker at work", { ...swarm(A), ...members({ monitor: worker(A) }) });
add("a worker that reported is still at work", { ...swarm(A), ...members({ monitor: worker(A) }), ...report(A, BEFORE_STOP) });
add("a worker parked on mentions", { ...swarm(A), ...members({ monitor: worker(A, { wake_mode: "mentions" }) }) });
add("a worker parked on anything", { ...swarm(A), ...members({ monitor: worker(A, { wake_mode: "anything" }) }) });
add("a worker that neither works nor waits", { ...swarm(A), ...members({ monitor: worker(A, { wake_mode: "idle" }) }) });
add("a worker with no wake mode", { ...swarm(A), ...members({ monitor: { conversation_id: A } }) });
add("a worker said to be killed", { ...swarm(A), ...members({ monitor: worker(A, { killed: true }) }) });
add("a worker wanted killed", { ...swarm(A), ...members({ monitor: worker(A, { desired_state: "KILLED" }) }) });
add("a worker in the killed phase", { ...swarm(A), ...members({ monitor: worker(A, { phase: "KILLED" }) }) });
add("a worker wanted stopped", { ...swarm(A), ...members({ monitor: worker(A, { desired_state: "STOPPED", wake_mode: "mentions" }) }) });
add("a stopped worker", { ...swarm(A), ...members({ monitor: worker(A, { phase: "STOPPED" }) }) });
add("a worker in another phase", { ...swarm(A), ...members({ monitor: worker(A, { phase: "STARTING" }) }) });
add("a killed record of a worker", { ...swarm(A), ...record(A, { state: "SUBAGENT_STATE_KILLED" }), ...members({ monitor: worker(A) }) });
add("a coordinator is a child", { ...child(A), ...members({ lead: worker(A, { role: "coordinator" }) }), ...report(A, BEFORE_STOP) });
add("a roster cut off", { ...child(A), ...members('{"members":{"mon') });
add("a roster with a wrong field", { ...swarm(A), ...members({ monitor: worker(A, { killed: "no" }), other: worker(B) }) });
add("a roster with a null", { ...swarm(A), ...members({ monitor: worker(A, { role: null }) }) });
add("a roster whose members are a list", { ...swarm(A), ...members('{"members":[]}') });
add("a roster with no members", { ...swarm(A), ...members("{}") });
add("a member with no conversation", { ...child(A), ...members({ monitor: { wake_mode: "working" } }) });
add("a worker listed twice", { ...swarm(A), ...members({ monitor: worker(A), again: worker(A, { wake_mode: "idle" }) }) });
add("a worker whose launch is invoke_subagent", { ...child(A), ...members({ monitor: worker(A) }) });
add("a child whose launch is swarm but no worker", swarm(A));
const pair = (first, second) => ({
  ...swarm(A, { args: json({ action: "add", name: "m", n: 2 }) }),
  ...swarm(B, { args: json({ action: "add", name: "m", n: 2 }) }),
  ...members({ one: worker(A, first), two: worker(B, second) }),
});
add("two workers of one launch, one parked", pair({ wake_mode: "mentions" }, {}));
add("two workers of one launch, the other parked", pair({}, { wake_mode: "mentions" }));
add("two workers of one launch, both parked", pair({ wake_mode: "mentions" }, { wake_mode: "anything" }));
const cancelled = step({ status: "CANCELED" });
const readWorker = { ...swarm(A), ...receipts(A, json({ launch: true })) };
add("a cancelled worker after a stop", { ...readWorker, ...members({ monitor: worker(A) }), ...transcript(A, lines(cancelled)), ...stopNotice() });
add("a cancelled worker with no stop", { ...readWorker, ...members({ monitor: worker(A) }), ...transcript(A, lines(cancelled)) });
add("a finished step of a worker after a stop", { ...readWorker, ...members({ monitor: worker(A) }), ...transcript(A, lines(step())), ...stopNotice() });
add("a cancelled worker woken since", { ...readWorker, ...members({ monitor: worker(A) }), ...transcript(A, lines(cancelled)), ...stopNotice(), ...instruct(A, AFTER_STOP) });
add("a parked worker after a stop", { ...readWorker, ...members({ monitor: worker(A, { wake_mode: "mentions" }) }), ...transcript(A, lines(cancelled)), ...stopNotice() });
add("a parked worker beside a child at work", { ...swarm(A, { call: "w" }), ...child(B, { call: "c" }), ...members({ monitor: worker(A, { wake_mode: "mentions" }) }) });

add("two workers of one launch, one killed", pair({ killed: true }, {}));
add("two workers of one launch, both killed", pair({ killed: true }, { phase: "KILLED" }));
add("two workers of one launch, one killed and one parked", pair({ killed: true }, { wake_mode: "mentions" }));
add("two workers of one launch, one stopped and one idle", pair({ phase: "STOPPED" }, { wake_mode: "idle" }));
add("a killed worker with no inbox", members({ monitor: worker(A, { killed: true }) }));

const system_message = (content) => transcript(ROOT, lines(step({ step_index: 0 }), step({ type: "SYSTEM_MESSAGE", content })));
add("a system message of high priority at the end", system_message("[Message] priority=MESSAGE_PRIORITY_HIGH done"));
add("a system message of low priority at the end", system_message("[Message] priority=MESSAGE_PRIORITY_LOW done"));
add("a system message of both priorities at the end", system_message("priority=MESSAGE_PRIORITY_LOW priority=MESSAGE_PRIORITY_HIGH"));
add("a system message of no priority at the end", system_message("Go on"));
add("a system message with no content at the end", system_message(undefined));
add("a system message with null content at the end", system_message(null));
add("an empty system message at the end", system_message(""));
add("a system message answered", transcript(ROOT, lines(step({ type: "SYSTEM_MESSAGE" }), step({ step_index: 2 }))));
const waiting = (priority) => message(ROOT, "w", { id: "w", sender: A, priority, timestamp: AFTER_STOP });
add("a wake waiting for the root", waiting("MESSAGE_PRIORITY_HIGH"));
add("a low message waiting for the root", waiting("MESSAGE_PRIORITY_LOW"));
add("a wake the root has read", { ...waiting("MESSAGE_PRIORITY_HIGH"), ...receipts(ROOT, json({ w: true })) });
add("a wake with receipts cut off", { ...waiting("MESSAGE_PRIORITY_HIGH"), ...receipts(ROOT, "{") });
add("a wake with receipts cut off, and a system message", { ...waiting("MESSAGE_PRIORITY_HIGH"), ...receipts(ROOT, "{"), ...system_message("Go on") });
add("a message cut off beside a wake", { ...waiting("MESSAGE_PRIORITY_HIGH"), [`${ROOT}/${system}/messages/x.json`]: "{" });

// What each case is asked about its launching calls.
const CALLS = ["call_child", "call_a", "call_b", "a", "b", "w", "c"];
const queries = [
  { tasks: CALLS },
  { tasks: CALLS, sessions: { call_child: [A] } },
  { tasks: CALLS, sessions: { call_child: [A, B], w: ["not.an.id"] }, parked: ["call_child", "w"] },
  { tasks: ["call_child"], sessions: { call_child: [A] }, parked: ["call_child"] },
  { tasks: ["call_child"], sessions: { call_child: [A, B] }, parkedOnly: true },
  { tasks: [`swarm:${A}`, `swarm:${B}`] },
  { tasks: [] },
];

const bytes = (content) => {
  if (typeof content === "string") return Buffer.from(content);
  if (content.base64 !== undefined) return Buffer.from(content.base64, "base64");
  return Buffer.concat([Buffer.from(content.head), Buffer.alloc(content.pad, " ")]);
};
function lay(profile, { files, links = {}, folders = [] }) {
  const brain = path.join(profile, "antigravity-acp", "brain");
  fs.mkdirSync(brain, { recursive: true });
  const at = (name) => {
    const file = path.join(brain, name);
    fs.mkdirSync(path.dirname(file), { recursive: true });
    return file;
  };
  for (const [name, content] of Object.entries(files)) fs.writeFileSync(at(name), bytes(content));
  for (const folder of folders) fs.mkdirSync(path.join(brain, folder), { recursive: true });
  for (const [name, target] of Object.entries(links)) fs.symlinkSync(path.join(brain, target), at(name));
}

const answered = [];
for (const it of cases) {
  const profile = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "agy-work-")));
  lay(profile, it);
  const where = { profileDirectory: profile, rootSessionId: it.root ?? ROOT };
  const children = await Effect.runPromise(Work.readAntigravityDetachedChildrenAtWork(where));
  const reply = await Effect.runPromise(
    Work.readAntigravityPendingReply({ profileDirectory: profile, sessionId: where.rootSessionId }),
  );
  const asked = [];
  for (const query of queries) {
    const said = await Effect.runPromise(
      Work.readAntigravityChildrenAtWork({
        ...where,
        toolCallIds: query.tasks,
        childSessionIds: new Map(Object.entries(query.sessions ?? {})),
        parkedChildrenOnly: query.parkedOnly === true,
        parkedTaskIds: query.parked ?? [],
      }),
    );
    asked.push([said.atWork, said.parked, said.ended, Object.fromEntries(said.workerIds ?? [])]);
  }
  fs.rmSync(profile, { recursive: true, force: true });
  answered.push({ ...it, root: it.root ?? ROOT, children, reply, asked });
}
const written = JSON.stringify({ queries, cases: answered }, null, 1);
fs.writeFileSync(path.join(crate, "tests/fixtures/at-work.json"), `${written}\n`);
const spared = answered.filter((it) => it.children.some((child) => !child.parked));
const replies = answered.filter((it) => it.reply);
console.log(`${answered.length} cases, in ${spared.length} of them work goes on, in ${replies.length} a reply is due`);

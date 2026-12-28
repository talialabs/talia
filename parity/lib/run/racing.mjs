// Events that two writers store at the same time, each in its own order. A
// scenario names the types whose place among the others says nothing:
//
//   racing: { "provider-session.updated": "why" }
//
// Everything about such an event is still compared, and its order among those
// of its type in one thread, but not where it stands between the others. So the
// numbers that count events are left out for the whole scenario.
const LEFT_OUT = "<racing>";

import { readFileSync } from "node:fs";

// What is written for one run says nothing about when another's is, nor does a
// tool call's about the run itself.
const writer = ({ runId = "", kind = "" } = {}) => `${runId} ${kind}`;

const byWriter = (events, payloadOf) =>
  events.map((event) => [writer(payloadOf(event)), event]).sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)).map(([, event]) => event);

// Two racing types say nothing about each other either, so each comes by itself.
const last = (items, typeOf, types, payloadOf) => {
  const races = (item) => types.has(typeOf(item));
  const racing = [...types].flatMap((type) => byWriter(items.filter((item) => typeOf(item) === type), payloadOf));
  return [...items.filter((item) => !races(item)), ...racing];
};

// An event's own number in a stream, and a snapshot's number of the events before it.
const uncounted = (item) =>
  ["sequence", "snapshotSequence"].reduce((out, key) => (out && key in out ? { ...out, [key]: LEFT_OUT } : out), item);

function settled(record, types) {
  const { value } = record;
  if (record.kind === "stream") {
    const items = last(value.items, (item) => (item?.kind === "event" ? item.event.type : undefined), types, (item) => item.event.payload);
    return { ...record, value: { ...value, items: items.map(uncounted) } };
  }
  if (record.label === "event order") {
    const names = value.map((line) => line.split(" ")[1]);
    return { ...record, value: last(names, (name) => name, types, () => undefined) };
  }
  if (record.kind === "event") {
    const events = value.map((event) => ({ ...event, stream_version: LEFT_OUT }));
    const races = types.has(record.label.replace(/^event /, ""));
    return { ...record, value: races ? byWriter(events, (event) => event.payload_json) : events, unordered: races };
  }
  if (record.label === "db orchestration_v2_command_receipts" || record.label === "db orchestration_command_receipts") {
    if (!Array.isArray(value)) return record;
    return { ...record, value: value.map((receipt) => ({ ...receipt, result_sequence: LEFT_OUT })) };
  }
  return record;
}

// Whether a text and the turn item that mirrors it reach a client as one delta
// or as two depends on whether the server read both events in one go. Always
// compared as two, with their times always there.
function apart(item) {
  if (item?.kind !== "text-delta") return [item];
  const { mirrorItemId, mirrorUpdatedAt, ...delta } = item;
  delta.updatedAt ??= delta.occurredAt;
  if (!mirrorItemId) return [delta];
  const mirror = { ...delta, target: "turn-item", id: mirrorItemId, updatedAt: mirrorUpdatedAt ?? delta.updatedAt };
  return [{ ...delta, sequence: delta.sequence - 1 }, mirror];
}

const unbatched = (record) =>
  record.kind === "stream" && Array.isArray(record.value.items)
    ? { ...record, value: { ...record.value, items: record.value.items.flatMap(apart) } }
    : record;

/** The records of a side as they are compared. */
export function withoutRaces(side, racing) {
  const records = side.records.map(unbatched);
  if (!racing) return { ...side, records };
  const types = new Set(Object.keys(racing));
  return { ...side, records: records.map((record) => settled(record, types)) };
}

// Refs of the project that upstream has or lacks by how fast it is. A scenario
// names how their names end, with the reason:
//
//   racingRefs: { "/ordinal/0": "why" }
export function withoutRacingRefs(side, racing) {
  if (!racing) return side;
  const ends = Object.keys(racing);
  const stays = (ref) => !ends.some((end) => ref.split(" ")[0].endsWith(end));
  const records = side.records.map((record) =>
    record.label === "project" ? { ...record, value: { ...record.value, refs: record.value.refs.filter(stays) } } : record);
  return { ...side, records };
}

// Questions the server asks an agent by itself, at the same moment, neither
// waiting for the other. A scenario names them, with the reason:
//
//   racingRequests: { "thread/sample": "why" }
//
// Only the order of such questions that directly follow each other is left out:
// what they ask, how many there are, and what stands around them is compared.
export function withoutRacingRequests(side, racing) {
  if (!racing) return side;
  const races = (entry) => entry.method !== undefined && Object.hasOwn(racing, entry.method);
  const sorted = (entries) => {
    const out = [];
    let together = [];
    const flush = () => {
      out.push(...together.sort((a, b) => (a.method < b.method ? -1 : a.method > b.method ? 1 : 0)));
      together = [];
    };
    for (const entry of entries) {
      if (races(entry)) together.push(entry);
      else {
        flush();
        out.push(entry);
      }
    }
    flush();
    return out;
  };
  const records = side.records.map((record) =>
    record.label === "codex conversations" ? { ...record, value: record.value.map(sorted) } : record);
  return { ...side, records };
}

// Keys that talia writes and the pinned upstream does not have, on purpose. A
// scenario names them with the reason, as it does with `racing`, and everything
// else is compared as ever. Only a test in the crate says that the key is there.
// What a turn item says for the redesign (rows 52 to 54) is known everywhere, by
// the item's type: files and pull requests have `additions` upstream too, which
// are compared. talia-timeline compares the values with the redesign's own.
const ON_ITEMS = { file_change: ["additions", "deletions"], command_execution: ["failedTestCount"] };
const stripped = (value, keys) => {
  if (Array.isArray(value)) return value.map((item) => stripped(item, keys));
  if (value === null || typeof value !== "object") return value;
  const own = ON_ITEMS[value.type] ?? [];
  const kept = Object.entries(value).filter(([key]) => !keys.has(key) && !own.includes(key));
  return Object.fromEntries(kept.map(([key, item]) => [key, stripped(item, keys)]));
};

/** talia's side without the keys it adds. */
export function withoutAdded(side, adds) {
  const keys = new Set(Object.keys(adds));
  return { ...side, records: side.records.map((record) => ({ ...record, value: stripped(record.value, keys) })) };
}

// The one sentence that upstream gives every agent and talia does not, on purpose: talia sends feedback to nobody,
// so agents are not offered `t3_feedback` (docs/running.md). Taken out of both sides, so that upstream can still be
// compared with itself; that talia does not list the tool is tested in talia-mcp.
const NOT_OFFERED = /\n?Use `t3_feedback` only when the user asks you to send T3 feedback\./g;
const unsaid = (value) => {
  if (typeof value === "string") return value.replace(NOT_OFFERED, "");
  if (Array.isArray(value)) return value.map(unsaid);
  if (value === null || typeof value !== "object") return value;
  return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, unsaid(item)]));
};

// What an agent is told: talia calls itself and its tools by its own names there (talia-agent-names), and says in one
// sentence whose they are and in one when to ask the person. Both sides are read in talia's names. Everything else, the wire and what is stored, has
// upstream's names on both sides and is compared as it is, but for two things that follow from what an agent is told:
// the texts for agents that are stored too (SAID_TO_AGENTS), and how many bytes of texts Claude was sent.
const TOLD = /^(?:claude|codex|agy) conversations$|^claude one-shot calls$|^(?:what|how) .* (?:asked|told|sent|given|read|wrote)\b|^the servers opencode was told of$/;
const TOOLS = new Map(
  readFileSync(new URL("../../../crates/talia-agent-names/data/tools.txt", import.meta.url), "utf8")
    .split("\n")
    .filter((line) => line.includes(" "))
    .map((line) => line.split(" ")),
);
const WHOSE =
  "(?:The tools of the MCP server `talia` are talia's own,|When you cannot go on without a decision that only the user can make,)[^\n]*";
const WHOSE_TOOLS = new RegExp(`\n\n${WHOSE}|\n${WHOSE}\n|${WHOSE}\n\n`, "g");
const inTalias = (text) =>
  text
    .replace(WHOSE_TOOLS, "")
    // talia says how to ask, where upstream says only that the user is to be asked.
    .replace(/\botherwise ask the user(?=[,.])/g, "otherwise ask the user with your question tool if you have one")
    .replace(/\bOtherwise ask the user first(?=\.)/g, "Otherwise ask the user first, with your question tool if you have one")
    .replace(/\bmcp__t3-code(?=(?:-direct)?__)|\bmcp_servers\.t3-code\b/g, (name) => name.replace("t3-code", "talia"))
    .replace(/\bt3_[a-z_]+/g, (name) => TOOLS.get(name) ?? (name.endsWith("_") ? name.slice(3) : name))
    .replace(/\bt3_code_(?=\w+)/g, "talia_")
    .replace(/(?<![\w.-]|(?<!\/mcp)\/)t3-code(?=-direct|-[0-9a-f]{16}|(?![\w-]))/g, "talia")
    .replace(/(?<![\w.])T3(?: Code)?(?![\w-])(?! for GitHub)/g, "talia");
const renamed = (value) => {
  if (typeof value === "string") return inTalias(value);
  if (Array.isArray(value)) return value.map(renamed);
  if (value === null || typeof value !== "object") return value;
  return Object.fromEntries(Object.entries(value).map(([key, item]) => [inTalias(key), renamed(item)]));
};

// Whole texts for an agent, or by one, by how they begin: what was said before in the thread, what happened while it was
// away, why a command was refused (an agent repeats it), and Codex asking whether it may use a tool.
const SAID_TO_AGENTS = new RegExp(
  [
    "Provider context handoff\\. ",
    "Note: the (?:T3|talia) server restarted, ",
    "(?:It did not run: )?The active (?:T3|talia) runtime policy ",
    "Allow the (?:t3-code|talia) MCP server to run tool ",
  ]
    .map((start) => `^${start}`)
    .join("|"),
);
const mapped = (value, change) => {
  if (Array.isArray(value)) return value.map((item) => mapped(item, change));
  if (value === null || typeof value !== "object") return change(value);
  return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, change(mapped(item, change), key)]));
};

// `claudeAttachmentBudget.bytesUsed` is the sum of the messages a session was sent, as JSON, over all of its processes.
// Each sum of a side, with what it is once the messages are in talia's names: worked out and not let pass, so that a
// wrong sum still shows.
const bytes = (text) => Buffer.byteLength(JSON.stringify(text));
export function sentBytes(records) {
  const sums = new Map();
  const sessions = new Map();
  for (const conversation of records.find(({ label }) => label === "claude conversations")?.value ?? []) {
    const args = conversation.find((entry) => entry.args)?.args ?? [];
    const session = args.map((arg) => /^--(?:resume|session-id)=(.+)$/.exec(arg)?.[1]).find(Boolean);
    let [sum, now] = sessions.get(session) ?? [0, 0];
    for (const { prompt } of conversation.filter((entry) => entry.prompt !== undefined)) {
      sum += bytes(prompt);
      now += bytes(inTalias(prompt));
      if (sum !== now) sums.set(sum, now);
    }
    sessions.set(session, [sum, now]);
  }
  return sums;
}

// Rules that talia has beyond upstream's. Two only forbid: a thread of OpenCode may not call the server's own tools under
// the names of other threads, as upstream says too, and as an older version named them; and Claude is not given a server
// that has the name which talia's had. And a thread of OpenCode reads the attachments its messages name without a question,
// and changes them only with one.
const isOwnRule = (rule) => {
  const [what, where, effect] = [rule?.permission ?? rule?.action, rule?.pattern ?? rule?.resource, rule?.effect ?? rule?.action];
  if (what === "talia-????????????????_*") return effect === "deny";
  if (typeof where !== "string" || !where.endsWith("/attachments/*")) return false;
  return (what === "external_directory" && effect === "allow") || (what === "edit" && effect === "ask");
};
const FORMER = '{"serverName":"t3-code"}';
const withoutFormer = (text) =>
  text.replace(`"deniedMcpServers":[${FORMER}],`, "").replace(`"deniedMcpServers":[${FORMER}]`, "").replace(`,${FORMER}]`, "]");
const withoutOwnRules = (value) =>
  mapped(value, (item, key) => {
    if ((key === "permissions" || key === "permission") && Array.isArray(item)) return item.filter((rule) => !isOwnRule(rule));
    return typeof item === "string" ? withoutFormer(item) : item;
  });

/** A side with what its agents were told in talia's names. */
export function inTaliasNames(side) {
  const sums = sentBytes(side.records);
  const stored = (value, key) => {
    if (key === "bytesUsed") return sums.get(value) ?? value;
    // An approval's card has the server's name beside Codex's question.
    return typeof value === "string" && (key === "appName" || SAID_TO_AGENTS.test(value)) ? inTalias(value) : value;
  };
  const read = (record) => (TOLD.test(record.label) ? renamed(withoutOwnRules(record.value)) : mapped(record.value, stored));
  return { ...side, records: side.records.map((record) => ({ ...record, value: read(record) })) };
}

/** A side without what talia leaves out of the agents' instructions. */
export const withoutFeedback = (side) => ({
  ...side,
  records: side.records.map((record) => ({ ...record, value: unsaid(record.value) })),
});

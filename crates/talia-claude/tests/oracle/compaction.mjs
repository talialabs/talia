// Records what upstream reads out of Claude's transcripts for a compaction in
// the background, into tests/fixtures/compaction.json: made-up sessions, each
// with a compacted copy and the work that followed the cut. The sessions are
// drawn from a seed, so a second run shows no difference.
import * as fs from "node:fs";
import { adapters, crate, exposing, load } from "./upstream.mjs";

exposing(`${adapters}/ClaudeAdapter.ts`, ["claudeRetainedBudget"]);
const upstream = await load(`${adapters}/claudePreparedCompaction.ts`);
const { claudeRetainedBudget } = await load(`${adapters}/ClaudeAdapter.ts`);

let state = 1;
const seed = (value) => (state = value);
// mulberry32
const random = () => {
  state = (state + 0x6d2b79f5) | 0;
  let t = Math.imul(state ^ (state >>> 15), 1 | state);
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
};
const chance = (odds) => random() < odds;
const pick = (list) => list[Math.floor(random() * list.length)];

/** A session that entries are added to, one step at a time. */
function session(rare) {
  const entries = [];
  let count = 0;
  let head = null;
  const id = (prefix) => `${prefix}${(count += 1)}`;
  const time = () => `2026-01-01T00:00:${String(Math.floor(random() * 6)).padStart(2, "0")}Z`;
  const entry = (fields, parent = head) => ({
    uuid: id("u"),
    parentUuid: parent,
    sessionId: "src",
    timestamp: time(),
    ...fields,
  });
  const chain = (fields, parent) => {
    const added = entry(fields, parent);
    entries.push(added);
    head = added.uuid;
    return added;
  };
  const says = (content, stop = "end_turn", message = id("m")) => ({
    type: "assistant",
    message: { id: message, content, stop_reason: stop },
  });
  const call = (tool) => ({ type: "tool_use", id: tool, name: "Bash", input: {} });
  const result = (tool) => ({
    type: "user",
    message: { content: [{ type: "tool_result", tool_use_id: tool, content: "out" }] },
  });
  const steps = {
    prompt: () => chain({ type: "user", message: { content: "Do it" } }),
    text: () => chain(says([{ type: "text", text: "Done" }])),
    tool: () => {
      const tool = id("t");
      chain(says([call(tool)], "tool_use"));
      if (chance(0.9)) chain({ ...result(tool), toolUseResult: { stdout: "out" } });
    },
    background: () => {
      const tool = id("t");
      chain(says([call(tool)], "tool_use"));
      chain({ ...result(tool), toolUseResult: { backgroundTaskId: "b1", stdout: "" } });
    },
    parallel: () => {
      const message = id("m");
      const [one, two] = [id("t"), id("t")];
      const first = chain(says([call(one)], "tool_use", message));
      const second = chain(says([call(two)], "tool_use", message));
      const resultOfFirst = entry(result(one), first.uuid);
      const resultOfSecond = entry(result(two), chance(0.2) ? first.uuid : second.uuid);
      const written = chance(0.5) ? [resultOfFirst, resultOfSecond] : [resultOfSecond, resultOfFirst];
      if (chance(0.15)) written.pop();
      entries.push(...written);
      head = pick(written).uuid;
    },
    sidechain: () => entries.push(entry({ ...says([{ type: "text", text: "side" }]), isSidechain: true })),
    progress: () => {
      const added = entry({ type: "progress", data: { note: "p" } });
      entries.push(added);
      if (chance(0.5)) head = added.uuid;
    },
    snapshot: () => entries.push({ type: "file-history-snapshot", data: {} }),
    rewind: () => {
      const earlier = entries.filter((added) => added.uuid && !added.isSidechain);
      if (earlier.length > 0) head = pick(earlier).uuid;
    },
    compacted: () => {
      chain({ type: "system", subtype: "compact_boundary", compactMetadata: {} });
      chain({ type: "user", isCompactSummary: true, message: { content: "Summary" } });
    },
    queued: () => chain({ type: "attachment", attachment: { type: "queued_command", prompt: "Also this" } }),
    orphan: () => chain({ type: "user", message: { content: "Lost" } }, "nowhere"),
    stray: () => chain(result("t999")),
    other: () => chain({ type: "user", sessionId: "elsewhere", message: { content: "Theirs" } }),
  };
  const common = ["prompt", "text", "text", "tool", "tool", "parallel"];
  const unusual = ["sidechain", "progress", "snapshot", "rewind", "background", ...rare];
  return {
    entries,
    step: (name) => steps[name](),
    add: (number) => {
      for (let made = 0; made < number; made += 1) steps[pick(chance(0.8) ? common : unusual)]();
    },
  };
}

/** The fork of `source` at `cut`, after `/compact` ran on it. */
function copyOf(source, cut, odd) {
  const kept = [];
  for (const entry of source) {
    if (entry.uuid !== undefined && !entry.isSidechain) kept.push(entry);
    if (entry.uuid === cut) break;
  }
  const renamed = new Map(kept.map((entry, index) => [entry.uuid, `c${index + 1}`]));
  const rows = kept.map((entry) => ({
    ...entry,
    uuid: renamed.get(entry.uuid),
    parentUuid: renamed.get(entry.parentUuid) ?? null,
    sessionId: "copy",
    forkedFrom: { sessionId: "src", messageUuid: entry.uuid },
  }));
  let head = rows.at(-1)?.uuid ?? null;
  const add = (fields) => {
    const uuid = `k${rows.length}`;
    rows.push({ uuid, parentUuid: head, sessionId: "copy", ...fields });
    head = uuid;
    return uuid;
  };
  const is = (name) => odd.includes(name);
  if (!is("untitled")) {
    rows.push({ type: "custom-title", customTitle: upstream.CLAUDE_COMPACTION_TITLE, sessionId: "copy" });
  }
  if (is("renamed")) rows.push({ type: "custom-title", customTitle: "Mine", sessionId: "copy" });
  if (is("notified")) {
    rows.push({ type: "queue-operation", operation: "enqueue", content: "<task-notification>b1</task-notification>", sessionId: "copy" });
    add({
      type: "user",
      origin: { kind: "task-notification" },
      promptSource: "system",
      queueTranscriptOnly: true,
      message: { content: "<task-notification>b1</task-notification>" },
    });
  }
  if (is("enqueued-twice")) {
    rows.push({ type: "queue-operation", operation: "enqueue", content: "more work", sessionId: "copy" });
  }
  rows.push({
    type: "queue-operation",
    operation: "enqueue",
    ...(is("stripped") ? {} : { content: "/compact" }),
    sessionId: "copy",
  });
  let synthetic;
  if (is("synthetic") || is("cancelled")) {
    synthetic = add({
      type: "assistant",
      message: {
        model: "<synthetic>",
        stop_reason: "stop_sequence",
        content: [{ type: "text", text: "No response requested." }],
      },
    });
  }
  if (is("worked")) add({ type: "assistant", message: { id: "w", content: [{ type: "text", text: "I did" }] } });
  if (is("queued")) add({ type: "attachment", attachment: { type: "queued_command" } });
  if (is("cancelled")) return rows;
  if (!is("no-boundary")) {
    const before = rows.filter((row) => row.forkedFrom).slice(-2).map((row) => row.uuid);
    const metadata = is("preserved")
      ? { preservedMessages: { uuids: before } }
      : is("preserved-all")
        ? { preservedMessages: { allUuids: before, uuids: [] } }
        : is("preserved-gone")
          ? { preservedMessages: { uuids: [...before, "gone"] } }
          : is("segment")
            ? { preservedSegment: { headUuid: "x" } }
            : {};
    add({ type: "system", subtype: "compact_boundary", logicalParentUuid: synthetic ?? head, compactMetadata: metadata });
  }
  if (!is("no-summary")) add({ type: "user", isCompactSummary: true, message: { content: "Summary" } });
  add({ type: "user", rowSource: "local", message: { content: "<command-name>/compact</command-name>" } });
  add({ type: "user", message: { content: "<local-command-stdout>Compacted</local-command-stdout>" } });
  if (is("typed")) add({ type: "user", message: { content: "And now this" } });
  if (chance(0.3)) rows.push({ type: "last-prompt", leafUuid: head, sessionId: "copy" });
  return rows;
}

const text = (rows) => rows.map((row) => JSON.stringify(row)).join("\n") + "\n";

function read(input, options) {
  const reader = upstream.claudeTranscriptReader(options);
  const bytes = Buffer.from(input);
  // In pieces, so that a line is put together from several.
  for (let at = 0; at < bytes.length; at += 97) reader.push(bytes.subarray(at, at + 97));
  return reader.end();
}

const uuids = (entries) => entries.map((entry) => entry.uuid ?? null);

function record(name, source, copy, cut, cursor, live = true) {
  const parsed = read(source, { live, keepAfter: cut ?? undefined, digest: true });
  const copied = read(copy);
  let made = 0;
  const tail =
    cut === null || !copied.entries
      ? undefined
      : upstream.claudePreparedCompactionTail({
          source: parsed.entries,
          settledCursor: cursor,
          copy: copied.entries,
          sourceSessionId: "src",
          copySessionId: "copy",
          cutPoint: cut,
        });
  const lines = copy.split("\n").filter((line) => line.includes('"backgroundTaskId"'));
  return {
    name,
    source,
    copy,
    cut,
    cursor,
    live,
    expected: {
      entries: parsed.entries?.length ?? null,
      backgroundTasks: parsed.backgroundTasks,
      endsWithNewline: parsed.endsWithNewline,
      digest: parsed.digest,
      cutPoint: upstream.claudeCompactionCutPoint(parsed.entries) ?? null,
      unused: [
        upstream.isUnusedClaudeCompaction(copied.entries),
        upstream.isUnusedClaudeCompaction(copied.entries, cut ?? undefined),
      ],
      tail:
        tail === undefined
          ? null
          : {
              size: tail.size,
              lines: tail.lines(() => `n${(made += 1)}`),
              retained: tail.retained === undefined ? null : uuids(tail.retained),
              budget: tail.retained === undefined ? null : claudeRetainedBudget(tail.retained),
            },
      detached: lines.map((line) => upstream.detachClaudeCompactionTask(line, "src")),
    },
  };
}

const oddities = [
  "untitled",
  "renamed",
  "notified",
  "enqueued-twice",
  "stripped",
  "synthetic",
  "cancelled",
  "worked",
  "queued",
  "preserved",
  "preserved-all",
  "preserved-gone",
  "segment",
  "no-boundary",
  "no-summary",
  "typed",
];

const rareSteps = ["compacted", "queued", "orphan", "stray", "other"];

function drawn(number) {
  seed(1000 + number);
  const made = session(chance(0.3) ? [pick(rareSteps)] : []);
  made.add(1 + Math.floor(random() * 6));
  const cut = upstream.claudeCompactionCutPoint(made.entries.map((entry) => structuredClone(entry))) ?? null;
  const odd = [];
  if (chance(0.45)) odd.push(pick(oddities));
  if (chance(0.15)) odd.push(pick(oddities));
  const copy = cut === null ? [] : copyOf(made.entries, cut, odd);
  made.add(Math.floor(random() * 5));
  const known = made.entries.filter((entry) => entry.uuid !== undefined);
  const cursor = chance(0.5) ? null : chance(0.1) ? "gone" : pick(known).uuid;
  let source = text(made.entries);
  if (chance(0.05)) source += '{"type":"user","uu';
  if (chance(0.03)) source = `not json\n${source}`;
  if (chance(0.03)) source = `\ufeff${source}`;
  return record(`drawn-${number} ${odd.join(" ")}`.trim(), source, text(copy), cut, cursor);
}

/** One session for each oddity of a copy, with a tail that fits. */
function named(odd, index) {
  seed(index + 7);
  const made = session([]);
  for (const step of ["prompt", "tool", "background", "text"]) made.step(step);
  const cut = made.entries.at(-1).uuid;
  const copy = copyOf(made.entries, cut, odd === "none" ? [] : [odd]);
  for (const step of ["prompt", "tool", "parallel", "text"]) made.step(step);
  const cursor = made.entries.at(-1).uuid;
  return record(`copy ${odd}`, text(made.entries), text(copy), cut, cursor);
}

/**
 * The rows of upstream's own two tests of these functions in
 * ClaudeAdapter.test.ts: "only accepts enqueues accounted for by the copy's own
 * /compact or task notification" and "cuts compaction only where every tool call
 * has its result and copies a self-contained tail".
 */
function upstreams() {
  const made = [];
  const notification =
    "<task-notification>\n<task-id>bg</task-id>\n<status>stopped</status>\n</task-notification>";
  const enqueue = (content) => ({ type: "queue-operation", operation: "enqueue", content });
  const system = {
    type: "user",
    uuid: "n1",
    parentUuid: "c1",
    isSidechain: false,
    origin: { kind: "task-notification" },
    promptSource: "system",
    queueTranscriptOnly: true,
    message: { role: "user", content: notification },
  };
  const unlabelled = { type: "queue-operation", operation: "enqueue", sessionId: "copy" };
  const command = {
    type: "user",
    sessionId: "copy",
    rowSource: "local",
    message: { role: "user", content: "<command-name>/compact</command-name>\n" },
  };
  const prompt = `${notification}\nWhat causes this message?`;
  const inherited = { ...system, uuid: "n0", forkedFrom: { messageUuid: "s0" } };
  const enqueued = {
    "stripped": [unlabelled, command],
    "stripped alone": [unlabelled],
    "stripped, the command copied": [unlabelled, { ...command, forkedFrom: {} }],
    "stripped, the command elsewhere": [unlabelled, { ...command, sessionId: "other" }],
    "stripped twice": [unlabelled, command, unlabelled],
    "compact then stripped": [enqueue("/compact"), command, unlabelled],
    "notified": [enqueue(notification), enqueue("/compact"), system],
    "a prompt with a notification": [enqueue(prompt), enqueue("/compact")],
    "notified once more": [enqueue(notification), enqueue("/compact"), system, enqueue(notification)],
    "an inherited notification": [inherited, enqueue(notification), enqueue("/compact")],
  };
  for (const [name, rows] of Object.entries(enqueued)) {
    const copy = [
      { type: "custom-title", customTitle: upstream.CLAUDE_COMPACTION_TITLE, sessionId: "copy" },
      { type: "user", uuid: "c1", parentUuid: null, forkedFrom: { messageUuid: "s1" } },
      ...rows,
    ];
    made.push(record(`upstream enqueue ${name}`, "", text(copy), "s1", null));
  }

  const line = (uuid, parentUuid, type, content, stopReason) =>
    JSON.stringify({
      type,
      uuid,
      parentUuid,
      sessionId: "src",
      isSidechain: false,
      message:
        type === "user"
          ? { role: "user", content }
          : { role: "assistant", content, stop_reason: stopReason ?? null },
    });
  const use = (id) => ({ type: "tool_use", id, name: "Bash", input: {} });
  const res = (id) => ({ type: "tool_result", tool_use_id: id, content: "ok" });
  const parallel = [
    line("u0", null, "user", "Hi"),
    line("a0", "u0", "assistant", [{ type: "text", text: "Hello" }], "end_turn"),
    line("u1", "a0", "user", "Run both"),
    line("a1", "u1", "assistant", [use("tool-a"), use("tool-b")], "tool_use"),
    line("r1", "a1", "user", [res("tool-a")]),
  ];
  const finished = [
    ...parallel,
    line("r2", "r1", "user", [res("tool-b")]),
    line("a2", "r2", "assistant", [{ type: "text", text: "Both ran" }], "end_turn"),
  ];
  const steers = ["first", "second"].map((prompt) =>
    JSON.stringify({
      type: "attachment",
      uuid: prompt,
      parentUuid: "a2",
      sessionId: "src",
      attachment: { type: "queued_command", prompt },
    }),
  );
  const withId = (raw, id) => {
    const entry = JSON.parse(raw);
    return JSON.stringify({ ...entry, message: { ...entry.message, id } });
  };
  const branched = [
    ...parallel.slice(0, 3),
    withId(line("b1", "u1", "assistant", [use("tool-c")], "tool_use"), "msg-b"),
    withId(line("b2", "b1", "assistant", [use("tool-d")], "tool_use"), "msg-b"),
    withId(line("b3", "b2", "assistant", [use("tool-e")], "tool_use"), "msg-b"),
    line("rd", "b2", "user", [res("tool-d")]),
    line("re", "b3", "user", [res("tool-e")]),
    line("rc", "b1", "user", [res("tool-c")]),
    line("a3", "rc", "assistant", [{ type: "text", text: "All ran" }], "end_turn"),
  ];
  const [rd, re, rc] = branched.slice(6, 9);
  const done = (uuid, parent) =>
    line(uuid, parent, "assistant", [{ type: "text", text: "Done" }], "end_turn");
  const sibling = withId(line("x2", "x1", "assistant", [use("tool-x")], "tool_use"), "msg-x");
  const sources = {
    "parallel unfinished": [parallel],
    "parallel finished": [finished],
    "settled cursor missing": [finished.slice(0, 2), "a0", "a2"],
    "steered": [[...finished, ...steers], "a0"],
    "half a line, being written": [[...finished, '{"type":"user"'], "a0"],
    "half a line": [[...finished, '{"type":"user"'], "a0", null, false],
    "cut at a result": [finished, "r1"],
    "tail unfinished": [parallel, "a0"],
    "branched": [branched, "a0"],
    "branched, one result": [[...branched.slice(0, 6), rc], "a0"],
    "branched, results out of order": [[...branched.slice(0, 6), rc, rd, re], "a0"],
    "a stale result": [
      [
        ...parallel.slice(0, 3),
        withId(line("s1", "u1", "assistant", [use("tool-s")], "tool_use"), "msg-s"),
        line("stale", "u1", "user", [res("tool-s")]),
        line("rs", "s1", "user", [res("tool-s")]),
        done("a4", "rs"),
      ],
      "a0",
    ],
    "a sibling written twice": [
      [
        ...parallel.slice(0, 3),
        withId(line("x1", "u1", "assistant", [use("tool-w")], "tool_use"), "msg-x"),
        sibling,
        sibling,
        line("rx", "x2", "user", [res("tool-x")]),
        line("rw", "x1", "user", [res("tool-w")]),
        done("a5", "rw"),
      ],
      "a0",
    ],
  };
  const copyAt = (cut) => [
    { type: "user", uuid: "c0", parentUuid: null, sessionId: "copy" },
    {
      type: "assistant",
      uuid: "c1",
      parentUuid: "c0",
      sessionId: "copy",
      forkedFrom: { sessionId: "src", messageUuid: cut },
    },
    { type: "system", subtype: "compact_boundary", uuid: "c2", parentUuid: null, sessionId: "copy" },
    { type: "user", uuid: "c3", parentUuid: "c2", isCompactSummary: true, sessionId: "copy" },
  ];
  for (const [name, [rows, cut, cursor, live]] of Object.entries(sources)) {
    // Without a cut of its own, a source is only asked where it can be cut.
    const at = cut ?? "a0";
    made.push(record(`upstream cut ${name}`, rows.join("\n"), text(copyAt(at)), at, cursor ?? null, live ?? true));
  }
  return made;
}

const cases = ["none", ...oddities].map(named);
cases.push(...upstreams());
for (let number = 0; number < 160; number += 1) cases.push(drawn(number));

fs.writeFileSync(
  `${crate}tests/fixtures/compaction.json`,
  `[\n${cases.map((one) => JSON.stringify(one)).join(",\n")}\n]\n`,
);
const some = (check) => cases.filter((one) => check(one.expected)).length;
console.log(
  `compaction: ${cases.length} cases, ${some((it) => it.cutPoint !== null)} with a cut, ${some((it) => it.tail !== null)} with a tail, ${some((it) => (it.tail?.size ?? 0) > 0)} of them with work in it, ${some((it) => it.unused[0])} unused, ${some((it) => !it.unused[0] && it.unused[1])} only for cleanup, ${some((it) => it.entries === null)} unreadable`,
);

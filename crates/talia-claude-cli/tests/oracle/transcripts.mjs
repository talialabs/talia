// Writes synthetic transcript files, runs the Agent SDK's own
// `getSessionMessages`, `getSubagentMessages` and `forkSession` on them, and
// records the files and what the SDK made of them.
//
// Run it with regenerate.sh; tests/it/transcripts.rs lays the same files out
// again and compares. Paths under the work folder, and the project folder
// names derived from them, are written as tokens.

import { execFileSync } from "node:child_process";
import * as fs from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import * as nodePath from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = nodePath.dirname(fileURLToPath(import.meta.url));
const upstream = process.env.TALIA_UPSTREAM;
if (!upstream) throw new Error("TALIA_UPSTREAM is not set; run `. scripts/upstream-env.sh`");
const serverRequire = createRequire(nodePath.join(upstream, "apps/server/package.json"));
const sdkPath = serverRequire.resolve("@anthropic-ai/claude-agent-sdk");
const sdkVersion = JSON.parse(
  fs.readFileSync(nodePath.join(nodePath.dirname(sdkPath), "package.json"), "utf8"),
).version;

const work = fs.realpathSync(fs.mkdtempSync(nodePath.join(tmpdir(), "talia-transcripts-")));
const config = nodePath.join(work, "config");
process.env.CLAUDE_CONFIG_DIR = config;
const sdk = await import(pathToFileURL(sdkPath).href);

// The project folders the cases use, by their names here.
const folders = [];
const noteFolder = (name, directory, suffix) => {
  if (!folders.some((folder) => folder.name === name)) {
    folders.push({ name, directory: nodePath.relative(work, directory), ...(suffix ? { suffix } : {}) });
  }
  return name;
};
const folderName = (directory) => directory.replace(/[^a-zA-Z0-9]/g, "-");
const ownFolder = (directory) => noteFolder(folderName(directory), directory);
let counter = 0;
const id = () => {
  counter += 1;
  return `00000000-0000-4000-8000-${String(counter).padStart(12, "0")}`;
};
const time = (n) => `2026-01-01T00:00:${String(n).padStart(2, "0")}.000Z`;
let clock = 0;

// Entry builders. `parent` is a uuid or null.
const session = { current: "" };
const user = (uuid, parent, content, extra = {}) => ({
  type: "user",
  uuid,
  parentUuid: parent,
  sessionId: session.current,
  timestamp: time(clock++),
  message: { role: "user", content },
  ...extra,
});
const assistant = (uuid, parent, content, extra = {}, message = {}) => ({
  type: "assistant",
  uuid,
  parentUuid: parent,
  sessionId: session.current,
  timestamp: time(clock++),
  message: { id: `msg-${uuid.slice(-4)}`, role: "assistant", model: "claude-opus-5-5", content, ...message },
  ...extra,
});
const text = (value) => [{ type: "text", text: value }];
const lines = (entries) => entries.map((entry) => (typeof entry === "string" ? entry : JSON.stringify(entry))).join("\n") + "\n";

const cases = [];
const sessionCase = (name, build, { lookupDir = "cwd", resumeAt } = {}) => {
  const sessionId = id();
  session.current = sessionId;
  const cwd = nodePath.join(work, "projects-cwd", name);
  fs.mkdirSync(cwd, { recursive: true });
  const folder = nodePath.join(config, "projects", ownFolder(fs.realpathSync(cwd)));
  fs.mkdirSync(folder, { recursive: true });
  const built = build(sessionId);
  fs.writeFileSync(nodePath.join(folder, `${sessionId}.jsonl`), lines(Array.isArray(built) ? built : built.entries));
  cases.push({ kind: "session", name, sessionId, dir: lookupDir === "cwd" ? cwd : null, resumeAt: resumeAt?.(built) ?? null });
  return { sessionId, cwd, folder };
};

// 1. A plain conversation.
sessionCase("linear", () => {
  const [u1, a1, u2, a2] = [id(), id(), id(), id()];
  return [user(u1, null, "hello"), assistant(a1, u1, text("hi")), user(u2, a1, text("again")), assistant(a2, u2, text("sure"))];
});

// 2. A rollback: a later branch from the first reply.
sessionCase("branch", () => {
  const [u1, a1, u2, a2, u3, a3] = [id(), id(), id(), id(), id(), id()];
  return [
    user(u1, null, "one"),
    assistant(a1, u1, text("1")),
    user(u2, a1, "two"),
    assistant(a2, u2, text("2")),
    user(u3, a1, "two again"),
    assistant(a3, u3, text("2'")),
  ];
});

// 3. Sidechains, progress, system entries, metadata lines, junk.
sessionCase("noise", () => {
  const [u1, p1, a1, s1, side, sys] = [id(), id(), id(), id(), id(), id()];
  return [
    { type: "summary", summary: "x", leafUuid: u1 },
    "not json",
    "",
    "   " + JSON.stringify(user(u1, null, "start")),
    { type: "progress", uuid: p1, parentUuid: u1, sessionId: session.current, timestamp: time(clock++), data: {} },
    assistant(a1, p1, text("reply")),
    user(side, a1, "side", { isSidechain: true }),
    { type: "system", uuid: sys, parentUuid: a1, subtype: "informational", sessionId: session.current, timestamp: time(clock++), content: "note" },
    { type: "custom-title", customTitle: "T", sessionId: session.current },
    user(s1, sys, "after system", { isMeta: true }),
  ];
});

// 4. One assistant message in fragments, with parallel tool calls.
sessionCase("fragments", () => {
  const [u1, f1, f2, r1, r2, a2] = [id(), id(), id(), id(), id(), id()];
  const message = { id: "msg-shared" };
  return [
    user(u1, null, "run both"),
    assistant(f1, u1, [{ type: "tool_use", id: "toolu_1", name: "Bash", input: {} }], {}, message),
    assistant(f2, f1, [{ type: "tool_use", id: "toolu_2", name: "Bash", input: {} }], {}, message),
    user(r1, f1, [{ type: "tool_result", tool_use_id: "toolu_1", content: "one" }], { sourceToolAssistantUUID: f1 }),
    user(r2, f2, [{ type: "tool_result", tool_use_id: "toolu_2", content: "two" }], { sourceToolAssistantUUID: f2 }),
    assistant(a2, r2, text("done")),
  ];
});

// 5. A compaction that keeps a segment.
sessionCase("compaction", () => {
  const [u1, a1, u2, a2, boundary, summary, a3] = [id(), id(), id(), id(), id(), id(), id()];
  return [
    user(u1, null, "old"),
    assistant(a1, u1, text("old reply")),
    user(u2, a1, "kept"),
    assistant(a2, u2, text("kept reply")),
    {
      type: "system",
      subtype: "compact_boundary",
      uuid: boundary,
      parentUuid: null,
      sessionId: session.current,
      timestamp: time(clock++),
      compactMetadata: { trigger: "auto", preservedSegment: { headUuid: u2, anchorUuid: summary, tailUuid: a2 } },
    },
    user(summary, boundary, "summary", { isCompactSummary: true }),
    assistant(a3, a2, text("after")),
  ];
});

// 6. A steer taken mid-turn, and one still queued after the leaf.
sessionCase("queued", () => {
  const [u1, a1, q1, a2, q2] = [id(), id(), id(), id(), id()];
  const source = id();
  return [
    user(u1, null, "work"),
    assistant(a1, u1, text("working")),
    { type: "attachment", uuid: q1, parentUuid: a1, sessionId: session.current, timestamp: time(clock++), attachment: { type: "queued_command", prompt: "steer", source_uuid: source } },
    { type: "queue-operation", operation: "remove", reason: "absorbed_mid_turn", commandUuid: source, sessionId: session.current },
    assistant(a2, q1, text("steered")),
    { type: "attachment", uuid: q2, parentUuid: a2, sessionId: session.current, timestamp: time(clock++), attachment: { type: "queued_command", prompt: [{ type: "text", text: "later" }] } },
  ];
}, { resumeAt: () => undefined });

// 7. A failed request's placeholder reply.
sessionCase("failed-request", () => {
  const [u1, a1] = [id(), id()];
  return [user(u1, null, "go"), assistant(a1, u1, text("API Error"), { isApiErrorMessage: true }, { model: "<synthetic>" })];
});

// 8. An interrupt after a tool call.
sessionCase("interrupted", () => {
  const [u1, a1, r1, i1] = [id(), id(), id(), id()];
  return [
    user(u1, null, "edit"),
    assistant(a1, u1, [{ type: "tool_use", id: "toolu_9", name: "Edit", input: {} }]),
    user(r1, a1, [{ type: "tool_result", tool_use_id: "toolu_9", is_error: true, content: "The user doesn't want to proceed with this tool use. The tool use was rejected." }]),
    user(i1, r1, text("[Request interrupted by user for tool use]")),
  ];
});

// 9. A local command and its output.
sessionCase("local-command", () => {
  const [u1, a1, c1, c2, c3] = [id(), id(), id(), id(), id()];
  return [
    user(u1, null, "hi"),
    assistant(a1, u1, text("hello")),
    user(c1, a1, "<local-command-caveat>Caveat</local-command-caveat>", { isMeta: true }),
    user(c2, c1, "<command-name>/cost</command-name>"),
    user(c3, c2, "<local-command-stdout>$0</local-command-stdout>"),
  ];
});

// 10. The history cut at an earlier message.
sessionCase("resume-at", () => {
  const [u1, a1, u2, i2, u3, a3] = [id(), id(), id(), id(), id(), id()];
  return { entries: [
    user(u1, null, "a"),
    assistant(a1, u1, text("b")),
    user(u2, a1, "c"),
    user(i2, u2, "[Request interrupted by user]"),
    user(u3, i2, "d"),
    assistant(a3, u3, text("e")),
  ], cut: i2 };
}, { resumeAt: (built) => built.cut });

// 11. No dir: every project folder is searched.
sessionCase("no-dir", () => {
  const [u1, a1] = [id(), id()];
  return [user(u1, null, "found"), assistant(a1, u1, text("anywhere"))];
}, { lookupDir: null });

// 12. A session in another checkout of the same repository.
{
  const sessionId = id();
  session.current = sessionId;
  const main = nodePath.join(work, "projects-cwd", "repo");
  const linked = nodePath.join(work, "projects-cwd", "repo-linked");
  fs.mkdirSync(main, { recursive: true });
  const git = (args, cwd) => execFileSync("git", args, { cwd, stdio: "ignore", env: { ...process.env, GIT_AUTHOR_NAME: "t", GIT_AUTHOR_EMAIL: "t@t", GIT_COMMITTER_NAME: "t", GIT_COMMITTER_EMAIL: "t@t" } });
  git(["init", "-q", "-b", "main"], main);
  git(["commit", "-q", "--allow-empty", "-m", "init"], main);
  git(["worktree", "add", "-q", linked], main);
  const folder = nodePath.join(config, "projects", ownFolder(fs.realpathSync(main)));
  fs.mkdirSync(folder, { recursive: true });
  const [u1, a1] = [id(), id()];
  fs.writeFileSync(nodePath.join(folder, `${sessionId}.jsonl`), lines([user(u1, null, "in main"), assistant(a1, u1, text("ok"))]));
  cases.push({ kind: "session", name: "worktree", sessionId, dir: linked, resumeAt: null });
}

// 13. Subagents.
{
  const { sessionId, cwd, folder } = sessionCase("with-subagents", () => {
    const [u1, a1] = [id(), id()];
    return [user(u1, null, "spawn"), assistant(a1, u1, text("spawned"))];
  });
  const subagents = nodePath.join(folder, sessionId, "subagents");
  const agent = (agentId, entries, sidecar, nested = "") => {
    const directory = nodePath.join(subagents, nested);
    fs.mkdirSync(directory, { recursive: true });
    fs.writeFileSync(nodePath.join(directory, `agent-${agentId}.jsonl`), lines(entries));
    if (sidecar !== undefined) {
      fs.writeFileSync(nodePath.join(directory, `agent-${agentId}.meta.json`), JSON.stringify(sidecar));
    }
    cases.push({ kind: "subagent", name: `subagent-${agentId}`, sessionId, agentId, dir: cwd });
  };
  session.current = sessionId;
  const [s1, s2, s3, s4] = [id(), id(), id(), id()];
  agent("a1b2c3d4e5f60718", [
    user(s1, null, "task", { isSidechain: true, agentId: "a1b2c3d4e5f60718" }),
    assistant(s2, s1, text("thinking"), { isSidechain: true }, { model: "claude-haiku-5-5" }),
    assistant(s3, s2, text("more"), { isSidechain: true }, { model: "  claude-sonnet-5-5 " }),
    { type: "attachment", uuid: s4, parentUuid: s3, sessionId, timestamp: time(clock++), attachment: { type: "queued_command", prompt: "q" } },
  ], { toolUseId: "toolu_agent_1", parentAgentId: "root-agent", agentType: "general-purpose" });
  const [n1, n2] = [id(), id()];
  agent("nested", [user(n1, null, "nested task"), assistant(n2, n1, text("ok"), {}, { model: "claude-opus-5-5" })], { toolUseId: "bad id with spaces" }, "workflows/run-1");
  const [m1] = [id()];
  agent("nometa", [user(m1, null, "no sidecar")], undefined);
  agent("empty", ["not json"], { toolUseId: "toolu_empty" });
  cases.push({ kind: "subagent", name: "subagent-missing", sessionId, agentId: "missing", dir: cwd });
}

// 14. Forks: what `forkSession` writes, from the whole session or up to a
// message, and the errors it gives.
const forkCases = [];
const forkCase = (name, build, { options = () => ({}), lookupDir = "cwd", sidecarTitle, sessionId = id() } = {}) => {
  session.current = sessionId;
  const cwd = nodePath.join(work, "projects-cwd", name);
  fs.mkdirSync(cwd, { recursive: true });
  const folder = nodePath.join(config, "projects", ownFolder(fs.realpathSync(cwd)));
  fs.mkdirSync(folder, { recursive: true });
  const built = build(sessionId);
  if (built !== null) {
    fs.writeFileSync(nodePath.join(folder, `${sessionId}.jsonl`), lines(Array.isArray(built) ? built : built.entries));
  }
  if (sidecarTitle !== undefined) {
    fs.mkdirSync(nodePath.join(folder, sessionId), { recursive: true });
    fs.writeFileSync(nodePath.join(folder, sessionId, "custom-title.json"), JSON.stringify({ customTitle: sidecarTitle }));
  }
  forkCases.push({ name, sessionId, dir: lookupDir === "cwd" ? cwd : null, folder, options: options(built) });
};

// The whole session, with every kind of line a fork carries over.
forkCase("fork-whole", (sessionId) => {
  const [u1, p1, a1, s1, side, r1, a2, d1] = [id(), id(), id(), id(), id(), id(), id(), id()];
  return [
    { type: "history-suppression", sessionId, cause: "x", ts: time(clock++) },
    user(u1, null, "<command-name>/init</command-name>", { teamName: "team", agentName: "a", slug: "s", sessionKind: "k" }),
    { type: "progress", uuid: p1, parentUuid: u1, sessionId, timestamp: time(clock++), data: {} },
    assistant(a1, p1, text("reply"), { sourceToolAssistantUUID: u1, turnAttributionKey: "t" }),
    user(side, a1, "side", { isSidechain: true }),
    { type: "system", subtype: "model_refusal_fallback", uuid: s1, parentUuid: a1, logicalParentUuid: u1, sessionId, timestamp: time(clock++), content: "x" },
    { type: "attachment", uuid: d1, parentUuid: s1, sessionId, timestamp: time(clock++), attachment: { type: "deferred_tools_record", nameOnlyAnnouncements: [u1, "elsewhere", 5, a1] } },
    user(r1, d1, "next", { logicalParentUuid: null }),
    assistant(a2, r1, text("done"), { logicalParentUuid: "gone" }),
    { type: "atis-latch", sessionId, atis: "abc~!" },
    { type: "atis-latch", sessionId: "other", atis: "zzz" },
    { type: "tools-used", sessionId, tools: ["Bash", "", 3, "Edit"] },
    { type: "content-replacement", sessionId, replacements: [{ kind: "r" }, "skip", null, [1]] },
    { type: "relocated", sessionId, relocatedCwd: "/moved" },
    { type: "relocated", sessionId, relocatedCwd: "" },
    { type: "ai-title", aiTitle: 'An "AI" title', sessionId },
  ];
});

// Up to a message on an older branch.
forkCase("fork-branch", () => {
  const [u1, a1, u2, a2, u3, a3] = [id(), id(), id(), id(), id(), id()];
  return { entries: [
    user(u1, null, "one"),
    assistant(a1, u1, text("1")),
    user(u2, a1, "two"),
    assistant(a2, u2, text("2")),
    user(u3, a1, "two again"),
    assistant(a3, u3, text("2'")),
  ], cut: a2 };
}, { options: (built) => ({ upToMessageId: built.cut }) });

// Up to a message after a compaction that kept a segment.
const compacted = (cutAt) => () => {
  const [u1, a1, u2, a2, boundary, summary, a3, u4, a4] = [id(), id(), id(), id(), id(), id(), id(), id(), id()];
  const entries = [
    user(u1, null, "old"),
    assistant(a1, u1, text("old reply")),
    user(u2, a1, "kept"),
    assistant(a2, u2, text("kept reply")),
    {
      type: "system",
      subtype: "compact_boundary",
      uuid: boundary,
      parentUuid: null,
      sessionId: session.current,
      timestamp: time(clock++),
      compactMetadata: { trigger: "auto", preservedSegment: { headUuid: u2, anchorUuid: summary, tailUuid: a2 }, runningTurnSends: 1, preTokens: 9 },
    },
    user(summary, boundary, "summary", { isCompactSummary: true }),
    assistant(a3, a2, text("after")),
    user(u4, a3, "more"),
    assistant(a4, u4, text("more reply")),
  ];
  return { entries, cut: { a1, a2, a3, a4 }[cutAt] };
};
forkCase("fork-compaction-after", compacted("a3"), { options: (built) => ({ upToMessageId: built.cut }) });
forkCase("fork-compaction-before", compacted("a1"), { options: (built) => ({ upToMessageId: built.cut }) });
forkCase("fork-compaction-whole", compacted("a4"));

// A rollback past a compaction, then a turn on the older branch: the
// compaction no longer leads anywhere the cut keeps.
const rewound = (cutAt) => () => {
  const [u1, a1, u2, a2, boundary, summary, a3, u5, a5] = [id(), id(), id(), id(), id(), id(), id(), id(), id()];
  const entries = [
    user(u1, null, "start"),
    assistant(a1, u1, text("started")),
    user(u2, a1, "kept"),
    assistant(a2, u2, text("kept reply")),
    {
      type: "system",
      subtype: "compact_boundary",
      uuid: boundary,
      parentUuid: null,
      sessionId: session.current,
      timestamp: time(clock++),
      compactMetadata: { preservedSegment: { headUuid: u2, anchorUuid: summary, tailUuid: a2 } },
    },
    user(summary, boundary, "summary", { isCompactSummary: true }),
    assistant(a3, a2, text("after")),
    user(u5, a1, "instead"),
    assistant(a5, u5, text("other way")),
  ];
  return { entries, cut: { a5, summary, a3 }[cutAt] };
};
forkCase("fork-rewound-compaction", rewound("a5"), { options: (built) => ({ upToMessageId: built.cut }) });
forkCase("fork-rewound-summary", rewound("summary"), { options: (built) => ({ upToMessageId: built.cut }) });
forkCase("fork-rewound-old-branch", rewound("a3"), { options: (built) => ({ upToMessageId: built.cut }) });
forkCase("fork-rewound-whole", rewound("a5"));

// A compaction that names the messages it kept.
forkCase("fork-preserved-messages", () => {
  const [u1, a1, boundary, u2, a2] = [id(), id(), id(), id(), id()];
  return { entries: [
    user(u1, null, "first"),
    assistant(a1, u1, text("first reply")),
    {
      type: "system",
      subtype: "compact_boundary",
      uuid: boundary,
      parentUuid: null,
      sessionId: session.current,
      timestamp: time(clock++),
      compactMetadata: { preservedMessages: { anchorUuid: boundary, uuids: [u1, a1], allUuids: [u1, a1, "x"] } },
    },
    user(u2, boundary, "second"),
    assistant(a2, u2, text("second reply")),
  ], cut: u2 };
}, { options: (built) => ({ upToMessageId: built.cut }) });

// Up to a steer, named by the message it copied.
forkCase("fork-queued", () => {
  const [u1, a1, q1, a2] = [id(), id(), id(), id()];
  const source = id();
  return { entries: [
    user(u1, null, "work"),
    assistant(a1, u1, text("working")),
    { type: "attachment", uuid: q1, parentUuid: a1, sessionId: session.current, timestamp: time(clock++), attachment: { type: "queued_command", prompt: "steer", source_uuid: source } },
    assistant(a2, q1, text("steered")),
  ], cut: source };
}, { options: (built) => ({ upToMessageId: built.cut }) });

// Titles: written in the file, beside it, from the first prompt, or given.
forkCase("fork-title-custom", () => {
  const [u1, a1] = [id(), id()];
  return [user(u1, null, "prompt"), assistant(a1, u1, text("ok")), { type: "custom-title", customTitle: "Mine", sessionId: session.current }];
}, { sidecarTitle: "Sidecar" });
forkCase("fork-title-sidecar", () => {
  const [u1, a1] = [id(), id()];
  return [user(u1, null, "prompt"), assistant(a1, u1, text("ok"))];
}, { sidecarTitle: "  Side\u0007car title  " });
forkCase("fork-title-bash", () => {
  const [m1, u1, a1] = [id(), id(), id()];
  return [user(m1, null, "meta", { isMeta: true }), user(u1, m1, text("<bash-input> ls -la </bash-input>")), assistant(a1, u1, text("ok"))];
});
forkCase("fork-title-long", () => {
  const [i1, u1, a1] = [id(), id(), id()];
  return [
    user(i1, null, "[Request interrupted by user]"),
    user(u1, i1, `${"x".repeat(199)}\u{1F600}\nand more`),
    assistant(a1, u1, text("ok")),
  ];
});
forkCase("fork-title-plugin", () => {
  const [u1, a1] = [id(), id()];
  const prompt = "do the thing";
  const content = `The Helper plugin sent a message:\n${prompt}\n\nThis is how Claude Code surfaces a prompt a plugin submits between turns — it starts this turn in the user's place. Address the message above.`;
  return [user(u1, null, content, { pluginPrompt: { text: prompt } }), assistant(a1, u1, text("ok"))];
});
forkCase("fork-title-command", () => {
  const [u1, u2, a1] = [id(), id(), id()];
  return [user(u1, null, "<command-name>/review</command-name>"), user(u2, u1, "<local-command-stdout>x</local-command-stdout>"), assistant(a1, u2, text("ok"))];
});
forkCase("fork-title-given", () => {
  const [u1, a1] = [id(), id()];
  return [user(u1, null, "prompt"), assistant(a1, u1, text("ok"))];
}, { options: () => ({ title: "  Given  " }) });
forkCase("fork-no-dir", () => {
  const [u1, a1] = [id(), id()];
  return [user(u1, null, "anywhere"), assistant(a1, u1, text("ok"))];
}, { lookupDir: null });

// Errors.
forkCase("fork-bad-id", () => null, { sessionId: "not-a-uuid" });
forkCase("fork-missing", () => null);
forkCase("fork-missing-no-dir", () => null, { lookupDir: null });
forkCase("fork-sidechain-only", () => [user(id(), null, "side", { isSidechain: true })]);
forkCase("fork-progress-only", () => [{ type: "progress", uuid: id(), parentUuid: null, sessionId: session.current, timestamp: time(clock++), data: {} }]);
forkCase("fork-unknown-message", () => {
  const [u1, a1] = [id(), id()];
  return [user(u1, null, "x"), assistant(a1, u1, text("y"))];
}, { options: () => ({ upToMessageId: "00000000-0000-4000-8000-999999999999" }) });

// 15. A working directory whose folder name is cut at 200 characters: the
// SDK also looks in every folder that starts with the cut and holds a
// transcript recorded there (`Zn`, `_l`).
const longName = (directory) => {
  const name = folderName(directory);
  if (name.length <= 200) return name;
  let hash = 0;
  for (let i = 0; i < directory.length; i++) hash = ((hash << 5) - hash + directory.charCodeAt(i)) | 0;
  return `${name.slice(0, 200)}-${Math.abs(hash).toString(36)}`;
};
{
  const segment = "a-rather-long-folder-name-for-a-project-checkout";
  const longCwd = nodePath.join(work, "projects-cwd", "long", segment, segment, segment, segment, "repo");
  fs.mkdirSync(longCwd, { recursive: true });
  const real = fs.realpathSync(longCwd);
  const projects = nodePath.join(config, "projects");
  const prefix = folderName(real).slice(0, 200) + "-";
  const record = (cwd) => ({ type: "user", uuid: id(), parentUuid: null, sessionId: "x", timestamp: time(clock++), cwd, message: { role: "user", content: "elsewhere" } });
  const conversation = (cwd, extra = []) => {
    const [u1, a1] = [id(), id()];
    return [user(u1, null, "in the long folder", { cwd }), assistant(a1, u1, text("found")), ...extra];
  };
  const place = (folder, sessionId, entries, { siblings = [], size } = {}) => {
    fs.mkdirSync(folder, { recursive: true });
    let body = lines(entries);
    if (size !== undefined) body = lines([...entries.slice(0, 1), { type: "file-history-snapshot", pad: "p".repeat(size) }, ...entries.slice(1)]);
    fs.writeFileSync(nodePath.join(folder, `${sessionId}.jsonl`), body);
    for (const [name, sibling] of siblings) fs.writeFileSync(nodePath.join(folder, name), lines(sibling));
  };
  const longCase = (name, folderSuffix, build, options = {}) => {
    const sessionId = id();
    session.current = sessionId;
    const folder = nodePath.join(projects, folderSuffix === null ? noteFolder(longName(real), real) : noteFolder(prefix + folderSuffix, real, folderSuffix));
    place(folder, sessionId, build(), options);
    cases.push({ kind: "session", name, sessionId, dir: longCwd, resumeAt: null });
    return { sessionId, folder };
  };
  longCase("long-own", null, () => conversation(real));
  longCase("long-prefix-cwd", "bun1", () => conversation(real));
  // The recorded directory is compared in its folder-name form.
  longCase("long-prefix-sanitized", "bun2", () => conversation(real.replaceAll("/", ".")));
  longCase("long-prefix-sibling", "bun3", () => conversation("/somewhere/else"), { siblings: [["a-sibling.jsonl", [record(real)]], ["note.txt", [record("/x")]]] });
  longCase("long-prefix-elsewhere", "bun4", () => conversation("/somewhere/else"));
  longCase("long-prefix-relocated-away", "bun5", () => conversation(real, [{ type: "relocated", sessionId: session.current, relocatedCwd: "/moved/away" }]));
  longCase("long-prefix-relocated-here", "bun6", () => conversation("/old/place", [{ type: "relocated", sessionId: session.current, relocatedCwd: real }]), { size: 70000 });
  // A folder that is a symbolic link is not a directory entry the scan takes.
  {
    const sessionId = id();
    session.current = sessionId;
    const target = nodePath.join(work, "linked-target");
    place(target, sessionId, conversation(real));
    fs.symlinkSync(target, nodePath.join(projects, noteFolder(prefix + "bun7", real, "bun7")));
    cases.push({ kind: "session", name: "long-prefix-symlink", sessionId, dir: longCwd, resumeAt: null });
  }
  fs.writeFileSync(nodePath.join(projects, noteFolder(prefix + "plain-file", real, "plain-file")), "");
  // A fork from a prefix folder writes its copy there.
  {
    const sessionId = id();
    session.current = sessionId;
    const folder = nodePath.join(projects, noteFolder(prefix + "bun8", real, "bun8"));
    place(folder, sessionId, conversation(real));
    forkCases.push({ name: "fork-long-prefix", sessionId, dir: longCwd, folder, options: {} });
  }
}

// 16. Files over 5 MiB: the SDK reads them from their last compaction that
// keeps nothing on, in 1 MiB pieces (`wke`, `zM`). Each layout puts lines at
// chosen offsets around the pieces' edges.
const MiB = 1048576;
const bigCase = (name, build, { env } = {}) => {
  const sessionId = id();
  session.current = sessionId;
  const cwd = nodePath.join(work, "projects-cwd", name);
  fs.mkdirSync(cwd, { recursive: true });
  const folder = nodePath.join(config, "projects", ownFolder(fs.realpathSync(cwd)));
  fs.mkdirSync(folder, { recursive: true });
  const parts = [];
  let size = 0;
  const put = (entry) => {
    const line = (typeof entry === "string" ? entry : JSON.stringify(entry)) + "\n";
    parts.push(line);
    size += Buffer.byteLength(line);
  };
  // A line that is not an entry, sized so that the next line starts at `offset`.
  const padTo = (offset) => {
    const room = offset - size - 1 - JSON.stringify({ type: "file-history-snapshot", pad: "" }).length;
    if (room < 0) throw new Error(`${name}: cannot pad to ${offset}`);
    put({ type: "file-history-snapshot", pad: "p".repeat(room) });
  };
  const raw = (line) => {
    parts.push(line);
    size += Buffer.byteLength(line);
  };
  build({ put, padTo, raw, sessionId });
  if (size <= 5 * MiB) padTo(5 * MiB + 1000);
  fs.writeFileSync(nodePath.join(folder, `${sessionId}.jsonl`), parts.join(""));
  cases.push({ kind: "session", name, sessionId, dir: cwd, resumeAt: null, ...(env ? { env } : {}) });
};
const boundaryEntry = (uuid, parent, compactMetadata = { trigger: "auto", preTokens: 1 }) => ({
  type: "system",
  subtype: "compact_boundary",
  uuid,
  parentUuid: parent,
  sessionId: session.current,
  timestamp: time(clock++),
  compactMetadata,
});
// Before the compaction: a conversation, a steer taken mid-turn, and a
// boundary whose parent is the old reply, so that the history the SDK
// gives shows whether the old part was read.
const beforeAndAfter = (boundaryLine, { at } = {}) => ({ put, padTo }) => {
  const [u1, a1, b1, s1, q1, a2] = [id(), id(), id(), id(), id(), id()];
  const source = id();
  put(user(u1, null, "old"));
  put(assistant(a1, u1, text("old reply")));
  put({ type: "queue-operation", operation: "remove", reason: "absorbed_mid_turn", commandUuid: source, sessionId: session.current });
  padTo(at ?? 5 * MiB + 2000);
  put(boundaryLine(b1, a1));
  put(user(s1, b1, "summary", { isCompactSummary: true }));
  put({ type: "attachment", uuid: q1, parentUuid: s1, sessionId: session.current, timestamp: time(clock++), attachment: { type: "queued_command", prompt: "steer", source_uuid: source } });
  put(assistant(a2, q1, text("after")));
};
bigCase("big-compaction", beforeAndAfter((uuid, parent) => boundaryEntry(uuid, parent)));
bigCase("big-compaction-skip-disabled", beforeAndAfter((uuid, parent) => boundaryEntry(uuid, parent)), { env: { CLAUDE_CODE_DISABLE_PRECOMPACT_SKIP: "Yes" } });
bigCase("big-compaction-skip-not-disabled", beforeAndAfter((uuid, parent) => boundaryEntry(uuid, parent)), { env: { CLAUDE_CODE_DISABLE_PRECOMPACT_SKIP: "0" } });
// A compaction that keeps a segment is not where the read starts.
bigCase("big-preserved", ({ put, padTo }) => {
  const [u0, a0, b0, u1, a1, b1, a2] = [id(), id(), id(), id(), id(), id(), id()];
  put(user(u0, null, "first"));
  put(assistant(a0, u0, text("first reply")));
  padTo(MiB * 2);
  put(boundaryEntry(b0, a0));
  put(user(u1, b0, "second"));
  put(assistant(a1, u1, text("second reply")));
  padTo(5 * MiB + 100);
  put(boundaryEntry(b1, a1, { preservedSegment: { headUuid: u1, anchorUuid: b1, tailUuid: a1 } }));
  put(assistant(a2, b1, text("third reply")));
});
// The boundary's mark past a line's first 256 bytes is not looked at.
bigCase("big-mark-late", beforeAndAfter((uuid, parent) => ({
  type: "system",
  compactMetadata: { note: "n".repeat(300) },
  subtype: "compact_boundary",
  uuid,
  parentUuid: parent,
  sessionId: session.current,
  timestamp: time(clock++),
})));
// A boundary line across a piece's edge, carried 50 bytes: found only when
// it starts `{"type":"system"`.
bigCase("big-straddle-system", beforeAndAfter((uuid, parent) => boundaryEntry(uuid, parent), { at: 5 * MiB - 50 }));
bigCase("big-straddle-other-order", beforeAndAfter((uuid, parent) => ({ subtype: "compact_boundary", ...boundaryEntry(uuid, parent) }), { at: 5 * MiB - 50 }));
// Carried less than 30 bytes, the line is read with the rest of the piece.
bigCase("big-straddle-short", beforeAndAfter((uuid, parent) => ({ subtype: "compact_boundary", ...boundaryEntry(uuid, parent) }), { at: 5 * MiB - 20 }));
// Attribution snapshots: all but the last are dropped and the last goes to
// the end. A line that starts like one but parses as a message shows it.
const snapshot = (uuid, parent, label) =>
  `{"type":"attribution-snapshot","type":"user","uuid":"${uuid}","parentUuid":${parent === null ? "null" : `"${parent}"`},"sessionId":"${session.current}","timestamp":"${time(clock++)}","message":{"role":"user","content":"${label}"}}`;
bigCase("big-snapshots", ({ put, padTo, raw }) => {
  const [u1, a1, b1, u2, s0, s1, s2, a2, s3] = [id(), id(), id(), id(), id(), id(), id(), id(), id()];
  put(user(u1, null, "old"));
  put(snapshot(s0, u1, "before the compaction"));
  put(assistant(a1, u1, text("old reply")));
  padTo(3 * MiB);
  put(boundaryEntry(b1, a1));
  put(user(u2, b1, "after"));
  put(snapshot(s1, u2, "snapshot one"));
  padTo(4 * MiB - 40);
  put(snapshot(s2, s1, "snapshot across an edge"));
  padTo(5 * MiB + 10);
  put(assistant(a2, s2, text("reply")));
  raw(snapshot(s3, a2, "last, without a newline"));
});
bigCase("big-snapshot-straddle-last", ({ put, padTo }) => {
  const [u1, a1, b1, u2, s1, a2] = [id(), id(), id(), id(), id(), id()];
  put(user(u1, null, "old"));
  put(assistant(a1, u1, text("old reply")));
  padTo(3 * MiB);
  put(boundaryEntry(b1, a1));
  put(user(u2, b1, "after"));
  padTo(4 * MiB - 40);
  put(snapshot(s1, u2, "snapshot across an edge"));
  put(assistant(a2, u2, text("reply")));
  padTo(5 * MiB + 10);
  put("partial line without a newline");
});

// 17. A Claude home whose name is not in NFC: the SDK normalises it.
{
  const decomposed = nodePath.join(work, "home-café");
  const composed = decomposed.normalize("NFC");
  const env = { CLAUDE_CONFIG_DIR: decomposed };
  const cwd = nodePath.join(work, "projects-cwd", "nfc");
  fs.mkdirSync(cwd, { recursive: true });
  const folder = nodePath.join(composed, "projects", ownFolder(fs.realpathSync(cwd)));
  fs.mkdirSync(folder, { recursive: true });
  for (const name of ["nfc-config", "fork-nfc-config"]) {
    const sessionId = id();
    session.current = sessionId;
    const [u1, a1] = [id(), id()];
    fs.writeFileSync(nodePath.join(folder, `${sessionId}.jsonl`), lines([user(u1, null, "composed"), assistant(a1, u1, text("found"))]));
    if (name.startsWith("fork")) forkCases.push({ name, sessionId, dir: cwd, folder, options: {}, env });
    else cases.push({ kind: "session", name, sessionId, dir: cwd, resumeAt: null, env });
  }
}

// 18. Titles from a first prompt with pasted content (`tC`).
const pasted = (id, body) => `<pasted_content id="${id}">\n${body}\n</pasted_content id="${id}">`;
forkCase("fork-title-pasted", () => {
  const [u1, a1] = [id(), id()];
  return [user(u1, null, `Look at this:\n\n${pasted("a1b2", "line one\nline two")}\n\n\nthanks`), assistant(a1, u1, text("ok"))];
});
forkCase("fork-title-pasted-blocks", () => {
  const [u1, a1] = [id(), id()];
  return [user(u1, null, [{ type: "text", text: `${pasted("00ff", "")}\n\n${pasted("0001", "<bash-input> ls </bash-input>")}` }]), assistant(a1, u1, text("ok"))];
});
forkCase("fork-title-pasted-odd", () => {
  const [u1, a1] = [id(), id()];
  return [
    user(u1, null, `see ${pasted("ABCD", "upper")} and <pasted_content id="12">\nshort\n${pasted("beef", "x")}${pasted("cafe", "y")} end <pasted_content id="0002">\nunclosed`),
    assistant(a1, u1, text("ok")),
  ];
});
forkCase("fork-title-pasted-command", () => {
  const [u1, u2, a1] = [id(), id(), id()];
  return [user(u1, null, pasted("dead", "<command-name>/pasted</command-name>")), user(u2, u1, `﻿ ${pasted("f00d", " ")} ﻿`), assistant(a1, u2, text("ok"))];
});
forkCase("fork-title-given-bom", () => {
  const [u1, a1] = [id(), id()];
  return [user(u1, null, "prompt"), assistant(a1, u1, text("ok"))];
}, { options: () => ({ title: "﻿ Given \u0085" }) });


// 19. What a queued command becomes: delivery records, copies that differ,
// forwarded and meta commands, origins and flags.
sessionCase("queued-kinds", () => {
  const ids = Array.from({ length: 16 }, id);
  const [u1, a1, d1, d2, d3, m1, m2, m3, f1, n1, n2, a2, u2, a3, c1, c2] = ids;
  const [s1, s2] = [id(), id()];
  const queued = (uuid, parent, attachment) => ({ type: "attachment", uuid, parentUuid: parent, sessionId: session.current, timestamp: time(clock++), attachment: { type: "queued_command", ...attachment } });
  const removed = (fields) => ({ type: "queue-operation", operation: "remove", reason: "absorbed_mid_turn", sessionId: session.current, ...fields });
  return [
    user(u1, null, "go", { interruptedByShutdown: true, toolDenialUnanswered: "stream-closed", origin: { kind: "task-notification", runId: "run.1", extra: 1, subkind: "s", taskKind: "mcp-task" } }),
    assistant(a1, u1, text("ok"), { toolDenialUnanswered: "other", isVisibleInTranscriptOnly: true }),
    queued(d1, a1, { prompt: "one", delivery_id: "x", source_uuid: s1 }),
    queued(d2, d1, { prompt: "one again", delivery_id: "x" }),
    queued(d3, d2, { prompt: "not taken", delivery_id: "y" }),
    removed({ deliveryId: "x" }),
    queued(m1, d3, { prompt: "meta hidden", isMeta: true, source_uuid: s2 }),
    queued(m2, m1, { prompt: "from a peer", isMeta: true, origin: { kind: "peer" } }),
    queued(m3, m2, { prompt: "differs", source_uuid: s2 }),
    removed({ commandUuid: s2 }),
    queued(f1, m3, { prompt: "forwarded", forwardedIntent: { lineage: "l", source: "typed" } }),
    queued(n1, f1, { prompt: "a task ended", commandMode: "task-notification", runId: "wf_1" }),
    queued(n2, n1, { prompt: 5 }),
    assistant(a2, n2, text("done")),
    user(u2, a2, "a meta message from a channel", { isMeta: true, origin: { kind: "channel", server: "x" } }),
    assistant(a3, u2, text("seen")),
    user(c1, a3, "shown only in the transcript", { isVisibleInTranscriptOnly: true }),
    assistant(c2, c1, text("end"), { teamName: "" }),
  ];
});

// 20. Leaves that may not lead, and a file where none may.
sessionCase("sidechain-leaf", () => {
  const [u1, a1, s1, s2, t1] = [id(), id(), id(), id(), id()];
  return [
    user(u1, null, "main"),
    assistant(a1, u1, text("reply")),
    user(s1, a1, "side", { isSidechain: true }),
    assistant(s2, s1, text("side reply"), { isSidechain: true }),
    user(t1, a1, "team", { teamName: "t" }),
  ];
});
sessionCase("only-sidechains", () => {
  const [s1, s2, m1] = [id(), id(), id()];
  return [
    user(s1, null, "side", { isSidechain: true }),
    assistant(s2, s1, text("side reply"), { isSidechain: true }),
    user(m1, null, "meta", { isMeta: true, isSidechain: true }),
  ];
});
sessionCase("cycle", () => {
  const [u1, a1, u2] = [id(), id(), id()];
  return [user(u1, a1, "one"), assistant(a1, u1, text("two")), user(u2, a1, "three")];
});

// 21. Parallel tool calls whose results hang from another block, a repeated
// tool id, and a result of a subagent's call.
sessionCase("parallel-elsewhere", () => {
  const [u1, f1, f2, f3, r1, r2, r3, r4, a2] = [id(), id(), id(), id(), id(), id(), id(), id(), id()];
  const message = { id: "msg-three" };
  const call = (tool) => [{ type: "tool_use", id: tool, name: "Bash", input: {} }];
  const result = (tool) => [{ type: "tool_result", tool_use_id: tool, content: "ok" }];
  return [
    user(u1, null, "run three"),
    assistant(f1, u1, call("toolu_a"), {}, message),
    assistant(f2, f1, call("toolu_b"), {}, message),
    assistant(f3, f2, call("toolu_c"), {}, message),
    user(r1, "elsewhere", result("toolu_a"), { sourceToolAssistantUUID: f1 }),
    user(r2, r1, result("toolu_b")),
    user(r4, f2, result("toolu_b"), { agentId: "other" }),
    user(r3, f3, result("toolu_c")),
    assistant(a2, r3, text("done")),
  ];
});

// 22. A directory name the environment gives every project.
{
  const sessionId = id();
  session.current = sessionId;
  const cwd = nodePath.join(work, "projects-cwd", "named");
  fs.mkdirSync(cwd, { recursive: true });
  const folder = nodePath.join(config, "projects", "one-name");
  fs.mkdirSync(folder, { recursive: true });
  const [u1, a1] = [id(), id()];
  fs.writeFileSync(nodePath.join(folder, `${sessionId}.jsonl`), lines([user(u1, null, "named"), assistant(a1, u1, text("ok"))]));
  const env = { CLAUDE_CONFIG_DIR: config, CLAUDE_CODE_PROJECT_DIR_NAME: "one-name" };
  cases.push({ kind: "session", name: "folder-override", sessionId, dir: cwd, resumeAt: null, env });
}

// 23. Ids that are not session ids, and a session that is not there.
cases.push({ kind: "session", name: "bad-id", sessionId: "../x", dir: null, resumeAt: null });
cases.push({ kind: "session", name: "missing", sessionId: id(), dir: null, resumeAt: null });

// 24. Titles: an AI title, and custom titles with escapes.
forkCase("fork-title-ai", () => {
  const [u1, a1] = [id(), id()];
  return [user(u1, null, "prompt"), assistant(a1, u1, text("ok")), { type: "ai-title", aiTitle: "From the model", sessionId: session.current }];
});
forkCase("fork-title-escaped", () => {
  const [u1, a1] = [id(), id()];
  return [user(u1, null, "prompt"), assistant(a1, u1, text("ok")), { type: "custom-title", customTitle: 'A "quoted" \\ title\n\u{1F600}', sessionId: session.current }, { type: "custom-title", customTitle: "", sessionId: session.current }];
});

const results = [];
// A case's own environment, set for its call only.
const withEnv = async (env, run) => {
  const saved = {};
  for (const [key, value] of Object.entries(env ?? {})) {
    saved[key] = process.env[key];
    process.env[key] = value;
  }
  try {
    return await run();
  } finally {
    for (const [key, value] of Object.entries(saved)) {
      if (value === undefined) delete process.env[key];
      else process.env[key] = value;
    }
  }
};

// What is on disk before any fork, long runs of one character shortened.
const files = [];
const links = [];
const walk = (directory) => {
  for (const entry of fs.readdirSync(directory, { withFileTypes: true })) {
    const path = nodePath.join(directory, entry.name);
    const relative = nodePath.relative(work, path);
    if (entry.isSymbolicLink()) {
      links.push({ path: relative, target: nodePath.relative(work, fs.realpathSync(path)) });
    } else if (entry.isDirectory()) {
      walk(path);
    } else {
      files.push({ path: relative, content: fs.readFileSync(path, "utf8") });
    }
  }
};
for (const name of fs.readdirSync(work)) {
  if (name !== "projects-cwd") walk(nodePath.join(work, name));
}
const runs = (content) => {
  const parts = [];
  let from = 0;
  let start = 0;
  for (let at = 1; at <= content.length; at += 1) {
    if (content[at] === content[start]) continue;
    if (at - start >= 1000) {
      parts.push(content.slice(from, start), { repeat: content[start], times: at - start });
      from = at;
    }
    start = at;
  }
  parts.push(content.slice(from));
  return parts;
};

for (const testCase of cases) {
  const options = testCase.dir === null ? {} : { dir: testCase.dir };
  if (testCase.kind === "session") {
    const messages = await withEnv(testCase.env, () => sdk.getSessionMessages(testCase.sessionId, options));
    delete testCase.resumeAt;
    results.push({ ...testCase, messages });
  } else {
    const messages = await sdk.getSubagentMessages(testCase.sessionId, testCase.agentId, options);
    results.push({ ...testCase, messages });
    const limited = await sdk.getSubagentMessages(testCase.sessionId, testCase.agentId, { ...options, limit: 1 });
    results.push({ ...testCase, name: `${testCase.name}-limit`, limit: 1, messages: limited });
  }
}

for (const testCase of forkCases) {
  const options = { ...(testCase.dir === null ? {} : { dir: testCase.dir }), ...testCase.options };
  const { folder, ...recorded } = testCase;
  try {
    const forked = await withEnv(testCase.env, () => sdk.forkSession(testCase.sessionId, options));
    const file = nodePath.join(folder, `${forked.sessionId}.jsonl`);
    const written = fs.readFileSync(file, "utf8");
    const mode = fs.statSync(file).mode & 0o777;
    const messages = await withEnv(testCase.env, () =>
      sdk.getSessionMessages(forked.sessionId, testCase.dir === null ? {} : { dir: testCase.dir }),
    );
    fs.rmSync(file);
    results.push({ kind: "fork", ...recorded, folder: nodePath.relative(work, folder), forkedSessionId: forked.sessionId, written, mode, messages });
  } catch (error) {
    results.push({ kind: "fork", ...recorded, folder: nodePath.relative(work, folder), error: error.message });
  }
}

const fixture = {
  sdkVersion,
  folders: folders.map(({ name, ...folder }, at) => ({ token: `{F${at}}`, ...folder })),
  files: files.map(({ path, content }) => ({ path, content: runs(content) })),
  links,
  cases: results,
};
// Tokens for the folder names, longest first, then for the work folder.
let serialized = JSON.stringify(fixture, null, 1);
const names = folders
  .map(({ name }, at) => ({ name, token: `{F${at}}` }))
  .sort((a, b) => b.name.length - a.name.length);
for (const { name, token } of names) serialized = serialized.replaceAll(name, token);
// One case records its working directory with dots for slashes.
serialized = serialized.replaceAll(work.replaceAll("/", "."), "{WORK.}").replaceAll(work, "{WORK}");
fs.writeFileSync(nodePath.join(here, "../fixtures/transcripts.json"), `${serialized}\n`);
fs.rmSync(work, { recursive: true, force: true });
process.exit(0);

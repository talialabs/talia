// Records what upstream's `parseAgentSessionTranscript` makes of made-up
// session files, for src/history/import/tests.rs.
//
//   . scripts/upstream-env.sh
//   node crates/talia-projects/upstream/make-transcripts.mjs
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { load } from "./lib.mjs";

const { parseAgentSessionTranscript } = await load("src/project/AgentSessionScanner.ts");

const lines = (...records) => records.map((record) => (typeof record === "string" ? record : JSON.stringify(record))).join("\n") + "\n";
const at = (second) => `2026-05-01T10:00:${String(second % 60).padStart(2, "0")}.000Z`;
const user = (content, more = {}) => ({ type: "user", timestamp: at(1), message: { role: "user", content }, ...more });
const reply = (content, more = {}) => ({
  type: "assistant",
  timestamp: at(2),
  message: { role: "assistant", model: "claude-test", content },
  ...more,
});
const text = (value) => [{ type: "text", text: value }];
const session = "01234567-89ab-4def-8123-456789abcdef";

const claude = {
  plain: lines(user("Fix the bug\nplease", { sessionId: session }), reply(text("Done."))),
  "no session id": lines(user("hello"), reply(text("hi"))),
  "ai title": lines(user("hello"), { aiTitle: "A generated title" }, reply(text("hi"))),
  "custom title wins": lines(user("hello"), { customTitle: "Mine" }, { aiTitle: "Theirs" }, reply(text("hi"))),
  "custom title cleared": lines(user("hello"), { customTitle: "Mine" }, { customTitle: "" }, { aiTitle: "Theirs" }),
  "title that is markup": lines(user("hello"), { aiTitle: "<command-name>/clear</command-name>" }, reply(text("x"))),
  "compaction session": lines(user("hello"), { customTitle: "T3 Code (background compaction)" }),
  "hidden records": lines(
    user("meta", { isMeta: true }),
    user("side", { isSidechain: true }),
    user("summary", { isCompactSummary: true }),
    user("real"),
    reply(text("ok")),
  ),
  "wrong types drop the line": lines(user("kept"), { ...user("null cwd"), cwd: null }, { ...user("x"), isMeta: "no" }, { type: "user", message: { content: {} } }, "not json", "{", reply(text("ok"))),
  "text blocks": lines(user([{ type: "text", text: "\n\n  one  " }, { type: "image", source: {} }, { type: "tool_result", content: "x" }, { type: "text", text: "two\n" }]), reply(text("ok"))),
  "command with arguments": lines(user("<command-name>/review</command-name>\n<command-message>review</command-message>\n<command-args>the parser</command-args>"), reply(text("ok"))),
  "bare command then prompt": lines(user("<command-name>/clear</command-name>"), user("now do it"), reply(text("ok"))),
  "bare command only": lines(user("<command-name>/clear</command-name>")),
  "bare command answered": lines(user("<command-message>init</command-message>\n<command-args></command-args>"), reply(text("ok"))),
  "shell": lines(user("<bash-input>ls</bash-input>"), user("<bash-stdout>a</bash-stdout><bash-stderr></bash-stderr>"), user("then this"), reply(text("ok"))),
  "shell output quoting tags": lines(user("<bash-stdout></bash-stdout> and </bash-stderr>"), user("<bash-stderr>x</bash-stderr>"), user("go")),
  "local command output": lines(user("<local-command-caveat>c</local-command-caveat>\n<local-command-stdout>o</local-command-stdout>"), user("<local-command-stdout>o</local-command-stdout>\nand a question"), reply(text("ok"))),
  "task notification": lines(user("<task-notification>done</task-notification> trailing"), user("[Request interrupted by user]"), user("[Request interrupted by user for tool use]"), user("go on"), reply(text("ok"))),
  "scratch reminder": lines(user("<system-reminder>\nThe user started this session without choosing a project folder, so your working directory is a scratch workspace the app created for it: /tmp/x\n</system-reminder>\nDo a thing"), reply(text("ok"))),
  "title past reminders": lines(user("<system-reminder>r</system-reminder>\n<ide_opened_file>f</ide_opened_file> <ide_selection>s</ide_selection>\n<project id=\"chan_1\" type=\"project\">p</project>\nThe request"), reply(text("ok"))),
  "wake envelope": lines(user("<wake reason=\"x\" current-time=\"y\">\nWake up and check\n</wake>"), reply(text("ok"))),
  "queued command": lines(user("first"), { type: "attachment", timestamp: at(3), attachment: { type: "queued_command", commandMode: "prompt", prompt: "mid turn" } }, { type: "attachment", attachment: { type: "queued_command", commandMode: "task", prompt: "no" } }, { type: "attachment", attachment: { type: "queued_command", commandMode: "prompt", prompt: "meta", isMeta: true } }, reply(text("ok"))),
  "only claude's own errors": lines(user("hi"), { type: "assistant", message: { role: "assistant", model: "<synthetic>", content: text("Invalid API key") } }),
  "a synthetic and a real reply": lines(user("hi"), { type: "assistant", message: { role: "assistant", model: "<synthetic>", content: text("err") } }, reply(text("ok"))),
  "no user": lines(reply(text("alone"))),
  empty: lines({ type: "summary" }),
  "long title": lines(user(`${"word ".repeat(30)}end`), reply(text("ok"))),
  "long title of emoji": lines(user("👨‍👩‍👧‍👦🇫🇷".repeat(20)), reply(text("ok"))),
  "bad timestamp": lines(user("hi", { timestamp: "nonsense" }), reply(text("ok"), { timestamp: "2026-05-01T12:00:00+02:00" })),
  "many messages": lines(...Array.from({ length: 230 }, (_, index) => (index % 2 === 0 ? user(`q${index}`, { timestamp: at(index) }) : reply(text(`a${index}`))))),
  "many messages, late first user": lines(reply(text("before")), ...Array.from({ length: 230 }, (_, index) => reply(text(`a${index}`))), user("q"), reply(text("last"))),
};

const meta = (id, more = {}) => ({ type: "session_meta", payload: { id, cwd: "/work", ...more } });
const item = (role, value, turn) => ({
  type: "response_item",
  timestamp: at(4),
  payload: {
    type: "message",
    role,
    content: [{ type: role === "user" ? "input_text" : "output_text", text: value }],
    ...(turn === undefined ? {} : { internal_chat_message_metadata_passthrough: { turn_id: turn } }),
  },
});
const event = (value) => ({ type: "event_msg", timestamp: at(5), payload: { type: "user_message", message: value } });

const codex = {
  plain: lines(meta("t1"), { type: "turn_context", payload: { model: "gpt-test" } }, event("Add a test"), item("assistant", "Added.")),
  "session_id field": lines({ type: "session_meta", payload: { session_id: "t2" } }, item("user", "hi"), item("assistant", "yo")),
  "first id wins": lines(meta("t3"), meta("t4"), event("x"), item("assistant", "y")),
  "no id": lines(event("x"), item("assistant", "y")),
  "item then event": lines(meta("t5"), item("user", "same "), event("same"), item("assistant", "ok")),
  "event then item": lines(meta("t6"), event("same"), item("user", "same"), item("assistant", "ok")),
  "same words in another turn": lines(meta("t7"), event("go"), item("assistant", "one"), item("user", "go"), item("assistant", "two")),
  "turn ids": lines(meta("t8"), item("user", "setup", "a"), item("user", "go", "a"), event("go"), item("assistant", "ok"), item("user", "other", "b")),
  preamble: lines(meta("t9"), item("user", "<environment_context>e</environment_context>\n# AGENTS.md instructions for /work\n<INSTRUCTIONS>i</INSTRUCTIONS>\n## My request for Codex:\nMake it fast"), item("assistant", "ok")),
  "shell command": lines(meta("t10"), event("<user_shell_command>ls</user_shell_command>"), event("then this"), item("assistant", "ok")),
  "other items": lines(meta("t11"), { type: "response_item", payload: { type: "reasoning" } }, item("developer", "no"), event("  "), event("yes"), item("assistant", "")),
  "assistant only": lines(meta("t12"), item("assistant", "y")),
  nothing: lines(meta("t13")),
};

const pi = {
  plain: lines({ type: "session", id: "p1", cwd: "/work" }, { type: "message", id: "a", parentId: null, timestamp: at(1), message: { role: "user", content: "hello" } }, { type: "message", id: "b", parentId: "a", message: { role: "assistant", content: text("hi") } }),
  "abandoned branch": lines({ type: "session", id: "p2" }, { type: "message", id: "a", parentId: null, message: { role: "user", content: "one" } }, { type: "message", id: "b", parentId: "a", message: { role: "assistant", content: text("abandoned") } }, { type: "message", id: "c", parentId: "a", message: { role: "assistant", content: text("kept") } }),
  "tool results link the tree": lines({ type: "session", id: "p3" }, { type: "message", id: "a", message: { role: "user", content: "run" } }, { type: "message", id: "t", parentId: "a", message: { role: "toolResult", content: text("big") } }, { type: "message", id: "n", parentId: "t", message: { role: "assistant", content: null } }, { type: "message", id: "d", parentId: "n", message: { role: "assistant", content: text("done") } }),
  named: lines({ type: "session", id: "p4" }, { type: "session_info", id: "i", name: "Old" }, { type: "message", id: "a", parentId: "i", message: { role: "user", content: "q" } }, { type: "session_info", id: "j", parentId: "a", name: " New " }),
  "linear without ids": lines({ type: "message", message: { role: "user", content: "v1" } }, { type: "message", message: { role: "assistant", content: "ok" } }),
  "files and a skill": lines({ type: "session", id: "p5" }, { type: "message", id: "a", message: { role: "user", content: '<file name="/a/b.txt">\ncontents\n</file>\n<file name="/c.png">[Image 1]</file>\n<skill name="tidy" location="/s">\nbody\n</skill>\n\nplease tidy' } }),
  "a skill alone": lines({ type: "session", id: "p6" }, { type: "message", id: "a", message: { role: "user", content: '<skill name="tidy" location="/s">\nbody\n</skill>' } }),
};

const cases = [];
for (const [source, group] of [["claudeAgent", claude], ["codex", codex], ["pi", pi]]) {
  for (const [name, contents] of Object.entries(group)) {
    const fileName = source === "claudeAgent" ? session : `rollout-${name.length}`;
    const lastActiveAtMs = Date.UTC(2026, 4, 1, 11);
    const thread = parseAgentSessionTranscript({
      source,
      providerInstanceId: source,
      fallbackSessionId: fileName,
      lastActiveAtMs,
      contents,
    });
    cases.push({ source, name, fileName, lastActiveAtMs, contents, thread });
  }
}

const here = NodePath.dirname(new URL(import.meta.url).pathname);
NodeFS.writeFileSync(NodePath.join(here, "../tests/fixtures/transcripts.json"), `${JSON.stringify(cases, null, 1)}\n`);
console.log(`${cases.length} cases, ${cases.filter((case_) => case_.thread !== null).length} with a thread`);
process.exit(0);

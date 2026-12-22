// The threads the fixtures are made of: upstream's recorded provider sessions,
// and synthetic ones that reach the window's and the pages' bounds. Shared by
// make-fixtures.mjs and make-http-fixtures.mjs.
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";

import { upstreamModule } from "../../talia-store/upstream/lib.mjs";

const Schema = await upstreamModule("node_modules/effect/dist/Schema.js");
const contracts = await upstreamModule("node_modules/@t3tools/contracts/src/index.ts");

export const decodeEvent = Schema.decodeUnknownSync(
  Schema.toCodecJson(contracts.OrchestrationV2DomainEvent),
);
export const encodeEvent = Schema.encodeSync(
  Schema.toCodecJson(contracts.OrchestrationV2DomainEvent),
);

/** The builders, reading recorded sessions from `recordings`. */
export function scenarios(recordings) {
  function recorded(name) {
    const file = JSON.parse(NodeFS.readFileSync(NodePath.join(recordings, `${name}.json`), "utf8"));
    const events = [];
    let skipped = 0;
    for (const stored of file.result.storedEvents) {
      try {
        decodeEvent(stored.event);
        events.push(stored.event);
      } catch {
        skipped += 1;
      }
    }
    if (skipped > 0) console.log(`${name}: ${skipped} events no longer decode`);
    return events;
  }

  const template = recorded("codex/todo_list");
  const pick = (type, test = () => true) =>
    structuredClone(template.find((event) => event.type === type && test(event.payload)));
  const templates = {
    thread: pick("thread.created"),
    run: pick("run.created"),
    message: pick("message.updated", (p) => p.role === "user"),
    userItem: pick("turn-item.updated", (p) => p.type === "user_message"),
    assistantItem: pick("turn-item.updated", (p) => p.type === "assistant_message"),
    command: pick("turn-item.updated", (p) => p.type === "command_execution"),
  };

  const at = (seconds) => new Date(Date.UTC(2026, 0, 1) + seconds * 1000).toISOString();

  /** Builds the events of one synthetic thread. */
  function builder(name) {
    const threadId = `thread:syn:${name}`;
    const events = [];
    let clock = 0;
    let next = 0;
    const push = (event) => {
      next += 1;
      events.push({ ...event, id: `event:syn:${name}:${next}`, threadId, occurredAt: at(clock) });
    };
    const envelope = (type, payload, runId) => {
      push({
        type,
        driver: "codex",
        providerInstanceId: "codex",
        ...(runId === undefined ? {} : { runId }),
        payload,
      });
    };
    const thread = structuredClone(templates.thread.payload);
    Object.assign(thread, { id: threadId, title: name, createdAt: at(0), updatedAt: at(0) });
    thread.lineage = { ...thread.lineage, rootThreadId: threadId };
    push({ type: "thread.created", providerInstanceId: "codex", payload: thread });

    let run;
    let ordinal = 0;
    const base = () => ({
      threadId,
      runId: run.id,
      nodeId: `node:syn:${name}:${run.ordinal}`,
      providerThreadId: null,
      providerTurnId: null,
      nativeItemRef: null,
      parentItemId: null,
      status: "completed",
      title: null,
      startedAt: at(clock),
      completedAt: at(clock),
      updatedAt: at(clock),
    });
    const api = {
      threadId,
      events,
      envelope,
      at: () => at(clock),
      base,
      item(type, fields) {
        clock += 1;
        ordinal += 1;
        const item = { id: `item:${name}:${ordinal}`, ...base(), ordinal, type, ...fields };
        envelope("turn-item.updated", item, run.id);
        return item;
      },
      message(role, text, extra = {}) {
        clock += 1;
        const message = structuredClone(templates.message.payload);
        Object.assign(message, {
          id: `message:${name}:${next}`,
          threadId,
          runId: run.id,
          nodeId: `node:syn:${name}:${run.ordinal}`,
          role,
          text,
          streaming: false,
          createdAt: at(clock),
          updatedAt: at(clock),
          ...extra,
        });
        envelope("message.updated", message, run.id);
        return message;
      },
      run(text, status = "completed") {
        clock += 60;
        const number = (run?.ordinal ?? 0) + 1;
        const userMessageId = `message:${name}:run-${number}`;
        run = structuredClone(templates.run.payload);
        Object.assign(run, {
          id: `run:${name}:${number}`,
          threadId,
          ordinal: number,
          status,
          userMessageId,
          rootNodeId: `node:syn:${name}:${number}`,
          activeAttemptId: null,
          requestedAt: at(clock),
          startedAt: at(clock),
          completedAt: status === "completed" ? at(clock + 30) : null,
        });
        envelope("run.created", run, run.id);
        api.message("user", text, { id: userMessageId });
        const userItem = structuredClone(templates.userItem.payload);
        api.item("user_message", {
          createdBy: userItem.createdBy,
          creationSource: userItem.creationSource,
          messageId: userMessageId,
          inputIntent: "turn_start",
          text,
          attachments: [],
        });
        return run;
      },
      answer(text) {
        const message = api.message("assistant", text);
        api.item("assistant_message", { messageId: message.id, text, streaming: false });
      },
      command(input, output, extra = {}) {
        const fields = { input, output, exitCode: 0, ...extra };
        if (fields.exitCode === undefined) delete fields.exitCode;
        api.item("command_execution", fields);
      },
    };
    return api;
  }

  const words = (seed, count) =>
    Array.from({ length: count }, (_, index) => `${seed}-${index % 17}`).join(" ");

  function manyTurns() {
    const thread = builder("many-turns");
    for (let turn = 1; turn <= 24; turn += 1) {
      thread.run(`Question ${turn} ${words("q", 12)}`);
      thread.item("reasoning", {
        text: `**Plan ${turn}**\n${words("think", 60)}`,
        streaming: false,
      });
      thread.command(`ls dir-${turn}`, words("file", 40));
      thread.command(`grep x-${turn}`, "No such file or directory", { exitCode: 2 });
      thread.answer(`Answer ${turn} ${words("a", 30)}`);
    }
    return thread;
  }

  function longTurn() {
    const thread = builder("long-turn");
    thread.run("First question");
    thread.answer("First answer");
    thread.run("Do the long job", "running");
    for (let step = 1; step <= 520; step += 1) thread.command(`step ${step}`, "ok");
    return thread;
  }

  function bulky() {
    const thread = builder("bulky");
    thread.run("Use the tools");
    thread.item("dynamic_tool", {
      toolName: "mcp__t3-code__t3_thread_read",
      input: { threadId: "thread:other", note: "x".repeat(20000) },
      output: [
        {
          type: "text",
          text: JSON.stringify({
            thread: { threadId: "thread:other", title: " Other ", link: "t3://other" },
            threadId: "thread:other",
          }),
        },
      ],
    });
    thread.item("dynamic_tool", {
      toolName: "html_render",
      input: { html: "<p>hi</p>" },
      output: {
        structuredContent: {
          htmlRender: { attachmentId: "att-1", title: " Chart ", height: 5000.4, heights: [[800, 300.5], [400, 500]] },
          sentMessage: "hello",
          linkedCount: 2,
          state: "open",
          guides: [{ outcome: "started" }],
          checks: [{ rerun: true }],
        },
      },
    });
    thread.item("dynamic_tool", { toolName: "noisy", input: "  first line\nsecond " + "y".repeat(17000), output: "" });
    thread.item("file_change", {
      fileName: "a.txt",
      diffStr: "+a\n".repeat(20000),
      oldStr: "old",
      newStr: "new",
      status: "failed",
    });
    thread.command("cat big", "z".repeat(50000), { exitCode: undefined });
    thread.command("run", "Process exited with code 3\r\n", { exitCode: undefined });
    const prompt = `Look into it. ${words("prompt", 100)}`;
    const result = `See [the report](https://example.com/${"p".repeat(300)}) and ${words("res", 80)}`;
    thread.item("subagent", {
      subagentId: "node:syn:bulky:child",
      origin: "provider_native",
      driver: "codex",
      providerInstanceId: "codex",
      childThreadId: null,
      prompt,
      result,
      title: null,
    });
    thread.item("reasoning", { text: "r".repeat(1000), streaming: false });
    thread.item("checkpoint", {
      checkpointId: "checkpoint:bulky:1",
      scopeId: "checkpoint-scope:bulky:1",
      files: Array.from({ length: 260 }, (_, index) => ({
        path: `f/${index}`,
        kind: "modified",
        additions: 1,
        deletions: 2,
      })),
    });
    thread.item("proposed_plan", {
      planId: "plan:bulky:1",
      markdown: "# Plan\n\n- one",
      streaming: false,
    });
    thread.answer("Done.");
    return thread;
  }

  return { recorded, builder, words, at, manyTurns, longTurn, bulky };
}

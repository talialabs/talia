// What an ordinary conversation writes, and the awkward cases around it: late
// and repeated updates, positions, search text and every thread event.
import {
  DRIVER,
  INSTANCE,
  SELECTION,
  assistantItem,
  at,
  attempt,
  commandItem,
  eventsOf,
  item,
  message,
  node,
  providerThread,
  providerTurn,
  request,
  run,
  scenario,
  scope,
  session,
  thread,
  toolItem,
  userItem,
} from "./builders.mjs";

const nativeRef = (nativeId, driver = DRIVER) => ({ driver, nativeId, strength: "strong" });

const conversation = (capabilities) =>
  scenario("conversation", ({ event, write }) => {
    const T = "thread:1";
    const R = "run:1";
    const N = "node:run:1";
    const inRun = { runId: R, nodeId: N };
    const text = "Fix `main.rs`, see https://example.com/issue/1 and \"quotes\"";

    write([event("thread.created", T, 0, thread(T))]);
    write([
      event(
        "message.updated",
        T,
        1,
        message(T, "message:item:user:1", { role: "user", text, ...inRun }),
        inRun,
      ),
      event(
        "run.created",
        T,
        1,
        run(T, R, {
          rootNodeId: N,
          activeAttemptId: "attempt:1",
          userMessageId: "message:item:user:1",
        }),
        { runId: R },
      ),
      event("run-attempt.created", T, 1, attempt(R, "attempt:1"), inRun),
      event("node.updated", T, 1, node(T, N, { runId: R }), inRun),
      event("checkpoint-scope.created", T, 1, scope(T, "scope:1", { runId: R }), inRun),
      event("turn-item.updated", T, 1, userItem(T, "item:user:1", { text, ...inRun }), inRun),
    ]);

    const from = { driver: DRIVER, providerInstanceId: INSTANCE };
    const placeholder = {
      status: "not_loaded",
      providerSessionId: null,
      firstRunOrdinal: null,
      lastRunOrdinal: null,
    };
    write([
      event(
        "provider-session.attached",
        T,
        2,
        session("provider-session:1", capabilities),
        from,
      ),
      event("provider-thread.updated", T, 2, providerThread(T, "provider-thread:1", placeholder)),
    ]);
    const loaded = {
      status: "active",
      ownerNodeId: N,
      nativeThreadRef: nativeRef("native-thread-1"),
      updatedAt: at(3),
    };
    write([
      event(
        "provider-thread.updated",
        T,
        3,
        providerThread(T, "provider-thread:1", loaded),
        from,
      ),
    ]);
    write([
      event(
        "run.updated",
        T,
        4,
        run(T, R, {
          status: "running",
          rootNodeId: N,
          activeAttemptId: "attempt:1",
          providerThreadId: "provider-thread:1",
          userMessageId: "message:item:user:1",
          startedAt: at(4),
        }),
        { runId: R },
      ),
      event(
        "run-attempt.updated",
        T,
        4,
        attempt(R, "attempt:1", {
          status: "running",
          providerTurnId: "provider-turn:1",
          startedAt: at(4),
        }),
        inRun,
      ),
      event(
        "node.updated",
        T,
        4,
        node(T, N, {
          runId: R,
          providerThreadId: "provider-thread:1",
          providerTurnId: "provider-turn:1",
        }),
        inRun,
      ),
      event("provider-turn.updated", T, 4, providerTurn("provider-turn:1"), inRun),
    ]);

    const streaming = (body, second) => [
      event(
        "message.updated",
        T,
        second,
        message(T, "message:item:assistant:1", {
          ...inRun,
          text: body,
          streaming: true,
          updatedAt: at(second),
        }),
        inRun,
      ),
      event(
        "turn-item.updated",
        T,
        second,
        assistantItem(T, "item:assistant:1", {
          ...inRun,
          messageId: "message:item:assistant:1",
          text: body,
          streaming: true,
          status: "running",
          updatedAt: at(second),
        }),
        inRun,
      ),
    ];
    write(streaming("He", 5));
    write(streaming("Hello", 6));
    write(streaming("Hello, 世界 and 日本語のテキスト", 7));

    const usage = (used, second) => ({
      usedTokens: used,
      maxTokens: 200000,
      inputTokens: used - 10,
      outputTokens: 10,
      updatedAt: at(second),
    });
    write([
      event(
        "provider-turn.updated",
        T,
        8,
        providerTurn("provider-turn:1", { tokenUsage: usage(1200, 8) }),
        inRun,
      ),
    ]);
    write([event("provider-turn.updated", T, 9, providerTurn("provider-turn:1"), inRun)]);

    const tool = (second, status, over = {}) =>
      event(
        "turn-item.updated",
        T,
        second,
        toolItem(T, "item:tool:1", {
          ...inRun,
          providerThreadId: "provider-thread:1",
          providerTurnId: "provider-turn:1",
          status,
          updatedAt: at(second),
          ...over,
        }),
        inRun,
      );
    write([tool(10, "running")]);
    write([tool(11, "running", { title: "Reading", output: "partial" })]);
    write([tool(12, "completed", { output: { ok: true }, completedAt: at(12) })]);

    const command = (second, status, over = {}) =>
      event(
        "turn-item.updated",
        T,
        second,
        commandItem(T, "item:command:1", { ...inRun, status, updatedAt: at(second), ...over }),
        inRun,
      );
    write([command(13, "running")]);
    write([
      command(14, "completed", { output: "a\nb\n", exitCode: 0, completedAt: at(14) }),
    ]);

    const approval = (second, status) =>
      event(
        "turn-item.updated",
        T,
        second,
        item("approval_request", T, "item:approval:1", {
          ...inRun,
          requestId: "request:1",
          requestKind: "command",
          status,
          updatedAt: at(second),
        }),
        inRun,
      );
    write([
      event("runtime-request.updated", T, 15, request("request:1"), inRun),
      approval(15, "waiting"),
    ]);
    write([
      event(
        "runtime-request.updated",
        T,
        16,
        request("request:1", { status: "resolved", resolvedAt: at(16) }),
        inRun,
      ),
      approval(16, "completed"),
    ]);

    write([
      event(
        "provider-session.updated",
        T,
        17,
        session("provider-session:1", capabilities, { status: "running", updatedAt: at(17) }),
        from,
      ),
    ]);
    write([event("thread.visited", T, 18, thread(T, { lastVisitedAt: at(18) }))]);

    const final = "Done. 世界 https://example.com/a?b=1#c";
    write([
      event(
        "message.updated",
        T,
        19,
        message(T, "message:item:assistant:1", { ...inRun, text: final, updatedAt: at(19) }),
        inRun,
      ),
      event(
        "turn-item.updated",
        T,
        19,
        assistantItem(T, "item:assistant:1", {
          ...inRun,
          messageId: "message:item:assistant:1",
          text: final,
          updatedAt: at(19),
          completedAt: at(19),
        }),
        inRun,
      ),
      event(
        "provider-turn.updated",
        T,
        19,
        providerTurn("provider-turn:1", {
          status: "completed",
          completedAt: at(19),
          tokenUsage: usage(2400, 19),
        }),
        inRun,
      ),
    ]);
    write([
      event(
        "run.updated",
        T,
        20,
        run(T, R, {
          status: "completed",
          rootNodeId: N,
          activeAttemptId: "attempt:1",
          providerThreadId: "provider-thread:1",
          userMessageId: "message:item:user:1",
          startedAt: at(4),
          completedAt: at(20),
        }),
        { runId: R },
      ),
      event(
        "run-attempt.updated",
        T,
        20,
        attempt(R, "attempt:1", {
          status: "completed",
          providerTurnId: "provider-turn:1",
          startedAt: at(4),
          completedAt: at(20),
        }),
        inRun,
      ),
      event(
        "node.updated",
        T,
        20,
        node(T, N, { runId: R, status: "completed", completedAt: at(20) }),
        inRun,
      ),
      event(
        "provider-thread.updated",
        T,
        20,
        providerThread(T, "provider-thread:1", {
          ...loaded,
          status: "idle",
          updatedAt: at(20),
        }),
        from,
      ),
    ]);
    write([
      event(
        "provider-session.detached",
        T,
        21,
        { providerSessionId: "provider-session:1", detachedAt: at(21), reason: "idle" },
        from,
      ),
    ]);
  });

/** Updates that leave out what was recorded, and events that do not bump the thread. */
const lateAndRepeated = (capabilities) =>
  scenario("late-and-repeated", ({ event, write }) => {
    const T = "thread:1";
    const CHILD = "thread:child";
    const R = "run:1";
    write([
      event("thread.created", T, 0, thread(T)),
      event("thread.created", CHILD, 0, thread(CHILD)),
    ]);
    write([event("thread.created", T, 1, thread(T, { title: "Renamed", updatedAt: at(1) }))]);

    const delivery = { disposition: "open", nextGeneration: 1, delivery: null };
    write([
      event(
        "run.created",
        T,
        2,
        run(T, R, {
          delegatedCompletion: delivery,
          explicitQueue: true,
          restartCancelledBackgroundWork: [{ kind: "shell", label: "npm run dev" }],
        }),
      ),
    ]);
    write([event("run.updated", T, 3, run(T, R, { status: "running" }))]);
    write([
      event(
        "run.updated",
        T,
        4,
        run(T, R, {
          status: "waiting",
          output: { value: { answer: 1, ok: true }, submittedAt: at(4) },
        }),
      ),
    ]);
    write([
      event(
        "run.updated",
        T,
        5,
        run(T, R, { status: "completed", output: { value: "other", submittedAt: at(5) } }),
      ),
    ]);
    write([
      event(
        "run.updated",
        T,
        6,
        run(T, R, {
          status: "completed",
          delegatedCompletion: { ...delivery, disposition: "disposed" },
          restartCancelledBackgroundWork: [],
        }),
        { cleanup: true },
      ),
    ]);

    const tasks = (list, second, extra = {}) =>
      event(
        "provider-thread.updated",
        T,
        second,
        providerThread(T, "provider-thread:1", {
          pendingBackgroundTasks: list,
          updatedAt: at(second),
        }),
        extra,
      );
    const first = { kind: "command", taskId: "task:1", description: "build" };
    const second = { kind: "monitor", taskId: "task:2", needsUserAction: true };
    write([tasks([first, second], 7, { runId: "run:a" })]);
    write([tasks([first, second, { kind: "command", taskId: "task:3" }], 8, { runId: "run:b" })]);
    write([
      tasks(
        [
          { ...first, needsUserAction: true },
          { kind: "monitor", taskId: "task:2" },
          { kind: "command", taskId: "task:3", runId: "run:c" },
        ],
        9,
      ),
    ]);
    write([tasks([{ ...first, needsUserAction: true }, second], 10, { runId: "run:d" })]);

    // A provider thread of another app thread, one of none, and a placeholder.
    write([
      event(
        "provider-thread.updated",
        T,
        11,
        providerThread(CHILD, "provider-thread:child", { updatedAt: at(11) }),
      ),
      event(
        "provider-thread.updated",
        T,
        11,
        providerThread(null, "provider-thread:none", { updatedAt: at(11) }),
      ),
      event(
        "provider-thread.updated",
        CHILD,
        11,
        providerThread(CHILD, "provider-thread:later", {
          status: "not_loaded",
          providerSessionId: null,
          firstRunOrdinal: null,
          updatedAt: at(11),
        }),
      ),
    ]);
    // A cleanup write: the records change, the thread's activity time does not.
    write([
      event(
        "provider-thread.updated",
        T,
        12,
        providerThread(T, "provider-thread:1", { status: "closed", updatedAt: at(12) }),
        { cleanup: true },
      ),
      event("node.updated", T, 12, node(T, "node:x", { status: "cancelled" }), {
        cleanup: true,
      }),
    ]);

    const turn = (second, over) =>
      event("provider-turn.updated", T, second, providerTurn("provider-turn:1", over));
    const usage = { usedTokens: 10, updatedAt: at(13) };
    const whole = {
      usageStatus: "complete",
      usageScope: "main_agent",
      hasSubagents: false,
      inputTokens: 3,
      outputTokens: 4,
    };
    write([turn(13, { tokenUsage: usage })]);
    write([
      turn(14, {
        status: "completed",
        completedAt: at(14),
        nativeTurnRef: nativeRef("native-turn-1", "codex"),
        turnTokenUsage: whole,
      }),
    ]);
    write([
      turn(15, {
        status: "completed",
        nativeTurnRef: nativeRef("native-turn-1", "opencode"),
        turnTokenUsage: whole,
      }),
    ]);
    write([turn(16, { tokenUsage: { usedTokens: 20, updatedAt: at(16) } })]);
    write([
      turn(17, {
        status: "completed",
        completedAt: at(17),
        nativeTurnRef: nativeRef("native-turn-1", "opencode"),
        turnTokenUsage: whole,
      }),
    ]);

    write([
      event("provider-session.attached", T, 18, session("provider-session:1", capabilities)),
      event("provider-session.attached", CHILD, 18, session("provider-session:1", capabilities)),
    ]);
    write([
      event("provider-session.attached", T, 19, session("provider-session:1", capabilities)),
    ]);
    write([
      event("provider-session.detached", T, 20, {
        providerSessionId: "provider-session:1",
        detachedAt: at(20),
      }),
    ]);
    // A message and a node that change thread.
    write([
      event("message.updated", T, 21, message(T, "message:moved", { streaming: true })),
      event("node.updated", T, 21, node(T, "node:moved")),
    ]);
    write([
      event(
        "message.updated",
        CHILD,
        22,
        message(CHILD, "message:moved", { streaming: true, updatedAt: at(22) }),
      ),
      event("node.updated", CHILD, 22, node(CHILD, "node:moved", { kind: "tool_call" })),
    ]);
  });

/**
 * Tools that end: with the ids they had, with a node or a parent that arrives late, too large to
 * be written in place, and begun again.
 */
const ended = () =>
  scenario("ended", ({ event, write }) => {
    const T = "thread:1";
    const command = (second, name, over = {}) =>
      event(
        "turn-item.updated",
        T,
        second,
        item("command_execution", T, `item:${name}`, {
          runId: "run:1",
          nodeId: `node:${name}`,
          providerThreadId: "provider-thread:1",
          providerTurnId: "provider-turn:1",
          status: "running",
          input: `run ${name}`,
          updatedAt: at(second),
          ...over,
        }),
      );
    const tool = (second, name, over = {}, extra = {}) =>
      event(
        "node.updated",
        T,
        second,
        node(T, `node:${name}`, {
          runId: "run:1",
          parentNodeId: "node:root",
          rootNodeId: "node:root",
          kind: "tool_call",
          providerThreadId: "provider-thread:1",
          providerTurnId: "provider-turn:1",
          ...over,
        }),
        extra,
      );
    const done = (second) => ({ status: "completed", completedAt: at(second) });
    write([event("thread.created", T, 0, thread(T))]);
    write([event("run.created", T, 1, run(T, "run:1", { status: "running" }))]);
    for (const name of ["plain", "failed", "large"]) write([tool(2, name), command(2, name)]);
    write([tool(2, "late", { parentNodeId: null }), command(2, "late", { nodeId: null })]);
    write([command(3, "plain", { output: "one line" })]);
    write([tool(4, "plain", done(4)), command(4, "plain", { ...done(4), output: "two lines" })]);
    write([
      tool(5, "failed", { status: "failed", completedAt: at(5) }),
      command(5, "failed", { status: "failed", completedAt: at(5), exitCode: 1 }),
    ]);
    write([tool(6, "late", done(6)), command(6, "late", { ...done(6), output: "late" })]);
    write([command(7, "large", { ...done(7), output: "é".repeat(40_000) })]);
    // Written again as it is, begun again, and ended by a cleanup.
    write([tool(8, "plain", done(4)), command(8, "plain", { ...done(4), output: "two lines" })]);
    write([tool(9, "plain", { startedAt: at(9) }), command(9, "plain")]);
    write([tool(10, "large", { status: "cancelled" }, { cleanup: true })]);
  });

const positions = () =>
  scenario("positions", ({ event, write }) => {
    const T = "thread:1";
    const at1 = (second, id, over) =>
      event(
        "turn-item.updated",
        T,
        second,
        userItem(T, id, { updatedAt: at(second), runId: "run:1", ...over }),
      );
    write([event("thread.created", T, 0, thread(T))]);
    write([
      event("run.created", T, 1, run(T, "run:1", { status: "running" })),
      at1(1, "item:a"),
    ]);
    write([at1(2, "item:b"), at1(2, "item:steer", { status: "pending" })]);
    write([at1(3, "item:c"), at1(3, "item:d")]);
    write([at1(4, "item:steer", { status: "pending", text: "edited" })]);
    write([at1(5, "item:steer", { status: "completed" })], {
      moveTurnItemToEnd: "item:steer",
    });
    write([at1(6, "item:d")], { moveTurnItemToEnd: "item:d" });
    write([at1(7, "item:b")], { moveTurnItemToEnd: "item:b" });
    // A run given in the same write, one already stored, one unknown, none.
    write([
      event("run.created", T, 8, run(T, "run:2", { ordinal: 2, status: "queued" })),
      at1(8, "item:e", { runId: "run:2" }),
      at1(8, "item:queued", { runId: "run:2", status: "pending" }),
    ]);
    write([
      at1(9, "item:f", { runId: "run:2" }),
      at1(9, "item:unknown", { runId: "run:9" }),
      at1(9, "item:free", { runId: null }),
    ]);
    write([
      at1(10, "item:free", { runId: null, text: "again" }),
      at1(10, "item:c", { runId: "run:2" }),
      at1(10, "item:steer", { runId: "run:2", status: "pending" }),
    ]);
    write([at1(11, "item:steer", { runId: "run:2", status: "running" })]);
  });

/** Which finished dynamic tool rows keep their output in the timeline. */
const inlineOutput = () =>
  scenario("inline-output", ({ event, write }) => {
    const T = "thread:1";
    write([event("thread.created", T, 0, thread(T))]);
    const cases = [
      { output: "ok" },
      { output: { viewedImagePath: "/work/a.png" } },
      { input: { htmlRender: 1 } },
      { output: { t3McpApp: { server: "s", tool: "t" } } },
      { output: { SentMessage: "upper case" } },
      { title: "sentMessag", output: "ſentMessage" },
      { toolName: "mcp__t3-code__delegate_task" },
      { toolName: "mcp__t3-code__send_to_user" },
      { toolName: "t3-code.t3_widget_set" },
      { toolName: "delegate task" },
      { toolName: "delegate𝔘task" },
      { toolName: "other", input: { toolName: "delegate_task" } },
      { toolName: "a", input: 'x "toolName":"send_to_user"' },
      { toolName: "execute", output: '{"homeWidgetId":"w"}' },
      { toolName: "execute", output: { widget: { id: "w" } } },
      { toolName: "execute", output: { homeWidgetId: "  " } },
      { toolName: "execute", output: { homeWidgetId: 4 } },
      { toolName: "execute", output: { homeWidgetId: "w".repeat(257) } },
      { toolName: "execute", output: { homeWidgetId: "w", isError: true } },
      { toolName: "execute", output: { homeWidgetId: "w", error: null } },
      { toolName: "execute", output: { homeWidgetId: "w", error: 0 } },
      { toolName: "execute", output: { _tag: "OrchestratorMcpFailure", homeWidgetId: "w" } },
      { toolName: "execute", output: [{ type: "text", text: ' {"homeWidgetId":"w"}' }] },
      { toolName: "execute", output: [{ text: { text: '{"homeWidgetId":"w"}' } }] },
      { toolName: "execute", output: [{ text: "x" }, { text: '{"is_error":true}' }] },
      { toolName: "execute", output: { content: [{ text: '{"homeWidgetId":"w"}' }] } },
      { toolName: "execute", output: { structuredContent: { homeWidgetId: "w" }, content: 1 } },
      { toolName: "execute", output: { structuredContent: null, homeWidgetId: "w" } },
      { toolName: "execute", output: { output: 'at 1\nCommand output:\n{"homeWidgetId":"w"}' } },
      { toolName: "execute", output: `{"homeWidgetId":"w","pad":"${"é".repeat(8200)}"}` },
      { toolName: "execute", output: `{"homeWidgetId":"w","pad":"${"e".repeat(8200)}"}` },
      { toolName: "execute", output: Array.from({ length: 33 }, () => ({ text: "{}" })) },
      {
        toolName: "execute",
        output: { content: { content: { content: { content: { homeWidgetId: "w" } } } } },
      },
      {
        toolName: "execute",
        output: {
          content: { content: { content: { content: { content: { homeWidgetId: "w" } } } } },
        },
      },
      { toolName: "mcp__t3code__t3_widget_set completed", output: { homeWidgetId: "w" } },
    ];
    cases.forEach((over, index) => {
      write([
        event(
          "turn-item.updated",
          T,
          index + 1,
          toolItem(T, `item:${index}`, { ordinal: 0, ...over }),
        ),
      ]);
    });
    // The column follows the item through a running update and a settled one.
    write([
      event("turn-item.updated", T, 90, toolItem(T, "item:0", { status: "running" })),
    ]);
    write([
      event(
        "turn-item.updated",
        T,
        91,
        toolItem(T, "item:0", { status: "running", output: { sentMessage: "x" } }),
      ),
    ]);
    write([
      event("turn-item.updated", T, 92, toolItem(T, "item:0", { output: { sentMessage: "x" } })),
    ]);
  });

const search = () =>
  scenario("search", ({ event, write }) => {
    const T = "thread:1";
    const OTHER = "thread:2";
    const say = (threadId, id, second, over) =>
      event(
        "message.updated",
        threadId,
        second,
        message(threadId, id, { updatedAt: at(second), ...over }),
      );
    write([
      event("thread.created", T, 0, thread(T)),
      event("thread.created", OTHER, 0, thread(OTHER)),
    ]);
    write([
      say(T, "message:1", 1, { role: "user", text: "see [the docs](https://docs.rs/tokio)" }),
      say(T, "message:2", 1, { text: "東京タワー and 中文 mixed words" }),
      say(OTHER, "message:3", 1, { text: "“curly” quotes — and a dash" }),
      say(OTHER, "message:4", 1, { text: "", attachments: [] }),
    ]);
    write([say(T, "message:2", 2, { text: "changed 東京" })]);
    write([say(T, "message:2", 3, { text: "changed 東京", streaming: true })]);
    write([say(T, "message:2", 4, { text: "changed 大阪", streaming: true })]);
    write([say(T, "message:2", 5, { text: "changed 大阪" })]);
    write([event("thread.archived", T, 6, thread(T, { archivedAt: at(6) }))]);
    write([say(T, "message:5", 7, { text: "written while archived" })]);
    write([event("thread.unarchived", T, 8, thread(T))]);
    write([event("thread.deleted", OTHER, 9, thread(OTHER, { deletedAt: at(9) }))]);
  });

const threadEvents = (capabilities) =>
  scenario("threads", ({ event, write }) => {
    const T = "thread:1";
    const FORK = "thread:fork";
    write([event("thread.created", T, 0, thread(T, { worktreePath: "/work/a" }))]);
    write([
      event("run.created", T, 1, run(T, "run:1", { status: "completed" })),
      event("run.created", T, 1, run(T, "run:2", { ordinal: 2, status: "rolled_back" })),
      event("run.created", T, 1, run(T, "run:3", { ordinal: 3, status: "completed" })),
      event("run.created", T, 1, run(T, "run:4", { ordinal: 4, status: "completed" })),
    ]);
    const forked = thread(FORK, {
      forkedFrom: { type: "run", threadId: T, runId: "run:3" },
      lineage: { parentThreadId: T, relationshipToParent: "fork", rootThreadId: T },
    });
    write([event("thread.created", FORK, 2, forked)]);
    // Read once; a later fork point does not replace it.
    write([
      event("thread.created", FORK, 3, {
        ...forked,
        forkedFrom: { type: "run", threadId: T, runId: "run:4" },
      }),
    ]);

    let second = 10;
    const change = (type, over) => {
      second += 1;
      write([
        event(
          type,
          T,
          second,
          thread(T, { worktreePath: "/work/a", updatedAt: at(second), ...over }),
        ),
      ]);
    };
    const settled = { settledOverride: "settled", settledAt: at(12) };
    change("thread.visited", { lastVisitedAt: at(11) });
    change("thread.settled", settled);
    change("thread.settled", settled);
    change("thread.metadata-updated", { ...settled, title: "Same worktree" });
    change("thread.metadata-updated", { ...settled, worktreePath: "/work/b" });
    change("thread.settled", { settledOverride: "settled", settledAt: at(16) });
    change("thread.settled", { settledOverride: "settled", settledAt: at(17) });
    change("thread.unsettled", {});
    change("thread.settled", { ...settled, worktreePath: null });
    change("thread.metadata-updated", { worktreePath: null });
    change("thread.snoozed", { snoozedUntil: at(900), snoozedAt: at(20) });
    change("thread.unsnoozed", {});
    change("thread.pinned", { pinnedAt: at(22), pinOrderKey: "a0" });
    change("thread.pin-reordered", { pinnedAt: at(22), pinOrderKey: "a1" });
    change("thread.unpinned", {});
    change("thread.active-reordered", { activeOrderKey: "b0" });
    change("thread.auto-settle-set", { autoSettle: false });
    change("thread.tags-updated", { tags: ["one", "two"] });
    change("thread.tool-overrides-updated", { toolOverrides: { skills: { review: false } } });
    change("thread.marked-unread", { lastVisitedAt: null });
    change("thread.pull-request-synced", { pullRequests: [] });
    change("thread.issue-synced", { issues: [] });
    change("thread.runtime-mode-updated", { runtimeMode: "approval-required" });
    change("thread.interaction-mode-updated", { interactionMode: "plan" });
    change("thread.model-selection-updated", {
      modelSelection: { ...SELECTION, options: [{ id: "effort", value: "high" }] },
    });
    change("thread.provider-switched", { providerInstanceId: "codex" });
    change("thread.guest-share-updated", { guestShare: null });
    change("thread.archived", { archivedAt: at(38) });
    change("thread.unarchived", {});
    change("thread.deleted", { deletedAt: at(40) });
    write([
      event("provider-session.attached", T, 50, session("provider-session:1", capabilities)),
    ]);
  });

export const conversationScenarios = (capabilities) => [
  conversation(capabilities),
  lateAndRepeated(capabilities),
  ended(),
  positions(),
  inlineOutput(),
  search(),
  threadEvents(capabilities),
];

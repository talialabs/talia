// Shared helpers for the capture drivers. See ../README.md.
//
// A driver opens an Agent SDK query with the options upstream's Claude adapter
// sets (ClaudeAdapterV2.ts, makeClaudeQueryOptions and the runner's openQuery),
// but with `pathToClaudeCodeExecutable` pointing at the recording wrapper. The
// wrapper writes the wire; this file writes `driver.ndjson`, the same session
// seen from the SDK's side: every SDK call, every callback and every message
// the SDK delivered.

import { createRequire } from "node:module";
import { appendFileSync, mkdirSync, realpathSync, rmSync } from "node:fs";
import { randomUUID } from "node:crypto";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));

const upstream = process.env.TALIA_UPSTREAM;
if (!upstream) throw new Error("TALIA_UPSTREAM is not set; run `. scripts/upstream-env.sh` first");
const outRoot = process.env.CLAUDE_WIRE_OUT;
if (!outRoot) throw new Error("CLAUDE_WIRE_OUT is not set (the directory for raw captures)");
const workRoot = process.env.CLAUDE_WIRE_WORK;
if (!workRoot) throw new Error("CLAUDE_WIRE_WORK is not set (a throwaway directory for the agent)");

// The SDK and zod are loaded from upstream's server package, so the captures
// use exactly the SDK version upstream pins.
const serverRequire = createRequire(join(upstream, "apps/server/package.json"));
export const sdk = await import(
  pathToFileURL(serverRequire.resolve("@anthropic-ai/claude-agent-sdk")).href
);
export const { z } = await import(pathToFileURL(serverRequire.resolve("zod")).href);

export const CHEAP_MODEL = process.env.CLAUDE_WIRE_MODEL ?? "claude-haiku-5-5";
export const OTHER_MODEL = process.env.CLAUDE_WIRE_OTHER_MODEL ?? "claude-sonnet-5-5";

// ClaudeHome.ts, CLAUDE_HOST_SESSION_VARIABLES: what upstream removes from the
// environment it gives the CLI. The second list is what a Claude Code or T3
// Code session that runs this driver adds on top; a server's own environment
// would not have them.
const HOST_SESSION_VARIABLES = [
  "CLAUDECODE",
  "CLAUDE_CODE_SESSION_ID",
  "CLAUDE_CODE_HOST_SESSION_ID",
  "CLAUDE_CODE_CHILD_SESSION",
  "CLAUDE_CODE_SESSION_ATTENDED",
  "CLAUDE_CODE_MESSAGING_SOCKET",
  "CLAUDE_CODE_MESSAGING_TOKEN",
  "CLAUDE_CODE_EXECPATH",
  "CLAUDE_CODE_DESKTOP_APP_VERSION",
  "CLAUDE_EFFORT",
  "CLAUDE_PID",
  "CLAUDE_AGENT_SDK_VERSION",
];
const DRIVER_HOST_VARIABLES = [
  "AI_AGENT",
  "CLAUDE_CODE_AUTO_COMPACT_WINDOW",
  "CLAUDE_CODE_CHILD_NOTES_DIR",
  "CLAUDE_CODE_STARTER_READS_FOLDER_SETTINGS",
  "CLAUDE_CODE_TASK_LIST_ID",
  "CLAUDE_CODE_SDK_READS_SESSION_STATE",
  "ELECTRON_RUN_AS_NODE",
  "T3CODE_THREAD_ID",
  // This tool's own variables.
  "CLAUDE_WIRE_BASE",
  "CLAUDE_WIRE_OUT",
  "CLAUDE_WIRE_WORK",
  "CLAUDE_WIRE_MODEL",
  "CLAUDE_WIRE_OTHER_MODEL",
];

export function baseEnvironment() {
  const env = { ...process.env, CLAUDE_CODE_ENTRYPOINT: "t3-code" };
  for (const name of [...HOST_SESSION_VARIABLES, ...DRIVER_HOST_VARIABLES]) delete env[name];
  // Not something upstream sets for a session (only for its capability probe).
  // Set here so the captures do not connect the account's claude.ai connectors.
  env.ENABLE_CLAUDEAI_MCP_SERVERS = "false";
  return env;
}

export const sleep = (ms) => new Promise((done) => setTimeout(done, ms));

/** An async iterable fed by `push`, like the prompt queue upstream hands to `query()`. */
function promptQueue() {
  const items = [];
  let wake;
  let closed = false;
  return {
    push(item) {
      items.push(item);
      wake?.();
    },
    close() {
      closed = true;
      wake?.();
    },
    async *[Symbol.asyncIterator]() {
      for (;;) {
        while (items.length > 0) yield items.shift();
        if (closed) return;
        await new Promise((done) => (wake = done));
        wake = undefined;
      }
    },
  };
}

function describe(value) {
  if (value instanceof Error) return { error: value.message };
  if (value === undefined) return null;
  try {
    return JSON.parse(
      JSON.stringify(value, (_key, item) => (typeof item === "function" ? "<function>" : item)),
    );
  } catch {
    return String(value);
  }
}

/**
 * One capture: a directory for the wrapper's files and the driver log, and a
 * throwaway working directory for the agent.
 */
export function capture(name) {
  const dir = join(outRoot, name);
  rmSync(dir, { recursive: true, force: true });
  mkdirSync(dir, { recursive: true });
  const work = join(workRoot, name);
  rmSync(work, { recursive: true, force: true });
  mkdirSync(work, { recursive: true });
  const cwd = realpathSync(work);
  const logPath = join(dir, "driver.ndjson");
  const log = (record) =>
    appendFileSync(logPath, JSON.stringify({ t: Date.now(), ...record }) + "\n");
  log({ kind: "note", text: `capture ${name}`, sdkVersion: sdk.AGENT_SDK_VERSION ?? null });

  /**
   * Opens a query the way upstream does.
   *
   * `overrides` are merged over the upstream-shaped options. `permission`
   * decides each `canUseTool` call: (toolName, input, options) => PermissionResult.
   */
  function open({
    sessionId,
    resume,
    resumeSessionAt,
    model = CHEAP_MODEL,
    permissionMode = "bypassPermissions",
    permission,
    mcpServers,
    overrides = {},
    env = {},
    stopHook,
    subagentStartHook,
  } = {}) {
    const prompts = promptQueue();
    const messages = [];
    const waiters = [];
    let ended = false;
    let failure;

    const callback =
      (label, fn) =>
      async (...args) => {
        log({ kind: "callback", name: label, args: describe(args.map(stripSignal)) });
        try {
          const result = await fn(...args);
          log({ kind: "callback_return", name: label, result: describe(result) });
          return result;
        } catch (error) {
          log({ kind: "callback_throw", name: label, error: String(error) });
          throw error;
        }
      };

    const canUseTool = callback("canUseTool", async (toolName, input, options) => {
      if (permission) return permission(toolName, input, options);
      return { behavior: "allow", updatedInput: input, toolUseID: options.toolUseID };
    });
    const onStop = callback("hook:Stop", async (input) => (stopHook ? stopHook(input) : {}));
    const hooks = {
      ...(subagentStartHook
        ? { SubagentStart: [{ hooks: [callback("hook:SubagentStart", subagentStartHook)] }] }
        : {}),
      Stop: [{ hooks: [onStop] }],
    };

    const options = {
      model,
      title: "wire capture",
      tools: { type: "preset", preset: "claude_code" },
      permissionMode,
      includePartialMessages: true,
      promptSuggestions: false,
      ...(resume === undefined ? { sessionId: sessionId ?? randomUUID() } : { resume }),
      ...(resumeSessionAt === undefined ? {} : { resumeSessionAt }),
      canUseTool,
      ...(permissionMode === "bypassPermissions" ? { allowDangerouslySkipPermissions: true } : {}),
      thinking: { type: "adaptive", display: "summarized" },
      settings: { showThinkingSummaries: true },
      onUserDialog: callback("onUserDialog", async () => ({ behavior: "cancel" })),
      onElicitation: callback("onElicitation", async () => ({ action: "decline" })),
      supportedDialogKinds: ["resume_return"],
      pathToClaudeCodeExecutable: resolve(here, "record-claude"),
      env: {
        ...baseEnvironment(),
        ...(resume === undefined
          ? {}
          : {
              CLAUDE_CODE_RESUME_INTERRUPTED_TURN: "1",
              CLAUDE_CODE_RESUME_REASON: "user_resume",
              MCP_CONNECTION_NONBLOCKING: "0",
            }),
        T3CODE_THREAD_ID: "thread-wire-capture",
        CLAUDE_CODE_TASK_LIST_ID: "thread-wire-capture",
        CLAUDE_WIRE_DIR: dir,
        ...env,
      },
      systemPrompt: {
        type: "preset",
        preset: "claude_code",
        append: "This session is a protocol capture. Follow each instruction literally and briefly.",
      },
      hooks,
      extraArgs: { "thinking-display": "summarized" },
      additionalDirectories: [cwd],
      cwd,
      stderr: () => {},
      ...overrides,
    };
    log({ kind: "call", name: "query.open", args: describe({ ...options, env: "<see launch file>" }) });
    const query = sdk.query({ prompt: prompts, options });

    const reader = (async () => {
      try {
        for await (const message of query) {
          messages.push(message);
          log({
            kind: "sdk_message",
            type: message.type,
            ...(message.subtype === undefined ? {} : { subtype: message.subtype }),
            ...(message.uuid === undefined ? {} : { uuid: message.uuid }),
            ...(message.type === "stream_event" ? { event: message.event?.type } : {}),
          });
          for (const waiter of [...waiters]) waiter.check();
        }
      } catch (error) {
        failure = error;
        log({ kind: "stream_error", error: String(error), detail: describe({ ...error }) });
      }
      ended = true;
      log({ kind: "stream_end" });
      for (const waiter of [...waiters]) waiter.check();
    })();

    /** Resolves with the first message at or after `from` that matches, or null when the stream ends. */
    function waitFor(predicate, { from = 0, timeoutMs = 120_000, label = "message" } = {}) {
      return new Promise((done, fail) => {
        let index = from;
        const timer = setTimeout(() => {
          waiters.splice(waiters.indexOf(waiter), 1);
          log({ kind: "wait_timeout", label });
          fail(new Error(`timed out waiting for ${label}`));
        }, timeoutMs);
        const waiter = {
          check() {
            for (; index < messages.length; index++) {
              if (predicate(messages[index])) {
                clearTimeout(timer);
                waiters.splice(waiters.indexOf(waiter), 1);
                done({ message: messages[index], index });
                return;
              }
            }
            if (ended) {
              clearTimeout(timer);
              waiters.splice(waiters.indexOf(waiter), 1);
              done({ message: null, index });
            }
          },
        };
        waiters.push(waiter);
        waiter.check();
      });
    }

    /** Calls an SDK method on the query and logs the call and its outcome. */
    async function call(name, ...args) {
      log({ kind: "call", name: `query.${name}`, args: describe(args) });
      try {
        const value = await query[name](...args);
        log({ kind: "return", name: `query.${name}`, value: describe(value) });
        return value;
      } catch (error) {
        log({ kind: "throw", name: `query.${name}`, error: String(error) });
        return undefined;
      }
    }

    /** A raw control request, sent the way upstream's sendClaudeControlRequest does. */
    async function request(body) {
      log({ kind: "call", name: "query.request", args: describe([body]) });
      try {
        const reply = await Reflect.apply(Reflect.get(query, "request"), query, [body]);
        log({ kind: "return", name: "query.request", value: describe(reply) });
        return reply?.response;
      } catch (error) {
        log({ kind: "throw", name: "query.request", error: String(error) });
        return undefined;
      }
    }

    /** `prompt.offer`: pushes one user message into the prompt queue. */
    function offer(text, extra = {}) {
      const message = {
        type: "user",
        message: { role: "user", content: text },
        parent_tool_use_id: null,
        uuid: randomUUID(),
        ...extra,
      };
      log({ kind: "call", name: "prompt.offer", args: [message] });
      prompts.push(message);
      return message;
    }

    /** Offers a prompt and waits for the result that ends its turn. */
    async function turn(text, extra = {}) {
      const from = messages.length;
      offer(text, extra);
      return waitFor((message) => message.type === "result", { from, label: "result" });
    }

    async function close() {
      log({ kind: "call", name: "query.close" });
      prompts.close();
      query.close();
      await Promise.race([reader, sleep(15_000)]);
      log({ kind: "return", name: "query.close" });
    }

    return {
      query,
      options,
      messages,
      waitFor,
      call,
      request,
      offer,
      turn,
      close,
      get ended() {
        return ended;
      },
      get failure() {
        return failure;
      },
      count: () => messages.length,
    };
  }

  return { name, dir, cwd, log, open };
}

function stripSignal(value) {
  if (value && typeof value === "object" && "signal" in value) {
    const { signal: _signal, ...rest } = value;
    return rest;
  }
  return value;
}

export const isInit = (message) => message.type === "system" && message.subtype === "init";
export const isResult = (message) => message.type === "result";
export const toolUseIn = (message, name) =>
  message.type === "assistant" && Array.isArray(message.message?.content)
    ? message.message.content.find(
        (block) => block.type === "tool_use" && (name === undefined || block.name === name),
      )
    : undefined;

/** Runs one scenario and makes sure the process exits. */
export async function run(name, body) {
  const session = capture(name);
  try {
    await body(session);
    session.log({ kind: "note", text: "scenario finished" });
  } catch (error) {
    session.log({ kind: "note", text: `scenario failed: ${error?.stack ?? error}` });
    console.error(error);
    process.exitCode = 1;
  }
  // Leave the wrapper a moment to write its exit record.
  await sleep(1500);
  process.exit();
}

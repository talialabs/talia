// Runs scenarios.json through upstream's copy of the Agent SDK against a
// recording stub of the CLI, and writes what the SDK did: the command it
// spawned, the lines it wrote and the messages it delivered.
//
// Run it with regenerate.sh; tests/it/sdk_wire.rs runs the same scenarios
// through the Rust client and compares.

import { createRequire } from "node:module";
import { EventEmitter } from "node:events";
import { PassThrough } from "node:stream";
import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const upstream = process.env.TALIA_UPSTREAM;
if (!upstream) throw new Error("TALIA_UPSTREAM is not set; run `. scripts/upstream-env.sh`");
const serverRequire = createRequire(join(upstream, "apps/server/package.json"));
const sdkPath = serverRequire.resolve("@anthropic-ai/claude-agent-sdk");
const sdk = await import(pathToFileURL(sdkPath).href);
const sdkVersion = JSON.parse(readFileSync(join(dirname(sdkPath), "package.json"), "utf8")).version;

const spec = JSON.parse(readFileSync(join(here, "scenarios.json"), "utf8"));

const initializeResponse = {
  commands: [],
  agents: [],
  output_style: "default",
  available_output_styles: ["default"],
  models: [],
  account: {},
};

function deadline(promise, what) {
  let timer;
  return Promise.race([
    promise,
    new Promise((_, fail) => {
      timer = setTimeout(() => fail(new Error(`timed out waiting for ${what}`)), 5000);
    }),
  ]).finally(() => clearTimeout(timer));
}

const settle = () => new Promise((done) => setTimeout(done, 30));

/** The CLI's side of the pipes. */
function stubProcess() {
  const stdin = new PassThrough();
  const stdout = new PassThrough();
  const events = new EventEmitter();
  const lines = [];
  let taken = 0;
  let waiting;
  let partial = "";
  stdin.setEncoding("utf8");
  stdin.on("data", (chunk) => {
    partial += chunk;
    let at;
    while ((at = partial.indexOf("\n")) >= 0) {
      lines.push(partial.slice(0, at));
      partial = partial.slice(at + 1);
    }
    waiting?.();
  });
  const ended = new Promise((done) => stdin.on("end", done));
  const child = {
    stdin,
    stdout,
    killed: false,
    exitCode: null,
    kill() {
      this.killed = true;
      return true;
    },
    on: (name, listener) => events.on(name, listener),
    once: (name, listener) => events.once(name, listener),
    off: (name, listener) => events.off(name, listener),
  };
  return {
    child,
    lines,
    ended,
    async next(what) {
      while (lines.length <= taken) {
        await deadline(new Promise((done) => (waiting = done)), what);
      }
      return JSON.parse(lines[taken++]);
    },
    write(message) {
      stdout.write(`${JSON.stringify(message)}\n`);
    },
    exit(code) {
      if (child.exitCode !== null) return;
      stdout.end();
      child.exitCode = code;
      setImmediate(() => events.emit("exit", code, null));
    },
  };
}

class McpServer {
  async connect(transport) {
    this.transport = transport;
    transport.onmessage = (message) => {
      if (message.method === undefined || message.id === undefined) return;
      const result = spec.mcpServer[message.method] ?? {};
      void transport.send({ jsonrpc: "2.0", id: message.id, result });
    };
    await transport.start();
  }
  async close() {}
}

function sdkOptions(o, answers, servers) {
  const options = { env: o.env };
  const copy = (name, as = name) => {
    if (o[name] !== undefined) options[as] = o[name];
  };
  [
    "cwd", "executableArgs", "model", "title", "permissionMode", "includePartialMessages",
    "promptSuggestions", "effort", "sessionId", "resume", "resumeSessionAt", "forkSession",
    "allowDangerouslySkipPermissions", "maxTurns", "maxBudgetUsd", "maxThinkingTokens", "agent",
    "betas", "debugFile", "debug", "fallbackModel", "includeHookEvents", "persistSession",
    "strictMcpConfig", "settingSources", "settings", "thinking", "additionalDirectories",
    "allowedTools", "disallowedTools", "supportedDialogKinds", "agents", "continue",
    "permissionPromptToolName",
  ].forEach((name) => copy(name));
  options.pathToClaudeCodeExecutable = o.executable;
  if (o.taskBudget !== undefined) options.taskBudget = { total: o.taskBudget };
  if (o.tools?.preset) options.tools = { type: "preset", preset: "claude_code" };
  if (o.tools?.list) options.tools = o.tools.list;
  if (o.plugins) options.plugins = o.plugins.map((path) => ({ type: "local", path }));
  if (o.extraArgs) options.extraArgs = Object.fromEntries(o.extraArgs);
  if (o.jsonSchema) options.outputFormat = { type: "json_schema", schema: o.jsonSchema };
  if (typeof o.systemPrompt === "string") options.systemPrompt = o.systemPrompt;
  else if (o.systemPrompt) {
    options.systemPrompt = { type: "preset", preset: "claude_code", ...o.systemPrompt };
  }
  const mcp = {};
  for (const [name, config] of o.mcpServers ?? []) mcp[name] = config;
  for (const name of o.sdkMcpServers ?? []) {
    servers[name] = new McpServer();
    mcp[name] = { type: "sdk", name, instance: servers[name] };
  }
  if (Object.keys(mcp).length > 0) options.mcpServers = mcp;
  if (o.canUseTool) options.canUseTool = async () => answers.current;
  if (o.onElicitation) options.onElicitation = async () => answers.current;
  if (o.onUserDialog) options.onUserDialog = async () => answers.current;
  if (o.hooks) {
    options.hooks = Object.fromEntries(
      Object.entries(o.hooks).map(([event, matchers]) => [
        event,
        matchers.map((matcher) => ({ ...matcher, hooks: [async () => answers.current] })),
      ]),
    );
  }
  return options;
}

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
      }
    },
  };
}

function call(query, name, args, servers) {
  switch (name) {
    case "interrupt":
      return query.interrupt(args[0] ? { cancelQueued: true } : undefined);
    case "getContextUsage":
      return query.getContextUsage(args[0] === undefined ? undefined : { detail: args[0] });
    case "getUsage":
      return query.usage_EXPERIMENTAL_MAY_CHANGE_DO_NOT_RELY_ON_THIS_API_YET({
        skipBehaviors: args[0],
      });
    case "setMcpServers":
      return query.setMcpServers(
        Object.fromEntries(
          args[0].map(([server, config]) => [
            server,
            config === "sdk" ? { type: "sdk", name: server, instance: servers[server] } : config,
          ]),
        ),
      );
    case "request":
      return Reflect.apply(Reflect.get(query, "request"), query, args);
    default:
      return query[name](...args);
  }
}

async function run(scenario) {
  const answers = { current: undefined };
  const servers = {};
  const stub = stubProcess();
  let spawned;
  const prompts = promptQueue();
  const options = sdkOptions(scenario.options, answers, servers);
  options.spawnClaudeCodeProcess = ({ command, args, cwd, env }) => {
    spawned = { command, args, cwd: cwd ?? null, env };
    return stub.child;
  };
  const query = sdk.query({ prompt: prompts, options });
  const delivered = [];
  let error = null;
  const reading = (async () => {
    try {
      for await (const message of query) delivered.push(message);
    } catch (caught) {
      error = caught.message;
    }
  })();

  const written = [];
  const next = async (what) => {
    const line = await stub.next(`${scenario.name}: ${what}`);
    written.push(stub.lines[written.length]);
    return line;
  };
  const respond = (request, step) => {
    const body = step.error
      ? { subtype: "error", request_id: request.request_id, error: step.error }
      : {
          subtype: "success",
          request_id: request.request_id,
          ...(step.respond === undefined ? {} : { response: step.respond }),
        };
    stub.write({ type: "control_response", response: body });
  };

  respond(await next("initialize"), { respond: initializeResponse });
  await query.initializationResult();

  let exited = false;
  for (const [index, step] of scenario.steps.entries()) {
    const what = `step ${index}`;
    if (step.user) {
      prompts.push(step.user);
      await next(what);
    } else if (step.cli) {
      await settle();
      answers.current = step.answer;
      stub.write(step.cli);
      const answered = step.cli.type === "control_request" && !step.silent && step.answer !== null;
      if (answered) await next(what);
      else await settle();
    } else if (step.call) {
      const result = call(query, step.call, step.args, servers).catch(() => {});
      respond(await next(what), step);
      await result;
    } else if (step.serverMessage) {
      await servers[step.serverMessage.server].transport.send(step.serverMessage.message);
      await next(what);
    } else if (step.endInput) {
      prompts.close();
      await deadline(stub.ended, `${scenario.name}: stdin to close`);
    } else if (step.exit !== undefined) {
      await settle();
      stub.exit(step.exit);
      exited = true;
    }
  }
  if (!exited) stub.exit(0);
  await deadline(reading, `${scenario.name}: the message stream to end`);
  query.close();
  if (written.length !== stub.lines.length) {
    throw new Error(`${scenario.name}: unexpected lines ${stub.lines.slice(written.length)}`);
  }
  return { name: scenario.name, ...spawned, lines: written, delivered, error };
}

const scenarios = [];
for (const scenario of spec.scenarios) scenarios.push(await run(scenario));
const out = join(here, "../fixtures/sdk-wire.json");
writeFileSync(out, `${JSON.stringify({ sdkVersion, scenarios }, null, 1)}\n`);
process.exit(0);

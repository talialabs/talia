// A scripted `opencode`: enough of `opencode --version` and `opencode serve`
// that a server built for the real one runs turns against it. What a turn does
// is chosen by words in the prompt:
//
//   PARITY RUN       reasoning, a comment, a command with output, a final answer
//   PARITY ITEMS     a file change, a read, a search, a web search, a list of steps
//   PARITY HOLD      a comment, a command that goes on, then nothing until it is aborted
//   PARITY STEER     waits for a second prompt and answers with it
//   PARITY ASK       asks whether a command may run, and says what the answer was
//   PARITY QUESTION  asks the user a question, and says what the answer was
//   PARITY TASK      a subagent in a session of its own; with ASKING in it, the
//                    subagent asks whether a command may run
//   PARITY BACKGROUND  a subagent that the turn does not wait for; once
//                    `$PARITY_SANDBOX/opencode.wake` is there it answers, and
//                    OpenCode goes on by itself with its result
//   PARITY FAIL      the turn fails
//   anything else    one final answer
//
// `PARITY WAIT` in any of them holds the turn back until the scenario creates
// `$PARITY_SANDBOX/opencode.go`. Sessions are kept in HOME so that they can be
// resumed. Every start and request is written to `$PARITY_SANDBOX/opencode.log`.
import { appendFileSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { homedir } from "node:os";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";

const VERSION = "1.15.13";
const args = process.argv.slice(2);
const sandbox = process.env.PARITY_SANDBOX ?? homedir();
const LOG = join(sandbox, "opencode.log");
const log = (entry) => appendFileSync(LOG, `${JSON.stringify({ pid: process.pid, ...entry })}\n`);

if (args[0] === "--version") {
  console.log(VERSION);
  process.exit(0);
}
if (args[0] !== "serve") {
  console.error(`the scripted opencode has no command ${args.join(" ")}`);
  process.exit(2);
}
const option = (name) => args.find((arg) => arg.startsWith(`--${name}=`))?.split("=")[1];
const hostname = option("hostname") ?? "127.0.0.1";
const port = Number(option("port") ?? 4096);
const password = process.env.OPENCODE_SERVER_PASSWORD ?? "";
log({
  start: true,
  args: args.map((arg) => arg.replace(/^--port=\d+$/, "--port=N")),
  cwd: process.cwd(),
  config: process.env.OPENCODE_CONFIG_CONTENT ?? null,
  password: password === "" ? "none" : "set",
});

const store = join(homedir(), ".parity-opencode.json");
const read = () => (existsSync(store) ? JSON.parse(readFileSync(store, "utf8")) : { sessions: {}, next: 0 });
const write = (state) => {
  mkdirSync(homedir(), { recursive: true });
  writeFileSync(store, JSON.stringify(state));
};
/** An id that is the same against either server, unique across restarts. */
function nextId(prefix) {
  const state = read();
  state.next += 1;
  write(state);
  return `${prefix}_parity${String(state.next).padStart(4, "0")}`;
}
let tick = 0;
const time = () => 1_767_225_600_000 + ++tick * 1000;

const model = (id, name, extra = {}) => ({
  id,
  name,
  release_date: "2026-01-01",
  limit: { context: 200_000, output: 32_000 },
  cost: { input: 1, output: 2 },
  ...extra,
});
const PROVIDERS = {
  all: [
    {
      id: "anthropic",
      name: "Anthropic",
      models: {
        "claude-parity": model("claude-parity", "Claude Parity", {
          family: "claude-parity",
          variants: { low: {}, high: {} },
        }),
        "claude-parity-old": model("claude-parity-old", "Claude Parity Old", {
          family: "claude-parity",
          release_date: "2025-01-01",
        }),
      },
    },
    { id: "idle", name: "Idle", models: { nothing: model("nothing", "Nothing") } },
  ],
  connected: ["anthropic"],
  default: { anthropic: "claude-parity" },
};
/** A folder with a configuration of its own has one model more. */
function providers(directory) {
  if (!existsSync(join(directory, "opencode.jsonc"))) return PROVIDERS;
  const [anthropic, ...others] = PROVIDERS.all;
  const models = { ...anthropic.models, "parity-folder": model("parity-folder", "Folder Parity") };
  return { ...PROVIDERS, all: [{ ...anthropic, models }, ...others] };
}
const AGENTS = [
  { name: "build", mode: "primary", permission: [], options: {} },
  { name: "plan", mode: "primary", permission: [], options: {} },
  { name: "general", mode: "subagent", permission: [], options: {} },
];
const SKILLS = [{ name: "parity-skill", description: "A skill of the script", location: "/skills/parity/SKILL.md", content: "" }];
const COMMANDS = [{ name: "init", description: "Create AGENTS.md", hints: ["$ARGUMENTS"], template: "" }];

const listeners = new Set();
const emit = (type, properties) => {
  const data = `data: ${JSON.stringify({ type, properties })}\n\n`;
  for (const listener of listeners) listener.write(data);
};

/** Turns that run, by session. */
const running = new Map();
/** Permission requests and questions waiting for an answer. */
const awaited = new Map();

const session = (id) => read().sessions[id];
function saveSession(value) {
  const state = read();
  state.sessions[value.id] = value;
  write(state);
}
function saveMessage(sessionID, info, parts = []) {
  const found = session(sessionID);
  if (!found) return;
  const at = found.messages.findIndex((message) => message.info.id === info.id);
  if (at < 0) found.messages.push({ info, parts });
  else found.messages[at].info = info;
  saveSession(found);
}
function savePart(part) {
  const found = session(part.sessionID);
  const message = found?.messages.find((candidate) => candidate.info.id === part.messageID);
  if (!message) return;
  const at = message.parts.findIndex((candidate) => candidate.id === part.id);
  if (at < 0) message.parts.push(part);
  else message.parts[at] = part;
  saveSession(found);
}

const message = (info) => {
  saveMessage(info.sessionID, info);
  emit("message.updated", { sessionID: info.sessionID, info });
};
const part = (value) => {
  savePart(value);
  emit("message.part.updated", { sessionID: value.sessionID, part: value, time: time() });
};
const status = (sessionID, value) => emit("session.status", { sessionID, status: value });

function userMessage(sessionID, body) {
  const id = body.messageID ?? nextId("msg");
  message({
    id,
    sessionID,
    role: "user",
    time: { created: time() },
    agent: body.agent ?? "build",
    model: body.model,
  });
  for (const [index, input] of (body.parts ?? []).entries()) {
    part({ ...input, id: `prt_${id.slice(4)}_${index}`, sessionID, messageID: id });
  }
  return id;
}

/** One assistant message answering `parentID`, written part by part. */
function assistant(sessionID, parentID, body) {
  const id = nextId("msg");
  const info = {
    id,
    sessionID,
    parentID,
    role: "assistant",
    time: { created: time() },
    modelID: body.model?.modelID ?? "claude-parity",
    providerID: body.model?.providerID ?? "anthropic",
    agent: body.agent ?? "build",
    mode: body.agent ?? "build",
    path: { cwd: session(sessionID)?.directory ?? "/", root: "/" },
    cost: 0,
    tokens: { input: 0, output: 0, reasoning: 0, cache: { read: 0, write: 0 } },
  };
  message(info);
  const base = () => ({ id: nextId("prt"), sessionID, messageID: id });
  return {
    id,
    async text(text, type = "text") {
      const value = { ...base(), type, text: "", time: { start: time() } };
      part(value);
      await delay(10);
      const half = Math.ceil(text.length / 2);
      for (const delta of [text.slice(0, half), text.slice(half)]) {
        emit("message.part.delta", { sessionID, messageID: id, partID: value.id, field: "text", delta });
        // Well past the time a server gathers deltas for, on a busy machine too.
        await delay(150);
      }
      part({ ...value, text, time: { start: value.time.start, end: time() } });
      await delay(100);
    },
    tool(tool, input, title, metadata = {}) {
      const value = { ...base(), type: "tool", callID: nextId("call"), tool };
      const start = time();
      part({ ...value, state: { status: "running", input, title, metadata, time: { start } } });
      return {
        callID: value.callID,
        done(output, metadata = {}) {
          part({
            ...value,
            state: { status: "completed", input, title, output, metadata, time: { start, end: time() } },
          });
        },
        fail(error) {
          part({ ...value, state: { status: "error", input, error, metadata: {}, time: { start, end: time() } } });
        },
      };
    },
    /** A step that left the context this large, with the reply still going on. */
    step(input) {
      const tokens = { input, output: 80, reasoning: 20, cache: { read: 300, write: 40 } };
      part({ ...base(), type: "step-finish", reason: "tool-calls", cost: 0.01, tokens });
    },
    finish(extra = {}) {
      const tokens = { input: 1200, output: 80, reasoning: 20, cache: { read: 300, write: 40 } };
      part({ ...base(), type: "step-finish", reason: "stop", cost: 0.01, tokens });
      message({ ...info, tokens, cost: 0.01, time: { created: info.time.created, completed: time() }, finish: "stop", ...extra });
    },
  };
}

function ask(kind, sessionID, value) {
  const id = nextId(kind === "permission" ? "per" : "que");
  return new Promise((resolve) => {
    awaited.set(id, { resolve, sessionID, kind });
    emit(`${kind}.asked`, { id, sessionID, ...value });
  });
}

function idle(sessionID) {
  running.delete(sessionID);
  status(sessionID, { type: "idle" });
  emit("session.idle", { sessionID });
}

/** A `task` call of `sessionID`'s reply: the subagent's session, and what it was told. */
function helper(sessionID, reply, body, extra = {}) {
  const parent = session(sessionID);
  // As OpenCode makes a subagent's session: with what its parent forbids.
  const child = created(nextId("ses"), parent.directory, {}, {
    parentID: sessionID,
    permission: parent.permission.filter((rule) => rule.action === "deny" || rule.permission === "external_directory"),
  });
  saveSession(child);
  emit("session.created", { sessionID: child.id, info: info(child) });
  const input = { description: "Look", prompt: "look", subagent_type: "general", ...extra };
  const metadata = { parentSessionId: sessionID, sessionId: child.id, ...extra };
  const task = reply.tool("task", input, "Look", metadata);
  status(child.id, { type: "busy" });
  const told = userMessage(child.id, { parts: [{ type: "text", text: "look" }], agent: "general", model: body.model });
  const says = assistant(child.id, told, { ...body, agent: "general" });
  return { child, task, says, metadata };
}

/**
 * A background task that ends after its turn, once the file `opencode.wake` is
 * there: OpenCode tells its own session the result and answers, with no prompt.
 */
async function background(sessionID, body, { child, says }) {
  const wake = join(sandbox, "opencode.wake");
  while (!existsSync(wake)) await delay(25);
  rmSync(wake);
  await says.text("CHILD_OK");
  says.finish();
  idle(child.id);
  // Well past the time either server takes to end the subagent.
  await delay(500);
  running.set(sessionID, { aborted: false, more: [], abort() {} });
  const id = nextId("msg");
  const asked = { id, sessionID, role: "user", time: { created: time() }, agent: body.agent ?? "build", model: body.model };
  message(asked);
  const result = `<task id="${child.id}" state="completed">\n<task_result>\nCHILD_OK\n</task_result>\n</task>`;
  part({ id: nextId("prt"), sessionID, messageID: id, type: "text", synthetic: true, text: result });
  status(sessionID, { type: "busy" });
  const reply = assistant(sessionID, id, body);
  await reply.text("The background task returned CHILD_OK.");
  reply.finish();
  idle(sessionID);
}

async function turn(sessionID, body) {
  const text = (body.parts ?? []).filter((input) => input.type === "text").map((input) => input.text).join("\n");
  const current = { aborted: false, more: [] };
  current.stopped = new Promise((resolve) => {
    current.abort = () => {
      current.aborted = true;
      resolve();
    };
  });
  running.set(sessionID, current);
  // The prompt is answered, and what it starts is stored, before anything is
  // said: else a server's own writes and these race.
  await delay(250);
  const parentID = userMessage(sessionID, body);
  status(sessionID, { type: "busy" });
  if (text.includes("PARITY WAIT")) {
    while (!existsSync(join(sandbox, "opencode.go"))) await delay(25);
  }
  const reply = assistant(sessionID, parentID, body);
  await delay(200);
  if (text.includes("PARITY FAIL")) {
    const error = { name: "APIError", data: { message: "The script failed the turn.", statusCode: 500, isRetryable: false } };
    reply.finish({ error });
    emit("session.error", { sessionID, error });
    return idle(sessionID);
  }
  if (text.includes("PARITY HOLD")) {
    await reply.text("Holding until interrupted.");
    const command = reply.tool("bash", { command: "sleep 600", description: "Waits" }, "Waits");
    await current.stopped;
    command.fail("Tool execution aborted");
    const error = { name: "MessageAbortedError", data: { message: "Aborted" } };
    reply.finish({ error });
    emit("session.error", { sessionID, error });
    return idle(sessionID);
  }
  if (text.includes("PARITY RUN")) {
    await reply.text("A command will tell.", "reasoning");
    await reply.text("Running it now.");
    const command = reply.tool("bash", { command: "echo parity", description: "Prints parity" }, "Prints parity");
    await delay(20);
    command.done("parity\n", { exit: 0, output: "parity\n", description: "Prints parity" });
    await reply.text("The command printed parity.");
  } else if (text.includes("PARITY BIG")) {
    // Near the compaction point, and the turn goes on while a copy of the
    // session is compacted beside it.
    await reply.text("That was a lot.");
    reply.step(150_000);
    const summarized = join(sandbox, "opencode.summarized");
    for (let waited = 0; !existsSync(summarized) && waited < 400; waited++) await delay(25);
    // The server takes the copy in before the turn ends.
    await delay(500);
  } else if (text.includes("PARITY ITEMS")) {
    const directory = session(sessionID)?.directory ?? ".";
    const file = join(directory, "parity.txt");
    writeFileSync(file, "parity\n");
    reply
      .tool("write", { filePath: file, content: "parity\n" }, "parity.txt")
      .done("Wrote file successfully.", { filepath: file, exists: false, diff: "+parity\n" });
    reply
      .tool("read", { filePath: join(directory, "README.md") }, "README.md")
      .done(`<path>${directory}/README.md</path>\n<type>file</type>\n<content>\n1: # parity\n</content>`, {});
    reply.tool("grep", { pattern: "parity" }, "parity").done("Found 1 matches\n/a/b.txt:\n  Line 1: parity\n", { matches: 1 });
    reply.tool("websearch", { query: "parity" }, "parity").done("Results.", {});
    emit("todo.updated", {
      sessionID,
      todos: [
        { content: "Look", status: "completed", priority: "high" },
        { content: "Write", status: "in_progress", priority: "medium" },
        { content: "Never", status: "cancelled", priority: "low" },
      ],
    });
    await delay(20);
    await reply.text("Everything is done.");
  } else if (text.includes("PARITY STEER")) {
    await reply.text("Waiting for more.");
    while (current.more.length === 0) await delay(25);
    const steer = current.more.shift();
    const next = assistant(sessionID, steer.id, body);
    await next.text(`You added: ${steer.text}`);
    next.finish();
    return idle(sessionID);
  } else if (text.includes("PARITY ASK")) {
    const command = reply.tool("bash", { command: "echo asked", description: "Asks first" }, "Asks first");
    const answer = await ask("permission", sessionID, {
      permission: "bash",
      patterns: ["echo asked"],
      always: ["echo *"],
      metadata: {},
      tool: { messageID: reply.id, callID: command.callID },
    });
    if (current.aborted) {
      command.fail("Tool execution aborted");
      const error = { name: "MessageAbortedError", data: { message: "Aborted" } };
      reply.finish({ error });
      emit("session.error", { sessionID, error });
      return idle(sessionID);
    }
    if (answer.reply === "reject") command.fail("The user rejected permission to use this specific tool call.");
    else command.done("asked\n", { exit: 0, output: "asked\n" });
    await reply.text(`The answer was ${answer.reply}.`);
  } else if (text.includes("PARITY TASK")) {
    const { child, task, says, metadata } = helper(sessionID, reply, body);
    await delay(100);
    if (text.includes("ASKING")) {
      const command = says.tool("bash", { command: "echo asked", description: "Asks first" }, "Asks first");
      const answer = await ask("permission", child.id, {
        permission: "bash",
        patterns: ["echo asked"],
        always: ["echo *"],
        metadata: {},
        tool: { messageID: says.id, callID: command.callID },
      });
      if (answer.reply === "reject") command.fail("The user rejected permission to use this specific tool call.");
      else command.done("asked\n", { exit: 0, output: "asked\n" });
    }
    await says.text("The helper looked.");
    says.finish();
    idle(child.id);
    task.done("done", metadata);
    await reply.text("The helper is done.");
  } else if (text.includes("PARITY BACKGROUND")) {
    const started = helper(sessionID, reply, body, { background: true });
    await delay(100);
    started.task.done("Background task started", started.metadata);
    await reply.text("The helper works in the background.");
    reply.finish();
    idle(sessionID);
    return background(sessionID, body, started);
  } else if (text.includes("PARITY QUESTION")) {
    const answer = await ask("question", sessionID, {
      questions: [
        {
          header: "Colour",
          question: "Which colour?",
          options: [
            { label: "Red", description: "The warm one" },
            { label: "Blue", description: "The cold one" },
          ],
        },
      ],
    });
    await reply.text(`You chose ${answer.answers?.flat().join(", ") || "nothing"}.`);
  } else {
    const words = /PARITY (?:WAIT, )?(.*)/s.exec(text)?.[1] ?? "nothing";
    await reply.text(`Parity says ${words.trim()}.`);
  }
  reply.finish();
  idle(sessionID);
}

const created = (id, directory, body, extra = {}) => ({
  id,
  slug: id,
  version: VERSION,
  projectID: "parity",
  directory,
  title: body?.title ?? "New session",
  permission: body?.permission ?? [],
  time: { created: time(), updated: time() },
  messages: [],
  ...extra,
});
const info = ({ messages: _messages, ...rest }) => rest;

async function route(method, path, directory, body) {
  const [, first, second, third] = path.split("/");
  if (method === "GET") {
    if (path === "/global/health") return { healthy: true, version: VERSION };
    if (path === "/provider") return providers(directory);
    if (path === "/agent") return AGENTS;
    if (path === "/skill") return SKILLS;
    if (path === "/command") return COMMANDS;
    if (path === "/mcp") return {};
    if (path === "/config") return {};
    if (path === "/path") return { directory, worktree: directory, home: homedir(), config: homedir(), state: homedir() };
    if (path === "/session/status") {
      return Object.fromEntries([...running.keys()].map((id) => [id, { type: "busy" }]));
    }
  }
  if (method === "POST" && path === "/mcp") return {};
  if (method === "POST" && path === "/session") {
    const value = created(nextId("ses"), directory, body);
    saveSession(value);
    emit("session.created", { sessionID: value.id, info: info(value) });
    return info(value);
  }
  if (first === "permission" || first === "question") {
    const found = awaited.get(second);
    if (!found) return undefined;
    awaited.delete(second);
    if (third === "reply") {
      emit(`${first}.replied`, { sessionID: found.sessionID, requestID: second, ...body });
    } else emit(`${first}.rejected`, { sessionID: found.sessionID, requestID: second });
    found.resolve(body ?? {});
    return true;
  }
  if (first !== "session") return undefined;
  const found = session(second);
  if (!found) return undefined;
  if (third === undefined) {
    if (method === "GET") return info(found);
    if (method === "PATCH") {
      saveSession({ ...found, ...body });
      return info({ ...found, ...body });
    }
    if (method === "DELETE") return true;
  }
  if (third === "children") {
    return Object.values(read().sessions).filter((value) => value.parentID === second).map(info);
  }
  if (third === "message" && method === "GET") return found.messages;
  if (third === "message" && body?.noReply) {
    // Text added to a session with no reply asked for.
    const id = userMessage(second, body);
    return session(second).messages.find((entry) => entry.info.id === id);
  }
  if (third === "message") {
    // A question outside of any turn, as for a title.
    const asked = (body.parts ?? []).map((input) => input.text ?? "").join("\n");
    const properties = body.format?.schema?.properties ?? {};
    const answer = Object.fromEntries(
      Object.keys(properties).map((key) => [key, key === "title" ? "A title by OpenCode" : "parity"]),
    );
    const object = Object.keys(answer).length > 0 ? answer : { title: "A title by OpenCode", branch: "parity" };
    log({ generated: asked.includes("title") ? "title" : "other" });
    // A model takes a moment: by then either server has started the run.
    await delay(1500);
    return {
      info: { id: nextId("msg"), sessionID: second, role: "assistant", time: { created: time() } },
      parts: [{ id: nextId("prt"), type: "text", text: JSON.stringify(object) }],
    };
  }
  if (third === "prompt_async") {
    const current = running.get(second);
    if (current) {
      const id = userMessage(second, body);
      current.more.push({ id, text: (body.parts ?? []).map((input) => input.text ?? "").join("\n") });
    } else {
      turn(second, body).catch((error) => log({ error: String(error.stack ?? error) }));
    }
    return null;
  }
  if (third === "command") {
    // A command answers once its reply is written.
    const [providerID, ...modelID] = String(body.model).split("/");
    const words = { type: "text", text: `/${body.command} ${body.arguments}` };
    await turn(second, { ...body, model: { providerID, modelID: modelID.join("/") }, parts: [words, ...(body.parts ?? [])] });
    return session(second).messages.findLast((entry) => entry.info.role === "assistant");
  }
  if (third === "abort") {
    const current = running.get(second);
    for (const [id, waiting] of awaited) {
      if (waiting.sessionID === second) {
        awaited.delete(id);
        waiting.resolve({ reply: "reject" });
      }
    }
    current?.abort();
    return true;
  }
  if (third === "summarize" && found.forked) {
    // A copy made to be compacted beside its source: the request and the
    // summary are kept, as OpenCode keeps them.
    const request = nextId("msg");
    message({ id: request, sessionID: second, role: "user", time: { created: time() }, agent: "build", model: body });
    part({ id: nextId("prt"), sessionID: second, messageID: request, type: "compaction", auto: false });
    const summary = {
      id: nextId("msg"),
      sessionID: second,
      parentID: request,
      role: "assistant",
      summary: true,
      time: { created: time() },
      modelID: body.modelID,
      providerID: body.providerID,
      tokens: { input: 1000, output: 200, reasoning: 0, cache: { read: 0, write: 0 } },
    };
    message(summary);
    part({ id: nextId("prt"), sessionID: second, messageID: summary.id, type: "text", text: "Parity was compacted.", time: { start: time(), end: time() } });
    message({ ...summary, finish: "stop", time: { created: summary.time.created, completed: time() } });
    writeFileSync(join(sandbox, "opencode.summarized"), "");
    return true;
  }
  if (third === "summarize") {
    status(second, { type: "busy" });
    emit("session.compacted", { sessionID: second });
    idle(second);
    return true;
  }
  if (third === "fork") {
    const at = found.messages.findIndex((entry) => entry.info.id === body?.messageID);
    const value = created(nextId("ses"), found.directory, {}, { permission: found.permission });
    // As OpenCode does, the copy's messages point at each other by their new ids.
    const renamed = new Map();
    value.forked = true;
    value.messages = (at < 0 ? found.messages : found.messages.slice(0, at)).map((entry) => {
      const id = nextId("msg");
      renamed.set(entry.info.id, id);
      const parent = entry.info.parentID === undefined ? {} : { parentID: renamed.get(entry.info.parentID) ?? entry.info.parentID };
      return { info: { ...entry.info, ...parent, id, sessionID: value.id }, parts: entry.parts.map((it) => ({ ...it, sessionID: value.id, messageID: id })) };
    });
    saveSession(value);
    return info(value);
  }
  return undefined;
}

const server = createServer((request, response) => {
  const url = new URL(request.url, `http://${hostname}:${port}`);
  const chunks = [];
  request.on("data", (chunk) => chunks.push(chunk));
  request.on("end", async () => {
    const expected = `Basic ${Buffer.from(`opencode:${password}`).toString("base64")}`;
    if (password !== "" && request.headers.authorization !== expected) {
      response.writeHead(401).end();
      return;
    }
    const directory = url.searchParams.get("directory") ?? decodeURIComponent(request.headers["x-opencode-directory"] ?? "") ?? "";
    const text = Buffer.concat(chunks).toString("utf8");
    const body = text ? JSON.parse(text) : undefined;
    log({ method: request.method, path: url.pathname, directory, ...(body === undefined ? {} : { body }) });
    if (request.method === "GET" && url.pathname === "/event") {
      response.writeHead(200, { "content-type": "text/event-stream", "cache-control": "no-cache" });
      response.write(`data: ${JSON.stringify({ type: "server.connected", properties: {} })}\n\n`);
      listeners.add(response);
      response.on("close", () => listeners.delete(response));
      return;
    }
    const answer = await route(request.method, url.pathname, directory, body);
    if (answer === undefined) {
      response.writeHead(404, { "content-type": "application/json" }).end(JSON.stringify({ name: "NotFoundError", data: { message: `no ${url.pathname}` } }));
    } else if (answer === null) {
      response.writeHead(204).end();
    } else {
      response.writeHead(200, { "content-type": "application/json" }).end(JSON.stringify(answer));
    }
  });
});
server.listen(port, hostname, () => console.log(`opencode server listening on http://${hostname}:${port}`));
process.on("SIGTERM", () => process.exit(0));

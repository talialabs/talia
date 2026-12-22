// Writes tests/fixtures/bridge.json: what upstream's `acp-mcp-bridge` and
// `acp-mcp-call` send to the MCP endpoint and write out, for the same input
// and the same answers.
import * as fs from "node:fs";
import * as path from "node:path";
import { PassThrough, Readable } from "node:stream";
import { setTimeout as delay } from "node:timers/promises";
import { bare, crate, load } from "./upstream.mjs";

const Effect = await bare("effect/Effect");
const bridge = await load("apps/server/src/mcp/AcpMcpStdioBridge.ts");

const ENDPOINT = "http://127.0.0.1:1/mcp";
const AUTHORIZATION = "Bearer bridge-test";
const SENT = [
  "accept",
  "authorization",
  "content-type",
  "mcp-session-id",
  "mcp-protocol-version",
  "mcp-method",
  "mcp-name",
  "t3-tool-exposure",
];

// The endpoint: an answer for each JSON-RPC method, "response" for what has
// none, and "DELETE". "$ID" stands for the id of the request.
const endpoint = (replies, requests) => async (request, signal) => {
  const body = await request.text();
  let message;
  try {
    message = JSON.parse(body);
  } catch {
    message = undefined;
  }
  const record = { method: request.method, headers: {}, body };
  for (const name of SENT) {
    const value = request.headers.get(name);
    if (value !== null) record.headers[name] = value;
  }
  requests.push(record);
  const key = request.method === "DELETE" ? "DELETE" : (message?.method ?? "response");
  const reply = replies[key] ?? { status: 202 };
  if (reply.hang) {
    return new Promise((_, reject) =>
      signal?.addEventListener("abort", () => {
        record.aborted = true;
        reject(new Error("aborted"));
      }),
    );
  }
  const text = (reply.body ?? "").replaceAll("$ID", JSON.stringify(message?.id ?? null));
  const headers = { ...(reply.headers ?? {}) };
  if (reply.type) headers["content-type"] = reply.type;
  return new Response(reply.status === 202 || reply.status === 204 ? null : text, {
    status: reply.status ?? 200,
    headers,
  });
};

const fetching = (answer) => (url, init) =>
  answer(new Request(url, { method: init.method, headers: init.headers, body: init.body }), init.signal);

const json = (body, more = {}) => ({ type: "application/json", body, ...more });
const sse = (...events) => ({ type: "text/event-stream", body: events.join("") });
const event = (data) => `event: message\ndata: ${data}\n\n`;
const result = (value) => `{"jsonrpc":"2.0","id":$ID,"result":${value}}`;
const initialized = json(result('{"protocolVersion":"2025-06-18","capabilities":{}}'), {
  headers: { "mcp-session-id": "session-42" },
});
const call = (id, name, args = {}) =>
  JSON.stringify({ jsonrpc: "2.0", id, method: "tools/call", params: { name, arguments: args } });
const hello = [
  '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}',
  '{"jsonrpc":"2.0","method":"notifications/initialized"}',
];
const claim = { "io.modelcontextprotocol/protocolVersion": "2026-07-28" };
// What JSON.parse takes and a stricter reader refuses: half of a pair, a number
// beyond a double, and deep nesting.
const odd = `"text":"cut \\ud83d","n":1e999,"deep":${"[".repeat(200)}${"]".repeat(200)}`;
const oddResult = result(`{"content":[{"type":"text",${odd}}]}`);

const bridged = [
  {
    name: "a session",
    replies: {
      initialize: initialized,
      "tools/list": sse(
        event('{"jsonrpc":"2.0","method":"notifications/progress","params":{}}'),
        ": a comment\r\n\r\n",
        "event: endpoint\ndata: not for MCP\n\n",
        `event:message\r\ndata: {"jsonrpc":"2.0",\r\ndata: "id":$ID,"result":{"tools":[]}}\r\n\r\n`,
        'data: {"unfinished":true}',
      ),
      "tools/call": json(result('{"content":[{"type":"text","text":"done \\u2028 here"}]}')),
    },
    lines: [
      ...hello,
      '{"jsonrpc":"2.0","id":"two","method":"tools/list"}',
      call(3, "delegate_task", { task: "Look" }),
      "",
      "   ",
      call(4, " späced ☃ "),
      call(5, "=?base64?eA==?="),
      '{"jsonrpc":"2.0","id":6,"method":"resources/read","params":{"uri":"t3://thread/ä","name":"no"}}',
      '{"jsonrpc":"2.0","id":7,"method":"prompts/get","params":{"name":"plain"}}',
      '{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{}}',
      // An answer of the agent to the server, and what is no message at all.
      '{"jsonrpc":"2.0","id":"ask-1","result":{}}',
      "{not json",
      "5",
      "null",
    ],
  },
  {
    name: "exposure",
    exposure: "deferred-proxy",
    replies: { initialize: initialized },
    lines: [...hello],
  },
  {
    name: "initialized again",
    replies: {
      initialize: initialized,
      ping: json(result("{}")),
    },
    lines: [...hello, '{"jsonrpc":"2.0","id":2,"method":"ping"}', hello[0].replace('"id":1', '"id":3')],
  },
  {
    name: "failures",
    replies: {
      initialize: initialized,
      "tools/list": { status: 500, body: "boom" },
      "notifications/progress": { status: 404 },
      ping: json(""),
      "resources/list": { status: 204 },
      "prompts/list": json(result("{}"), { status: 201 }),
      "resources/read": json(`[${result("{}")},{"jsonrpc":"2.0","method":"notifications/x"}]`),
    },
    lines: [
      ...hello,
      '{"jsonrpc":"2.0","id":2,"method":"tools/list"}',
      '{"jsonrpc":"2.0","method":"notifications/progress","params":{}}',
      '{"jsonrpc":"2.0","id":3,"method":"ping"}',
      '{"jsonrpc":"2.0","id":4,"method":"resources/list"}',
      '{"jsonrpc":"2.0","id":5,"method":"prompts/list"}',
      '{"jsonrpc":"2.0","id":6,"method":"resources/read","params":{"uri":"a"}}',
    ],
  },
  {
    name: "what JSON.parse takes",
    replies: {
      initialize: initialized,
      "tools/call": json(oddResult),
      "tools/list": sse(event(oddResult)),
    },
    lines: [
      ...hello,
      `{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"x","arguments":{${odd}}}}`,
      `{"jsonrpc":"2.0","id":3,"method":"tools/list","params":{${odd}}}`,
    ],
  },
  {
    name: "a protocol named in the request, and cancelled",
    replies: {
      "server/discover": json(result('{"protocolVersion":"2026-07-28"}')),
      "tools/call": { hang: true },
      initialize: initialized,
    },
    lines: [
      JSON.stringify({ jsonrpc: "2.0", id: 1, method: "server/discover", params: { _meta: claim } }),
      JSON.stringify({ jsonrpc: "2.0", id: 2, method: "tools/call", params: { name: "x", _meta: claim } }),
      '{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":2}}',
      '{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":99}}',
      ...hello,
    ],
  },
];

const quiet = async (count) => {
  let before = -1;
  while (before !== count()) {
    before = count();
    await delay(40);
  }
};

const bridges = [];
for (const one of bridged) {
  const requests = [];
  const output = [];
  const input = new PassThrough();
  const running = Effect.runPromise(
    bridge.runAcpMcpStdioBridge({
      endpoint: ENDPOINT,
      authorization: AUTHORIZATION,
      ...(one.exposure ? { toolExposure: one.exposure } : {}),
      input,
      output: { write: (chunk) => output.push(chunk) },
      fetchImplementation: fetching(endpoint(one.replies, requests)),
    }),
  );
  const steps = [];
  let asked = 0;
  let said = 0;
  for (const line of one.lines) {
    input.write(`${line}\n`);
    await quiet(() => requests.length + output.length + requests.filter((it) => it.aborted).length);
    steps.push({ send: line, requests: requests.slice(asked), output: output.slice(said) });
    asked = requests.length;
    said = output.length;
  }
  input.end();
  await running;
  bridges.push({ name: one.name, exposure: one.exposure ?? null, replies: one.replies, steps });
}

const structured = { taskId: "task-1", status: "failed" };
const answered = {
  structuredContent: structured,
  content: [
    { type: "text", text: JSON.stringify(structured) },
    { type: "text", text: "The command failed." },
    { type: "image", data: "image-data", mimeType: "image/png" },
  ],
  isError: true,
};
const session = (toolReply) => ({
  initialize: initialized,
  "tools/call": toolReply,
  DELETE: { status: 204 },
});
const failure = (error) => json(`{"jsonrpc":"2.0","id":$ID,"error":${error}}`);
const called = [
  { name: "structured", args: ["task_status", '{"taskId":"task-1"}'], replies: session(json(result(JSON.stringify(answered)))) },
  { name: "from stdin", args: ["x", "-"], stdin: ['{"task":"say \\"hi\\"",', '"mode":"async"}\r\n'], replies: session(json(result('{"content":[]}'))) },
  { name: "no session id", args: ["x", "{}"], replies: { initialize: json(result("{}")), "tools/call": json(result('{"content":[]}')) } },
  {
    name: "a ping before the result",
    args: ["x", "{}"],
    replies: session(
      sse(
        event('{"jsonrpc":"2.0","id":"server-1","method":"ping"}'),
        event('{"jsonrpc":"2.0","id":"server-2","method":"roots/list"}'),
        event(result('{"content":[{"type":"text","text":"after"}]}')),
      ),
    ),
  },
  { name: "what JSON.parse takes", args: ["x", `{${odd}}`], replies: session(json(oddResult)) },
  { name: "unknown tool", args: ["nope", "{}"], replies: session(failure(`{"code":-32602,"message":"Tool 'nope' not found"}`)) },
  { name: "refused", args: ["x", "{}"], replies: session(failure('{"code":-32000,"message":"Not\\n  allowed","data":{"a":1}}')) },
  { name: "no answer", args: ["x", "{}"], replies: session(json("")) },
  { name: "not a session", args: ["x", "{}"], replies: { initialize: { status: 401 } } },
  { name: "the call refused", args: ["x", "{}"], replies: session({ status: 403 }) },
  { name: "one argument", args: ["x"], replies: {} },
  { name: "no arguments", args: [], replies: {} },
  { name: "not JSON", args: ["x", "{"], replies: {} },
  { name: "a list", args: ["x", "[]"], replies: {} },
  { name: "no endpoint", args: ["x", "{}"], env: {}, replies: {} },
];

const calls = [];
const stdin = Object.getOwnPropertyDescriptor(process, "stdin");
for (const one of called) {
  const requests = [];
  const written = { stdout: "", stderr: "" };
  const originals = { stdout: process.stdout.write, stderr: process.stderr.write };
  const fetched = globalThis.fetch;
  const environment = one.env ?? {
    T3_ACP_MCP_ENDPOINT: ENDPOINT,
    T3_ACP_MCP_AUTHORIZATION: AUTHORIZATION,
  };
  delete process.env.T3_ACP_MCP_ENDPOINT;
  delete process.env.T3_ACP_MCP_AUTHORIZATION;
  Object.assign(process.env, environment);
  globalThis.fetch = (url, init) => fetching(endpoint(one.replies, requests))(url, init);
  if (one.stdin) {
    Object.defineProperty(process, "stdin", { value: Readable.from(one.stdin), configurable: true });
  }
  process.stdout.write = (chunk) => ((written.stdout += chunk), true);
  process.stderr.write = (chunk) => ((written.stderr += chunk), true);
  process.exitCode = 0;
  try {
    await bridge.runAcpMcpCliFastPath("acp-mcp-call", one.args);
  } finally {
    process.stdout.write = originals.stdout;
    process.stderr.write = originals.stderr;
    globalThis.fetch = fetched;
    Object.defineProperty(process, "stdin", stdin);
  }
  const exit = process.exitCode ?? 0;
  process.exitCode = 0;
  calls.push({ name: one.name, args: one.args, stdin: one.stdin ?? null, env: environment, replies: one.replies, requests, ...written, exit });
}

fs.writeFileSync(
  path.join(crate, "tests/fixtures/bridge.json"),
  `${JSON.stringify({ bridges, calls }, null, 1)}\n`,
);
process.exit(0);

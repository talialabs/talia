// Records what upstream's own code does with scripted input, as fixtures for
// the Rust tests, which then need no Node:
//
//   ../fixtures/conversations.json  messages in and out of upstream's /ws route
//   ../fixtures/handshake.json      upgrade answers, extension negotiation,
//                                   frame-level behaviour and captured bytes
//   ../fixtures/frame-parts.json    outputs of upstream's splitSocketFrame
//
// Run it with ./record.sh after changing the conversations below or re-pinning
// upstream.
import { execFileSync } from "node:child_process";
import { readFileSync, realpathSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import * as NodeNet from "node:net";
import { fileURLToPath } from "node:url";

import { splitSocketFrame } from "upstream:packages/shared/src/socketFrameParts.ts";

import { connectRaw, frame, sleep, takeFrames, UPGRADE_HEADERS } from "./raw-socket.mjs";
import { startReferenceServer } from "./reference-server.mjs";

// The `ws` library upstream's server is built on. Its client, unlike Node's
// own `WebSocket`, compresses what it sends, as a browser does.
const { WebSocket: WsClient } = createRequire(
  `${realpathSync(`${process.env.TALIA_UPSTREAM}/apps/server/node_modules/@effect/platform-node`)}/package.json`,
)("ws");

const fixtures = new URL("../fixtures/", import.meta.url);
const QUIET_MS = 150;
const PART_PREFIX = "\u001e";

const fnv1a = (text) => {
  let hash = 0xcbf29ce484222325n;
  for (const byte of Buffer.from(text, "utf8")) {
    hash ^= BigInt(byte);
    hash = (hash * 0x100000001b3n) & 0xffffffffffffffffn;
  }
  return hash.toString(16).padStart(16, "0");
};

// What cannot or need not be compared literally. The Rust test applies the
// same rules to its own output.
const normalise = (value) => {
  if (typeof value === "string") {
    const bytes = Buffer.byteLength(value);
    return bytes > 256 ? `<${bytes} bytes, fnv1a ${fnv1a(value)}>` : value;
  }
  if (Array.isArray(value)) return value.map(normalise);
  if (value !== null && typeof value === "object") {
    const out = {};
    for (const [key, entry] of Object.entries(value)) out[key] = normalise(entry);
    // The id of the fiber that read the Interrupt.
    if (out._tag === "Interrupt" && "fiberId" in out) out.fiberId = "<fiber id>";
    return out;
  }
  return value;
};

// A long string in something to send is written as {"$repeat":[unit,count]},
// here and in the fixture, and expanded just before sending.
const expand = (value) => {
  if (Array.isArray(value)) return value.map(expand);
  if (value !== null && typeof value === "object") {
    if (Array.isArray(value.$repeat)) return value.$repeat[0].repeat(value.$repeat[1]);
    return Object.fromEntries(Object.entries(value).map(([key, entry]) => [key, expand(entry)]));
  }
  return value;
};
const repeat = (unit, count) => ({ $repeat: [unit, count] });

// -- The conversations --------------------------------------------------------

const request = (id, tag, payload, extra = {}) => ({
  _tag: "Request",
  id,
  tag,
  payload,
  headers: [],
  ...extra,
});
const ack = (requestId) => ({ _tag: "Ack", requestId });
const interrupt = (requestId) => ({ _tag: "Interrupt", requestId, interruptors: [] });
const ping = { _tag: "Ping" };
const eof = { _tag: "Eof" };
const raw = (text) => ({ raw: text });
const binary = (text) => ({ binary: text });
const wait = (ms) => ({ wait: ms });
// Too large to be quiet about in time: collect until the server closes.
const closes = (message) => ({ closes: message });
const echo = (id, value, extra) => request(id, "test.echo", { value }, extra);

const conversations = [];
const conversation = (name, sends, options = {}) =>
  conversations.push({ name, query: options.query ?? "", headers: options.headers, sends });

conversation("unary results", [
  echo(0, { a: 1 }),
  echo("abc", 1),
  echo(1.5, 1),
  raw('{"_tag":"Request","id":2.0,"tag":"test.echo","payload":{"value":"float id"},"headers":[]}'),
  request(3, "test.void", null),
  request(4, "test.fail", { error: { _tag: "ToyError", message: "expected" } }),
  request(5, "test.die", { defect: "boom" }),
  request(6, "test.die", { defect: { a: [1, null] } }),
  request(7, "test.dieError", { message: "bad" }),
  request(8, "test.echo", null),
  request(9, "test.throw", { message: "thrown" }),
  // Trace fields are accepted and change nothing.
  echo(10, 1, { traceId: "0af7651916cd43dd8448eb211c80319c", spanId: "b7ad6b7169203331", sampled: true }),
  // Unknown envelope fields are ignored.
  echo(11, 1, { extra: { nested: true } }),
]);

conversation("unknown methods and envelopes", [
  request(0, "nope", {}),
  { _tag: "Request", id: 1, payload: {}, headers: [] },
  { _tag: "Request", id: 2, tag: 5, payload: {}, headers: [] },
  { _tag: "Request", id: 3, tag: null, payload: {}, headers: [] },
  { _tag: "Request", id: 4, tag: ["a", null, ["b"]], payload: {}, headers: [] },
  { _tag: "Request", id: 5, tag: { a: 1 }, payload: {}, headers: [] },
  { _tag: "Request", id: 6, tag: 1.5e300, payload: {}, headers: [] },
  { _tag: "Foo" },
  { noTag: true },
  { _tag: 7 },
  ack(99),
  interrupt(99),
  { _tag: "Ack" },
  { _tag: "Interrupt" },
  ping,
]);

for (const [label, id] of [
  ["null", null],
  ["boolean", true],
  ["object", { a: 1 }],
  ["array", [1, [2, null]]],
  ["missing", undefined],
]) {
  conversation(`invalid id: ${label}`, [request(id, "test.echo", { value: 1 }), ping]);
}

conversation("malformed messages", [
  raw("{nope"),
  ping,
  raw("5"),
  raw('"text"'),
  raw("true"),
  raw("[]"),
  raw("[[]]"),
  raw('[5,{"_tag":"Ping"}]'),
  raw(""),
  raw('\ufeff{"_tag":"Ping"}'),
  ping,
]);
conversation("binary messages are read as text", [
  binary('{"_tag":"Ping"}'),
  binary(JSON.stringify(echo(0, "binary é€😀"))),
  binary('\ufeff{"_tag":"Ping"}'),
  ping,
]);
conversation("null message closes the socket", [raw("null")]);
conversation("null inside a batch closes the socket", [
  raw('[{"_tag":"Ping"},null,{"_tag":"Ping"}]'),
]);

conversation("batch", [[echo(0, 1), ping, echo(1, 2)]]);
conversation("batch with a stream", [
  [request(0, "test.count", { count: 3 }), ping, echo(1, 2)],
  ack(0),
  [ack(0), ping, ack(0)],
]);

conversation(
  "headers",
  [
    request(
      0,
      "test.echo",
      { headerNames: ["x-one", "x-two", "x-three", "origin", "x-absent"] },
      {
        headers: [
          ["X-Two", "req"],
          ["x-three", "r3"],
          ["x-three", "r3b"],
        ],
      },
    ),
    { _tag: "Request", id: 1, tag: "test.echo", payload: { value: 1 } },
    request(2, "test.echo", { value: 1 }, { headers: null }),
    request(3, "test.echo", { value: 1 }, { headers: [null] }),
    request(4, "test.echo", { value: 1 }, { headers: [[1, "b"]] }),
    request(5, "test.echo", { value: 1 }, { headers: { a: "b" } }),
    request(6, "test.echo", { value: 1 }, { headers: [[]] }),
  ],
  { headers: { "x-one": "up1", "x-two": "up2", origin: "http://origin.test" } },
);

conversation("interrupts", [
  request(0, "test.never", {}),
  interrupt(0),
  request(1, "test.count", { count: 3, then: "never" }),
  interrupt(1),
  ack(1),
  interrupt(1),
  // The id is free again.
  echo(1, "again"),
  // A stream waiting for an ack.
  request(2, "test.count", { count: 3 }),
  interrupt(2),
  ack(2),
  ping,
]);

conversation("stream endings", [
  request(0, "test.count", { count: 0 }),
  request(1, "test.count", { count: 1 }),
  ack(1),
  request(2, "test.count", { count: 1, then: "fail", error: { _tag: "ToyError" } }),
  ack(2),
  request(3, "test.count", { count: 0, then: "die", defect: "stream defect" }),
  request(4, "test.chunks", { chunks: [[1, 2, 3], [4], [5, 6]] }),
  ack(4),
  ack(4),
  ack(4),
  request(5, "test.count", { count: 0, then: "fail", error: "early" }),
]);

conversation("duplicate id closes the socket", [request(0, "test.never", {}), echo(0, 1), ping]);
conversation("an id can be reused once its request is over", [echo(0, 1), echo(0, 2)]);
conversation("number and string ids are different requests", [
  request(1, "test.never", {}),
  echo("1", 1),
  interrupt("1"),
  interrupt(1),
]);
conversation("duplicate id of an unknown method does not close", [
  request(0, "test.never", {}),
  request(0, "nope", {}),
  interrupt(0),
]);

conversation("eof with nothing running", [eof, echo(0, 1), ping]);
conversation("eof, then a request while one is running", [
  request(0, "test.never", {}),
  eof,
  ping,
  echo(1, 1),
  ping,
]);
conversation("eof, then the last request ends", [
  request(0, "test.never", {}),
  eof,
  interrupt(0),
  echo(1, 1),
  ping,
]);
conversation("eof, then an ack for nothing", [request(0, "test.never", {}), eof, ack(5), ping]);
conversation("eof, then an interrupt for nothing", [
  request(0, "test.never", {}),
  eof,
  interrupt(5),
  ping,
]);
conversation("eof, then an unknown method", [
  request(0, "test.never", {}),
  eof,
  request(1, "nope", {}),
  ping,
]);
conversation("eof, then a stream still takes acks", [
  request(0, "test.count", { count: 2 }),
  eof,
  ack(0),
  ack(0),
  echo(1, 1),
]);

conversation("discard and notifications", [
  echo(0, 1, { discard: true }),
  request(1, "test.fail", { error: "e" }, { discard: true }),
  request(2, "test.count", { count: 3 }, { discard: true }),
  request(3, "nope", {}, { discard: true }),
  echo(4, 1, { isNotification: true }),
  request(5, "nope", {}, { isNotification: true }),
  request(null, "test.echo", { value: 1 }, { isNotification: true }),
  request(1, "test.echo", { value: 1 }, { isNotification: true, headers: null }),
  echo(6, 1, { discard: "yes" }),
  echo(7, 1, { isNotification: 1 }),
  request(8, "test.never", {}, { discard: true }),
  interrupt(8),
  ping,
]);

conversation("the session is revoked", [
  request(0, "test.never", {}),
  request(1, "test.revoke", {}),
]);

conversation("heartbeats while nothing is written", [
  echo(0, 1),
  wait(15_000),
  echo(1, 1),
  wait(15_000),
  wait(6_000),
  wait(21_000),
  ping,
]);

// Flow control: ask for 30 chunks and never acknowledge, then acknowledge one
// at a time. Each step records what the Ack released.
const ACKS = 12;
const FLOW_STREAMS = [
  ["test.count", 1],
  ["subscribeServerConfig", 1],
  ["orchestration.subscribeShell", 70000],
  ["orchestration.subscribeThread", 70000],
  ["terminal.attach", 1],
  ["terminal.attach", 20000],
  ["terminal.observe", 70000],
];
for (const ackWindow of [undefined, "1", "2", "3", "4", "9", "0", "x", "2.5", "%32", "+2", "0004", "99999999999999999999"]) {
  // Values upstream clamps or rejects only need one stream to show it.
  const negotiable = ackWindow === undefined || /^[1-4]$/.test(ackWindow);
  for (const [tag, size] of negotiable ? FLOW_STREAMS : FLOW_STREAMS.slice(0, 1)) {
    conversation(
      `flow: ackWindow ${ackWindow ?? "absent"}, ${tag}, ${size} byte events`,
      [request(0, tag, { count: 30, size }), ...Array.from({ length: ACKS }, () => ack(0))],
      { query: ackWindow === undefined ? "" : `ackWindow=${ackWindow}` },
    );
  }
}
conversation(
  "flow: two streams have separate windows",
  [
    request(0, "orchestration.subscribeThread", { count: 12 }),
    request(1, "terminal.attach", { count: 12 }),
    ack(0),
    ack(1),
    ack(1),
    ack(0),
  ],
  { query: "ackWindow=4" },
);
conversation(
  "flow: an interrupt drops the window",
  [
    request(0, "orchestration.subscribeThread", { count: 12, then: "never" }),
    interrupt(0),
    request(0, "orchestration.subscribeThread", { count: 12 }),
    ack(0),
    ack(0),
  ],
  { query: "ackWindow=2" },
);
conversation(
  "flow: acks before the window fills are not credited later",
  [
    request(0, "orchestration.subscribeThread", { count: 3, then: "never" }),
    ack(0),
    ack(0),
    interrupt(0),
  ],
  { query: "ackWindow=4" },
);
conversation(
  "flow: the exit waits for the window",
  [
    request(0, "orchestration.subscribeThread", { count: 9, then: "fail", error: "late" }),
    ack(0),
    ack(0),
    ack(0),
  ],
  { query: "ackWindow=4" },
);

// What the byte window charges, by event type. Each item is about 20 kB in
// the field upstream counts for its type, so four fill the 64 KiB window.
const chars = repeat("é", 10_000);
for (const [label, item] of [
  ["output", { type: "output", threadId: "t", terminalId: "d", data: chars }],
  ["error", { type: "error", message: chars }],
  ["activity", { type: "activity", label: chars }],
  ["cleared", { type: "cleared", pendingControlSequence: chars }],
  ["snapshot", { type: "snapshot", snapshot: { threadId: "t", terminalId: "d", history: chars, cwd: "/", worktreePath: null, label: "l", sessionGeneration: "g" } }],
  ["started", { type: "started", snapshot: { history: chars } }],
  ["restarted", { type: "restarted", snapshot: { cwd: chars } }],
  ["closed", { type: "closed", threadId: chars, terminalId: "d" }],
  ["uncounted field", { type: "exited", note: chars }],
]) {
  conversation(`byte window: ${label}`, [
    request(0, "terminal.attach", { items: Array.from({ length: 10 }, () => item) }),
    ack(0),
    ack(0),
  ]);
}
// A chunk is charged for each of its events, plus one envelope.
conversation("byte window: several events in a chunk", [
  request(0, "terminal.attach", {
    chunks: Array.from({ length: 6 }, () =>
      Array.from({ length: 40 }, () => ({ type: "output", data: repeat("x", 100) })),
    ),
  }),
  ack(0),
  ack(0),
]);

// An envelope of this much text goes out whole, one byte more is split.
const big = (id, unit, count) => echo(id, repeat(unit, count));
conversation(
  "frame parts",
  [
    echo(0, "small"),
    big(1, "x", 100_000),
    request(2, "test.count", { count: 2, size: 60_000 }),
    ack(2),
    ack(2),
    big(3, "x", 49_151 - 91),
    big(4, "x", 49_152 - 91),
    big(5, "é€😀", 20_000),
  ],
  { query: "frameParts=1&ackWindow=4" },
);
conversation("frameParts with any value", [big(0, "x", 60_000)], { query: "frameParts=0" });
conversation("without frameParts a large frame is one message", [big(0, "x", 100_000)]);

// Last: it is the largest.
conversation("a message over 100 MiB closes the socket", [
  echo(0, 1),
  closes(echo(1, repeat("x", 100 * 1024 * 1024))),
]);

// -- Running them -------------------------------------------------------------

const { port, close } = await startReferenceServer();

const converse = async ({ name, query, headers, sends }) => {
  const url = `ws://127.0.0.1:${port}/ws?orchestrationProtocol=2${query ? `&${query}` : ""}`;
  const socket = new WebSocket(url, headers ? { headers } : undefined);
  const received = [];
  let last = Date.now();
  let closed = null;
  socket.addEventListener("message", (event) => {
    received.push(event.data);
    last = Date.now();
  });
  socket.addEventListener("close", (event) => {
    closed = event.code;
  });
  await new Promise((resolve, reject) => {
    socket.addEventListener("open", resolve);
    socket.addEventListener("error", () => reject(new Error(`${name}: socket error`)));
  });
  const steps = [];
  let pending = "";
  for (const send of sends) {
    if (closed !== null) {
      // Upstream closed the socket; what was left to send is not recorded.
      console.log(`${name}: closed with ${closed} after step ${steps.length}`);
      break;
    }
    const kind =
      send !== null && typeof send === "object" && !Array.isArray(send)
        ? ["raw", "binary", "wait", "closes"].find((key) => key in send)
        : undefined;
    let step;
    if (kind === "wait") {
      await sleep(send.wait);
      step = { wait: send.wait };
    } else {
      if (kind === "raw") {
        socket.send(send.raw);
        step = { raw: send.raw };
      } else if (kind === "binary") {
        socket.send(new TextEncoder().encode(send.binary));
        step = { binary: send.binary };
      } else if (kind === "closes") {
        socket.send(JSON.stringify(expand(send.closes)));
        step = { send: send.closes };
        const deadline = Date.now() + 60_000;
        while (closed === null && Date.now() < deadline) await sleep(10);
        if (closed === null) throw new Error(`${name}: the server did not close`);
      } else {
        socket.send(JSON.stringify(expand(send)));
        step = { send };
      }
      last = Date.now();
      while (Date.now() - last < QUIET_MS && closed === null) await sleep(10);
    }
    const messages = received.splice(0);
    step.receive = [];
    for (const message of messages) {
      if (message.startsWith(PART_PREFIX)) {
        pending += message.slice(1);
      } else {
        step.receive.push(normalise(JSON.parse(pending + message)));
        pending = "";
      }
    }
    if (query.includes("frameParts")) {
      // [UTF-8 bytes, carries the part prefix] for each socket message.
      step.messages = messages.map((message) => [
        Buffer.byteLength(message),
        message.startsWith(PART_PREFIX),
      ]);
    }
    if (closed !== null) step.closed = closed;
    steps.push(step);
  }
  socket.close();
  return { name, query, ...(headers ? { headers } : {}), steps };
};

const recorded = [];
for (const entry of conversations) recorded.push(await converse(entry));

// -- The upgrade --------------------------------------------------------------

const upgrade = [];
for (const [path, headers] of [
  ["/ws", {}],
  ["/ws?orchestrationProtocol=1", {}],
  ["/ws?orchestrationProtocol=1&orchestrationProtocol=2", {}],
  ["/ws?orchestrationProtocol=", {}],
  ["/ws?orchestrationProtocol=02", {}],
  ["/ws?orchestrationProtocol=+2", {}],
  ["/ws?frameParts=1&ackWindow=4", {}],
  ["/ws", { "x-t3-orchestration-protocol": "2" }],
  // Compatible, but not a WebSocket upgrade.
  ["/ws?orchestrationProtocol=2", {}],
  ["/ws?orchestrationProtocol=%32", {}],
  ["/ws?orchestrationProtocol=2&orchestrationProtocol=1", {}],
]) {
  const response = await fetch(`http://127.0.0.1:${port}${path}`, { headers });
  upgrade.push({
    path,
    headers,
    status: response.status,
    contentType: response.headers.get("content-type"),
    body: await response.text(),
  });
}

const PATH = "/ws?orchestrationProtocol=2";
const compressed = (received) => received.map((entry) => (entry.head & 0x40) !== 0);

/** Which frames come compressed for a small and a large reply. */
const compressionOf = async (socket) => {
  socket.write(frame(1, JSON.stringify(echo(0, "s"))));
  socket.write(frame(1, JSON.stringify(echo(1, "x".repeat(2000)))));
  await sleep(QUIET_MS * 2);
  return compressed(socket.state.frames);
};

const extensions = [];
for (const [offer, subject] of [
  [null, "test"],
  ["permessage-deflate; client_max_window_bits", "test"],
  ["permessage-deflate", "test"],
  ["permessage-deflate; client_max_window_bits=12", "test"],
  ["permessage-deflate; server_no_context_takeover", "test"],
  ["permessage-deflate; client_no_context_takeover", "test"],
  ["permessage-deflate; client_no_context_takeover; client_max_window_bits", "test"],
  ["permessage-deflate; server_max_window_bits=10", "test"],
  ["permessage-deflate; server_max_window_bits=15; client_max_window_bits", "test"],
  ["x-webkit-deflate-frame", "test"],
  ["foo, permessage-deflate", "test"],
  ["permessage-deflate; bogus", "test"],
  ["permessage-deflate; server_max_window_bits=7", "test"],
  ["permessage-deflate; client_max_window_bits, permessage-deflate", "test"],
  ["permessage-deflate; client_max_window_bits", "desktop-bootstrap"],
]) {
  const socket = await connectRaw(port, `${PATH}&subject=${subject}`, {
    ...UPGRADE_HEADERS,
    ...(offer === null ? {} : { "Sec-WebSocket-Extensions": offer }),
  });
  const entry = {
    offer,
    subject,
    status: socket.status,
    accepted: socket.headers["sec-websocket-extensions"] ?? null,
  };
  if (socket.status === 101) {
    entry.accept = socket.headers["sec-websocket-accept"];
    entry.compressed = await compressionOf(socket);
  }
  socket.close();
  extensions.push(entry);
}

// Handshakes upstream refuses, and what it says.
const refused = [];
for (const [label, changes] of [
  ["no key", { "Sec-WebSocket-Key": null }],
  ["short key", { "Sec-WebSocket-Key": "c2hvcnQ=" }],
  ["version 8", { "Sec-WebSocket-Version": "8" }],
  ["version 12", { "Sec-WebSocket-Version": "12" }],
  ["no version", { "Sec-WebSocket-Version": null }],
]) {
  const headers = Object.fromEntries(
    Object.entries({ ...UPGRADE_HEADERS, ...changes }).filter(([, value]) => value !== null),
  );
  const socket = await connectRaw(port, PATH, headers);
  refused.push({ label, headers, status: socket.status });
  socket.close();
}

// -- Frames that break the protocol, or exercise it ---------------------------

const framing = [];
const text = '{"_tag":"Ping"}';
for (const [label, bytes] of [
  ["unmasked frame", [frame(1, text, { mask: false })]],
  ["reserved bit 2", [frame(1, text, { rsv: 2 })]],
  ["reserved bit 3", [frame(1, text, { rsv: 1 })]],
  ["compressed bit without the extension", [frame(1, text, { rsv: 4 })]],
  ["unknown data opcode", [frame(3, text)]],
  ["unknown control opcode", [frame(11, "")]],
  ["continuation without a start", [frame(0, text)]],
  ["new message inside a fragmented one", [frame(1, "{", { fin: false }), frame(1, text)]],
  ["fragmented ping", [frame(9, "x", { fin: false })]],
  ["ping over 125 bytes", [frame(9, "x".repeat(126))]],
  ["invalid utf-8", [frame(1, Buffer.from([0x22, 0xff, 0x22]))]],
  ["close with one byte", [frame(8, Buffer.from([1]))]],
  ["close with a reserved code", [frame(8, Buffer.from([0x03, 0xed]))]],
  ["close with code 999", [frame(8, Buffer.from([0x03, 0xe7]))]],
  ["close with code 4000", [frame(8, Buffer.from([0x0f, 0xa0]))]],
  ["close with a reason", [frame(8, Buffer.concat([Buffer.from([0x03, 0xe8]), Buffer.from("done")]))]],
  ["close with no code", [frame(8)]],
  ["close 1001", [frame(8, Buffer.from([0x03, 0xe9]))]],
  [
    "fragmented message with a ping inside",
    [frame(1, '{"_tag":', { fin: false }), frame(9, "hi"), frame(0, '"Ping"}')],
  ],
  ["ping frame", [frame(9, "payload")]],
  ["unsolicited pong frame", [frame(10, "payload"), frame(1, text)]],
  ["data after close", [frame(8, Buffer.from([0x03, 0xe8])), frame(1, text)]],
]) {
  const socket = await connectRaw(port, PATH, UPGRADE_HEADERS);
  for (const piece of bytes) socket.write(piece);
  await sleep(QUIET_MS * 2);
  framing.push({
    label,
    send: bytes.map((piece) => piece.toString("base64")),
    // Each frame the server sent: its first byte and its payload.
    receive: socket.state.frames.map((entry) => [entry.head, entry.payload.toString("base64")]),
    ended: socket.state.ended,
  });
  socket.close();
}

// -- Compressed connections, byte for byte -------------------------------------

/** Both directions of a connection made by the `ws` client through a proxy. */
const captureCompressed = async (offer) => {
  const fromClient = [];
  const fromServer = [];
  const proxy = NodeNet.createServer((client) => {
    const server = NodeNet.connect(port, "127.0.0.1");
    client.on("data", (chunk) => {
      fromClient.push(chunk);
      server.write(chunk);
    });
    server.on("data", (chunk) => {
      fromServer.push(chunk);
      client.write(chunk);
    });
    client.on("error", () => server.destroy());
    server.on("error", () => client.destroy());
    client.on("close", () => server.destroy());
    server.on("close", () => client.destroy());
  });
  await new Promise((resolve) => proxy.listen(0, "127.0.0.1", resolve));
  const socket = new WsClient(`ws://127.0.0.1:${proxy.address().port}${PATH}&frameParts=1`, {
    perMessageDeflate: offer,
  });
  const received = [];
  socket.on("message", (data) => received.push(data.toString("utf8")));
  await new Promise((resolve, reject) => {
    socket.once("open", resolve);
    socket.once("error", reject);
  });
  const value = "compressible compressible é€😀 ".repeat(40);
  const sent = [echo(0, value), ping, echo(1, value), echo(2, "x".repeat(100_000))].map((message) =>
    JSON.stringify(message),
  );
  for (const message of sent) {
    socket.send(message);
    await sleep(QUIET_MS);
  }
  const extensionsAccepted = socket.extensions;
  socket.close();
  await sleep(QUIET_MS);
  proxy.close();
  const body = (chunks) => {
    const all = Buffer.concat(chunks);
    return all.subarray(all.indexOf("\r\n\r\n") + 4);
  };
  const header = (chunks) =>
    /^sec-websocket-extensions: *(.*?) *\r$/im.exec(Buffer.concat(chunks).toString("latin1"))?.[1] ??
    null;
  const clientBytes = body(fromClient);
  const serverBytes = body(fromServer);
  // Data frames only; the closing frames are not compared.
  const data = (bytes) => takeFrames(bytes).frames.filter((entry) => entry.opcode !== 8);
  return {
    offer,
    offerHeader: header(fromClient),
    acceptedHeader: header(fromServer),
    extensions: extensionsAccepted,
    sent,
    received,
    clientBytes: clientBytes.toString("base64"),
    serverBytes: serverBytes.toString("base64"),
    clientCompressed: compressed(data(clientBytes)),
    serverCompressed: compressed(data(serverBytes)),
  };
};
const deflate = [];
for (const offer of [true, { serverNoContextTakeover: true, clientNoContextTakeover: true }]) {
  deflate.push(await captureCompressed(offer));
}
close();

// -- Writing the fixtures -----------------------------------------------------

const pinned = readFileSync(new URL("../../../../scripts/upstream-pin.sh", import.meta.url), "utf8");
const upstreamCommit = /UPSTREAM_COMMIT="([0-9a-f]+)"/.exec(pinned)[1];
const effectVersion = JSON.parse(
  readFileSync(
    execFileSync("node", ["-p", "require.resolve('effect/package.json')"], {
      cwd: `${process.env.TALIA_UPSTREAM}/apps/server`,
      encoding: "utf8",
    }).trim(),
    "utf8",
  ),
).version;

const about = "Recorded by crates/talia-rpc/tests/interop/record.mjs from upstream's own code. Do not edit by hand.";
const head = `"about": ${JSON.stringify(about)},
"upstreamCommit": ${JSON.stringify(upstreamCommit)},
"effectVersion": ${JSON.stringify(effectVersion)}`;
const lines = (items) => items.map((item) => JSON.stringify(item)).join(",\n");

writeFileSync(
  new URL("conversations.json", fixtures),
  `{
${head},
"conversations": [
${recorded
  .map(
    ({ steps, ...entry }) =>
      `{"name":${JSON.stringify(entry.name)},"query":${JSON.stringify(entry.query)}${
        entry.headers ? `,"headers":${JSON.stringify(entry.headers)}` : ""
      },"steps":[\n${lines(steps)}\n]}`,
  )
  .join(",\n")}
]
}
`,
);

writeFileSync(
  new URL("handshake.json", fixtures),
  `{
${head},
"upgrade": [
${lines(upgrade)}
],
"extensions": [
${lines(extensions)}
],
"refused": [
${lines(refused)}
],
"framing": [
${lines(framing)}
],
"deflate": [
${lines(deflate)}
]
}
`,
);

// splitSocketFrame, on inputs small enough to keep whole and on large ones
// described by a repeated unit.
const describeParts = (parts) => parts.map((part) => Buffer.byteLength(part));
const splitCases = [];
for (const [input, partBytes] of [
  ["", 8],
  ["abc", 8],
  ["abcdefg", 8],
  ["abcdefgh", 8],
  ["abcdefghijklmnopqrstuvwxyz", 8],
  ["ééééééééééé", 8],
  ["a€b€c€d€e€f€", 8],
  ["😀😀😀😀😀😀", 8],
  ["a😀b😀c😀d😀", 6],
  ['{"k":"é€😀\u001e"}', 5],
  [`é${"a".repeat(40)}é${"b".repeat(17)}`, 8],
  [`${"a".repeat(23)}€${"b".repeat(23)}`, 24],
]) {
  splitCases.push({ input, partBytes, parts: splitSocketFrame(input, partBytes) });
}
for (const [unit, count] of [
  ["x", 49_150],
  ["x", 49_151],
  ["x", 49_152],
  ["x", 150_000],
  ["é", 30_000],
  ["€", 40_000],
  ["😀", 30_000],
  ["a😀é€", 20_000],
  [`${"q".repeat(100)}é`, 2_000],
  [`€${"q".repeat(16)}`, 20_000],
]) {
  const parts = splitSocketFrame(unit.repeat(count));
  splitCases.push({
    repeat: unit,
    count,
    partBytes: 48 * 1024,
    partLengths: describeParts(parts),
    fnv1a: parts.map(fnv1a),
  });
}
writeFileSync(
  new URL("frame-parts.json", fixtures),
  `{
${head},
"cases": [
${lines(splitCases)}
]
}
`,
);

console.log(
  `recorded ${recorded.length} conversations, ${upgrade.length} upgrades, ${extensions.length} extension offers, ${framing.length} framing cases and ${splitCases.length} split cases into ${fileURLToPath(fixtures)}`,
);
setTimeout(() => process.exit(0), 50);

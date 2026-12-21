// Checks that upstream's whole server, booted by check-real-server.sh, answers
// the protocol-level part of the recordings as the route that was recorded
// does: the same upgrade answers, extension negotiation, frame handling and
// conversations that need none of the toy methods.
//
//   node --import ./register.mjs check-real-server.mjs <port> <session.json>
import { deepStrictEqual } from "node:assert/strict";
import { readFileSync } from "node:fs";

import { connectRaw, sleep, UPGRADE_HEADERS } from "./raw-socket.mjs";

const [port, sessionFile] = process.argv.slice(2);
const authorization = `Bearer ${JSON.parse(readFileSync(sessionFile, "utf8")).token}`;
const fixture = (name) =>
  JSON.parse(readFileSync(new URL(`../fixtures/${name}`, import.meta.url), "utf8"));
const { conversations } = fixture("conversations.json");
const handshake = fixture("handshake.json");
const PATH = "/ws?orchestrationProtocol=2";
const QUIET_MS = 150;

const differences = [];
const compare = (actual, expected, what) => {
  try {
    deepStrictEqual(actual, expected);
  } catch {
    differences.push({ what, expected, actual });
  }
};

for (const entry of handshake.upgrade) {
  const response = await fetch(`http://127.0.0.1:${port}${entry.path}`, {
    headers: { ...entry.headers, authorization },
  });
  compare(
    [response.status, response.headers.get("content-type"), await response.text()],
    [entry.status, entry.contentType, entry.body],
    `upgrade ${entry.path}`,
  );
}

const upgradeHeaders = { ...UPGRADE_HEADERS, Authorization: authorization };
for (const entry of handshake.extensions) {
  // The session here is not the desktop app's own.
  if (entry.subject !== "test") continue;
  const socket = await connectRaw(port, PATH, {
    ...upgradeHeaders,
    ...(entry.offer === null ? {} : { "Sec-WebSocket-Extensions": entry.offer }),
  });
  compare(
    [socket.status, socket.headers["sec-websocket-extensions"] ?? null],
    [entry.status, entry.accepted],
    `offer ${entry.offer}`,
  );
  socket.close();
}

for (const entry of handshake.framing) {
  const socket = await connectRaw(port, PATH, upgradeHeaders);
  for (const piece of entry.send) socket.write(Buffer.from(piece, "base64"));
  await sleep(QUIET_MS * 2);
  compare(
    [
      socket.state.frames.map((frame) => [frame.head, frame.payload.toString("base64")]),
      socket.state.ended,
    ],
    [entry.receive, entry.ended],
    `framing: ${entry.label}`,
  );
  socket.close();
}

const PROTOCOL_ONLY = /^(unknown methods|invalid id|malformed messages|null )/;
let replayed = 0;
for (const { name, steps } of conversations.filter(({ name }) => PROTOCOL_ONLY.test(name))) {
  const socket = new WebSocket(`ws://127.0.0.1:${port}${PATH}`, { headers: { authorization } });
  const received = [];
  let closed = null;
  let last = Date.now();
  socket.addEventListener("message", (event) => {
    received.push(JSON.parse(event.data));
    last = Date.now();
  });
  socket.addEventListener("close", (event) => (closed = event.code));
  await new Promise((resolve, reject) => {
    socket.addEventListener("open", resolve);
    socket.addEventListener("error", () => reject(new Error(`${name}: socket error`)));
  });
  for (const [index, step] of steps.entries()) {
    socket.send(step.raw ?? JSON.stringify(step.send));
    last = Date.now();
    while (Date.now() - last < QUIET_MS && closed === null) await sleep(10);
    compare(
      [received.splice(0), closed ?? undefined],
      [step.receive, step.closed],
      `${name}, step ${index}`,
    );
  }
  socket.close();
  replayed += 1;
}

console.log(
  `${handshake.upgrade.length} upgrades, ${handshake.framing.length} framing cases and ${replayed} conversations checked`,
);
if (differences.length > 0) {
  console.log(JSON.stringify(differences, null, 1));
  process.exit(1);
}
console.log("the whole server answers as the recorded route does");
process.exit(0);

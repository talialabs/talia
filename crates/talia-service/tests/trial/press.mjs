// A client of a real server, for `run-press`. Whether it offers an update, what the press asks for and
// what it makes of the next server's `ready` is upstream's own web code (`../upstream/web.mjs`).
//   node press.mjs <port> <cookie> offer | press [target] | stage
import { APP, library, upstream } from "../upstream/web.mjs";

const [port, cookie, what, named] = process.argv.slice(2);
const Schema = await library("effect/Schema");
const Effect = await library("effect/Effect");
const { ServerConfig, ServerLifecycleStreamEvent, ServerSelfUpdateProgressEvent } = await upstream("packages/contracts/src/server.ts");
const skew = await upstream("apps/web/src/versionSkew.ts");
const { validateServerUpdateReadyEvent } = await upstream("packages/client-runtime/src/state/server.ts");

const say = (value) => console.log(JSON.stringify(value));
const open = () => new Promise((opened, failed) => {
  const socket = new WebSocket(`ws://127.0.0.1:${port}/ws?orchestrationProtocol=2`, { headers: { cookie } });
  const asked = new Map();
  let id = 0;
  // The end of a call, also when the server goes on the way: { exit } or { lost }.
  const ask = (tag, payload, each) => new Promise((ended) => {
    asked.set(String(++id), { ended, each });
    socket.send(JSON.stringify({ _tag: "Request", id: String(id), tag, payload, headers: [] }));
  });
  socket.onopen = () => opened({ ask, close: () => socket.close() });
  socket.onerror = () => failed(new Error("no socket"));
  socket.onclose = () => { for (const { ended } of asked.values()) ended({ lost: true }); };
  socket.onmessage = ({ data }) => {
    const message = JSON.parse(data);
    const one = asked.get(String(message.requestId));
    if (message._tag === "Chunk") {
      for (const value of message.values) one?.each?.(value);
      socket.send(JSON.stringify({ _tag: "Ack", requestId: message.requestId }));
    } else if (message._tag === "Exit") one?.ended({ exit: message.exit });
  };
});
const again = async () => {
  for (;;) {
    try { return await open(); } catch { await new Promise((later) => setTimeout(later, 200)); }
  }
};
const why = (exit) => exit.cause?.[0]?.error ?? exit.cause;

const here = await open();
const { exit } = await here.ask("server.getConfig", {});
if (exit._tag !== "Success") { say({ refused: why(exit) }); process.exit(0); }
const config = Schema.decodeUnknownSync(ServerConfig)(exit.value);
const mismatch = skew.resolveServerConfigVersionMismatch(config);
const offer = mismatch && { method: skew.resolveServerSelfUpdateCapability(config), target: mismatch.clientVersion };
if (what === "offer") {
  say({ version: config.environment.serverVersion, label: config.environment.label, offer });
  process.exit(0);
}
if (what === "stage") {
  const { exit } = await here.ask("server.updateServer", { targetVersion: named ?? APP, stageOnly: true });
  say(exit._tag === "Success" ? { staged: exit.value } : { refused: why(exit) });
  process.exit(0);
}

const stages = [];
let result = null;
const ended = await here.ask("server.updateServerWithProgress", { targetVersion: named ?? mismatch?.clientVersion ?? APP }, (event) => {
  Schema.decodeUnknownSync(ServerSelfUpdateProgressEvent)(event);
  if (event.type === "progress") stages.push(event.stage);
  else result = event.result;
});
if (result === null) {
  say({ stages, refused: ended.lost ? "lost" : why(ended.exit) });
  process.exit(0);
}
// The server that says how the update went: the next one, or this one once more.
const ready = await new Promise((found) => {
  const listen = async () => {
    for (;;) {
      const socket = await again();
      await socket.ask("subscribeServerLifecycle", {}, (event) => {
        if (event.type === "ready" && event.payload.updateOutcome?.id === result.updateId) found(event);
      });
      socket.close();
    }
  };
  void listen();
});
const checked = await Effect.runPromiseExit(validateServerUpdateReadyEvent(result, Schema.decodeUnknownSync(ServerLifecycleStreamEvent)(ready)));
say({
  stages, result, version: ready.payload.environment.serverVersion, outcome: ready.payload.updateOutcome,
  client: checked._tag === "Success" ? "updated" : checked.cause.reasons[0].error.message,
});
process.exit(0);

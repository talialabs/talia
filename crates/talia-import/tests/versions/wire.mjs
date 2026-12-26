// A client that knows the frames of T3 Code's socket and nothing of its schemas,
// so that the same script talks to releases that are a year apart.
import { setTimeout as delay } from "node:timers/promises";

const PART = "\u001e";
const PATIENCE = 60_000;

/** Signs in with the pairing code a server printed and opens its socket. */
export async function connect({ origin, token }) {
  const post = (path, body, headers = {}) =>
    fetch(`${origin}${path}`, {
      method: "POST",
      headers: { "content-type": "application/json", ...headers },
      body: JSON.stringify(body),
    });
  const signedIn = await post("/api/auth/browser-session", { credential: token });
  const cookie = signedIn.headers.getSetCookie()[0]?.split(";")[0];
  if (!cookie) throw new Error(`the sign-in answered ${signedIn.status}: ${await signedIn.text()}`);

  const requests = new Map();
  const wakes = new Set();
  const url = `${origin.replace(/^http/, "ws")}/ws?orchestrationProtocol=2`;
  const socket = new WebSocket(url, { headers: { cookie } });
  await new Promise((resolve, reject) => {
    socket.addEventListener("open", resolve, { once: true });
    socket.addEventListener("error", () => reject(new Error("the socket did not open")), { once: true });
  });
  const send = (message) => socket.send(JSON.stringify(message));
  let parts = "";
  socket.addEventListener("message", ({ data }) => {
    if (data.startsWith(PART)) {
      parts += data.slice(1);
      return;
    }
    const messages = [JSON.parse(parts + data)].flat();
    parts = "";
    for (const message of messages) {
      const request = requests.get(String(message.requestId));
      if (!request) continue;
      if (message._tag === "Chunk") {
        request.items.push(...message.values);
        send({ _tag: "Ack", requestId: message.requestId });
      }
      if (message._tag === "Exit") request.exit = message.exit;
    }
    for (const wake of wakes) wake();
  });

  let ids = 0;
  const request = (tag, payload) => {
    ids += 1;
    const made = { id: String(ids), items: [], exit: undefined };
    requests.set(made.id, made);
    send({ _tag: "Request", id: made.id, tag, payload, headers: [] });
    return made;
  };
  const until = async (done, what) => {
    const deadline = Date.now() + PATIENCE;
    for (;;) {
      const found = done();
      if (found) return found;
      if (Date.now() > deadline) throw new Error(`${what} never came`);
      await new Promise((resolve) => {
        const timer = setTimeout(end, 250);
        function end() {
          clearTimeout(timer);
          wakes.delete(end);
          resolve();
        }
        wakes.add(end);
      });
    }
  };

  return {
    post: (path, body) => post(path, body, { cookie }),
    delay,
    until,
    /** The answer, or why there is none. */
    async call(tag, payload) {
      const made = request(tag, payload);
      const exit = await until(() => made.exit, `the answer to ${tag}`);
      if (exit._tag === "Success") return { ok: true, value: exit.value };
      return { ok: false, why: JSON.stringify(exit.cause ?? exit).slice(0, 300) };
    },
    /** What a stream has said until `done(items)` holds. */
    async listen(tag, payload, done, what) {
      const made = request(tag, payload);
      await until(() => made.exit || done(made.items), what);
      if (made.exit && !done(made.items)) throw new Error(`${tag}: ${JSON.stringify(made.exit).slice(0, 300)}`);
      if (!made.exit) send({ _tag: "Interrupt", requestId: made.id, interruptors: [] });
      return made.items;
    },
    close: () => socket.close(),
  };
}

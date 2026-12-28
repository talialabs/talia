// A small client of the server's socket: one answer, or a stream until it is stopped.
const PART = "\u001e";

async function bearerFor(origin, code) {
  const body = new URLSearchParams({
    grant_type: "urn:ietf:params:oauth:grant-type:token-exchange",
    subject_token: code,
    subject_token_type: "urn:t3:params:oauth:token-type:environment-bootstrap",
    requested_token_type: "urn:ietf:params:oauth:token-type:access_token",
    client_label: "trial",
    client_device_type: "desktop",
  });
  const response = await fetch(`${origin}/oauth/token`, { method: "POST", body });
  if (!response.ok) throw new Error(`no session: ${response.status}`);
  return (await response.json()).access_token;
}

export async function connect(origin, code) {
  const authorization = `Bearer ${await bearerFor(origin, code)}`;
  const socket = new WebSocket(`${origin.replace(/^http/, "ws")}/ws?orchestrationProtocol=2`, { headers: { authorization } });
  const waiting = new Map();
  let [next, parts] = [0, ""];
  const send = (message) => socket.send(JSON.stringify(message));
  socket.addEventListener("message", ({ data }) => {
    // A long message comes in parts.
    if (data.startsWith(PART)) return void (parts += data.slice(1));
    const whole = parts + data;
    parts = "";
    for (const message of [JSON.parse(whole)].flat()) {
      const id = String(message.requestId);
      const one = waiting.get(id);
      if (message._tag === "Chunk") {
        send({ _tag: "Ack", requestId: message.requestId });
        message.values.forEach((value) => one?.item(value));
      } else if (message._tag === "Exit") {
        waiting.delete(id);
        one?.exit(message.exit);
      }
    }
  });
  socket.addEventListener("close", () => {
    for (const one of waiting.values()) one.exit({ _tag: "Failure", cause: "the connection ended" });
    waiting.clear();
  });
  await new Promise((resolve, reject) => {
    socket.addEventListener("open", resolve, { once: true });
    socket.addEventListener("error", () => reject(new Error("the server refused the socket")), { once: true });
  });
  const request = (tag, payload, handlers) => {
    if (socket.readyState !== WebSocket.OPEN) return void handlers.exit({ _tag: "Failure", cause: "the connection ended" });
    const id = String((next += 1));
    waiting.set(id, handlers);
    send({ _tag: "Request", id, tag, payload, headers: [] });
    return id;
  };
  return {
    call: (tag, payload) =>
      new Promise((resolve, reject) => {
        const exit = (exit) => (exit._tag === "Success" ? resolve(exit.value) : reject(new Error(`${tag}: ${JSON.stringify(exit.cause)}`)));
        request(tag, payload, { item: () => {}, exit });
      }),
    /** Returns what stops it. */
    follow(tag, payload, item) {
      const id = request(tag, payload, { item, exit: () => {} });
      return () => waiting.delete(id) && send({ _tag: "Interrupt", requestId: id, interruptors: [] });
    },
    close: () => socket.close(),
  };
}

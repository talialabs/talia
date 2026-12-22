// Follows the web app's sockets: which methods it called and how each went.

/** An RPC failure in one line. */
function why(cause) {
  return cause
    .map((reason) => {
      if (reason._tag === "Die") return `defect: ${text(reason.defect)}`;
      if (reason._tag === "Fail") return `error: ${text(reason.error)}`;
      return reason._tag;
    })
    .join("; ")
    .slice(0, 300);
}

const text = (value) => (typeof value === "string" ? value : JSON.stringify(value));

export class Calls {
  /** In the order they were made: `{ method, payload, status, detail, chunks }`. */
  list = [];
  sockets = 0;
  lastChange = Date.now();

  follow(socket) {
    // Calls go over `/ws`; the preview's socket carries pictures.
    if (new URL(socket.url()).pathname !== "/ws") return;
    this.sockets += 1;
    const open = new Map();
    const read = (handle) => {
      // A frame that starts with this character is a part of a longer one.
      let parts = "";
      return ({ payload }) => {
        this.lastChange = Date.now();
        const frame = String(payload);
        if (frame.startsWith("\u001e")) {
          parts += frame.slice(1);
          return;
        }
        const whole = parts + frame;
        parts = "";
        const messages = JSON.parse(whole);
        for (const message of Array.isArray(messages) ? messages : [messages]) handle(message);
      };
    };
    socket.on(
      "framesent",
      read((message) => {
        if (message._tag === "Request") {
          const call = { method: message.tag, payload: message.payload, status: "silent", detail: "", chunks: 0 };
          open.set(String(message.id), call);
          this.list.push(call);
        } else if (message._tag === "Interrupt") {
          const call = open.get(String(message.requestId));
          if (call?.status === "silent") call.status = "given up";
        }
      }),
    );
    socket.on(
      "framereceived",
      read((message) => {
        const call = open.get(String(message.requestId));
        if (!call) return;
        if (message._tag === "Chunk") {
          call.chunks += message.values.length;
          call.status = "streams";
          call.first ??= message.values[0];
          if (process.env.TALIA_WEB_TRACE) (call.items ??= []).push(...message.values);
        } else if (message._tag === "Exit") {
          const failed = message.exit._tag === "Failure" && !message.exit.cause.every(({ _tag }) => _tag === "Interrupt");
          if (failed) {
            call.detail = why(message.exit.cause);
            call.status = / is not available on this server yet$/.test(call.detail) ? "missing" : "FAILS";
          } else if (call.status !== "given up") {
            call.status = "ok";
            call.answer = message.exit.value;
          }
        }
      }),
    );
  }

  /** One line for each method and way it went, worst first. */
  lines() {
    const order = ["FAILS", "missing", "silent", "given up", "streams", "ok"];
    const groups = new Map();
    for (const { method, status, detail } of this.list) {
      const key = `${status}\t${method}\t${detail}`;
      groups.set(key, (groups.get(key) ?? 0) + 1);
    }
    return [...groups]
      .map(([key, count]) => ({ parts: key.split("\t"), count }))
      .sort((a, b) => order.indexOf(a.parts[0]) - order.indexOf(b.parts[0]))
      .map(({ parts: [status, method, detail], count }) =>
        [status.padEnd(8), `${method}${count > 1 ? ` ×${count}` : ""}`, status === "missing" ? "" : detail]
          .join("  ")
          .trimEnd(),
      );
  }
}

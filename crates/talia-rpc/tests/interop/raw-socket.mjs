// A WebSocket client below the message level, for what Node's `WebSocket`
// cannot do or does not show: chosen extension offers, frames that break the
// protocol, and the frame bits of what the server sends.
import * as NodeNet from "node:net";
import { randomBytes } from "node:crypto";

/** A client frame, masked. `opcode` and `bits` as given. */
export const frame = (opcode, payload = Buffer.alloc(0), { fin = true, rsv = 0, mask = true } = {}) => {
  const data = Buffer.from(payload);
  const head = [(fin ? 0x80 : 0) | (rsv << 4) | opcode];
  const maskBit = mask ? 0x80 : 0;
  if (data.length < 126) {
    head.push(maskBit | data.length);
  } else if (data.length < 65536) {
    head.push(maskBit | 126, data.length >> 8, data.length & 0xff);
  } else {
    const length = Buffer.alloc(8);
    length.writeBigUInt64BE(BigInt(data.length));
    head.push(maskBit | 127, ...length);
  }
  if (!mask) return Buffer.concat([Buffer.from(head), data]);
  const key = randomBytes(4);
  const masked = Buffer.from(data.map((byte, index) => byte ^ key[index & 3]));
  return Buffer.concat([Buffer.from(head), key, masked]);
};

/** The complete frames at the start of `buffer`, and what is left. */
export const takeFrames = (buffer) => {
  const frames = [];
  let rest = buffer;
  for (;;) {
    if (rest.length < 2) break;
    let length = rest[1] & 0x7f;
    let offset = 2;
    if (length === 126) {
      if (rest.length < 4) break;
      length = rest.readUInt16BE(2);
      offset = 4;
    } else if (length === 127) {
      if (rest.length < 10) break;
      length = Number(rest.readBigUInt64BE(2));
      offset = 10;
    }
    const masked = (rest[1] & 0x80) !== 0;
    const keyLength = masked ? 4 : 0;
    if (rest.length < offset + keyLength + length) break;
    let payload = rest.subarray(offset + keyLength, offset + keyLength + length);
    if (masked) {
      const key = rest.subarray(offset, offset + 4);
      payload = Buffer.from(payload.map((byte, index) => byte ^ key[index & 3]));
    }
    frames.push({ head: rest[0], opcode: rest[0] & 0x0f, payload: Buffer.from(payload) });
    rest = rest.subarray(offset + keyLength + length);
  }
  return { frames, rest };
};

export const sleep = (millis) => new Promise((resolve) => setTimeout(resolve, millis));

/**
 * Sends an upgrade request and resolves with the response's status and
 * headers, a `write` for raw bytes and the frames that have arrived.
 */
export const connectRaw = (port, path, headers = {}) =>
  new Promise((resolve, reject) => {
    const socket = NodeNet.connect(port, "127.0.0.1");
    const state = { frames: [], buffer: Buffer.alloc(0), ended: false };
    let upgraded = false;
    socket.on("error", () => {
      state.ended = true;
    });
    socket.on("close", () => {
      state.ended = true;
    });
    socket.on("data", (chunk) => {
      state.buffer = Buffer.concat([state.buffer, chunk]);
      if (!upgraded) {
        const end = state.buffer.indexOf("\r\n\r\n");
        if (end === -1) return;
        const lines = state.buffer.subarray(0, end).toString("latin1").split("\r\n");
        state.buffer = state.buffer.subarray(end + 4);
        upgraded = true;
        const status = Number(lines[0].split(" ")[1]);
        const responseHeaders = Object.fromEntries(
          lines.slice(1).map((line) => {
            const colon = line.indexOf(":");
            return [line.slice(0, colon).toLowerCase(), line.slice(colon + 1).trim()];
          }),
        );
        resolve({
          status,
          headers: responseHeaders,
          write: (bytes) => socket.write(bytes),
          state,
          close: () => socket.destroy(),
        });
      }
      const taken = takeFrames(state.buffer);
      state.buffer = taken.rest;
      state.frames.push(...taken.frames);
    });
    socket.once("connect", () => {
      const lines = [
        `GET ${path} HTTP/1.1`,
        `Host: 127.0.0.1:${port}`,
        ...Object.entries(headers).map(([name, value]) => `${name}: ${value}`),
      ];
      socket.write(`${lines.join("\r\n")}\r\n\r\n`);
    });
    socket.setTimeout(10_000, () => reject(new Error(`no answer from ${path}`)));
  });

export const UPGRADE_HEADERS = {
  Connection: "Upgrade",
  Upgrade: "websocket",
  "Sec-WebSocket-Version": "13",
  "Sec-WebSocket-Key": "dGhlIHNhbXBsZSBub25jZQ==",
};

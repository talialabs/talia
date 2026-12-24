// A PNG of raw RGBA and back, as much of the format as these pictures need: eight bits a channel,
// no filter. Nothing but Node: no package.
import { crc32, deflateSync, inflateSync } from "node:zlib";

const SIGNATURE = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);

function chunk(type, data) {
  const body = Buffer.concat([Buffer.from(type, "latin1"), data]);
  const out = Buffer.alloc(body.length + 8);
  out.writeUInt32BE(data.length, 0);
  body.copy(out, 4);
  out.writeUInt32BE(crc32(body), body.length + 4);
  return out;
}

export function encode(width, height, rgba) {
  const header = Buffer.alloc(13);
  header.writeUInt32BE(width, 0);
  header.writeUInt32BE(height, 4);
  header.set([8, 6, 0, 0, 0], 8);
  const line = width * 4;
  const rows = Buffer.alloc(height * (line + 1));
  for (let y = 0; y < height; y++) rgba.copy(rows, y * (line + 1) + 1, y * line, (y + 1) * line);
  return Buffer.concat([SIGNATURE, chunk("IHDR", header), chunk("IDAT", deflateSync(rows, { level: 9 })), chunk("IEND", Buffer.alloc(0))]);
}

/** Of a PNG that `encode` wrote. */
export function decode(png) {
  const width = png.readUInt32BE(16);
  const height = png.readUInt32BE(20);
  const data = [];
  for (let at = 8; at < png.length; ) {
    const length = png.readUInt32BE(at);
    if (png.toString("latin1", at + 4, at + 8) === "IDAT") data.push(png.subarray(at + 8, at + 8 + length));
    at += length + 12;
  }
  const rows = inflateSync(Buffer.concat(data));
  const line = width * 4;
  const rgba = Buffer.alloc(height * line);
  for (let y = 0; y < height; y++) {
    if (rows[y * (line + 1)] !== 0) throw new Error("a PNG that png.mjs did not write");
    rows.copy(rgba, y * line, y * (line + 1) + 1, (y + 1) * (line + 1));
  }
  return { width, height, rgba };
}

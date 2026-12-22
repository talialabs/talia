// Two pictures of the same moment, one from each server: the share of pixels that differ, and a
// picture of both with the differences marked.
import { readFileSync, writeFileSync } from "node:fs";

import { decode, encode } from "./png.mjs";

/** Channels may differ by this much before a pixel counts: the noise of compositing. */
const NOISE = 2;
const GAP = 8;

/**
 * `{ share, differing, total }`; a size that differs counts as every pixel of the larger one
 * that the other lacks. With `out`, writes left, right and the marked difference side by side
 * when the share is above `limit`.
 */
export function compare(leftPath, rightPath, { out, limit = 0 } = {}) {
  const left = decode(readFileSync(leftPath));
  const right = decode(readFileSync(rightPath));
  const width = Math.max(left.width, right.width);
  const height = Math.max(left.height, right.height);
  const marks = new Uint8Array(width * height);
  let differing = 0;
  for (let y = 0; y < height; y += 1) {
    for (let x = 0; x < width; x += 1) {
      const inLeft = x < left.width && y < left.height;
      const inRight = x < right.width && y < right.height;
      let differs = !(inLeft && inRight);
      if (!differs) {
        const a = (y * left.width + x) * 4;
        const b = (y * right.width + x) * 4;
        for (let channel = 0; channel < 3; channel += 1) {
          if (Math.abs(left.data[a + channel] - right.data[b + channel]) > NOISE) differs = true;
        }
      }
      if (differs) {
        marks[y * width + x] = 1;
        differing += 1;
      }
    }
  }
  const total = width * height;
  const share = differing / total;
  if (out && share > limit) writeFileSync(out, encode(beside(left, right, marks, width, height)));
  return { share, differing, total };
}

function beside(left, right, marks, width, height) {
  const out = { width: width * 3 + GAP * 2, height, data: null };
  out.data = Buffer.alloc(out.width * out.height * 4, 0x80);
  const paste = (image, offset) => {
    for (let y = 0; y < image.height; y += 1) {
      image.data.copy(
        out.data,
        (y * out.width + offset) * 4,
        y * image.width * 4,
        (y + 1) * image.width * 4,
      );
    }
  };
  paste(left, 0);
  paste(right, width + GAP);
  // The third panel: the right picture, washed out, with what differs in red.
  for (let y = 0; y < height; y += 1) {
    for (let x = 0; x < width; x += 1) {
      const to = (y * out.width + (width + GAP) * 2 + x) * 4;
      if (marks[y * width + x]) out.data.set([0xe0, 0x10, 0x30, 0xff], to);
      else if (x < right.width && y < right.height) {
        const from = (y * right.width + x) * 4;
        for (let channel = 0; channel < 3; channel += 1) {
          out.data[to + channel] = 170 + Math.floor(right.data[from + channel] / 3);
        }
        out.data[to + 3] = 0xff;
      }
    }
  }
  return out;
}

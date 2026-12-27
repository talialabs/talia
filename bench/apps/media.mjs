// Puts pictures and videos into threads of the home: files of the size that screenshots and recordings have.
import { copyFileSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { crc32, deflateSync } from "node:zlib";

/** Two threads, opened over a slow line. In the first ten messages have a picture and ten answers name one; the last answer of the second names a video. */
export const PICTURES = { title: "Thread of pictures", turns: 12, last: "The pictures end here." };
export const VIDEO = { title: "Thread of videos", turns: 3, last: "The videos end here." };

const chunk = (type, data) => {
  const body = Buffer.concat([Buffer.from(type, "latin1"), data]);
  const ends = Buffer.alloc(8);
  ends.writeUInt32BE(data.length, 0);
  ends.writeUInt32BE(crc32(body), 4);
  return Buffer.concat([ends.subarray(0, 4), body, ends.subarray(4)]);
};
/** A page with lines and a part that can hardly be made smaller, so that the file has about this many bytes. */
function screenshot(n, bytes) {
  const width = 1600 + (n % 4) * 426;
  const height = Math.round(width / 1.6);
  const noisy = height - Math.min(height - 200, Math.round(bytes / width / 2.7));
  const raw = Buffer.alloc(height * (width * 3 + 1));
  let seed = n;
  let at = 0;
  for (let y = 0; y < height; y++) {
    raw[at++] = 0;
    for (let x = 0; x < width; x++) {
      const line = x % 80 < 2 || y % 60 < 2 ? 40 : 0;
      for (const base of [200 - n * 6, 120 + n * 5, 220]) {
        if (y >= noisy) seed = (Math.imul(seed, 1103515245) + 12345) & 0x7fffffff;
        raw[at++] = base - line + (y >= noisy ? (seed >>> 16) % 10 : 0);
      }
    }
  }
  const head = Buffer.alloc(13);
  head.writeUInt32BE(width, 0);
  head.writeUInt32BE(height, 4);
  head.set([8, 2, 0, 0, 0], 8);
  return Buffer.concat([Buffer.from("89504e470d0a1a0a", "hex"), chunk("IHDR", head), chunk("IDAT", deflateSync(raw)), chunk("IEND", Buffer.alloc(0))]);
}
/** clip.mp4 as a file of this size: its box of pictures and sound is longer than what is in it, and its index is at the end. */
function recording(bytes) {
  const clip = readFileSync(join(fileURLToPath(new URL(".", import.meta.url)), "clip.mp4"));
  const index = clip.lastIndexOf("moov") - 4;
  const more = bytes - clip.length;
  const data = clip.indexOf("mdat") - 4;
  clip.writeUInt32BE(clip.readUInt32BE(data) + more, data);
  return Buffer.concat([clip.subarray(0, index), Buffer.alloc(more), clip.subarray(index)]);
}

/** `db` is the open database, and the threads are in it. Before the project's files are committed. */
export function addMedia(db, { userdata, project, pictures, videos }) {
  const shots = join(project, "shots");
  mkdirSync(shots, { recursive: true });
  const files = Array.from({ length: 20 }, (_, i) => {
    const path = join(shots, `shot-${i + 1}.png`);
    // The last that was sent and the last that is named stand on the screen together. They are of like size: README.md, "The home".
    const inSight = i === 9 || i === 19;
    const file = screenshot(i + 1, inSight ? 1_000_000 : 300_000 + (((i + 1) * 7) % 20) * 140_000);
    writeFileSync(path, file);
    return { path, size: file.length };
  });
  const clip = join(shots, "run.mp4");
  writeFileSync(clip, recording(4_000_000));
  const items = (thread, type) => db.prepare("select turn_item_id, run_id, payload_json from orchestration_v2_projection_turn_items where thread_id=? and type=? order by ordinal").all(thread, type).map((row) => ({ ...row, payload: JSON.parse(row.payload_json) }));
  const save = ({ turn_item_id: id, payload }) => {
    db.prepare("update orchestration_v2_projection_turn_items set payload_json=? where turn_item_id=?").run(JSON.stringify(payload), id);
    const message = payload.messageId && db.prepare("select payload_json from orchestration_v2_projection_messages where message_id=?").get(payload.messageId);
    if (!message) return;
    const { text, attachments } = payload;
    db.prepare("update orchestration_v2_projection_messages set payload_json=?, search_text=? where message_id=?").run(JSON.stringify({ ...JSON.parse(message.payload_json), text, ...(attachments && { attachments }) }), text.toLowerCase(), payload.messageId);
  };
  const lastAnswers = (thread, runs) => {
    const all = items(thread, "assistant_message");
    return runs.map((run) => all.findLast(({ run_id }) => run_id === run)).filter(Boolean);
  };

  const asked = items(pictures, "user_message").slice(-10);
  asked.forEach((row, i) => {
    const { path, size } = files[i];
    const id = `${pictures}-00000000-0000-4000-8000-${String(i + 1).padStart(12, "0")}`;
    copyFileSync(path, join(userdata, "attachments", `${id}.png`));
    Object.assign(row.payload, { text: `Message ${i + 1}: look at this`, attachments: [{ type: "image", id, name: `shot-${i + 1}.png`, mimeType: "image/png", sizeBytes: size }] });
    save(row);
  });
  const said = lastAnswers(pictures, asked.map(({ run_id }) => run_id));
  said.forEach((row, i) => {
    row.payload.text = [`Answer ${i + 1}.`, `![picture ${i + 11}](${files[i + 10].path})`, i === said.length - 1 ? PICTURES.last : "That is all."].join("\n\n");
    save(row);
  });
  const [filmed] = lastAnswers(videos, items(videos, "user_message").slice(-1).map(({ run_id }) => run_id));
  filmed.payload.text = `Recorded.\n\n![the run](${clip})\n\n${VIDEO.last}`;
  save(filmed);
  return { sent: asked.length, answers: said.length };
}

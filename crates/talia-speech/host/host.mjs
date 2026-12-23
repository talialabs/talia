// Runs upstream's speech worker, which is written for Node's channel to its
// parent, over pipes: talia is not Node. Only the channel is ours; what the
// worker does is upstream's (`upstream-*.mjs`, see build.mjs).
//
//   node host.mjs <upstream script>
//
// A message is two lengths (little endian, 32 bits), JSON, and bytes. Bytes
// stand in the message where its `$bytes` says, as the array `$type` names.
// Messages come in on stdin and go out on descriptor 3, so that what a native
// library prints goes to stderr and not between them.
import { writeSync } from "node:fs";
import { pathToFileURL } from "node:url";
import { join } from "node:path";

const script = process.argv[2];
const workers = [];
let disconnect = () => process.kill(process.pid, "SIGKILL");

const listen = process.on.bind(process);
process.on = (event, handler) => {
  if (event === "message") workers.push(handler);
  else if (event === "disconnect") disconnect = handler;
  else listen(event, handler);
  return process;
};

const write = (bytes) => {
  for (let at = 0; at < bytes.length; ) {
    try {
      at += writeSync(3, bytes, at);
    } catch (error) {
      if (error.code !== "EAGAIN") throw error;
    }
  }
};
process.send = (message) => {
  let header = message;
  let bytes = Buffer.alloc(0);
  for (const [key, value] of Object.entries(message)) {
    if (!ArrayBuffer.isView(value)) continue;
    bytes = Buffer.from(value.buffer, value.byteOffset, value.byteLength);
    header = { ...message, [key]: undefined, $bytes: key };
  }
  const json = Buffer.from(JSON.stringify(header));
  const lengths = Buffer.alloc(8);
  lengths.writeUInt32LE(json.length, 0);
  lengths.writeUInt32LE(bytes.length, 4);
  write(lengths);
  write(json);
  write(bytes);
  return true;
};

// The person's dictionary: a term, its aliases and what sounds like it
// (`customWords.ts`).
const words = async ({ kind, text, words, dictionary }) => {
  const { makeSpeechTextCorrector, normalizeSpeechCustomWords } = await import(
    "./upstream-words.mjs"
  );
  const known = normalizeSpeechCustomWords(dictionary);
  const terms = known.map(({ term }) => term);
  const answer =
    kind === "words"
      ? { terms }
      : { text: makeSpeechTextCorrector(words ? terms : [], known)(text) };
  process.send({ type: "t3-speech-reply", ok: true, ...answer });
};

// A function the script offers besides its worker.
const answer = (ask, message) => {
  try {
    process.send({ type: "t3-speech-reply", ok: true, ...ask(message) });
  } catch (error) {
    process.send({ type: "t3-speech-reply", ok: false, error: String(error) });
  }
};

const deliver = (json, bytes) => {
  const message = JSON.parse(json.toString("utf8"));
  if (message.$bytes !== undefined) {
    // Its own copy, so that it starts where its array may.
    const copy = new ArrayBuffer(bytes.length);
    new Uint8Array(copy).set(bytes);
    const Samples = message.$type === "s16" ? Int16Array : Float32Array;
    const path = message.$bytes.split(".");
    const key = path.pop();
    path.reduce((object, part) => object[part], message)[key] = new Samples(copy);
  }
  const ask = module.asks?.[message.kind];
  if (message.kind === "correct" || message.kind === "words") void words(message);
  else if (ask) answer(ask, message);
  else for (const worker of workers) void worker(message);
};

const module = await import(pathToFileURL(join(import.meta.dirname, script)).href);

let chunks = [];
let held = 0;
let wanted = 8;
process.stdin.on("data", (chunk) => {
  chunks.push(chunk);
  held += chunk.length;
  while (held >= wanted) {
    let all = chunks.length === 1 ? chunks[0] : Buffer.concat(chunks);
    const jsonLength = all.readUInt32LE(0);
    const total = 8 + jsonLength + all.readUInt32LE(4);
    if (all.length < total) {
      chunks = [all];
      wanted = total;
      return;
    }
    deliver(all.subarray(8, 8 + jsonLength), all.subarray(8 + jsonLength, total));
    all = all.subarray(total);
    chunks = [all];
    held = all.length;
    wanted = 8;
  }
});
// The server is gone, or is done with this process.
process.stdin.on("end", () => disconnect());

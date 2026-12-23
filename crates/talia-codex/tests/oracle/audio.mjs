// Records into tests/fixtures/audio.json what upstream's `CodexAudio.ts` says
// about made-up files; `src/audio_tests.rs` compares. A file is a list of
// parts: hex text, or a number of zero bytes.
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { bare, crate, load } from "./upstream.mjs";

const Effect = await bare("effect/Effect");
const FileSystem = await bare("effect/FileSystem");
const NodeFileSystem = await bare("@effect/platform-node/NodeFileSystem");
const Audio = await load("apps/server/src/provider/CodexAudio.ts");

/** Hex text, with a long run of zeros as its length. */
const parts = (bytes) => {
  const out = [];
  let from = 0;
  for (let at = 0; at < bytes.length; at++) {
    let end = at;
    while (end < bytes.length && bytes[end] === 0) end++;
    if (end - at < 64) continue;
    if (at > from) out.push(bytes.subarray(from, at).toString("hex"));
    out.push(end - at);
    from = end;
    at = end - 1;
  }
  if (from < bytes.length) out.push(bytes.subarray(from).toString("hex"));
  return out;
};
const text = (value) => Buffer.from(value, "latin1");
const join = (...parts) => Buffer.concat(parts.map((part) => (typeof part === "string" ? text(part) : Buffer.from(part))));
const le = (value) => {
  const bytes = Buffer.alloc(4);
  bytes.writeUInt32LE(value >>> 0);
  return bytes;
};
const be = (value) => {
  const bytes = Buffer.alloc(4);
  bytes.writeUInt32BE(value >>> 0);
  return bytes;
};

// WAV
const chunk = (id, data, length = data.length) => join(id, le(length), data, data.length % 2 ? [0] : []);
const fmt = (byteRate) => join(le(0x00010001), le(16000), le(byteRate), le(0x00100002));
const wav = (chunks, riff) => {
  const body = join("WAVE", ...chunks);
  return join("RIFF", le(riff ?? body.length), body);
};
const sound = Buffer.alloc(64, 1);

// MP3: MPEG-1 layer III, 48 kHz, 128 kbps (384 bytes a frame), and others.
const frame = (header = 0xfffb94c0, length = 384) => {
  const bytes = Buffer.alloc(length);
  bytes.writeUInt32BE(header);
  return bytes;
};
const id3 = (size, { version = 3, flags = 0 } = {}) =>
  join("ID3", [version, 0, flags], [(size >> 21) & 127, (size >> 14) & 127, (size >> 7) & 127, size & 127]);
const tag = (size, options) => join(id3(size, options), Buffer.alloc(size), options?.flags ? Buffer.alloc(10) : []);
const frames = (count) => join(...Array.from({ length: count }, () => frame()));

// MP4
const box = (type, ...data) => {
  const body = join(...data);
  return join(be(8 + body.length), type, body);
};
const zeroBox = (type, ...data) => join(be(0), type, ...data);
const wideBox = (type, data = "", size) => {
  const body = join(data);
  const long = Buffer.alloc(8);
  long.writeBigUInt64BE(size ?? BigInt(16 + body.length));
  return join(be(1), type, long, body);
};
const hdlr = (kind, of = box) => of("hdlr", join(Buffer.alloc(8), kind));
const track = (kind) => box("trak", box("mdia", hdlr(kind)));
const ftyp = box("ftyp", "isom\0\0\0\0");
const m4a = (tracks) => join(ftyp, box("mdat"), box("moov", tracks));

// WebM
const element = (id, data, size) => {
  const body = join(data);
  return join(id, size ?? [0x40 | (body.length >> 8), body.length & 255], body);
};
const ebml = (doc = "webm") => element([0x1a, 0x45, 0xdf, 0xa3], element([0x42, 0x82], doc));
const trackType = (...value) => element([0x83], value);
const entry = (...fields) => element([0xae], join(...fields));
const tracks = (...entries) => element([0x16, 0x54, 0xae, 0x6b], join(...entries));
const segment = (content, size) => element([0x18, 0x53, 0x80, 0x67], content, size);
const info = element([0x15, 0x49, 0xa9, 0x66], "V_VP8 video");
const audioTracks = tracks(entry(element([0x86], "A_OPUS"), trackType(2)));
const webm = (content, size) => join(ebml(), segment(content, size));

// Ogg
const page = (flags, ...segments) =>
  join("OggS", [0, flags], Buffer.alloc(20), [segments.length], segments.map((it) => it.length), ...segments);
const ogg = (packet, next = page(0, text("tags"))) => join(page(2, text(packet)), next);

const files = [
  // wav
  ["wav", "plain", wav([chunk("fmt ", fmt(32000)), chunk("data", sound)])],
  ["wav", "unknown riff length", wav([chunk("fmt ", fmt(32000)), chunk("data", sound)], 0xffffffff)],
  ["wav", "riff past the end", wav([chunk("fmt ", fmt(32000)), chunk("data", sound)], 5000)],
  ["wav", "no larger than its header", wav([chunk("data", Buffer.alloc(24))])],
  ["wav", "data length unknown", wav([chunk("fmt ", fmt(8000)), chunk("data", sound, 0)])],
  ["wav", "data length past the end", wav([chunk("fmt ", fmt(8000)), chunk("data", sound, 9999)])],
  ["wav", "odd chunk before", wav([chunk("fmt ", fmt(8000)), chunk("JUNK", Buffer.alloc(7)), chunk("data", sound)])],
  ["wav", "no fmt", wav([chunk("data", sound)])],
  ["wav", "no byte rate", wav([chunk("fmt ", fmt(0)), chunk("data", sound)])],
  ["wav", "no data", wav([chunk("fmt ", fmt(8000)), chunk("JUNK", sound)])],
  ["wav", "webp", join("RIFF", le(38), "WEBP", Buffer.alloc(34))],
  // mp3
  ["mp3", "frames", frames(3)],
  ["mp3", "one long header", frame(0xfffb9000, 417)],
  ["mp3", "behind a tag", join(tag(100), frames(3))],
  ["mp3", "behind a tag with a footer", join(tag(20, { version: 4, flags: 0x10 }), frames(3))],
  ["mp3", "behind a tag larger than a read", join(tag(70000), frames(3))],
  ["mp3", "a tag past the end", join(id3(5000), Buffer.alloc(100))],
  ["mp3", "two tags", join(tag(10), tag(10), frames(2))],
  ["mp3", "garbage before the frame", join(Buffer.alloc(10), frames(2))],
  ["mp3", "a frame cut off", frame().subarray(0, 200)],
  ["mp3", "not audio", Buffer.alloc(500, 7)],
  // m4a
  ["m4a", "audio", m4a(track("soun"))],
  ["m4a", "audio and video", m4a(join(track("soun"), track("vide")))],
  ["m4a", "audio and chapters", m4a(join(track("soun"), track("text")))],
  ["m4a", "video only", m4a(track("vide"))],
  ["m4a", "no track", m4a("")],
  ["m4a", "moov first", join(ftyp, box("moov", track("soun")), box("mdat", "abc"))],
  ["m4a", "a long way to moov", join(ftyp, box("mdat", Buffer.alloc(9000)), box("moov", track("soun")))],
  ["m4a", "wide boxes", join(ftyp, wideBox("mdat"), wideBox("moov", wideBox("trak", wideBox("mdia", hdlr("soun", wideBox)))))],
  ["m4a", "wide size too large", join(ftyp, wideBox("mdat", "", 0x100000010n), box("moov", track("soun")))],
  ["m4a", "cut off", join(ftyp, wideBox("mdat").subarray(0, 12))],
  ["m4a", "moov to the end", join(ftyp, box("mdat", "abc"), zeroBox("moov", track("soun")))],
  ["m4a", "trak to the end", join(ftyp, zeroBox("moov", zeroBox("trak", track("soun"))))],
  ["m4a", "mdat to the end", join(ftyp, zeroBox("mdat", "abc"), box("moov", track("soun")))],
  ["m4a", "two moov", join(ftyp, box("moov", track("soun")), box("moov", track("soun")))],
  ["m4a", "no ftyp", join(box("mdat", "abc"), box("moov", track("soun")))],
  ["m4a", "short handler", join(ftyp, box("moov", box("hdlr", "abc")))],
  ["m4a", "too many boxes", join(ftyp, ...Array.from({ length: 60 }, () => box("free")), box("moov", track("soun")))],
  // webm
  ["webm", "audio", webm(join(info, audioTracks))],
  ["webm", "unknown segment size", webm(join(info, audioTracks), [0xff])],
  ["webm", "unknown size in eight bytes", webm(audioTracks, [0x01, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff])],
  ["webm", "video", webm(tracks(entry(trackType(1))))],
  ["webm", "audio then video", webm(tracks(entry(trackType(2)), entry(trackType(1))))],
  ["webm", "no track type", webm(tracks(entry()))],
  ["webm", "wide track type", webm(tracks(entry(trackType(0, 0, 0, 2))))],
  ["webm", "too wide a track type", webm(tracks(entry(trackType(0, 0, 0, 0, 2))))],
  ["webm", "no tracks", webm(info)],
  ["webm", "tracks cut off", webm(audioTracks).subarray(0, -2)],
  ["webm", "matroska", join(ebml("matroska"), segment(audioTracks))],
  ["webm", "no segment", ebml()],
  // ogg
  ["ogg", "opus", ogg("OpusHead\x01\x02")],
  ["ogg", "vorbis", ogg("\x01vorbis\0\0")],
  ["ogg", "flac", ogg("\x7fFLAC\x01\0\0")],
  ["ogg", "speex", ogg("Speex   1.2")],
  ["ogg", "theora", ogg("\x80theora\0\0")],
  ["ogg", "a second stream", ogg("OpusHead\x01\x02", page(2, text("\x80theora")))],
  ["ogg", "one page", page(2, text("OpusHead\x01\x02"))],
  ["ogg", "a short packet", ogg("Opus")],
  ["ogg", "no segment", join("OggS", [0, 2], Buffer.alloc(30))],
  // any
  ["wav", "empty", Buffer.alloc(0)],
  ["mp3", "a few bytes", Buffer.alloc(11)],
];

const directory = fs.mkdtempSync(path.join(os.tmpdir(), "talia-audio-"));
const cases = [];
for (const [extension, name, bytes] of files) {
  const file = path.join(directory, `case.${extension}`);
  fs.writeFileSync(file, bytes);
  const answer = await Effect.runPromise(
    Effect.gen(function* () {
      const fileSystem = yield* FileSystem.FileSystem;
      const open = yield* fileSystem.open(file);
      const audio = yield* Audio.isCodexAudio(open, `.${extension}`, bytes.length);
      const decoded = yield* Audio.codexDecodedAudioBytes(open, `.${extension}`, bytes.length);
      return { audio, decoded };
    }).pipe(Effect.scoped, Effect.provide(NodeFileSystem.layer)),
  );
  cases.push({ extension, name, parts: parts(bytes), ...answer });
}
fs.rmSync(directory, { recursive: true });
fs.writeFileSync(path.join(crate, "tests/fixtures/audio.json"), `${JSON.stringify(cases)}\n`);

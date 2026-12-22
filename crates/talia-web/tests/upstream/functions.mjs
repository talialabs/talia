// Writes src/mime.json, the media types upstream gives a file name, and
// expected/functions.json, what upstream's pure helpers for attachments and
// assets answer. Both from upstream's own functions. Started by record.sh.
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const upstream = process.env.TALIA_UPSTREAM;
const requireFromServer = createRequire(join(upstream, "apps/server/package.json"));
const Mime = await import(pathToFileURL(requireFromServer.resolve("effect/http/Mime")).href);
const standard = (
  await import(pathToFileURL(join(dirname(requireFromServer.resolve("effect/http/Mime")), "internal/mimeTypes.js")).href)
).default;
const Option = await import(pathToFileURL(requireFromServer.resolve("effect/Option")).href);
const media = await import(pathToFileURL(join(upstream, "packages/shared/src/mediaPreview.ts")).href);
const preview = await import(pathToFileURL(join(upstream, "packages/shared/src/filePreview.ts")).href);
const toolOutput = await import(pathToFileURL(join(upstream, "packages/shared/src/toolOutput.ts")).href);
const htmlRender = await import(pathToFileURL(join(upstream, "packages/shared/src/htmlRender.ts")).href);

// Every extension any of the tables could know.
const candidates = new Set(Object.values(standard).flat().map((extension) => extension.replace("*", "")));
for (const file of ["mediaPreview.ts", "filePreview.ts", "video.ts", "image.ts"]) {
  const source = readFileSync(join(upstream, "packages/shared/src", file), "utf8");
  for (const [, extension] of source.matchAll(/"\.?([a-z0-9]{1,8})"/g)) candidates.add(extension);
}

const table = (lookup) =>
  Object.fromEntries(
    [...candidates]
      .sort()
      .map((extension) => [extension, lookup(extension)])
      .filter(([, type]) => type != null),
  );
const result = {
  // `Mime.getType`, then `mediaMimeTypeFromExtension`: static files.
  standard: table((extension) => Option.getOrUndefined(Mime.getType(`a.${extension}`))),
  media: table((extension) => media.mediaMimeTypeFromExtension(`.${extension}`)),
  // `hostPreviewMimeTypeFromExtension`: assets shown inline.
  preview: table((extension) => preview.hostPreviewMimeTypeFromExtension(`.${extension}`)),
};
writeFileSync(join(here, "../../src/mime.json"), `${JSON.stringify(result)}\n`);

const store = await import(pathToFileURL(join(upstream, "apps/server/src/attachmentStore.ts")).href);
const http = await import(pathToFileURL(join(upstream, "apps/server/src/http.ts")).href);
const imageMime = await import(pathToFileURL(join(upstream, "apps/server/src/imageMime.ts")).href);
const dimensions = await import(pathToFileURL(join(upstream, "packages/shared/src/imageDimensions.ts")).href);

const each = (inputs, apply) => inputs.map((input) => ({ input, output: apply(input) ?? null }));

// Headers of images, hand-built so each branch of the reader is taken.
const u16 = (value, little) => (little ? [value & 255, value >> 8] : [value >> 8, value & 255]);
const u32 = (value) => [(value >>> 24) & 255, (value >>> 16) & 255, (value >>> 8) & 255, value & 255];
const ascii = (text) => [...Buffer.from(text, "latin1")];
const pngChunk = (type, data) => [...u32(data.length), ...ascii(type), ...data, 0, 0, 0, 0];
const png = (...chunks) => [0x89, 0x50, 0x4e, 0x47, 13, 10, 26, 10, ...pngChunk("IHDR", [...u32(640), ...u32(480), 8, 6, 0, 0, 0]), ...chunks.flat()];
const tiff = (orientation, little) => [
  ...ascii(little ? "II" : "MM"),
  ...u16(42, little),
  ...(little ? [8, 0, 0, 0] : [0, 0, 0, 8]),
  ...u16(1, little),
  ...u16(0x0112, little),
  ...u16(3, little),
  ...(little ? [1, 0, 0, 0] : [0, 0, 0, 1]),
  ...u16(orientation, little),
  0, 0,
];
const segment = (marker, data) => [0xff, marker, ...u16(data.length + 2, false), ...data];
const frame = (marker) => segment(marker, [8, ...u16(200, false), ...u16(300, false), 3, 1, 0x22, 0, 2, 0x11, 1]);
const exif = (orientation, little) => segment(0xe1, [...ascii("Exif"), 0, 0, ...tiff(orientation, little)]);
const jpeg = (...parts) => [0xff, 0xd8, ...parts.flat()];
const riff = (kind, data) => [...ascii("RIFF"), 0, 0, 0, 0, ...ascii("WEBP"), ...ascii(kind), ...data];
const vp8 = [0, 0, 0, 0, 0, 0, 0, 0x9d, 0x01, 0x2a, ...u16(321, true), ...u16(123, true)];
const images = [
  png(),
  png(pngChunk("eXIf", tiff(6, true))),
  png(pngChunk("eXIf", tiff(3, false))),
  png(pngChunk("IDAT", [1]), pngChunk("eXIf", tiff(6, true))),
  [...ascii("GIF89a"), ...u16(10, true), ...u16(20, true)],
  [...ascii("GIF89a"), 0, 0, 0, 0],
  riff("VP8 ", vp8),
  riff("VP8L", [0, 0, 0, 0, 0x2f, 0x63, 0x40, 0x0c, 0x00]),
  riff("VP8X", [0, 0, 0, 0, 0, 0, 0, 0, 99, 0, 0, 199, 0, 0]),
  riff("ICCP", [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
  jpeg(segment(0xe0, ascii("JFIF")), frame(0xc0)),
  jpeg(exif(6, true), frame(0xc2)),
  jpeg(exif(8, false), frame(0xc0)),
  jpeg(frame(0xc0), exif(5, true)),
  jpeg(exif(1, true), [0xff, 0xff, 0xd0], frame(0xc0)),
  jpeg(segment(0xc4, [0, 0, 0, 0, 0, 0, 0, 0]), [0xff, 0xda, 0, 2, 0, 0, 0, 0, 0, 0]),
  jpeg([0, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
  ascii("plain text, not an image at all"),
  [],
];

const names = ["shot.png", "a.PNG", "x.tar.gz", "noext", ".env", "x.part", "x.abcdefghijk", "x.é", "dir/x.Md", "x."];
const ids = [
  "pending-00000000-0000-4000-8000-000000000001",
  "pending-00000000-0000-4000-8000-000000000001-txt",
  "Thread_1-00000000-0000-4000-8000-000000000001",
  "a-b-00000000-0000-4000-8000-000000000001-bin",
  "pending-00000000-0000-4000-8000-000000000001.png",
  "../pending-00000000-0000-4000-8000-000000000001",
  "pending/00000000-0000-4000-8000-000000000001",
  "-00000000-0000-4000-8000-000000000001",
  "pending-nothex",
  "",
];
const threads = ["Thread: One/2", "pending", "  PENDING  ", "a__b--c", "---", "", "ü-x", "x".repeat(200), `${"y".repeat(79)}-z`];
const functions = {
  fileExtension: each(names, store.attachmentFileExtension),
  threadSegment: each(threads, store.toSafeThreadAttachmentSegment),
  idThreadSegment: each(ids, store.parseThreadSegmentFromAttachmentId),
  idExtension: each(ids, store.parseAttachmentFileExtension),
  idUuid: each(ids, store.parseAttachmentUuid),
  contentDisposition: each(
    [null, "a.txt", 'q"uo\te.txt', "né.txt", "100%41.txt", "100%.txt", "new\nline\u0000.txt", "'()*.txt", "\ud800.txt", "😀.png"],
    (name) => http.downloadContentDisposition(name ?? undefined),
  ),
  imageExtension: each(
    [
      { mimeType: "image/png" },
      { mimeType: "IMAGE/JPEG" },
      { mimeType: "image/svg+xml" },
      { mimeType: "image/x-icon", fileName: "a.ico" },
      { mimeType: "image/apng" },
      { mimeType: "image/unknown", fileName: "a.WEBP " },
      { mimeType: "image/unknown", fileName: "a.exe" },
      { mimeType: "constructor", fileName: "a" },
    ],
    imageMime.inferImageExtension,
  ),
  dataUrl: each(
    [
      "data:image/png;base64,aGVsbG8=",
      "  DATA:Image/PNG;name=x;BASE64,aGVs bG8=\n",
      "data:image/png;base64,",
      "data:image/png,aGVsbG8=",
      "data:;base64,aGVsbG8=",
      "data:a=b;base64,aGVsbG8=",
      "data:image/png;base64,aGV=bG8=",
      "data:image/png;base64,aGVsbG8",
      "data:image/png;base64,aGVsbA==",
      "data:image/png;base64,a===",
      "data:image/png;base64,aGVs!G8=",
      "image/png;base64,aGVsbG8=",
    ],
    imageMime.parseBase64DataUrl,
  ),
  imageDimensions: images.map((bytes) => ({
    input: Buffer.from(bytes).toString("base64"),
    output: dimensions.readImageDimensions(Uint8Array.from(bytes)),
  })),
  toolOutputImages: each(
    [
      null,
      "a string",
      { type: "image", mimeType: "image/png", data: "aGk=" },
      { type: "image", mimeType: "IMAGE/JPEG", data: "aGk=" },
      { type: "image", mimeType: "image/svg+xml", data: "aGk=" },
      { type: "image", source: { type: "base64", media_type: "image/gif", data: "aGk=" } },
      { type: "image", source: { type: "url", url: "x" }, mimeType: "image/png" },
      { type: "image", source: null, mimeType: "image/webp", data: 3 },
      { type: "text", text: "no" },
      [{ type: "text" }, { type: "image", mimeType: "image/png" }, { type: "image", mimeType: "image/png", data: "eA==" }],
      { content: [{ type: "image", mimeType: "image/png", data: "eQ==" }] },
      { content: "x", type: "image", mimeType: "image/png", data: "eg==" },
      Array.from({ length: 10 }, (_, i) => ({ type: "image", mimeType: "image/png", data: String(i) })),
    ],
    toolOutput.toolOutputImages,
  ),
  pageScripts: each(["scroll", "escape"], (name) =>
    name === "scroll" ? htmlRender.FILE_PREVIEW_SCROLL_SCRIPT : htmlRender.HTML_RENDER_ESCAPE_SCRIPT,
  ),
};
mkdirSync(join(here, "expected"), { recursive: true });
writeFileSync(join(here, "expected/functions.json"), `${JSON.stringify(functions, null, 1)}\n`);

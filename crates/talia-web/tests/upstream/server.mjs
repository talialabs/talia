// Records upstream's real server: the environment descriptor over HTTP, an
// upload through its signed URL, the asset URLs that serve it again and the
// inline attachment RPC. Started by record.sh.
//
// expected/server.json is a list of steps that tests/it replays against
// talia-web in order. A later step names an earlier answer as
// {"$ref": "<step>.<path>"}.
import { createHash } from "node:crypto";
import { mkdirSync, writeFileSync } from "node:fs";
import * as NodeHttp from "node:http";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { withUpstream } from "./upstream.mjs";

const here = dirname(fileURLToPath(import.meta.url));

const send = (port, { method = "GET", path, headers = {}, body, chunked = false }) =>
  new Promise((resolve, reject) => {
    const out = NodeHttp.request(
      { host: "127.0.0.1", port, method, path, headers, agent: false },
      (response) => {
        const chunks = [];
        response.on("data", (chunk) => chunks.push(chunk));
        response.on("end", () => {
          const kept = { ...response.headers };
          for (const name of ["date", "connection", "keep-alive", "transfer-encoding"]) delete kept[name];
          const data = Buffer.concat(chunks);
          // Compressed bytes and their length depend on the compressor's build.
          if (kept["content-encoding"]) delete kept["content-length"];
          const textual = !kept["content-encoding"] && data.length <= 400;
          resolve({
            status: response.statusCode,
            headers: Object.fromEntries(Object.entries(kept).sort()),
            ...(textual ? { body: data.toString("latin1") } : {}),
          });
        });
      },
    );
    out.on("error", reject);
    if (body !== undefined && chunked) out.write(body);
    out.end(body !== undefined && !chunked ? body : undefined);
  });

const PNG = Buffer.from(
  "iVBORw0KGgoAAAANSUhEUgAAAAIAAAADCAYAAAC56t6BAAAADklEQVR4nGNgGAWjAAUAAAMkAAE1XnK0AAAAAElFTkSuQmCC",
  "base64",
);
const TEXT = Buffer.from("some notes\nin a file\n".repeat(3));
const HTML = Buffer.from("<!doctype html><title>page</title><p>uploaded</p>\n");

await withUpstream(async ({ port, cookie, connect, scrub }) => {
  const steps = [];
  const saved = {};
  const lookup = (value) => {
    if (Array.isArray(value)) return value.map(lookup);
    if (value === null || typeof value !== "object") return value;
    if (typeof value.$ref === "string") {
      const [step, ...path] = value.$ref.split(".");
      const found = path.reduce((from, key) => from[key], saved[step]);
      return `${value.prefix ?? ""}${found}${value.suffix ?? ""}`;
    }
    return Object.fromEntries(Object.entries(value).map(([key, inner]) => [key, lookup(inner)]));
  };
  const client = await connect();

  const http = async (name, request) => {
    const { body, path, headers = {}, ...rest } = request;
    const response = await send(port, {
      ...rest,
      headers: lookup(headers),
      path: typeof path === "string" ? path : lookup(path),
      ...(body === undefined ? {} : { body: Buffer.from(body, "base64") }),
    });
    saved[name] = response;
    steps.push({ step: name, http: request, response });
  };
  const rpc = async (name, method, payload) => {
    const exit = await client.call(method, lookup(payload));
    saved[name] = exit;
    steps.push({ step: name, rpc: method, payload, exit });
    return exit;
  };

  // The descriptor, as the web app and a browser of another origin ask for it.
  const descriptor = "/.well-known/t3/environment";
  await http("descriptor", { path: descriptor });
  await http("descriptor-compressed", { path: descriptor, headers: { "accept-encoding": "gzip, br, zstd" } });
  await http("descriptor-origin", { path: descriptor, headers: { origin: "https://elsewhere.example" } });
  await http("descriptor-preflight", {
    method: "OPTIONS",
    path: descriptor,
    headers: { origin: "https://elsewhere.example", "access-control-request-method": "GET" },
  });
  await http("descriptor-head", { method: "HEAD", path: descriptor });

  const url = (step) => ({ $ref: `${step}.value.relativeUrl` });
  const image = { name: "shot.png", mimeType: "image/png", sizeBytes: PNG.length };
  await rpc("image-url", "attachments.createUploadUrl", image);
  const png = PNG.toString("base64");
  await http("upload-wrong-length", {
    method: "POST",
    path: url("image-url"),
    body: PNG.subarray(1).toString("base64"),
    headers: { "content-length": String(PNG.length - 1) },
  });
  await http("upload-short-chunked", {
    method: "POST",
    path: url("image-url"),
    body: PNG.subarray(1).toString("base64"),
    chunked: true,
    headers: { "transfer-encoding": "chunked" },
  });
  await http("upload", { method: "POST", path: url("image-url"), body: png });
  await http("upload-again", { method: "POST", path: url("image-url"), body: png });
  await http("upload-different", {
    method: "POST",
    path: url("image-url"),
    body: Buffer.from(PNG).reverse().toString("base64"),
  });
  await http("upload-tampered", {
    method: "POST",
    path: { $ref: "image-url.value.relativeUrl", suffix: "x" },
    body: png,
  });
  await http("upload-three-parts", {
    method: "POST",
    path: { $ref: "image-url.value.relativeUrl", suffix: ".x" },
    body: png,
  });
  await http("upload-no-token", { method: "POST", path: "/api/attachments/upload/", body: png });
  await http("upload-get", { path: url("image-url") });
  await http("upload-preflight", {
    method: "OPTIONS",
    path: "/api/attachments/upload/anything",
    headers: { origin: "https://elsewhere.example", "access-control-request-method": "POST" },
  });

  const file = { type: "file", name: "Notes.TXT", mimeType: "text/plain", sizeBytes: TEXT.length };
  await rpc("file-url", "attachments.createUploadUrl", file);
  await http("file-upload", { method: "POST", path: url("file-url"), body: TEXT.toString("base64") });
  const page = { type: "file", name: "page.html", mimeType: "text/html", sizeBytes: HTML.length };
  await rpc("html-url", "attachments.createUploadUrl", page);
  await http("html-upload", { method: "POST", path: url("html-url"), body: HTML.toString("base64") });
  const svg = { type: "file", name: "drawing", mimeType: "image/svg+xml", sizeBytes: 4 };
  await rpc("svg-url", "attachments.createUploadUrl", svg);

  await rpc("too-small", "attachments.createUploadUrl", { ...image, sizeBytes: 0 });
  await rpc("image-too-large", "attachments.createUploadUrl", { ...image, sizeBytes: 10 * 1024 * 1024 + 1 });
  await rpc("image-type", "attachments.createUploadUrl", { ...image, mimeType: "image/bmp" });
  await rpc("large-url", "attachments.createUploadUrl", {
    ...file,
    sizeBytes: 50 * 1024 * 1024 + 1,
  });

  // Serving what was uploaded.
  const resource = (step, extra = {}) => ({
    resource: { _tag: "attachment", attachmentId: { $ref: `${step}.value.attachmentId` }, ...extra },
  });
  const asset = async (name, from, extra) => {
    await rpc(`${name}-asset`, "assets.createUrl", resource(from, extra));
    await http(`${name}-get`, { path: url(`${name}-asset`) });
  };
  await asset("image", "image-url");
  await asset("file", "file-url");
  await asset("file-inline", "file-url", { disposition: "inline", fileName: "né \"x\"%41.txt", mimeType: "text/plain" });
  await asset("html-inline", "html-url", { disposition: "inline" });
  await asset("html-download", "html-url", { fileName: "page.html", mimeType: "text/html" });
  await asset("video", "file-url", { mimeType: "video/mp4; codecs=avc1" });
  const imageUrl = url("image-asset");
  await http("image-head", { method: "HEAD", path: imageUrl });
  await http("image-range", { path: imageUrl, headers: { range: "bytes=0-7" } });
  await http("image-range-suffix", { path: imageUrl, headers: { range: "bytes=-4" } });
  await http("image-range-open", { path: imageUrl, headers: { range: "bytes=60-" } });
  await http("image-range-past", { path: imageUrl, headers: { range: "bytes=500-600" } });
  await http("image-range-bad", { path: imageUrl, headers: { range: "lines=1-2" } });
  await http("image-if-range", { path: imageUrl, headers: { range: "bytes=0-7", "if-range": "x" } });
  await http("image-unchanged", {
    path: imageUrl,
    headers: { "if-none-match": { $ref: "image-get.headers.etag" } },
  });
  await http("image-other-name", { path: { $ref: "image-asset.value.relativeUrl", suffix: "x" } });
  await http("asset-tampered", { path: "/api/assets/nope.nope/name" });
  await http("asset-no-name", { path: "/api/assets/nope" });
  await rpc("unknown-asset", "assets.createUrl", {
    resource: { _tag: "attachment", attachmentId: "pending-00000000-0000-4000-8000-000000000000" },
  });

  // A project without a favicon, in a folder every machine has. Upstream answers
  // only for a project's own folder, so it gets one first.
  await client.call("projects.mutate", {
    type: "project.create",
    commandId: "command-favicon",
    projectId: "project-favicon",
    title: "share",
    workspaceRoot: "/usr/share",
  });
  await rpc("favicon-asset", "assets.createUrl", { resource: { _tag: "project-favicon", cwd: "/usr/share" } });
  await http("favicon-get", { path: url("favicon-asset") });

  await rpc("delete", "attachments.delete", { attachmentId: { $ref: "image-url.value.attachmentId" } });
  await http("deleted-get", { path: imageUrl });
  await rpc("delete-again", "attachments.delete", { attachmentId: { $ref: "image-url.value.attachmentId" } });
  await rpc("delete-claimed", "attachments.delete", { attachmentId: "thread-00000000-0000-4000-8000-000000000000" });

  const dataUrl = `data:image/png;base64,${png}`;
  const persist = (attachments, threadId = "Thread: One/2") => ({ threadId, messageId: "message-1", attachments });
  const inline = { type: "image", name: "shot.png", mimeType: "image/png", sizeBytes: PNG.length, dataUrl };
  await rpc("persist", "assets.persistChatAttachments", persist([inline, { ...inline, name: "two" }]));
  await rpc("persist-pending", "assets.persistChatAttachments", persist([inline], "pending"));
  await rpc("persist-wrong-type", "assets.persistChatAttachments", persist([{ ...inline, mimeType: "image/jpeg" }]));
  await rpc("persist-wrong-size", "assets.persistChatAttachments", persist([{ ...inline, sizeBytes: 3 }]));
  await rpc("persist-none", "assets.persistChatAttachments", persist([]));

  // The browser posts its traces whether or not anything collects them.
  await http("traces", {
    method: "POST",
    path: "/api/observability/v1/traces",
    headers: { cookie, "content-type": "application/json" },
    body: Buffer.from('{"resourceSpans":[]}').toString("base64"),
  });

  // Ids derived from the content, not random: kept so a replay can compare them.
  const derived = saved.persist.value.attachments.map((attachment) => attachment.id.replaceAll("-", "_"));
  steps.push({ step: "persist-ids", ids: derived });
  const recorded = scrub(steps);
  // The session cookie and every signed token are the recording's own.
  const text = JSON.stringify(recorded, null, 1)
    .replace(/t3_session_<port>=[\w.-]+/g, "<cookie>")
    .replace(/\/api\/(attachments\/upload|assets)\/[\w-]{20,}\.[\w-]{20,}/g, "/api/$1/<token>");
  mkdirSync(join(here, "expected"), { recursive: true });
  writeFileSync(join(here, "expected/server.json"), `${text}\n`);
});

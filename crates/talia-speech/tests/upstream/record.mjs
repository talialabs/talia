// Drives upstream's server for record.sh: see there.
//
//   node record.mjs <bin.ts> <work dir> <output>
import { execFileSync, spawn } from "node:child_process";
import { writeFileSync } from "node:fs";
import { createServer as createHttp } from "node:http";
import { createServer } from "node:net";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";

const [bin, work, output] = process.argv.slice(2);
const base = join(work, "base");
const preload = new URL("./blocked-network.mjs", import.meta.url).href;

const freePort = () =>
  new Promise((resolve) => {
    const server = createServer().listen(0, "127.0.0.1", () => {
      const { port } = server.address();
      server.close(() => resolve(port));
    });
  });

/** A request as a provider got it: who asks, and what. A form is read into its fields. */
async function received(request, body) {
  const type = request.headers["content-type"] ?? "";
  const got = { method: request.method, url: request.url };
  for (const name of ["authorization", "xi-api-key"])
    if (request.headers[name]) got[name] = request.headers[name];
  if (type.startsWith("multipart/form-data")) {
    const form = await new Response(body, { headers: { "content-type": type } }).formData();
    got.form = [];
    for (const [name, value] of form.entries()) {
      if (typeof value === "string") got.form.push([name, value]);
      else {
        const bytes = Buffer.from(await value.arrayBuffer()).toString("base64");
        got.form.push([name, { filename: value.name, type: value.type, base64: bytes }]);
      }
    }
  } else if (body.length) got.json = JSON.parse(body);
  return got;
}

// The providers, in one: a catalog for each public list, a refusal otherwise.
// `fake` holds a step's own answers, by path.
const seen = [];
let fake = {};
const provider = createHttp((request, response) => {
  const chunks = [];
  request.on("data", (chunk) => chunks.push(chunk));
  request.on("end", async () => {
    seen.push(await received(request, Buffer.concat(chunks)));
    const answer = fake[request.url] ?? catalogs[request.url];
    if (!answer) {
      response.writeHead(404).end();
      return;
    }
    const headers = { "content-type": answer.type ?? "application/json", ...answer.headers };
    response.writeHead(answer.status ?? 200, headers);
    if (answer.base64 !== undefined) response.end(Buffer.from(answer.base64, "base64"));
    else response.end(typeof answer.body === "string" ? answer.body : JSON.stringify(answer.body));
  });
});
const catalogs = {
  "/openrouter.ai/api/v1/models?output_modalities=transcription&zdr=true": {
    body: {
      data: [
        { id: "openai/whisper-large-v3-turbo", name: "OpenAI: Whisper Large V3 Turbo" },
        { id: "openai/gpt-4o-mini-transcribe", name: "   " },
        { id: "openrouter/auto", name: "A router, not a model" },
        { id: "google/chirp-3" },
      ],
    },
  },
  "/openrouter.ai/api/v1/models?output_modalities=speech": {
    body: {
      data: [
        { id: "qwen/qwen-audio-3.0-tts-flash", name: "Qwen TTS Flash", supported_voices: ["Cherry", "Ethan"] },
        { id: "openai/gpt-4o-mini-tts", supported_voices: null },
      ],
    },
  },
};
const providerPort = await freePort();
await new Promise((resolve) => provider.listen(providerPort, "127.0.0.1", resolve));

const port = await freePort();
const env = {
  ...process.env,
  // With it, upstream's server sets limits on systemd slices that every server
  // of the same user shares.
  XDG_RUNTIME_DIR: undefined,
  DBUS_SESSION_BUS_ADDRESS: undefined,
  TALIA_FAKE_PROVIDER_PORT: String(providerPort),
  NODE_OPTIONS: `--import ${preload}`,
};
const child = spawn(
  process.execPath,
  [bin, "serve", "--port", String(port), "--host", "127.0.0.1", "--base-dir", base],
  { cwd: join(work, "cwd"), stdio: ["ignore", "pipe", "pipe"], env },
);
let log = "";
child.stdout.on("data", (data) => (log += data));
child.stderr.on("data", (data) => (log += data));
const origin = `http://127.0.0.1:${port}`;

const ready = async () => {
  for (let attempt = 0; attempt < 600; attempt += 1) {
    if (child.exitCode !== null) break;
    const response = await fetch(`${origin}/.well-known/t3/environment`).catch(() => undefined);
    if (response?.status === 200) return response.json();
    await response?.arrayBuffer();
    await sleep(200);
  }
  throw new Error(`upstream's server did not come up:\n${log.slice(-4000)}`);
};

const issue = (...args) =>
  JSON.parse(
    execFileSync(process.execPath, [bin, "auth", "session", "issue", "--base-dir", base, "--json", ...args], {
      encoding: "utf8",
    }),
  ).token;

const DEFAULT_MODEL = "handy-computer/parakeet-unified-en-0.6b-gguf";
const OPTIONS = {
  speechLanguage: "auto",
  speechTranslateToEnglish: false,
  speechCustomWords: [],
  speechRemoveFillerWords: true,
  speechSilenceFiltering: true,
};
/** `encodeSpeechPcmRequest`: the options' length and flags, then both. */
const upload = (options, audio, flag = 0) => {
  const metadata = Buffer.from(typeof options === "string" ? options : JSON.stringify(options));
  const head = Buffer.alloc(4);
  head.writeUInt32LE((metadata.byteLength + flag) >>> 0, 0);
  return Buffer.concat([head, metadata, Buffer.from(audio)]);
};
const SILENCE = new Uint8Array(64);
const SYNTHESIS = { text: "Hello there.", model: "", voice: "", speed: 1, language: "auto" };

const json = (body) => ({ body: JSON.stringify(body), type: "application/json" });
const binary = (bytes) => ({ base64: bytes.toString("base64"), type: "application/octet-stream" });
const steps = [];
const get = (name, path, extra = {}) => steps.push({ name, method: "GET", path, ...extra });
const post = (name, path, body, extra = {}) =>
  steps.push({ name, method: "POST", path, ...(body ?? {}), ...extra });

get("status", "/api/voice/status");
get("models", "/api/voice/models");
get("models with benchmarks", "/api/voice/models?benchmarks=1");
get("models with a bad flag", "/api/voice/models?benchmarks=2");
get("keys", "/api/voice/cloud/keys");
get("keys warm", "/api/voice/cloud/keys?warm=openrouter");
get("keys warm unknown", "/api/voice/cloud/keys?warm=nobody");
get("synthesis local", "/api/voice/synthesis/local/models");
get("synthesis xai without a key", "/api/voice/synthesis/xai/models");
get("synthesis elevenlabs without a key", "/api/voice/synthesis/elevenlabs/models");
get("synthesis openrouter", "/api/voice/synthesis/openrouter/models");
get("synthesis unknown", "/api/voice/synthesis/openai/models");
get("dictation catalog", "/api/voice/cloud/openrouter/models");
post("timings unknown token", "/api/voice/synthesis/timings", json({ token: "nope", after: 0 }));
post("timings unknown token with levels", "/api/voice/synthesis/timings", json({ token: "nope", after: 2, levelsAfter: 0 }));
post("timings negative", "/api/voice/synthesis/timings", json({ token: "nope", after: -1 }));
get("audio unknown token", "/api/voice/synthesis/audio?token=nope");
get("audio without a token", "/api/voice/synthesis/audio");
post("select not installed", "/api/voice/models/select", json({ modelId: DEFAULT_MODEL }));
post("select unknown", "/api/voice/models/select", json({ modelId: "nobody/nothing" }));
post("select malformed", "/api/voice/models/select", json({ model: 1 }));
post("cancel nothing", "/api/voice/models/cancel", json({ modelId: DEFAULT_MODEL }));
post("remove nothing", "/api/voice/models/remove", json({ modelId: DEFAULT_MODEL }));
post("remove unknown", "/api/voice/models/remove", json({ modelId: "nobody/nothing" }));
post("download unknown", "/api/voice/models/download", json({ modelId: "nobody/nothing" }));
post("prepare", "/api/voice/models/prepare");
post("unload", "/api/voice/models/unload");
post("acceleration cpu", "/api/voice/acceleration", json({ acceleration: "cpu" }));
post("acceleration gpu", "/api/voice/acceleration", json({ acceleration: "gpu:x" }));
post("acceleration bad", "/api/voice/acceleration", json({ acceleration: "tpu" }));
post("acceleration auto", "/api/voice/acceleration", json({ acceleration: "auto" }));
post("unload never", "/api/voice/model-unload-timeout", json({ timeout: "never" }));
post("unload bad", "/api/voice/model-unload-timeout", json({ timeout: "soon" }));
post("unload default", "/api/voice/model-unload-timeout", json({ timeout: "min_15" }));
post("transcribe without a model", "/api/voice/transcribe", binary(upload(OPTIONS, SILENCE)));
post("transcribe garbage", "/api/voice/transcribe", binary(Buffer.from([1, 2, 3])));
post("transcribe bad options", "/api/voice/transcribe", binary(upload("{}", SILENCE)));
post("transcribe odd pcm16", "/api/voice/transcribe", binary(upload(OPTIONS, new Uint8Array(3), 0x80000000)));
post("transcribe no audio", "/api/voice/transcribe", binary(upload(OPTIONS, new Uint8Array(0))));
post("cloud transcribe without a key", "/api/voice/cloud/openai/transcribe", binary(upload(OPTIONS, SILENCE)));
post("set key with a space", "/api/voice/cloud/openai/key", json({ key: "sk bad" }));
post("set key as a url", "/api/voice/cloud/openai/key", json({ key: "https://example.test/key" }));
post("set key unknown provider", "/api/voice/cloud/nobody/key", json({ key: "sk-x" }));
post("set key", "/api/voice/cloud/openai/key", json({ key: "  sk-test-0123456789  " }));
get("keys after set", "/api/voice/cloud/keys");
post("cloud transcribe unreadable", "/api/voice/cloud/openai/transcribe", binary(Buffer.from([9, 9])));
post("remove key", "/api/voice/cloud/openai/key", json({ key: null }));
get("keys after removal", "/api/voice/cloud/keys");
post("synthesis without a key", "/api/voice/synthesis/xai/stream", json(SYNTHESIS));
post("synthesis local without a model", "/api/voice/synthesis/local/stream", json(SYNTHESIS));
post("synthesis empty text", "/api/voice/synthesis/xai/stream", json({ ...SYNTHESIS, text: "" }));
post("synthesis openrouter without a model", "/api/voice/synthesis/openrouter/stream", json(SYNTHESIS));
post("prepare local", "/api/voice/synthesis/local/prepare", json({ model: "" }));
post("prepare local unknown", "/api/voice/synthesis/local/prepare", json({ model: "nobody" }));
post("download local unknown", "/api/voice/synthesis/local/models/download", json({ modelId: "nobody" }));
post("cancel local unknown", "/api/voice/synthesis/local/models/cancel", json({ modelId: "nobody" }));
post("remove local unknown", "/api/voice/synthesis/local/models/remove", json({ modelId: "nobody" }));
post("sign in bad callback", "/api/voice/cloud/openrouter/sign-in", json({ callbackUrl: "http://example.test/api/voice/cloud/openrouter/callback" }));
post("sign in status unknown", "/api/voice/cloud/openrouter/sign-in/status", json({ state: "nope" }));
post("sign in code unknown", "/api/voice/cloud/openrouter/sign-in/code", json({ state: "nope", code: "abc" }));
get("sign in callback without a sign in", "/api/voice/cloud/openrouter/callback", { anonymous: true });
get("status without a login", "/api/voice/status", { anonymous: true });
get("status read only", "/api/voice/status", { readOnly: true });
post("acceleration read only", "/api/voice/acceleration", json({ acceleration: "cpu" }), { readOnly: true });
post("prepare, operate only", "/api/voice/models/prepare", null, { operateOnly: true });
post("prepare local, operate only", "/api/voice/synthesis/local/prepare", json({ model: "" }), { operateOnly: true });
post("unload, operate only", "/api/voice/models/unload", null, { operateOnly: true });
const CLEANUP = {
  options: { speechCustomWords: [], speechPostProcessingPrompt: { mode: "default", customInstructions: "" } },
  transcript: " \n ",
  draft: { text: "", selection: { start: 0, end: 0 } },
};
post("clean up nothing", "/api/voice/post-process", json(CLEANUP));
post("clean up without a draft", "/api/voice/post-process", json({ ...CLEANUP, draft: undefined }));
post("clean up in an unknown mode", "/api/voice/post-process", json({ ...CLEANUP, options: { ...CLEANUP.options, speechPostProcessingPrompt: { mode: "other", customInstructions: "" } } }));
post("clean up with a null cue", "/api/voice/post-process", json({ ...CLEANUP, options: { ...CLEANUP.options, speechCorrectionWord: null } }));
post("math of nothing", "/api/voice/synthesis/math", json({ formulas: [], language: "en" }));
post("math without a language", "/api/voice/synthesis/math", json({ formulas: [] }));
post("math of a formula half given", "/api/voice/synthesis/math", json({ formulas: [{ tex: "x" }], language: "en" }));
post("math read only", "/api/voice/synthesis/math", json({ formulas: [], language: "en" }), { readOnly: true });
post("clean up read only", "/api/voice/post-process", json(CLEANUP), { readOnly: true });

const { cloudSteps } = await import("./record-cloud.mjs").then((module) =>
  module.cloud({ json, binary, upload, OPTIONS, SILENCE, SYNTHESIS }),
);

const environment = await ready();
const token = issue();
const readOnly = issue("--scope", "orchestration:read");
const operateOnly = issue("--scope", "orchestration:operate");

const run = async (step) => {
  const headers = {};
  if (!step.anonymous) headers.authorization = `Bearer ${step.readOnly ? readOnly : step.operateOnly ? operateOnly : token}`;
  if (step.type) headers["content-type"] = step.type;
  const response = await fetch(`${origin}${step.path}`, {
    method: step.method,
    headers,
    body: step.base64 ? Buffer.from(step.base64, "base64") : step.body,
    redirect: "manual",
  });
  const type = response.headers.get("content-type")?.split(";")[0] ?? "";
  if (type === "audio/mpeg") {
    const bytes = Buffer.from(await response.arrayBuffer());
    const cache = response.headers.get("cache-control");
    return { status: response.status, type, cache, base64: bytes.toString("base64") };
  }
  const text = await response.text();
  let body = text;
  if (type === "application/json") body = JSON.parse(text);
  if (body && typeof body === "object" && "traceId" in body) body.traceId = "<trace>";
  return { status: response.status, type, body };
};

const recorded = { capabilities: {}, steps: [], socket: [], cloud: [] };
for (const key of ["voiceTranscription", "cloudVoiceTranscription", "voicePcm16", "voiceM4a"])
  recorded.capabilities[key] = environment.capabilities[key];
for (const step of steps) recorded.steps.push({ ...step, answer: await run(step) });

// The live dictation socket, where no model is installed.
const ticket = async () => {
  const response = await fetch(`${origin}/api/auth/websocket-ticket/media`, {
    method: "POST",
    headers: { authorization: `Bearer ${token}` },
  });
  return (await response.json()).ticket;
};
const START = { type: "start", options: OPTIONS };
for (const [name, frames] of [
  ["start without a model", [START]],
  ["finish before start", [{ type: "finish" }]],
  ["audio before start", ["audio"]],
  ["unreadable command", [{ type: "go" }]],
]) {
  const socket = new WebSocket(`ws://127.0.0.1:${port}/ws/voice?wsTicket=${await ticket()}`);
  const received = [];
  socket.addEventListener("message", (event) => received.push(JSON.parse(event.data)));
  const closed = new Promise((resolve) =>
    socket.addEventListener("close", (event) => resolve({ code: event.code, reason: event.reason })),
  );
  await new Promise((resolve, reject) => {
    socket.addEventListener("open", resolve);
    socket.addEventListener("error", () => reject(new Error("the socket did not open")));
  });
  for (const frame of frames) {
    socket.send(frame === "audio" ? new Uint8Array(8) : JSON.stringify(frame));
    await sleep(300);
  }
  recorded.socket.push({ name, frames, received, closed: await closed });
}
const refused = await fetch(`${origin}/ws/voice`, {
  headers: { upgrade: "websocket", connection: "upgrade" },
}).catch(() => undefined);
recorded.socketWithoutTicket = refused?.status;
// Speech through the providers, with keys that are none, against the fake one.
let token_ = "";
let state_ = "";
for (const step of cloudSteps) {
  const fill = (text) => text?.replaceAll("<token>", token_).replaceAll("<state>", state_);
  fake = step.fake ?? {};
  seen.length = 0;
  // A stream that fails part of the way breaks off.
  const answer = await run({ ...step, path: fill(step.path), body: fill(step.body) }).catch(
    (error) => ({ broken: `${step.name}: ${error.cause?.code ?? error.message}` }),
  );
  if (answer.body?.token) {
    token_ = answer.body.token;
    answer.body.token = "<token>";
  }
  // A sign-in's state and proof are random, and its label names this machine:
  // none of the three is kept.
  if (answer.body?.state) {
    state_ = answer.body.state;
    const url = new URL(answer.body.authorizationUrl);
    answer.random = { state: state_.length, challenge: url.searchParams.get("code_challenge").length };
    url.searchParams.set("code_challenge", "challenge");
    url.searchParams.set("state", "state");
    url.searchParams.set("key_label", "T3 Code (label)");
    answer.body = { authorizationUrl: url.toString(), state: "<state>" };
  }
  for (const one of seen)
    if (one.json?.code_verifier) one.json.code_verifier = `<verifier of ${one.json.code_verifier.length}>`;
  // Pieces of a long text are asked for two at a time, in no promised order.
  recorded.cloud.push({ ...step, answer, sent: [...seen] });
  fake = {};
}

writeFileSync(output, `${JSON.stringify(recorded, null, 2)}\n`);
child.kill("SIGTERM");
provider.close();

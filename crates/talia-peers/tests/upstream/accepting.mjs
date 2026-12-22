// Sends the requests of `requests.json` to one server and writes down its
// answers: the whole sign-in of a link, what is refused on the way, and what
// the token of a link opens.
//   accepting.mjs - <asked side> [output file]    (upstream | talia)
// `requests.json` is data so that the test in `it/accepting.rs` sends the same.
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { request as httpRequest } from "node:http";
import { tmpdir } from "node:os";
import path from "node:path";

import { killEverything } from "../../../../parity/lib/run/server.mjs";
import { start } from "./servers.mjs";

const [, asked, output] = process.argv.slice(2);
const dir = mkdtempSync(path.join(tmpdir(), "talia-accepting-"));
const script = JSON.parse(readFileSync(path.join(import.meta.dirname, "requests.json"), "utf8"));
const kept = new Map();
const filled = (text) => text.replace(/\{\{([^}]+)\}\}/g, (_, name) => kept.get(name) ?? `no ${name}`);
const hidden = (text) => {
  for (const [name, value] of [...kept].reverse()) text = text.replaceAll(value, `<${name}>`);
  return text
    .replace(/\d{4}-\d\d-\d\dT[\d:.]+Z/g, "<time>")
    .replace(/"credential":"[23456789A-HJ-NP-Z]{12}"/g, '"credential":"<code>"')
    .replace(/eyJ[\w-]+\.[\w-]{43}/g, "<token>")
    .replace(/[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}/g, "<uuid>")
    .replace(/"traceId":"[0-9a-f]{32}"/g, '"traceId":"<trace>"')
    .replace(/code=[\w-]{43}/g, "code=<grant>")
    .replace(/"expires_in":\d+/g, '"expires_in":0')
    .replaceAll(/t3_session_\d+_[0-9a-f]{12}/g, "<cookie>")
    .replaceAll(String(side.port), "<port>");
};
const ask = (origin, { method = "POST", path: route, json, form, text, headers = {} }) =>
  new Promise((resolve, reject) => {
    const body = json ? filled(JSON.stringify(json)) : form ? new URLSearchParams(Object.entries(form).map(([k, v]) => [k, filled(v)])).toString() : (text ?? "");
    const type = json ? "application/json" : form ? "application/x-www-form-urlencoded" : undefined;
    const request = httpRequest(origin + filled(route), {
      method,
      headers: {
        ...(type && { "content-type": type }),
        ...(method === "GET" ? {} : { "content-length": Buffer.byteLength(body) }),
        ...Object.fromEntries(Object.entries(headers).map(([name, value]) => [name, filled(value)])),
      },
    }, (answer) => {
      const parts = [];
      answer.on("data", (part) => parts.push(part));
      answer.on("end", () => resolve({ status: answer.statusCode, headers: answer.headers, body: Buffer.concat(parts).toString() }));
    });
    request.on("error", reject);
    request.end(method === "GET" ? undefined : body);
  });

const answers = [];
let side;
try {
  side = await start(asked, dir, "right");
  kept.set("origin", side.origin);
  kept.set("browser", side.cookie);
  for (const step of script) {
    if (step.code) {
      kept.set(step.code, (await side.post("/api/auth/pairing-token", step.of)).body.credential);
      continue;
    }
    const answer = await ask(side.origin, step);
    // A browser's session is in its cookie.
    if (step.keepCookie) kept.set(step.keepCookie, answer.headers["set-cookie"][0].split(";")[0]);
    for (const [name, pattern] of Object.entries(step.keep ?? {})) {
      const found = new RegExp(pattern).exec(answer.body);
      if (found) kept.set(name, found[1]);
    }
    // The web app's page answers a GET nobody else does; its text is not ours.
    // The page a refused sign-in shows is a part of the answer.
    const page = answer.headers["content-type"]?.startsWith("text/html") && !step.path.startsWith("/oauth/");
    answers.push({
      step: step.step,
      status: answer.status,
      type: answer.headers["content-type"],
      cache: answer.headers["cache-control"],
      ...(answer.headers.location && { location: hidden(answer.headers.location) }),
      body: page ? "<page>" : hidden(answer.body),
    });
  }
} finally {
  await side?.down().catch(() => {});
  killEverything();
  rmSync(dir, { recursive: true, force: true, maxRetries: 3 });
}
const text = `${JSON.stringify(answers, null, 1)}\n`;
if (output) writeFileSync(output, text);
else process.stdout.write(text);
process.exit(0);

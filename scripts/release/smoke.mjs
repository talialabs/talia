// Tries a finished package as a person would meet it: unpacked into an empty folder, started with a
// temporary HOME and a scripted `claude`, asked for its page, and given one message.
//
//   node scripts/release/smoke.mjs <talia-….tar.gz>
//
// Nothing of the machine's own state is used (parity/lib/run/sandbox.mjs). Needs git and Node 22 or newer.
import assert from "node:assert/strict";
import { execFile, execFileSync, spawn } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, readdirSync, realpathSync } from "node:fs";
import { createServer } from "node:net";
import { join, resolve } from "node:path";
import { promisify } from "node:util";

import { createRoot, createSandbox, removeRoot } from "../../parity/lib/run/sandbox.mjs";

const archive = resolve(process.argv[2] ?? "");
assert.ok(process.argv[2] && existsSync(archive), "usage: smoke.mjs <talia-….tar.gz>");

const freePort = () =>
  new Promise((done, fail) => {
    const server = createServer().once("error", fail);
    server.listen(0, "127.0.0.1", () => {
      const { port } = server.address();
      server.close(() => done(port));
    });
  });

const root = createRoot();
let server;
let output = "";
try {
  const sandbox = createSandbox(root, "release");
  const unpacked = join(root, "unpacked");
  mkdirSync(unpacked);
  execFileSync("tar", ["-xzf", archive, "-C", unpacked]);
  const entries = readdirSync(unpacked);
  assert.equal(entries.length, 1, `one folder in the archive, not ${entries.join(", ")}`);
  const folder = realpathSync(join(unpacked, entries[0]));
  for (const file of ["talia", "web/index.html", "VERSION", "README.md", "LICENSE", "LICENSE-upstream", "THIRD-PARTY.txt", "scripts/install"]) {
    assert.ok(existsSync(join(folder, file)), `${file} is missing`);
  }
  const talia = join(folder, "talia");
  const options = { env: sandbox.env, cwd: sandbox.project, encoding: "utf8", timeout: 120_000 };
  const run = (...args) => promisify(execFile)(talia, args, options).then((it) => it.stdout);
  const version = await run("--version");
  assert.equal(version.trim(), readFileSync(join(folder, "VERSION"), "utf8").trim());
  console.log(`version:\n${version.trim()}`);

  const port = await freePort();
  server = spawn(talia, ["serve", "--base-dir", sandbox.base, "--port", String(port)], {
    env: sandbox.env,
    cwd: sandbox.project,
    stdio: ["ignore", "pipe", "pipe"],
  });
  const ended = new Promise((done) => server.once("exit", (code, signal) => done({ code, signal })));
  await new Promise((ready, fail) => {
    const timer = setTimeout(() => fail(new Error("no pairing link within 90 s")), 90_000);
    for (const stream of [server.stdout, server.stderr]) {
      stream.setEncoding("utf8").on("data", (text) => {
        output += text;
        if (output.includes("Pairing URL:")) {
          clearTimeout(timer);
          ready();
        }
      });
    }
    void ended.then(({ code, signal }) => fail(new Error(`talia ended at once: ${code ?? signal}`)));
  });
  const origin = `http://127.0.0.1:${port}`;
  const get = async (path) => {
    const answer = await fetch(`${origin}${path}`, { signal: AbortSignal.timeout(30_000) });
    assert.equal(answer.status, 200, `GET ${path}`);
    return answer;
  };
  const page = await (await get("/")).text();
  assert.match(page, /<div id="root"/);
  const script = page.match(/src="(\/assets\/[^"]+\.js)"/);
  assert.ok(script, "the page names no script of its own");
  assert.ok((await (await get(script[1])).arrayBuffer()).byteLength > 1000);
  const environment = await (await get("/.well-known/t3/environment")).json();
  assert.ok(environment.serverVersion, "no serverVersion in the environment");
  console.log(`page and /.well-known answer; serverVersion ${environment.serverVersion}`);

  await run("project", "add", "--base-dir", sandbox.base, sandbox.project);
  const model = ["--provider", "claudeAgent", "--model", "claude-haiku-4-5"];
  const reply = await run("thread", "start", "--base-dir", sandbox.base, ...model, "--wait", sandbox.project, "say hello");
  assert.ok(reply.trim().length > 0, "the scripted agent's reply is empty");
  assert.ok(readFileSync(sandbox.claudeLog, "utf8").length > 0, "the scripted claude was never started");
  console.log(`a turn with the scripted claude ran; its reply:\n${reply.trim()}`);

  server.kill("SIGTERM");
  const stopped = await Promise.race([ended, new Promise((done) => setTimeout(done, 60_000, null).unref())]);
  assert.ok(stopped, "talia did not stop within 60 s of SIGTERM");
  console.log(`stopped: ${stopped.code ?? stopped.signal}`);
  console.log("PASS");
} catch (error) {
  // The pairing link is a way in; the server is gone after this, but a log need not hold it.
  console.log(output.replace(/((?:Pairing URL|Token):\s*)\S+/g, "$1<removed>").split("\n").slice(-60).join("\n"));
  throw error;
} finally {
  if (server && server.exitCode === null && server.signalCode === null) server.kill("SIGKILL");
  removeRoot(root);
}

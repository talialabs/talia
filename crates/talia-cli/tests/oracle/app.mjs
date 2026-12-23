// What upstream's own `t3 app` prints against a fake desktop app on its control
// socket, in a temporary home and a temporary TMPDIR of its own, and where
// upstream's function puts that socket, into tests/fixtures/app.json.
//
//   . scripts/upstream-env.sh && node crates/talia-cli/tests/oracle/app.mjs

import { spawn } from "node:child_process";
import fs from "node:fs";
import net from "node:net";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const upstream = process.env.TALIA_UPSTREAM;
const here = path.dirname(fileURLToPath(import.meta.url));
const bin = path.join(upstream, "apps/server/src/bin.ts");
const { resolveDesktopAppControlAddress } = await import(
  pathToFileURL(path.join(upstream, "packages/shared/src/desktopAppControl.ts"))
);

// Short, so that the socket stays in it; nothing of this user's is there.
const top = fs.realpathSync(fs.mkdtempSync("/tmp/ta-"));

const success = { version: 1, requestId: "$ID", ok: true, projectId: "p", threadId: "t" };
const failed = {
  version: 1,
  requestId: "$ID",
  ok: false,
  code: "project-create-failed",
  message: "The project could not be created.",
};
const line = (value) => `${JSON.stringify(value)}\n`;

// What the fake app writes back, and whether it then closes.
const REPLIES = {
  success: [line(success)],
  "more fields": [line({ ...success, more: 1 })],
  "two lines": [`${line(success)}nonsense\n`],
  "kept open": [line(success), "open"],
  "version one point zero": [line(success).replace('"version":1,', '"version":1.0,')],
  "no thread": [line({ ...success, threadId: undefined })],
  "empty project": [line({ ...success, projectId: "" })],
  "padded thread": [line({ ...success, threadId: " t " })],
  "version two": [line({ ...success, version: 2 })],
  "version a string": [line({ ...success, version: "1" })],
  "ok a string": [line({ ...success, ok: "true" })],
  "no ok": [line({ ...success, ok: undefined })],
  "a list": ["[1]\n"],
  "null": ["null\n"],
  "not JSON": ["{\n"],
  "an empty line": ["\n"],
  "another request": [line({ ...success, requestId: "other" })],
  "padded request": [line({ ...success, requestId: " $ID " })],
  "blank thread": [line({ ...success, threadId: "  " })],
  "blank request": [line({ ...success, requestId: "  " })],
  failed: [line(failed)],
  "failed for every code": [line({ ...failed, code: "request-timeout" })],
  "unknown code": [line({ ...failed, code: "nope" })],
  "empty message": [line({ ...failed, message: "" })],
  "padded message": [line({ ...failed, message: " no " })],
  "blank message": [line({ ...failed, message: "  " })],
  "success and failure": [line({ ...failed, ok: true })],
  "too large": ["x".repeat(65 * 1024)],
  "too large with its end": [line({ ...success, more: "x".repeat(65 * 1024) })],
  "nearly too large": [line({ ...success, more: "x".repeat(60 * 1024) })],
  "closed": [""],
  "closed before the end of the line": [JSON.stringify(success)],
  silent: ["", "open"],
};

// What else a run can find. `listen` names the data folders whose app listens.
const RUNS = [
  { name: "nothing there", listen: [] },
  { name: "no socket", listen: [], directory: "empty" },
  { name: "a socket nobody listens on", listen: [], directory: "stale" },
  { name: "open to others", listen: ["userdata"], directory: "open" },
  { name: "a link", listen: ["userdata"], directory: "link" },
  { name: "not a socket", listen: [], directory: "file" },
  { name: "development app", listen: ["dev"], named: false },
  { name: "both apps", listen: ["userdata", "dev"], named: false },
  { name: "a dead app and a development app", listen: ["dev"], directory: "stale", named: false },
  { name: "development app and a named folder", listen: ["dev"] },
  { name: "over ssh", listen: ["userdata"], env: { SSH_CONNECTION: "1 2 3 4" } },
  { name: "with an ssh terminal", listen: ["userdata"], env: { SSH_TTY: "/dev/pts/1" } },
  { name: "with an empty ssh variable", listen: ["userdata"], env: { SSH_TTY: "" } },
  { name: "a folder below", listen: ["userdata"], args: ["sub/../sub/./deeper/"] },
  { name: "the home", listen: ["userdata"], args: ["~"] },
  { name: "below the home", listen: ["userdata"], args: ["~/code"] },
  { name: "another folder", listen: ["userdata"], args: ["/srv/some where"] },
  { name: "an empty path", listen: ["userdata"], args: [""] },
  { name: "not ASCII", listen: ["userdata"], args: ['/tmp/ünï "quoted"'] },
];

const address = (stateDir, temp) =>
  resolveDesktopAppControlAddress({
    stateDir,
    platform: process.platform,
    tempDir: temp,
    userId: process.getuid(),
    joinPath: path.join,
  });

async function listening(at, chunks, received) {
  const server = net.createServer((socket) => {
    let buffer = "";
    socket.on("error", () => {});
    socket.on("data", (chunk) => {
      buffer += chunk;
      const newline = buffer.indexOf("\n");
      if (newline === -1) return;
      const request = JSON.parse(buffer.slice(0, newline));
      received.push(buffer.replaceAll(request.requestId, "$ID"));
      const [reply, open] = chunks;
      const said = reply.replaceAll("$ID", request.requestId);
      if (open) socket.write(said);
      else socket.end(said);
    });
  });
  await new Promise((resolve, reject) => server.once("error", reject).listen(at, resolve));
  return server;
}

const cli = (args, env, cwd) =>
  new Promise((resolve) => {
    const child = spawn(process.execPath, [bin, "app", ...args], { env, cwd });
    let stdout = "";
    let stderr = "";
    child.stdout.on("data", (chunk) => (stdout += chunk));
    child.stderr.on("data", (chunk) => (stderr += chunk));
    child.on("close", (code) => resolve({ code, stdout, stderr }));
  });

// The message and what it says of its cause, without the places in the code.
const failure = (stderr) => {
  const at = stderr.match(/ERROR \(#\d+\): \w+: /);
  if (!at) return stderr;
  return stderr
    .slice(at.index + at[0].length)
    .split("\n")
    .filter((text) => !/^\s+at /.test(text))
    .join("\n");
};

async function run(test, at) {
  const root = path.join(top, `${at}`);
  const home = path.join(root, "home");
  const temp = path.join(root, "tmp");
  const project = path.join(root, "project");
  for (const dir of [home, temp, project]) fs.mkdirSync(dir, { recursive: true });
  const named = test.named !== false;
  const base = named ? path.join(root, "base") : path.join(home, ".t3");
  const target = (name) => address(path.join(base, name), temp);
  const { directory } = target("userdata");
  if (test.listen.length > 0 || test.directory) {
    if (test.directory === "link") {
      fs.mkdirSync(`${directory}-elsewhere`, { mode: 0o700 });
      fs.symlinkSync(`${directory}-elsewhere`, directory);
    } else {
      fs.mkdirSync(directory, { mode: 0o700 });
    }
    if (test.directory === "open") fs.chmodSync(directory, 0o750);
  }
  if (test.directory === "file") fs.writeFileSync(target("userdata").address, "");
  if (test.directory === "stale") {
    const holder = spawn(process.execPath, [
      "-e",
      `require("net").createServer().listen(${JSON.stringify(target("userdata").address)}, () => console.log("up"))`,
    ]);
    await new Promise((resolve) => holder.stdout.once("data", resolve));
    holder.kill("SIGKILL");
    await new Promise((resolve) => holder.once("close", resolve));
  }
  const received = [];
  const servers = [];
  const chunks = test.reply ?? [line(success)];
  for (const name of test.listen) {
    const seen = [];
    received.push({ name, seen });
    servers.push(await listening(target(name).address, chunks, seen));
  }
  const args = [...(test.args ?? []), ...(named ? ["--base-dir", base] : [])];
  const ran = await cli(args, { HOME: home, TMPDIR: temp, PATH: "/nowhere", ...test.env }, project);
  for (const server of servers) server.close();
  const normalize = (text) =>
    text.replaceAll(root, "<TOP>").replace(/[0-9a-f]{8}-[0-9a-f-]{27}/g, "<uuid>");
  return {
    ...test,
    code: ran.code,
    stdout: normalize(ran.stdout),
    stderr: normalize(failure(ran.stderr)),
    received: received.flatMap(({ name, seen }) =>
      seen.map((request) => ({ name, request: normalize(request) })),
    ),
  };
}

const addresses = () => {
  const cases = [];
  const states = ["/home/u/.t3/userdata", "/home/u/.t3/dev", "/srv/ünïcode 🙂/userdata"];
  // Around the longest path a socket takes, on each system.
  const temps = ["/tmp", "/var/tmp/", "relative", "//twice//", "/x".repeat(40)];
  for (let length = 55; length <= 70; length += 1) temps.push(`/${"t".repeat(length - 1)}`);
  for (const platform of ["linux", "darwin"]) {
    for (const stateDir of states) {
      for (const tempDir of temps) {
        const userId = 1000;
        const found = resolveDesktopAppControlAddress({
          stateDir,
          platform,
          tempDir,
          userId,
          joinPath: path.posix.join,
        });
        cases.push({ platform, stateDir, tempDir, userId, ...found });
      }
    }
  }
  return cases;
};

try {
  const runs = [
    ...Object.entries(REPLIES).map(([name, reply]) => ({ name, reply, listen: ["userdata"] })),
    ...RUNS,
  ];
  const saved = [];
  for (const [at, test] of runs.entries()) {
    saved.push(await run(test, at));
    process.stderr.write(`${saved.at(-1).code} ${test.name}\n`);
  }
  const fixtures = path.join(here, "../fixtures/app.json");
  // The long replies are written as what makes them.
  const short = (key, value) =>
    typeof value === "string" && value.length > 2048
      ? value.replace(/x{100,}/g, (run) => `$x${run.length}$`)
      : value;
  const all = { addresses: addresses(), runs: saved };
  fs.writeFileSync(fixtures, `${JSON.stringify(all, short, 1)}\n`);
} finally {
  fs.rmSync(top, { recursive: true, force: true });
}

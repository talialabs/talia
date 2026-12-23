// Records what upstream's own commands print, against a running talia and, for
// `project`, also on a data folder that no server runs on, into the
// files the tests `it::commands` compare talia's own commands with. Run from the repository after building:
//
//   . scripts/upstream-env.sh
//   node crates/talia-server/tests/commands/record.mjs target/debug/talia target/debug/fake-claude
import { spawn, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { DatabaseSync } from "node:sqlite";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const [talia, fakeClaude] = process.argv.slice(2).map((file) => path.resolve(file));
const upstream = process.env.TALIA_UPSTREAM;
if (!talia || !fakeClaude || !upstream) throw new Error("usage: see the top of this file");

// Records one list of commands. With `serve`, a talia serves the data they are
// run on; without, upstream's command works on the data itself. With `peer`, a
// second talia runs too, for this environment to link.
async function record(
  steps,
  into,
  serve,
  { usage = false, settings = {}, workflow = false, peer = false } = {},
) {
  const top = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "talia-commands-")));
  const home = path.join(top, "home");
  const base = path.join(top, "base");
  const project = path.join(top, "project");
  folders(project);
  // A trace file as a server leaves it, for a group that has no server.
  if (!serve) traces(path.join(base, "userdata", "logs"));
  const bin = path.join(top, "bin");
  for (const dir of [home, bin, path.join(base, "userdata")]) {
    fs.mkdirSync(dir, { recursive: true });
  }
  if (workflow) {
    fs.mkdirSync(path.join(base, "workflows"), { recursive: true });
    fs.copyFileSync(path.join(here, "workflow.ts"), path.join(base, "workflows", "idle.ts"));
  }
  if (usage) madeUpUsage(home, path.join(base, "userdata"));
  // This machine's browser: nothing opens.
  for (const name of ["xdg-open", "open"]) {
    fs.writeFileSync(path.join(bin, name), "#!/bin/sh\n", { mode: 0o755 });
  }
  fs.writeFileSync(
    path.join(base, "userdata", "settings.json"),
    JSON.stringify({
      providerInstances: {
        claudeAgent: {
          driver: "claudeAgent",
          enabled: true,
          config: { binaryPath: fakeClaude },
          ...(usage ? { usageAccess: "allowed" } : {}),
        },
      },
      textGenerationModelSelection: { instanceId: "claudeAgent", model: "claude-haiku-4-5" },
      ...settings,
      // What a link calls this environment.
      ...(peer ? { environmentName: "Home box" } : {}),
    }),
  );

  // Nothing of this shell: it may belong to an agent of a live server.
  const env = {
    HOME: home,
    PATH: `${bin}:${path.join(here, "..", "no-agents")}:${process.env.PATH}`,
    TALIA_MODEL_MANIFEST_URL: "",
    TALIA_AGENT_SCOPES: "",
  };

  const normalize = (text) =>
    text
      .replaceAll(top, "<TOP>")
      .replace(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g, "<uuid>")
      .replace(/\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z/g, "<time>")
      .replace(/trace [0-9a-f]{32}/g, "trace <id>")
      // A workflow run's id.
      .replace(/\b[0-9a-f]{32}\b/g, "<run>")
      // What the machine and the moment of a run give a usage report or `doctor`.
      .replace(/"(hostId|volumeId|revision)":"[^"]*"/g, '"$1":"<$1>"')
      .replace(/"scanDurationMs":\d+/g, '"scanDurationMs":0')
      .replace(/\d+(\.\d+)? (KiB|MiB|GiB)/g, "<size>")
      .replace(/^.+ \(the machine name\)$/gm, "<machine> (the machine name)")
      // Only the address of the run differs.
      .replace(/127\.0\.0\.1:\d+/g, "<address>");

  const server = serve ? await start(env, base, project) : undefined;
  const other = peer ? await linkable(env, top) : undefined;
  try {
    // The definitions are read beside the start.
    if (workflow) {
      const bin = path.join(upstream, "apps/server/src/bin.ts");
      const cli = (...args) =>
        spawnSync(process.execPath, [bin, "workflow", ...args, "--base-dir", base], {
          env,
          encoding: "utf8",
          timeout: 60_000,
        });
      let tries = 600;
      let set;
      while ((set = cli("store", "set", "ready", "1")).status !== 0) {
        if (--tries === 0) throw new Error(`the workflow was not read: ${set.stderr}`);
        await new Promise((resolve) => setTimeout(resolve, 50));
      }
      cli("store", "delete", "ready");
    }
    const saved = {};
    const results = [];
    const fill = (arg) => arg.replace(/\$(\w+)/g, (whole, name) => saved[name] ?? whole);
    for (const step of steps) {
      // The other environment: a code from it, or the end of it.
      if (step.pair) {
        const printed = other.pair();
        saved.peer = printed.match(/^Pairing with .* \((\S+)\)\.$/m)[1];
        saved[step.pair] = printed.match(/^Token: (\S+)/m)[1];
        continue;
      }
      if (step.stopPeer) {
        await other.stop();
        continue;
      }
      // A change no command makes. Without a server, nothing can make it.
      if (step.prepare) {
        prepare(step.prepare, path.join(base, "userdata"));
        continue;
      }
      if (step.mutate) {
        if (server) await server.mutate({ ...step.mutate, projectId: fill(step.mutate.projectId) });
        continue;
      }
      if (step.write ?? step.read ?? step.list) {
        const named = step.write ?? step.read ?? step.list;
        const file = named.startsWith("base:")
          ? path.join(base, named.slice(5))
          : path.join(project, named);
        if (step.write) {
          fs.mkdirSync(path.dirname(file), { recursive: true });
          fs.writeFileSync(file, step.text);
        } else {
          const found = step.read
            ? fs.readFileSync(file, "utf8")
            : fs.readdirSync(file).sort().join("\n");
          results.push({ found: named, is: normalize(found) });
        }
        continue;
      }
      const args = step.args.map(fill);
      const ran = spawnSync(
        process.execPath,
        [path.join(upstream, "apps/server/src/bin.ts"), ...args, "--base-dir", base],
        { env, cwd: project, input: fill(step.stdin ?? ""), encoding: "utf8", timeout: 60_000 },
      );
      for (const [name, from] of Object.entries(step.save ?? {})) {
        saved[name] =
          from === "stderr-thread"
            ? ran.stderr.match(/^Thread (\S+)/m)?.[1]
            : from === "added"
              ? ran.stdout.match(/^Added project (\S+)/m)?.[1]
              : from === "linked"
                ? ran.stdout.match(/\(([0-9a-f-]{36})\)/)?.[1]
                : from.split(".").reduce((value, key) => value?.[key], JSON.parse(ran.stdout));
        if (!saved[name]) {
          throw new Error(`${args.join(" ")}: no ${from}\n${ran.stdout}${ran.stderr}`);
        }
      }
      results.push({
        args: step.args,
        code: ran.status,
        // A run that has just started may or may not have got to its step.
        stdout: step.unsettled
          ? ""
          : normalize(said(ran.stdout))
              .replace(
                "Pauses the background service, if installed, while it runs",
                "Needs the server to be stopped",
              )
              .replace("T3 Code is using default settings", "talia is using default settings")
              // talia also says what only the old database has.
              .replace(
                "so you can no longer roll back.",
                "so you can no longer roll back. Old tool activity, plans and diffs exist only in " +
                  "this file and are lost.",
              ),
        // talia does not call itself by upstream's name.
        stderr: normalize(failure(ran.stderr))
          .replaceAll("T3 Code", "talia")
          .replaceAll("t3 ", "talia ")
          // talia has no T3 Connect to turn on.
          .replace(" Turn on T3 Connect for hosted agents.", ""),
      });
      process.stderr.write(`${ran.status} ${args.join(" ")}\n`);
    }
    fs.writeFileSync(path.join(here, into), `${JSON.stringify(results, null, 1)}\n`);
  } finally {
    await other?.stop();
    await server?.stop();
    fs.rmSync(top, { recursive: true, force: true });
  }
}

// A second talia, on data of its own, that pairs.
async function linkable(env, top) {
  const base = path.join(top, "peer");
  const project = path.join(top, "peer-project");
  fs.mkdirSync(path.join(base, "userdata"), { recursive: true });
  fs.mkdirSync(project);
  const settings = { environmentName: "Peer box" };
  fs.writeFileSync(path.join(base, "userdata", "settings.json"), JSON.stringify(settings));
  const server = await start(env, base, project);
  let stopped;
  return {
    stop: () => (stopped ??= server.stop()),
    pair: () => {
      const ran = spawnSync(talia, ["pair", "--base-dir", base], { env, encoding: "utf8" });
      if (ran.status !== 0) throw new Error(`pair: ${ran.stderr}`);
      return ran.stdout;
    },
  };
}

// Upstream logs beside what it says, and prints an error with where it was
// thrown. talia prints what was said and the error's message.
function said(stdout) {
  // The help above an error names upstream's program and its global flags.
  if (stdout.startsWith("DESCRIPTION\n")) return "<help>\n";
  if (!/^\[[\d:.]+\] (INFO|WARN|DEBUG) /m.test(stdout)) return stdout;
  // Without them: a header line, and the object it may open.
  const kept = [];
  let open = false;
  for (const line of stdout.split("\n")) {
    if (open) open = line !== "}";
    else if (/^\[[\d:.]+\] (INFO|WARN|DEBUG) /.test(line)) open = line.endsWith("{");
    else kept.push(line);
  }
  return kept.join("\n");
}

function failure(stderr) {
  const thrown = stderr.match(/ERROR \(#\d+\): \w+: ([^]*?)\n    at /);
  return thrown ? `${thrown[1]}\n` : stderr;
}

function traces(logs) {
  fs.mkdirSync(logs, { recursive: true });
  fs.copyFileSync(path.join(here, "trace.ndjson"), path.join(logs, "server.trace.ndjson"));
  fs.copyFileSync(path.join(here, "trace.ndjson.1"), path.join(logs, "server.trace.ndjson.1"));
}

// One answer of Claude's in a transcript, and a price list saved just now, so
// that no list is fetched.
function madeUpUsage(home, state) {
  const folder = path.join(home, ".claude", "projects", "-work");
  fs.mkdirSync(folder, { recursive: true });
  const answer = (id, input, output, cacheRead, cacheWrite) =>
    JSON.stringify({
      type: "assistant",
      timestamp: "2026-02-02T10:00:00.000Z",
      requestId: `request-${id}`,
      sessionId: "session",
      cwd: "/work",
      message: {
        id: `message-${id}`,
        model: "claude-haiku-4-5",
        usage: {
          input_tokens: input,
          output_tokens: output,
          cache_read_input_tokens: cacheRead,
          cache_creation_input_tokens: cacheWrite,
        },
      },
    });
  fs.writeFileSync(
    path.join(folder, "session.jsonl"),
    `${answer(1, 100, 50, 1000, 10)}\n${answer(2, 7, 3, 333, 0)}\n`,
  );
  fs.writeFileSync(
    path.join(state, "usage-model-rates.json"),
    JSON.stringify({
      fetchedAtMs: Date.now(),
      document: {
        "claude-haiku-4-5": {
          litellm_provider: "anthropic",
          input_cost_per_token: 1e-6,
          output_cost_per_token: 5e-6,
          cache_read_input_token_cost: 1e-7,
          cache_creation_input_token_cost: 1.25e-6,
        },
      },
    }),
  );
}

// What `doctor` finds: a database from before 0.1.0 beside one that does not
// shrink, and settings no server takes.
function prepare(what, state) {
  if (what === "bad-settings") {
    fs.writeFileSync(path.join(state, "settings.json"), '{"providers":5}');
    return;
  }
  const current = new DatabaseSync(path.join(state, "statev2.sqlite"));
  current.exec("PRAGMA auto_vacuum = NONE; VACUUM");
  current.close();
  const old = path.join(state, "state.sqlite");
  fs.rmSync(old, { force: true });
  const legacy = new DatabaseSync(old);
  legacy.exec(
    "CREATE TABLE projection_projects (project_id TEXT, deleted_at TEXT);" +
      "CREATE TABLE projection_threads (thread_id TEXT, deleted_at TEXT);" +
      "CREATE TABLE projection_thread_messages (message_id TEXT, thread_id TEXT, updated_at TEXT)",
  );
  if (what === "legacy-behind") {
    legacy.exec("INSERT INTO projection_projects VALUES ('only-old', NULL)");
  }
  legacy.close();
}

// What the commands are run on.
function folders(project) {
  worktreeContainer(path.join(project, "box"));
  for (const dir of ["src", "one/a", "two", "repos/inner"]) {
    fs.mkdirSync(path.join(project, dir), { recursive: true });
  }
  fs.writeFileSync(path.join(project, "file.txt"), "");
  fs.symlinkSync("one", path.join(project, "link"));
  const made = spawnSync("git", ["init", "-q", path.join(project, "repos/inner")]);
  if (made.status !== 0) throw new Error("git init failed");
}

// A folder that holds only a repository's worktrees.
function worktreeContainer(box) {
  const git = (...args) => {
    const who = ["-c", "user.name=t", "-c", "user.email=t@example.test"];
    const ran = spawnSync("git", [...who, ...args], { encoding: "utf8" });
    if (ran.status !== 0) throw new Error(`git ${args.join(" ")}: ${ran.stderr}`);
  };
  const metadata = path.join(box, ".bare");
  fs.mkdirSync(box, { recursive: true });
  git("init", "-q", "--bare", metadata);
  const tree = spawnSync("git", ["-C", metadata, "mktree"], { input: "", encoding: "utf8" });
  const commit = spawnSync(
    "git",
    ["-C", metadata, "-c", "user.name=t", "-c", "user.email=t@example.test", "commit-tree", tree.stdout.trim(), "-m", "first"],
    { encoding: "utf8" },
  );
  git("-C", metadata, "update-ref", "HEAD", commit.stdout.trim());
  fs.writeFileSync(path.join(box, ".git"), "gitdir: ./.bare\n");
  git("-C", metadata, "worktree", "add", "-q", path.join(box, "main"), "-b", "main-tree");
}

// Starts a talia with one project at `project`; returns how to change and stop it.
async function start(env, base, project) {
  const server = spawn(talia, ["serve", "--port=0", "--base-dir", base, project], {
    env,
    stdio: ["ignore", "pipe", "pipe"],
  });
  let printed = "";
  let log = "";
  server.stdout.on("data", (chunk) => (printed += chunk));
  server.stderr.on("data", (chunk) => (log += chunk));
  const stop = async () => {
    server.kill("SIGTERM");
    await new Promise((resolve) => server.on("exit", resolve));
  };
  const until = async (pick) => {
    for (let i = 0; i < 600; i++) {
      const found = pick();
      if (found) return found;
      await new Promise((resolve) => setTimeout(resolve, 50));
    }
    await stop();
    throw new Error(`the server did not get ready:\n${log}`);
  };
  const origin = await until(() => log.match(/ready on (\S+)/)?.[1]);
  const token = await until(() => printed.match(/^Token: (\S+)/m)?.[1]);
  const post = async (route, body, cookie) => {
    const response = await fetch(origin + route, {
      method: "POST",
      headers: { "content-type": "application/json", ...(cookie ? { cookie } : {}) },
      body: JSON.stringify(body),
    });
    if (!response.ok) throw new Error(`${route}: ${response.status} ${await response.text()}`);
    return response;
  };
  const paired = await post("/api/auth/browser-session", { credential: token });
  const cookie = paired.headers.get("set-cookie").split(";")[0];
  await post(
    "/api/projects/mutate",
    {
      type: "project.create",
      commandId: "command-commands",
      projectId: "project-commands",
      title: "Commands",
      workspaceRoot: project,
      defaultModelSelection: { instanceId: "claudeAgent", model: "claude-haiku-4-5" },
    },
    cookie,
  );
  return { stop, mutate: (body) => post("/api/projects/mutate", body, cookie) };
}

const read = (name) => JSON.parse(fs.readFileSync(path.join(here, name), "utf8"));
const only = process.argv[4];
if (!only || only === "thread") await record(read("scenario.json"), "expected.json", true);
if (!only || only === "project") {
  await record(read("project.json"), "project.expected.json", true);
  await record(read("project.json"), "project-offline.expected.json", false);
}
if (!only || only === "trace") await record(read("trace.json"), "trace.expected.json", false);
if (!only || only === "workflow") {
  const settings = { workflowsEnabled: true };
  await record(read("workflow.json"), "workflow.expected.json", true, { settings, workflow: true });
}
if (!only || only === "usage") {
  await record(read("usage.json"), "usage.expected.json", true, { usage: true });
}
if (!only || only === "doctor") {
  await record(read("doctor.json"), "doctor.expected.json", false);
}
if (!only || only === "feedback") {
  const automatic = { settings: { agentFeedback: { mode: "auto" } } };
  await record(read("feedback.json"), "feedback.expected.json", true, automatic);
  const asks = { settings: { agentFeedback: { mode: "on-request" } } };
  await record(read("feedback-asks.json"), "feedback-asks.expected.json", true, asks);
  const off = { settings: { agentFeedback: { mode: "off" } } };
  await record(read("feedback-off.json"), "feedback-off.expected.json", true, off);
}
if (!only || only === "theme") await record(read("theme.json"), "theme.expected.json", false);
if (!only || only === "environment") {
  await record(read("environment.json"), "environment.expected.json", false);
}
if (!only || only === "links") {
  await record(read("links.json"), "links.expected.json", true, { peer: true });
  await record(read("links.json"), "links-offline.expected.json", false, { peer: true });
}

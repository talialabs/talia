// Plays cases/<name>.json against upstream's server and writes what a web app
// would have received to expected/<name>.json. See record.sh.
//
// A case is `setup`, shell lines run in $ROOT before the server starts, and
// `steps`:
//   {"sh": line}                          something done in a terminal
//   {"call": method, "payload": {}}       the exit, as on the wire
//   {"open": name, "method", "payload"}   a subscription, kept open
//   {"project": id, "folder", "tracked"}  a project in $ROOT/folder
//   {"thread": id, "project", "worktree", "branch"}  an idle thread, titled by
//                                         its id
//   {"say": thread, "text"}               a message; how its run ended and its errors
//   {"settle": name}                      its state once it is quiet
//   {"close": name}
//   {"out": line}                         what a shell line prints
//   {"await": file}                       until something made that file
//   {"events": prefix}                    what commands with such ids stored;
//                                         with "sorted" in any order
//   {"stored": command}                   until that command has stored something
//   {"set": patch}                        a change of the settings
//   {"notices": true}                     the notices the server put into threads
// `$ROOT` stands for the case's folder everywhere. A call with
// `"worktree": "$NAME"` gives later steps the path of the worktree it made: the
// folder's name ends in a hash of temporary paths, which reads `-$HASH` here. `settings` is written into
// the server's settings before it starts. The cases `launch-*` are played by
// `talia-server/tests/it/launches.rs`; `steady` takes out what differs in them
// from run to run.
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { setTimeout as sleep } from "node:timers/promises";

import { openClient } from "../../../../parity/lib/run/client.mjs";
import { createRoot, createSandbox, removeRoot } from "../../../../parity/lib/run/sandbox.mjs";
import { freePort, startServer } from "../../../../parity/lib/run/server.mjs";

const here = import.meta.dirname;
const command = "node {upstream}/apps/server/src/bin.ts serve --port {port} --host 127.0.0.1 --base-dir {base_dir} {project}";
const QUIET_MS = 1_500;

const replaced = (value, from, to) => JSON.parse(JSON.stringify(value).replaceAll(from, to));

const steady = (text) =>
  text
    .replace(/-[0-9a-f]{16}\b/g, "-$$HASH")
    .replace(/\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b/g, "$$UUID")
    .replace(/"(pid|sessionGeneration)": ("[^"]*"|\d+)/g, '"$1": null')
    .replace(/\b[0-9a-f]{8}\b/g, "$$HEX")
    .replace(/\b\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z/g, "$$TIME");

/** What a client holds after `items`, as its reducer applies them. */
function folded(items) {
  let state;
  for (const item of items) {
    if (item?._tag === "localUpdated") state = { ...state, local: item.local };
    else if (item?._tag === "remoteUpdated") state = { ...state, remote: item.remote };
    else if (item?._tag === "snapshot") state = { local: item.local, remote: item.remote };
    else state = item;
  }
  return state;
}

/** What the server's database has, in order. */
function stored(sandbox) {
  const database = new DatabaseSync(join(sandbox.base, "userdata", "statev2.sqlite"), { readOnly: true });
  const rows = database
    .prepare("SELECT command_id, event_type, payload_json FROM orchestration_events ORDER BY sequence")
    .all();
  database.close();
  return rows;
}

async function signIn(server) {
  const descriptor = await (await fetch(`${server.origin}/.well-known/t3/environment`)).json();
  const answer = await fetch(`${server.origin}/api/auth/browser-session`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ credential: server.token }),
  });
  const cookie = answer.headers.getSetCookie()[0].split("; ")[0];
  return { origin: server.origin, cookie, descriptor };
}

async function record(name) {
  const text = readFileSync(join(here, "cases", `${name}.json`), "utf8");
  const top = createRoot();
  const sandbox = createSandbox(top, "server");
  const root = join(sandbox.dir, "case");
  mkdirSync(root);
  const { settings, setup, steps } = JSON.parse(text.replaceAll("$ROOT", root).replaceAll("$BASE", sandbox.base));
  const sh = (line) =>
    execFileSync("/bin/bash", ["-euc", line], { cwd: root, env: sandbox.env, stdio: ["ignore", "pipe", "pipe"] });
  let server;
  let client;
  try {
    if (settings) {
      const file = join(sandbox.base, "userdata", "settings.json");
      writeFileSync(file, JSON.stringify({ ...JSON.parse(readFileSync(file, "utf8")), ...settings }));
    }
    setup.forEach(sh);
    server = await startServer({ command, upstream: process.env.TALIA_UPSTREAM, sandbox, port: await freePort() });
    client = await openClient(await signIn(server));
    const open = new Map();
    const answers = [];
    const worktrees = new Map();
    let commands = 0;
    const made = async (method, body) => {
      const commandId = `vcs-${++commands}`;
      const answer = await client.call(method, { ...body, commandId });
      if (answer.clientError || answer.exit._tag !== "Success") throw new Error(JSON.stringify(answer));
    };
    for (const written of steps) {
      let step = written;
      for (const [name, path] of worktrees) step = replaced(step, name, path);
      if (step.sh) {
        sh(step.sh);
        answers.push(null);
      } else if (step.out) {
        answers.push(sh(step.out).toString());
      } else if (step.await) {
        for (let left = 600; !existsSync(step.await); left -= 1) {
          if (left === 0) throw new Error(`nobody made ${step.await}`);
          await sleep(50);
        }
        answers.push(null);
      } else if (step.stored) {
        for (let left = 600; !stored(sandbox).some((row) => row.command_id === step.stored); left -= 1) {
          if (left === 0) throw new Error(`${step.stored} stored nothing`);
          await sleep(50);
        }
        answers.push(null);
      } else if (step.events) {
        const rows = stored(sandbox).filter((row) => row.command_id?.startsWith(step.events));
        if (step.sorted) rows.sort((a, b) => (a.command_id < b.command_id ? -1 : a.command_id > b.command_id ? 1 : 0));
        answers.push(
          rows.map((row) => ({ command: row.command_id, type: row.event_type, payload: JSON.parse(row.payload_json) })),
        );
      } else if (step.set) {
        const answer = await client.call("server.updateSettings", { patch: step.set });
        if (answer.clientError || answer.exit._tag !== "Success") throw new Error(JSON.stringify(answer));
        answers.push(null);
      } else if (step.notices) {
        answers.push(
          stored(sandbox)
            .map((row) => JSON.parse(row.payload_json))
            .filter((payload) => payload.type === "system_notice"),
        );
      } else if (step.say) {
        const messageId = `message-${commands + 1}`;
        await made("orchestration.dispatchCommand", {
          type: "message.dispatch",
          createdBy: "user",
          creationSource: "web",
          threadId: step.say,
          messageId,
          text: step.text,
          attachments: [],
          dispatchMode: { type: "start_immediately" },
        });
        for (let left = 1200; ; left -= 1) {
          const payloads = stored(sandbox).map((row) => JSON.parse(row.payload_json));
          const run = payloads.findLast((payload) => payload.userMessageId === messageId);
          if (["completed", "failed", "interrupted", "cancelled"].includes(run?.status)) {
            const errors = payloads.filter((payload) => payload.type === "error" && payload.runId === run.id);
            answers.push({ status: run.status, began: run.startedAt !== null, errors });
            break;
          }
          if (left === 0) throw new Error(`the run of ${messageId} did not end: ${JSON.stringify(run)}`);
          await sleep(50);
        }
      } else if (step.thread) {
        await made("orchestration.dispatchCommand", {
          type: "thread.create",
          createdBy: "user",
          creationSource: "web",
          threadId: step.thread,
          projectId: step.project,
          title: step.thread,
          modelSelection: { instanceId: "claudeAgent", model: "claude-haiku-4-5" },
          runtimeMode: "full-access",
          interactionMode: "default",
          branch: step.branch ?? null,
          worktreePath: step.worktree,
        });
        answers.push(null);
      } else if (step.project) {
        await made("projects.mutate", {
          type: "project.create",
          projectId: step.project,
          title: step.project,
          workspaceRoot: `${root}/${step.folder}`,
          ...(step.tracked ? { trackedFolders: step.tracked } : {}),
          scripts: step.scripts ?? [],
        });
        answers.push(null);
      } else if (step.call) {
        const { exit, clientError } = await client.call(step.call, step.payload);
        if (clientError) throw new Error(`${step.call}: ${clientError}`);
        if (step.worktree) worktrees.set(step.worktree, exit.value.worktree.path);
        answers.push(exit);
      } else if (step.open) {
        open.set(step.open, await client.subscribe(step.method, step.payload));
        answers.push(null);
      } else if (step.settle) {
        const stream = open.get(step.settle);
        let seen = -1;
        while (stream.items.length !== seen) {
          seen = stream.items.length;
          await stream.waitFor((items) => items.length !== seen, QUIET_MS);
        }
        answers.push({ first: stream.items[0], state: folded(stream.items) });
      } else if (step.close) {
        await open.get(step.close).close({ quietMs: 0 });
        answers.push(null);
      }
    }
    const recorded = replaced(replaced(answers, root, "$ROOT"), sandbox.base, "$BASE");
    const file = join(here, "expected", `${name}.json`);
    const written = `${JSON.stringify(recorded, null, 1)}\n`.replace(/(\$BASE\/worktrees\/[^"]*)-[0-9a-f]{16}/g, "$1-$$HASH");
    writeFileSync(file, name.startsWith("launch-") ? steady(written) : written);
    console.log(`${name}: ${answers.length} steps`);
  } finally {
    await client?.close();
    await server?.stop();
    removeRoot(top);
  }
}

const only = process.argv[2] ?? "";
for (const file of readdirSync(join(here, "cases")).sort()) {
  const name = file.replace(/\.json$/, "");
  if (name.includes(only)) await record(name);
}
process.exit(0);

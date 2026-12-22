// Plays cases/<name>.json against upstream's server and writes what a web app
// would have received to expected/<name>.json. See record.sh.
//
// A case is `setup`, shell lines run in $ROOT before the server starts, and
// `steps`:
//   {"sh": line}                          something done in a terminal
//   {"var": "$NAME", "sh": line}          and what it printed, for later steps
//   {"call": method, "payload": {}}       the exit, as on the wire
//   {"call": ..., "save": {"$NAME": "completionToken"}}  keeps part of the value
//   {"run": payload}                      git.runStackedAction: what it streamed
//                                         and how it ended
//   {"show": line}                        something done in a terminal whose
//                                         output is kept
//   {"project": id, "folder", "tracked"}  a project in $ROOT/folder
//   {"thread": id, "project", "worktree"} an idle thread, titled by its id
//   {"set": patch}                        server.updateSettings
// A case with `"github": true` has a `gh` that leads to github.mjs. `"vcs": true`
// is for talia's side, which then has the part that makes worktrees.
// What a model is asked is kept in $ROOT/asked, the schema and then the prompt;
// it answers with $ROOT/answer when there is one.
// `$ROOT` stands for the case's folder everywhere and `$BASE` for the server's
// base directory. `generatedAt` and `completionToken` read `some`, as they
// differ each time, and a long string is its length and digest. How long a hook
// took reads `some` too.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { chmodSync, mkdirSync, readdirSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { join } from "node:path";

import { openClient } from "../../../../parity/lib/run/client.mjs";
import { createRoot, createSandbox, removeRoot } from "../../../../parity/lib/run/sandbox.mjs";
import { freePort, startServer } from "../../../../parity/lib/run/server.mjs";
import { serveGitHub, writeGh, writeNoSsh } from "./github.mjs";

const here = import.meta.dirname;
const command = "node {upstream}/apps/server/src/bin.ts serve --port {port} --host 127.0.0.1 --base-dir {base_dir} {project}";

const replaced = (value, from, to) => JSON.parse(JSON.stringify(value).replaceAll(from, () => to));

const settled = (value) =>
  JSON.parse(
    JSON.stringify(value, (key, inner) =>
      ((key === "generatedAt" || key === "completionToken") && typeof inner === "string") ||
      (key === "durationMs" && typeof inner === "number")
        ? "some"
        : inner,
    ),
  );

const LONG = 4_000;

const short = (value) =>
  JSON.parse(
    JSON.stringify(value, (_, inner) =>
      typeof inner === "string" && inner.length > LONG
        ? `${inner.length} units, sha256 ${createHash("sha256").update(inner).digest("hex")}`
        : inner,
    ),
  );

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

/** `claude` as the sandbox has it, noting the questions for one answer. */
function noting(sandbox, root) {
  const claude = join(sandbox.bin, "claude");
  renameSync(claude, `${claude}.scripted`);
  writeFileSync(
    claude,
    `#!/bin/bash
schema=
previous=
for argument in "$@"; do
  [ "$previous" = --json-schema ] && schema=$argument
  previous=$argument
done
[ -z "$schema" ] && exec '${claude}.scripted' "$@"
cat > '${root}/prompt'
{ printf '%s\\n' "$schema"; cat '${root}/prompt'; printf '\\n---\\n'; } >> '${root}/asked'
if [ -f '${root}/answer' ]; then
  printf '{"type":"result","subtype":"success","is_error":false,"structured_output":%s}\\n' "$(cat '${root}/answer')"
else
  exec '${claude}.scripted' "$@" < '${root}/prompt'
fi
`,
  );
  chmodSync(claude, 0o755);
}

async function record(name) {
  const text = readFileSync(join(here, "cases", `${name}.json`), "utf8");
  const top = createRoot();
  const sandbox = createSandbox(top, "server");
  const root = join(sandbox.dir, "case");
  mkdirSync(root);
  const { setup, steps, github } = JSON.parse(text.replaceAll("$ROOT", () => root).replaceAll("$BASE", () => sandbox.base));
  const sh = (line) =>
    execFileSync("/bin/bash", ["-euc", line], { cwd: root, env: sandbox.env, stdio: ["ignore", "pipe", "pipe"] }).toString();
  let server;
  let client;
  let closeGitHub;
  try {
    noting(sandbox, root);
    writeNoSsh(sandbox.bin);
    if (github) {
      const socket = join(sandbox.dir, "gh.sock");
      writeGh(sandbox.bin, root, socket);
      closeGitHub = await serveGitHub(socket, root);
    }
    setup.forEach(sh);
    server = await startServer({ command, upstream: process.env.TALIA_UPSTREAM, sandbox, port: await freePort() });
    client = await openClient(await signIn(server));
    const answers = [];
    const variables = new Map();
    let commands = 0;
    const made = async (method, body) => {
      const commandId = `git-${++commands}`;
      const answer = await client.call(method, { ...body, commandId });
      if (answer.clientError || answer.exit._tag !== "Success") throw new Error(JSON.stringify(answer));
    };
    for (const written of steps) {
      let step = written;
      for (const [variable, value] of variables) if (step.var !== variable) step = replaced(step, variable, value);
      if (step.var) {
        variables.set(step.var, sh(step.sh).trim());
        answers.push(null);
      } else if (step.sh) {
        sh(step.sh);
        answers.push(null);
      } else if (step.show) {
        answers.push(sh(step.show));
      } else if (step.set) {
        const answer = await client.call("server.updateSettings", { patch: step.set });
        if (answer.clientError || answer.exit._tag !== "Success") throw new Error(JSON.stringify(answer));
        answers.push(null);
      } else if (step.run) {
        const stream = await client.subscribe("git.runStackedAction", step.run);
        await stream.waitFor(() => false, 60_000);
        const { items, exit, clientError } = await stream.close({ quietMs: 0, maxMs: 0 });
        if (!exit || clientError) throw new Error(`git.runStackedAction: ${clientError ?? "no end"}`);
        answers.push(settled({ items, exit }));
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
          branch: null,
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
          scripts: [],
        });
        answers.push(null);
      } else if (step.call) {
        const { exit, clientError } = await client.call(step.call, step.payload);
        if (clientError) throw new Error(`${step.call}: ${clientError}`);
        for (const [variable, field] of Object.entries(step.save ?? {})) variables.set(variable, exit.value[field]);
        answers.push(settled(exit));
      } else {
        throw new Error(`${name}: an unknown step ${JSON.stringify(step)}`);
      }
    }
    const recorded = replaced(replaced(answers, root, "$ROOT"), sandbox.base, "$BASE");
    const file = join(here, "expected", `${name}.json`);
    writeFileSync(file, `${JSON.stringify(short(recorded), null, 1)}\n`);
    console.log(`${name}: ${answers.length} steps`);
  } finally {
    await client?.close();
    await server?.stop();
    closeGitHub?.();
    removeRoot(top);
  }
}

const only = process.argv[2] ?? "";
for (const file of readdirSync(join(here, "cases")).sort()) {
  const name = file.replace(/\.json$/, "");
  if (name.includes(only)) await record(name);
}
process.exit(0);

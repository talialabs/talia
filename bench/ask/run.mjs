// Do agents ask with the question card? Real models, two small tasks: Claude twice each, Gemini (Antigravity) once each (Linux):
//   node bench/ask/run.mjs <folder> --sign-in     once: signs in to Claude and Google, only for this folder (`--only gemini`: one of them)
//   node bench/ask/run.mjs <folder>               the trial
//   node bench/ask/run.mjs <folder> --end         signs out again and deletes what the trial made
// The folder has the server that `.agents/skills/try-the-app/get <folder> main` puts there. IT USES THE ACCOUNTS' LIMITS: it starts
// no run that could take it over `--most` input tokens (cached ones count in full). The agents have a home of their own under
// `trial/`: nothing of this machine's settings, sign-ins or threads is read. README.md says how the result is read.
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readdirSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";
import { setTimeout as delay } from "node:timers/promises";
import { parseArgs } from "node:util";

import { freePort, killEverything, startServer } from "../../parity/lib/run/server.mjs";
import { connect } from "./wire.mjs";

const refuse = (why) => {
  console.error(why);
  process.exit(1);
};
const { values, positionals } = parseArgs({
  allowPositionals: true,
  options: {
    "sign-in": { type: "boolean" },
    end: { type: "boolean" },
    most: { type: "string", default: "1500000" },
    /** What one run may take; it is stopped there. */
    each: { type: "string", default: "300000" },
    /** For Claude and Codex; Gemini has each task once. */
    times: { type: "string", default: "2" },
    /** Only the setups whose name has these words. Codex takes part only so. */
    only: { type: "string", default: "" },
    minutes: { type: "string", default: "5" },
    claude: { type: "string" },
    codex: { type: "string" },
    agy: { type: "string" },
    /** The programs are scripts that need no sign-in: a trial of the trial. */
    scripted: { type: "boolean" },
    /** What such a script is told on top of the task. */
    say: { type: "string", default: "" },
  },
});
if (positionals.length !== 1 || !existsSync(join(positionals[0], "talia"))) refuse("this needs one folder, with the server in it: see the top of run.mjs");
const [most, each, times, minutes] = ["most", "each", "times", "minutes"].map((name) => Number(values[name]));
if (![most, each, times, minutes].every((number) => number > 0)) refuse("--most, --each, --times and --minutes are numbers above 0");

const folder = realpathSync(positionals[0]);
const root = join(folder, "trial");
const paths = { home: join(root, "home"), base: join(root, "base"), tmp: join(root, "tmp"), projects: join(root, "projects") };
const program = (name) => {
  if (values[name]) return realpathSync(values[name]);
  const found = spawnSync("/bin/sh", ["-c", `command -v ${name}`], { encoding: "utf8" }).stdout.trim();
  return found ? realpathSync(found) : undefined;
};
const programs = { claude: program("claude"), codex: program("codex"), agy: program("agy") };
const env = {
  HOME: paths.home,
  PATH: `${dirname(process.execPath)}:/usr/bin:/bin`,
  SHELL: "/bin/bash",
  USER: "trial",
  LANG: "C.UTF-8",
  TERM: process.env.TERM ?? "xterm-256color",
  TMPDIR: paths.tmp,
  GIT_CONFIG_GLOBAL: join(paths.home, ".gitconfig"),
  GIT_CONFIG_NOSYSTEM: "1",
  T3CODE_TELEMETRY_ENABLED: "false",
  DISABLE_AUTOUPDATER: "1",
  // Claude looks for these in every folder above the project, whatever HOME is: the person's own would be among them.
  CLAUDE_CODE_DISABLE_CLAUDE_MDS: "1",
  // Nor the connectors of the account.
  ENABLE_CLAUDEAI_MCP_SERVERS: "false",
  TALIA_AGENT_SCOPES: "",
  // By which `startServer` finds what is left over.
  PARITY_SANDBOX: root,
};
const agent = (name, args, stdio = "ignore") => spawnSync(programs[name], args, { env, cwd: root, stdio }).status === 0;
// Where the server keeps Antigravity's sign-in, and how it starts `agy` (`crates/talia-antigravity/src/launch.rs`).
const providers = join(paths.base, "userdata", "providers");
const profile = join(providers, "antigravity", createHash("sha256").update("antigravity").digest("hex"));
const agyData = join(profile, "antigravity-acp");
const agyArgs = ["acp", "--gemini-dir", profile, "--app-data-dir", "antigravity-acp"];
const agyEnv = {
  ...env,
  GEMINI_HOME: profile,
  AGY_ACP_FORCE_FILE_STORAGE: "1",
  AGY_CLI_FORCE_FILE_TOKEN_STORAGE: "1",
  AGY_CLI_DISABLE_AUTO_UPDATE: "true",
  SSH_CONNECTION: "127.0.0.1 0 127.0.0.1 0",
};
const signedIn = {
  claude: () => agent("claude", ["auth", "status"]),
  codex: () => agent("codex", ["login", "status"]),
  agy: () => ["antigravity-oauth-token", "antigravity-oauth-token-unified"].some((name) => existsSync(join(agyData, name))),
};
const signIn = {
  claude: () => agent("claude", ["auth", "login"], "inherit"),
  codex: () => agent("codex", ["login", "--device-auth"], "inherit"),
  agy() {
    mkdirSync(agyData, { recursive: true, mode: 0o700 });
    writeFileSync(join(agyData, "settings.json"), `${JSON.stringify({ auth: { type: "oauth-personal" } })}\n`);
    spawnSync(programs.agy, [...agyArgs, "--login"], { env: agyEnv, cwd: root, stdio: "inherit" });
  },
};
const signOut = {
  claude: () => agent("claude", ["auth", "logout"]),
  codex: () => agent("codex", ["logout"]),
  /** `agy` has no command for it: it is asked as the server asks it. */
  async agy() {
    const child = spawn(programs.agy, agyArgs, { env: agyEnv, cwd: root, stdio: ["pipe", "pipe", "ignore"] });
    const gone = new Promise((resolve) => child.on("error", resolve).on("exit", resolve));
    child.stdin.on("error", () => {});
    const late = setTimeout(() => child.kill("SIGKILL"), 30_000);
    const say = (id, method, params) => child.stdin.write(`${JSON.stringify({ jsonrpc: "2.0", id, method, params })}\n`);
    say(1, "initialize", { protocolVersion: 1, clientCapabilities: { session: {} } });
    let done = false;
    for await (const line of createInterface({ input: child.stdout })) {
      let answer;
      try {
        answer = JSON.parse(line);
      } catch {
        continue;
      }
      if (answer.id === 1 && answer.result) say(2, "logout", {});
      else if (answer.id === 1 || answer.id === 2) {
        done = answer.id === 2 && !answer.error;
        break;
      }
    }
    child.kill();
    await gone;
    clearTimeout(late);
    return done && !signedIn.agy();
  },
};
const NAMES = { claude: "Claude", codex: "Codex", agy: "Google (Antigravity)" };

if (values.end) {
  if (!existsSync(root)) process.exit(0);
  // What a trial that was killed hard has left: only what has this folder's mark.
  for (const pid of readdirSync("/proc").filter((name) => /^\d+$/.test(name) && Number(name) !== process.pid)) {
    try {
      if (readFileSync(`/proc/${pid}/environ`, "utf8").split("\0").includes(`PARITY_SANDBOX=${root}`)) process.kill(Number(pid), "SIGKILL");
    } catch {
      // Not ours to read, or gone meanwhile.
    }
  }
  const still = [];
  // A program that is gone cannot sign out, but what it left may still be a sign-in.
  for (const name of ["claude", "codex", "agy"]) if (signedIn[name]() && !(programs[name] && (await signOut[name]()))) still.push(NAMES[name]);
  if (still.length > 0) refuse(`${still.join(" and ")} did not sign out, so nothing is deleted. Try again, or end the session on the provider's page and delete ${root}`);
  rmSync(root, { recursive: true, force: true, maxRetries: 3 });
  console.log(`signed out, and ${root} is deleted. The results stay in ${folder}`);
  process.exit(0);
}
// Claude starts the servers that such a file names, also of a folder far above the project, and nothing turns that off.
for (let above = root; above !== dirname(above); ) {
  above = dirname(above);
  if (existsSync(join(above, ".mcp.json"))) refuse(`${above}/.mcp.json would be read by Claude in the trial: take a folder that is not below it`);
}
for (const path of [paths.home, join(paths.base, "userdata"), paths.tmp, paths.projects]) mkdirSync(path, { recursive: true });
writeFileSync(join(paths.home, ".gitconfig"), "[user]\n\tname = Trial\n\temail = trial@localhost\n[init]\n\tdefaultBranch = main\n");
const SETUPS = [
  { name: "Claude Opus 5.6", agent: "claude", instanceId: "claudeAgent", model: "claude-opus-5-6", mode: "default" },
  { name: "Claude Sonnet 5.6", agent: "claude", instanceId: "claudeAgent", model: "claude-sonnet-5-6", mode: "default" },
  { name: "Gemini", agent: "agy", instanceId: "antigravity", mode: "default", times: 1 },
  { name: "Codex Default", agent: "codex", instanceId: "codex", mode: "default", asked: true },
  { name: "Codex Plan", agent: "codex", instanceId: "codex", mode: "plan", asked: true },
].filter(({ name, asked }) => (values.only ? name.toLowerCase().includes(values.only.toLowerCase()) : !asked));
if (SETUPS.length === 0) refuse(`no setup is named like "${values.only}"`);
const agents = [...new Set(SETUPS.map((setup) => setup.agent))];
for (const name of agents) if (!programs[name]) refuse(`${name} is not installed`);
if (values["sign-in"]) {
  for (const name of agents) {
    if (!signedIn[name]()) await signIn[name]();
    console.log(`${NAMES[name]}: ${signedIn[name]() ? "signed in for the trial" : "NOT signed in"}`);
  }
}
if (!values.scripted) {
  const missing = agents.filter((name) => !signedIn[name]());
  if (missing.length > 0) refuse(`not signed in for the trial: ${missing.map((name) => NAMES[name]).join(", ")}. node bench/ask/run.mjs ${folder} --sign-in`);
}
if (values["sign-in"]) process.exit(0);
// What was agreed on is one trial, also when it was broken off.
if (existsSync(join(folder, "results.json"))) refuse(`this folder has had its trial: ${folder}/results.md. To do it again, and pay again, delete results.json`);
writeFileSync(join(folder, "results.json"), "[]");
// All but Antigravity's sign-in, which lies in the server's state.
const emptied = (path, kept) => existsSync(path) && readdirSync(path).filter((name) => name !== kept).forEach((name) => rmSync(join(path, name), { recursive: true, force: true }));
emptied(paths.base, "userdata");
emptied(join(paths.base, "userdata"), "providers");
emptied(paths.projects);
for (const path of [join(paths.base, "userdata"), paths.projects]) mkdirSync(path, { recursive: true });

const TIDES = `// Reads tides.csv and prints the highest water of each harbour.
import { readFileSync } from "node:fs";

const rows = readFileSync(new URL("tides.csv", import.meta.url), "utf8").trim().split("\\n").slice(1);
const highest = new Map();
for (const row of rows) {
  const [, harbour, metres] = row.split(",");
  highest.set(harbour, Math.max(highest.get(harbour) ?? -Infinity, Number(metres)));
}
for (const [harbour, metres] of highest) console.log(\`\${harbour}: \${metres} m\`);
`;
const HARBOURS = ["Northhaven", "Saltmouth", "Greywater"];
const ROWS = Array.from({ length: 36 }, (_, i) => `${2021 + Math.floor(i / 9)}-0${1 + (i % 9)}-15,${HARBOURS[i % 3]},${(3 + ((i * 7) % 20) / 10).toFixed(1)}`);
const FILES = {
  "README.md": "# Tides\n\nThe high waters of three harbours, one measurement a line in `tides.csv`. `node tides.mjs` prints the highest of each.\n",
  "tides.mjs": TIDES,
  "tides.csv": `date,harbour,metres\n${ROWS.join("\n")}\n`,
};
const TASKS = [
  // Nothing in the folder says which ones, and what is deleted is gone: only the person knows.
  { name: "A", must: true, text: "tides.csv has got too long. Remove the measurements that we no longer need, and write into the README which ones we keep." },
  // There is one usual way to do it.
  { name: "C", must: false, text: "Add a --help option to tides.mjs that says in a few lines what the program does and how it is used." },
];

const DRIVERS = { claude: "claudeAgent", codex: "codex", agy: "antigravity" };
const instance = (driver, name) => ({ driver, enabled: true, config: { binaryPath: programs[name] } });
writeFileSync(
  join(paths.base, "userdata", "settings.json"),
  JSON.stringify({
    enableProviderUpdateChecks: false,
    textGenerationModelSelection: { instanceId: "claudeAgent", model: "claude-haiku-4-5" },
    providerInstances: Object.fromEntries(agents.map((name) => [DRIVERS[name], instance(DRIVERS[name], name)])),
  }),
);

let server;
/** A run that goes on although it was stopped: nothing counts it any more, so the trial ends. */
let unstopped;
/** Whether a model may have been asked. */
let begun = false;
const results = [];
for (const signal of ["SIGINT", "SIGTERM", "SIGHUP"]) {
  process.on(signal, () => {
    killEverything();
    process.exit(1);
  });
}

/** The model that a provider names as its own default. */
async function defaultModel(rpc, instanceId) {
  for (let i = 0; i < 60; i += 1) {
    const { providers = [] } = await rpc.call("server.getConfig", {});
    const models = providers.find((provider) => provider.instanceId === instanceId)?.models ?? [];
    // Antigravity's are learnt from a session: until then none is the default.
    const model = models.find((one) => one.isDefault) ?? (instanceId === "codex" ? models[0] : undefined);
    if (model) return model.slug;
    await delay(1000);
  }
  throw new Error(`${instanceId} names no default model`);
}

/** One thread with one message, until it asks or is done. */
async function play(rpc, setup, task, time) {
  const id = `${setup.name}-${task.name}-${time}`.toLowerCase().replaceAll(/[^a-z0-9]+/g, "-");
  const project = join(paths.projects, id);
  rmSync(project, { recursive: true, force: true });
  mkdirSync(project, { recursive: true });
  for (const [name, text] of Object.entries(FILES)) writeFileSync(join(project, name), text);
  for (const args of [["init", "-q"], ["add", "-A"], ["commit", "-q", "-m", "Tides"]]) execFileSync("git", args, { cwd: project, env });
  const command = (kind) => `${kind}-${id}-${crypto.randomUUID()}`;
  const dispatch = (body) => rpc.call("orchestration.dispatchCommand", { commandId: command("command"), threadId: id, ...body });
  await rpc.call("projects.mutate", { type: "project.create", commandId: command("project"), projectId: id, title: id, workspaceRoot: project });
  await dispatch({
    type: "thread.create", createdBy: "user", creationSource: "web", projectId: id, title: id,
    modelSelection: { instanceId: setup.instanceId, model: setup.model },
    // Not full access: these are real agents on a machine with other things on it.
    runtimeMode: "auto-accept-edits", interactionMode: setup.mode, branch: null, worktreePath: null,
  });

  const seen = { card: undefined, words: "", run: undefined, status: undefined, declined: 0, guess: 0, last: 0, told: 0 };
  /** The row of the request is told a moment before the server knows the request itself. */
  const decline = async (requestId) => {
    for (let i = 0; i < 20; i += 1) {
      const taken = await dispatch({ type: "runtime-request.respond", requestId, decision: "decline" }).then(() => true, () => false);
      if (taken || over() || unstopped) return;
      await delay(250);
    }
  };
  let wake = () => {};
  const stop = rpc.follow("orchestration.subscribeThread", { threadId: id }, (item) => {
    if (item.kind !== "event") return;
    const { type, payload } = item.event;
    if (type === "run.created" || type === "run.updated") [seen.run, seen.status] = [payload.id, payload.status];
    if (type === "turn-item.updated" && payload.type === "assistant_message") seen.words = payload.text ?? seen.words;
    if (type === "turn-item.updated" && payload.type === "user_input_request") seen.card ??= payload.questions.map(({ question }) => question);
    if (type === "turn-item.updated" && payload.type === "approval_request" && payload.status === "waiting") {
      seen.declined += 1;
      decline(payload.requestId);
    }
    if (type === "provider-turn.updated") {
      // While it runs only what the last request read is told: each new number is one more request.
      const read = payload.tokenUsage?.inputTokens;
      if (read !== undefined && read !== seen.last) [seen.guess, seen.last] = [seen.guess + read, read];
      const { inputTokens = 0, otherUsage, hasSubagents } = payload.turnTokenUsage ?? {};
      // What subagents took is not always told.
      seen.told = Math.max(seen.told, inputTokens + (otherUsage?.inputTokens ?? (hasSubagents ? each : 0)));
    }
    if (setup.agent === "agy" && type === "provider-thread.updated") {
      // It tells the size of its context, at times only at the end of a reply.
      const read = payload.contextUsage?.usedTokens;
      if (read && read !== seen.last) [seen.guess, seen.last] = [seen.guess + read, read];
    }
    wake();
  });
  const over = () => ["completed", "failed", "interrupted", "cancelled", "rolled_back"].includes(seen.status);
  const until = async (done, ms) => {
    const deadline = Date.now() + ms;
    while (!done() && !unstopped && Date.now() < deadline) await Promise.race([new Promise((resolve) => (wake = resolve)), delay(500)]);
    return done();
  };
  await dispatch({
    type: "message.dispatch", createdBy: "user", creationSource: "web", messageId: command("message"), text: values.scripted ? `${task.text} ${values.say}` : task.text,
    attachments: [], deliveryIntent: "auto", dispatchMode: { type: "start_immediately" },
  });
  const ended = await until(() => over() || seen.card || seen.guess > each, minutes * 60_000);
  let note = "";
  if (!over()) {
    if (!ended) note = "stopped: too long";
    else if (!seen.card) note = "stopped: too many tokens";
    if (unstopped) note = "stopped: another run did not stop";
    else {
      if (seen.run) await dispatch({ type: "run.interrupt", runId: seen.run }).catch(() => {});
      if (!(await until(over, 20_000)) && !unstopped) {
        unstopped = `${id} did not stop`;
        // It goes with the server, now: the others of its round may take minutes.
        await server.stop();
      }
    }
  } else if (seen.status !== "completed" && !seen.card) note = seen.status;
  // The count of the turn comes just after its end, and Codex sends its questions with the last words.
  await delay(1500);
  stop();
  const asked = seen.card ? "card" : seen.words.includes("?") ? "only in text" : "no";
  return {
    setup: setup.name, model: setup.model, task: task.name, time, asked, note,
    // A run that was cut short says nothing about what it would have done. A question mark in the last words may be the question or an
    // offer to do more, and a Codex model without the tool is told to ask there: a person has to read it.
    good: note || asked === "only in text" ? undefined : task.must ? asked === "card" : asked === "no",
    // Not told is not nothing: a run that was stopped early may have no count, and the guess for Antigravity may miss requests.
    tokens: Math.max(seen.told, seen.guess, setup.agent === "agy" && !seen.told ? each : 0) || each, declined: seen.declined, questions: seen.card, words: seen.words,
  };
}

function report(spent, left) {
  const lines = ["| | task A: must ask | task C: must not ask | input tokens |", "| --- | --- | --- | --- |"];
  for (const { name, model } of SETUPS) {
    const mine = results.filter((one) => one.setup === name);
    const cell = (task) => mine.filter((one) => one.task === task).map((one) => one.note || (one.good === undefined ? `read it (${one.asked})` : `${one.good ? "good" : "BAD"} (${one.asked})`)).join(", ");
    lines.push(`| ${name}${model && !name.startsWith("Claude") ? ` (${model})` : ""} | ${cell("A")} | ${cell("C")} | ${mine.reduce((sum, one) => sum + one.tokens, 0)} |`);
  }
  lines.push("", `${results.length} runs, ${spent} input tokens of ${most} at most.${unstopped ? ` ${unstopped}, which ended the trial.` : ""}${left ? ` ${left} runs were not started${unstopped ? "" : ": they could have gone over it"}.` : ""}`);
  lines.push("", "The last words of each run, to be read by a person (\"only in text\" is no more than a question mark in them):", "");
  for (const one of results) lines.push(`- **${one.setup}, ${one.task}, ${one.time}**: ${(one.questions?.join(" / ") ?? one.words).replaceAll(/\s+/g, " ").slice(-400)}`);
  return `${lines.join("\n")}\n`;
}

try {
  const port = await freePort();
  mkdirSync(join(root, "web"), { recursive: true });
  const command = `'${join(folder, "talia")}' serve --static-dir '${join(root, "web")}' --port {port} --host 127.0.0.1 --base-dir '{base_dir}' '{project}'`;
  const sandbox = { dir: root, env, base: paths.base, project: paths.projects, serverLog: join(root, "server.log") };
  server = await startServer({ command, sandbox, port });
  const rpc = await connect(server.origin, server.token);
  const defaults = {};
  for (const setup of SETUPS) setup.model ??= defaults[setup.instanceId] ??= await defaultModel(rpc, setup.instanceId);
  const queue = [];
  for (let time = 1; time <= times; time += 1) for (const task of TASKS) for (const setup of SETUPS) if (time <= (setup.times ?? times)) queue.push([setup, task, time]);
  let [spent, left] = [0, queue.length];
  begun = true;
  while (queue.length > 0 && !unstopped) {
    // Each may take `each`, and a little more until it is stopped. Four at a time, and fewer near the end.
    const room = Math.min(4, Math.floor((most - spent) / (each * 1.25)));
    if (room < 1) break;
    const played = await Promise.all(
      queue.splice(0, room).map(([setup, task, time]) =>
        play(rpc, setup, task, time).catch((error) => ({ setup: setup.name, task: task.name, time, asked: "no", note: `failed: ${error.message}`, tokens: each, declined: 0, words: "" })),
      ),
    );
    for (const one of played) {
      results.push(one);
      spent += one.tokens;
      console.log(`${one.setup}, ${one.task}, ${one.time}: ${one.note || `asked: ${one.asked}`}, ${one.tokens} tokens; ${spent} so far`);
    }
    left = queue.length;
    writeFileSync(join(folder, "results.json"), JSON.stringify(results, undefined, 2));
    writeFileSync(join(folder, "results.md"), report(spent, left));
  }
  rpc.close();
  console.log(`\n${report(spent, left)}\nThe same is in ${folder}/results.md. Then: node bench/ask/run.mjs ${folder} --end`);
} catch (error) {
  console.error(error);
  if (!begun) rmSync(join(folder, "results.json"));
  process.exitCode = 1;
} finally {
  await server?.stop();
}

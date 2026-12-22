// Stands as the sandbox's `claude` when the walk runs with the real one
// (`open --real-claude`). It starts the installed CLI with a login and nothing
// else of the user's setup, and reads along: the CLI is killed before the server
// sees a line if an MCP server other than the server's own, a plugin that does not
// ship with the CLI, a hook, another model or another command than the walk asks for
// turns up.
//
// Beside the conversations it lets one more request through: the title of a thread,
// once, by a smaller model, with a short prompt and without tools.
//
// argv: a JSON file `{ program, configDir, model, commands, titleModel, log }`, then
// what the server passes to `claude`.
import { spawn, spawnSync } from "node:child_process";
import { appendFileSync, existsSync, readFileSync } from "node:fs";
import { createInterface } from "node:readline";

const [file, ...given] = process.argv.slice(2);
const { program, configDir, model, commands, titleModel, log } = JSON.parse(readFileSync(file, "utf8"));
const note = (entry) => appendFileSync(log, `${JSON.stringify(entry)}\n`);

const env = { ...process.env, CLAUDE_CONFIG_DIR: configDir };
// The sandbox's proxy refuses everything.
for (const name of ["HTTP_PROXY", "HTTPS_PROXY", "http_proxy", "https_proxy", "NODE_USE_ENV_PROXY"]) delete env[name];

const args = [];
for (let at = 0; at < given.length; at += 1) {
  const [name] = given[at].split("=", 1);
  if (["--setting-sources", "--plugin-dir", "--plugin-dir-no-mcp"].includes(name)) {
    if (!given[at].includes("=")) at += 1;
  } else if (!["--strict-mcp-config", "--include-hook-events"].includes(name)) {
    args.push(given[at]);
  }
}

/** Whether this is the one request for a title, and nothing that could do more. */
function asksForTitle() {
  const value = (name) => (given.indexOf(name) < 0 ? undefined : given[given.indexOf(name) + 1]);
  const flags = given.filter((arg) => /^--?[a-z]/.test(arg)).map((arg) => arg.split("=", 1)[0]);
  const known = [
    "-p", "--output-format", "--json-schema", "--model", "--effort", "--settings", "--tools",
    "--disable-slash-commands", "--no-session-persistence", "--strict-mcp-config", "--permission-mode",
  ];
  try {
    return (
      flags.every((flag) => known.includes(flag)) &&
      flags.includes("--no-session-persistence") &&
      value("--output-format") === "json" &&
      value("--model") === titleModel &&
      value("--tools") === "" &&
      value("--permission-mode") === "dontAsk" &&
      JSON.parse(value("--settings")).disableAllHooks === true &&
      "title" in JSON.parse(value("--json-schema")).properties &&
      !(existsSync(log) && readFileSync(log, "utf8").includes('{"titleRequest":'))
    );
  } catch {
    return false;
  }
}

if (given[0] === "-p" && asksForTitle()) {
  const prompt = readFileSync(0, "utf8");
  if (prompt.length <= 6_000) {
    // Before it runs: a request that fails is not made again either.
    note({ titleRequest: prompt.length });
    const ran = spawnSync(program, ["--strict-mcp-config", "--setting-sources=project", ...args], {
      env, input: prompt, encoding: "utf8", stdio: ["pipe", "pipe", "inherit"],
    });
    const reason = wrongTitle(ran.stdout);
    if (reason) {
      note({ violation: reason });
      console.error(`stopped, not isolated: ${reason}`);
      process.exit(1);
    }
    process.stdout.write(ran.stdout);
    process.exit(ran.status ?? 1);
  }
}

/** Notes the title in the answer; returns what is wrong with it, if anything. */
function wrongTitle(answer) {
  let result;
  try {
    result = [JSON.parse(answer)].flat().findLast((message) => message.type === "result");
  } catch {
    // Said below.
  }
  if (!result) return "a title request without a result";
  // The CLI may answer with the walk's own model although the smaller one was asked for.
  const models = Object.keys(result.modelUsage ?? {});
  note({ titleModels: models });
  const others = models.filter((name) => !name.startsWith(titleModel) && !name.startsWith(model));
  if (others.length > 0) return `a title by ${others}`;
  if (result.structured_output?.title) note({ title: result.structured_output.title });
  return undefined;
}

const talks = given.some((arg) => arg.startsWith("--input-format"));
const asks = ["--version", "-v", "auth"].includes(given[0]);
if (!talks && !asks) {
  note({ refused: given.map((arg) => arg.slice(0, 60)) });
  console.error("this call is not part of the walk");
  process.exit(1);
}
if (talks) args.unshift("--strict-mcp-config", "--setting-sources=project", "--include-hook-events");
/** An argument for the log: the MCP configuration holds a token. */
const shown = (arg, index) => {
  const [name] = arg.split("=", 1);
  if (name === "--mcp-config" && arg !== name) return `${name}=…`;
  return args[index - 1] === "--mcp-config" ? "…" : arg.slice(0, 120);
};
note({ start: args.map(shown) });

const child = spawn(program, args, { env, stdio: ["pipe", "pipe", "inherit"] });
process.stdin.pipe(child.stdin);
child.stdin.on("error", () => {});
for (const signal of ["SIGTERM", "SIGINT", "SIGHUP"]) process.on(signal, () => child.kill(signal));
child.on("exit", (code, signal) => {
  note({ exit: code, signal });
  process.exitCode = code ?? 1;
  process.stdin.destroy();
});

/** The server's own MCP server, which it gives to each agent it starts. */
const OWN = "t3-code";
const isOwnTool = (name) => name === "ToolSearch" || name.startsWith(`mcp__${OWN}__`);

/** What is wrong with a line of the CLI, if anything. */
function wrong(message) {
  if (message.type === "system" && message.subtype === "init") {
    const listed = message.mcp_servers ?? [];
    const servers = listed.map((server) => `${server.name}: ${server.status}`);
    const others = listed.map((server) => server.name).filter((name) => name !== OWN);
    const foreign = (message.plugins ?? [])
      .filter((plugin) => plugin.path !== "builtin" || !plugin.source?.endsWith("@builtin"))
      .map((plugin) => plugin.name);
    note({ init: { model: message.model, permissionMode: message.permissionMode, servers, foreign, builtin: message.plugins?.length } });
    if (others.length > 0) return `MCP servers: ${others}`;
    if (foreign.length > 0) return `plugins: ${foreign}`;
    if (!message.model.startsWith(model)) return `model ${message.model}`;
  }
  if (message.type === "system" && String(message.subtype).startsWith("hook")) {
    return `a hook: ${message.hook_name}`;
  }
  if (message.type === "assistant") {
    for (const part of message.message?.content ?? []) {
      if (part.type !== "tool_use") continue;
      note({ tool: part.name, input: part.input });
      if (isOwnTool(part.name)) continue;
      if (part.name !== "Bash" || !commands.includes(part.input.command)) return `the tool ${part.name}`;
    }
  }
  return undefined;
}

if (talks) {
  for await (const line of createInterface({ input: child.stdout, crlfDelay: Infinity })) {
    let reason;
    try {
      reason = wrong(JSON.parse(line));
    } catch {
      reason = "a line that is not JSON";
    }
    if (reason) {
      note({ violation: reason });
      child.kill("SIGKILL");
      console.error(`stopped, not isolated: ${reason}`);
      break;
    }
    process.stdout.write(`${line}\n`);
  }
} else {
  child.stdout.pipe(process.stdout);
}

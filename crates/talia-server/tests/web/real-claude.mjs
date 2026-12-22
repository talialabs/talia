// Stands as the sandbox's `claude` when the walk runs with the real one
// (`open --real-claude`). It starts the installed CLI with a login and nothing
// else of the user's setup, and reads along: the CLI is killed before the server
// sees a line if an MCP server, a plugin that does not ship with the CLI, a hook,
// another model or another command than the walk asks for turns up.
//
// argv: a JSON file `{ program, configDir, model, commands, log }`, then what the
// server passes to `claude`.
import { spawn } from "node:child_process";
import { appendFileSync, readFileSync } from "node:fs";
import { createInterface } from "node:readline";

const [file, ...given] = process.argv.slice(2);
const { program, configDir, model, commands, log } = JSON.parse(readFileSync(file, "utf8"));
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
const talks = given.some((arg) => arg.startsWith("--input-format"));
const asks = ["--version", "-v", "auth"].includes(given[0]);
if (!talks && !asks) {
  note({ refused: given.map((arg) => arg.slice(0, 60)) });
  console.error("this call is not part of the walk");
  process.exit(1);
}
if (talks) args.unshift("--strict-mcp-config", "--setting-sources=project", "--include-hook-events");
note({ start: talks ? args.map((arg) => arg.slice(0, 120)) : given });

const child = spawn(program, args, { env, stdio: ["pipe", "pipe", "inherit"] });
process.stdin.pipe(child.stdin);
child.stdin.on("error", () => {});
for (const signal of ["SIGTERM", "SIGINT", "SIGHUP"]) process.on(signal, () => child.kill(signal));
child.on("exit", (code, signal) => {
  note({ exit: code, signal });
  process.exitCode = code ?? 1;
  process.stdin.destroy();
});

/** What is wrong with a line of the CLI, if anything. */
function wrong(message) {
  if (message.type === "system" && message.subtype === "init") {
    const servers = (message.mcp_servers ?? []).map((server) => server.name);
    const foreign = (message.plugins ?? [])
      .filter((plugin) => plugin.path !== "builtin" || !plugin.source?.endsWith("@builtin"))
      .map((plugin) => plugin.name);
    note({ init: { model: message.model, permissionMode: message.permissionMode, servers, foreign, builtin: message.plugins?.length } });
    if (servers.length > 0) return `MCP servers: ${servers}`;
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

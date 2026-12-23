// Writes expected/mcp_sign_in.json: the name the web app's own code shows for an MCP server.
// Needs `. scripts/upstream-env.sh`, then `node mcp_sign_in.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const git = (...args) => execFileSync("git", ["-C", upstream, ...args], { maxBuffer: 1 << 28 });
const source = git("show", `${WEB}:packages/client-runtime/src/work-log/presentation.ts`).toString("utf8");

const NAMES = [
  "logs", "  logs  ", "", "plugin:vercel:vercel", "plugin:a:b:c", "plugin:sentry", "plugin: sentry",
  "plugin::sentry", "plugin:a: b", "plugin:a:b ", "  plugin:a:  ", "plugin:", "plugin:a:", "Plugin:a:b",
  "my plugin:a:b", "plugin:a b:c", "claude_ai_Linear",
];

const dir = mkdtempSync(join(tmpdir(), "mcp-sign-in-"));
try {
  writeFileSync(join(dir, "name.ts"),
    source.match(/^export function formatMcpServerDisplayName\b[\s\S]*?\n}\n/m)[0]);
  const { formatMcpServerDisplayName } = await import(join(dir, "name.ts"));
  mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
  writeFileSync(new URL("expected/mcp_sign_in.json", import.meta.url),
    `${JSON.stringify(NAMES.map((name) => [name, formatMcpServerDisplayName(name)]), null, 1)}\n`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}

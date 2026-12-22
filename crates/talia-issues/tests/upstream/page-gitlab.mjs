// The `glab` that the browser step of the GitLab issues runs: the invented
// project of `gitlab-fixtures.mjs`, written into the sandbox's programs.

import { chmodSync, existsSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

export const GITLAB = {
  remote: "git@gitlab.com:acme/group/app.git",
  row: "Issue 7",
  body: "Body 7.",
  remark: "Second",
  said: "A word from the walk",
};

/** Puts `glab` into `bin`; each run adds its arguments to `log`. */
export function writeGlab(bin, log) {
  const fixtures = new URL("./gitlab-fixtures.mjs", import.meta.url).href;
  const tool = join(bin, "glab");
  writeFileSync(
    tool,
    `#!${process.execPath}
const { appendFileSync, readFileSync } = require("node:fs");
const args = process.argv.slice(2);
if (args[0] !== "api") process.exit(1);
const stdin = args.includes("--input") ? readFileSync(0, "utf8") : null;
appendFileSync(${JSON.stringify(log)}, JSON.stringify(args) + "\\n");
import(${JSON.stringify(fixtures)}).then(({ glab }) => {
  const reply = glab(args, stdin);
  let out = typeof reply.body === "string" ? reply.body : JSON.stringify(reply.body ?? null);
  if (args.includes("--include")) {
    const next = reply.next === undefined ? "" : "X-Next-Page: " + (reply.next ?? "") + "\\r\\n";
    out = "HTTP/2.0 200 OK\\r\\n" + next + "\\r\\n" + out;
  }
  process.stderr.write(reply.stderr ?? "");
  process.stdout.write(out);
  process.exitCode = reply.code ?? 0;
});
`,
  );
  chmodSync(tool, 0o755);
}

/** The requests `glab` made so far: method and path. */
export function glabRuns(log) {
  if (!existsSync(log)) return [];
  const lines = readFileSync(log, "utf8").split("\n").filter(Boolean);
  return lines.map((line) => {
    const args = JSON.parse(line);
    const method = args.includes("--method") ? args[args.indexOf("--method") + 1] : "GET";
    return `${method} ${args[1].split("?")[0]}`;
  });
}

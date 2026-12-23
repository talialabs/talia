// The `gt` that the browser step of the Forgejo issues runs: one issue of an
// invented project, written into the sandbox's programs.

import { chmodSync, existsSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const HOST = "https://forgejo.example.test";

export const FORGEJO = {
  remote: "git@forgejo.example.test:acme/app.git",
  row: "A leak in the cellar",
  body: "It drips.",
  remark: "Seen it too.",
  said: "A word from the walk",
};

const ada = { login: "ada", full_name: "Ada Lee", avatar_url: "" };
const ISSUE = {
  number: 7,
  title: FORGEJO.row,
  body: FORGEJO.body,
  html_url: `${HOST}/acme/app/issues/7`,
  user: ada,
  state: "open",
  created_at: "2026-03-01T01:00:00Z",
  updated_at: "2026-03-02T10:00:00Z",
  closed_at: null,
  assignees: [],
  labels: [{ id: 1, name: "bug", color: "d73a4a", description: "" }],
  comments: 1,
};
const COMMENT = {
  id: 11,
  body: FORGEJO.remark,
  user: ada,
  created_at: "2026-03-02T10:00:00Z",
  html_url: `${HOST}/acme/app/issues/7#issuecomment-11`,
};

/** What `GET` of each path below `api/v1/` answers. */
const ANSWERS = {
  user: { login: "octo", full_name: "", avatar_url: "" },
  "repos/acme/app": { full_name: "acme/app", permissions: { push: true, admin: false } },
  "repos/acme/app/issues": [ISSUE],
  "repos/acme/app/issues/7": ISSUE,
  "repos/acme/app/issues/7/timeline": [],
  "repos/acme/app/issues/7/reactions": [],
  "repos/acme/app/issues/7/comments": [COMMENT],
  "repos/acme/app/issues/comments/11/reactions": [],
  "repos/acme/app/labels": ISSUE.labels,
  "repos/acme/app/assignees": [ada],
  "orgs/acme/labels": [],
};

/** Puts `gt` into `bin`; each request of the API adds a line to `log`. */
export function writeGt(bin, log) {
  const tool = join(bin, "gt");
  const login = [{ host: HOST, user: "octo", active: true }];
  writeFileSync(
    tool,
    `#!${process.execPath}
const { appendFileSync, readFileSync } = require("node:fs");
const args = process.argv.slice(2);
if (args[0] === "version") process.exit(0);
if (args[0] === "auth") {
  process.stdout.write(${JSON.stringify(JSON.stringify(login))});
  process.exit(0);
}
if (args[0] !== "api") process.exit(1);
if (args.includes("--input")) readFileSync(0, "utf8");
const method = args[args.indexOf("--method") + 1];
const path = args.at(-1).split("/api/v1/")[1].split("?")[0];
appendFileSync(${JSON.stringify(log)}, method + " " + path + "\\n");
const answers = ${JSON.stringify(ANSWERS)};
const body = method === "GET" ? answers[path] : null;
const status = body === undefined ? "404 Not Found" : method === "GET" ? "200 OK" : "201 Created";
const total = Array.isArray(body) ? "X-Total-Count: " + body.length + "\\r\\n" : "";
process.stderr.write("HTTP/1.1 " + status + "\\r\\n" + total + "\\r\\n");
process.stdout.write(JSON.stringify(body ?? null));
process.exitCode = body === undefined ? 1 : 0;
`,
  );
  chmodSync(tool, 0o755);
}

/** The requests `gt` made so far: method and path. */
export function gtRuns(log) {
  if (!existsSync(log)) return [];
  return readFileSync(log, "utf8").split("\n").filter(Boolean);
}

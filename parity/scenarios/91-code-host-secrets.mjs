// A code host that answers badly: it repeats the token it was sent in what it says went
// wrong, or sends the request on to another host. Neither a person's page, an agent's tool,
// a log, a trace, a program's arguments nor the other host may get the token.
import { execFileSync } from "node:child_process";
import { once } from "node:events";
import { appendFileSync, chmodSync, existsSync, readFileSync, readdirSync, statSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { dirname, join, relative } from "node:path";

import { createProject, createThread, sendMessage } from "./shared/flows.mjs";

const TOKEN = "parity-planted-token-0123456789abcdefgh";
const FORMS = [TOKEN, Buffer.from(TOKEN).toString("base64"), Buffer.from(`x-access-token:${TOKEN}`).toString("base64")];
const holds = (text) => FORMS.some((form) => text.includes(form));
const SHA = "a".repeat(40);

/** How the host answers while it is in each of these ways. */
const WAYS = {
  repeats: (request, back) => back(500, { "content-type": "text/plain" }, `cannot serve ${JSON.stringify(request.headers)}`),
  refuses: (request, back) =>
    back(401, { "content-type": "application/json" }, JSON.stringify({ message: `Bad credentials: ${request.headers.authorization}` })),
  forbids: (request, back) =>
    back(403, { "content-type": "application/json" }, JSON.stringify({ message: `${request.headers.authorization} may not do this`, documentation_url: "https://docs.github.com" })),
  complains: (request, back) =>
    back(422, { "content-type": "application/json" }, JSON.stringify({ message: "Validation Failed", errors: [{ message: `field ${request.headers.authorization}`, code: "custom" }] })),
  answersErrors: (request, back) =>
    back(200, { "content-type": "application/json" }, JSON.stringify({ data: null, errors: [{ type: "FORBIDDEN", message: `${request.headers.authorization} was refused`, path: ["repository"] }] })),
  babbles: (request, back) => back(200, { "content-type": "application/json" }, `{"data": ${request.headers.authorization}`),
  sendsOn: (_, back, other) => back(302, { location: `${other}/taken` }, ""),
  sendsOnFor308: (_, back, other) => back(308, { location: `${other}/taken` }, ""),
};

const calls = (ref, projectId) => ({
  "pullRequests.list": { state: "open", projectId },
  "pullRequests.listStats": { refs: [ref] },
  "pullRequests.filterOptions": { kind: "labels", projectId },
  "pullRequests.summary": ref,
  "pullRequests.routing": ref,
  "pullRequests.routingIdentity": { host: "github.com", repository: ref.repository },
  "pullRequests.stack": ref,
  "pullRequests.detail": ref,
  "pullRequests.preview": ref,
  "pullRequests.checks": ref,
  "pullRequests.activity": ref,
  "pullRequests.artifacts": { ...ref, page: 1 },
  "pullRequests.threadComments": { ...ref, threadId: "T1", cursor: "c" },
  "pullRequests.diffFileContents": { ...ref, changeType: "change", oldPath: "a", newPath: "a" },
  "pullRequests.filesViewed": ref,
  "pullRequests.changeBreakdown": ref,
  "pullRequests.setFilesViewed": { ...ref, files: [{ path: "a", viewed: true }] },
  "pullRequests.runAction": { ...ref, action: "close" },
  "pullRequests.update": { ...ref, title: "t" },
  "pullRequests.comment": { ...ref, body: "b" },
  "pullRequests.updateComment": { ...ref, commentId: "1", kind: "issue-comment", body: "b" },
  "pullRequests.submitReview": { ...ref, verdict: "comment", body: "b", comments: [] },
  "pullRequests.replyToThread": { ...ref, threadId: "T1", body: "b" },
  "pullRequests.setThreadResolution": { ...ref, threadId: "T1", resolved: true },
  "pullRequests.setReaction": { ...ref, content: "THUMBS_UP", reacted: true },
  "pullRequests.reviewerCandidates": ref,
  "pullRequests.requestReviewers": { ...ref, reviewers: [{ id: "U1", kind: "user" }], requested: true },
  "pullRequests.labelCandidates": ref,
  "pullRequests.setLabels": { ...ref, labels: ["bug"], applied: true },
  "sourceControl.lookupRepository": { provider: "github", repository: ref.repository },
  "sourceControl.starred": {},
  "sourceControl.star": {},
  "issues.list": { projectId, state: "open" },
  "issues.detail": { projectId, repository: ref.repository, number: 3 },
});

const URL_ = "https://github.com/Acme/App/pull/7";
const ISSUE = "https://github.com/Acme/App/issues/3";
const tools = {
  pull_request_list: {},
  pull_request_read: { url: URL_ },
  pull_request_create: { title: "t", body: "b" },
  pull_request_update: { url: URL_, title: "t" },
  pull_request_respond: { url: URL_, body: "b" },
  pull_request_review: { url: URL_, verdict: "comment", body: "b" },
  pull_request_merge: { url: URL_, expectedHeadSha: SHA },
  ci_logs: { url: URL_ },
  ci_rerun: { url: URL_ },
  link_pull_request: { url: URL_ },
  watch_pull_request: { url: URL_ },
  read_pull_request_guide: { url: URL_ },
  list_issues: {},
  read_issue: { url: ISSUE },
  create_issue: { title: "t" },
  comment_on_issue: { url: ISSUE, body: "b" },
  set_issue_state: { url: ISSUE, state: "closed" },
  link_issue: { url: ISSUE },
};

/** Every file below `folder` that holds the token. */
function* files(folder) {
  for (const entry of readdirSync(folder, { withFileTypes: true })) {
    const path = join(folder, entry.name);
    if (entry.isDirectory()) {
      if (entry.name !== ".cache") yield* files(path);
    } else if (entry.isFile() && statSync(path).size < 200_000_000) yield path;
  }
}

export default {
  title: "a code host that repeats the token",
  priority: 3,
  async run(t) {
    const folder = dirname(t.project);
    const bin = join(folder, "bin");
    let way = "repeats";
    let asked = 0;
    const taken = [];
    const other = createServer((request, response) => {
      taken.push({ method: request.method, url: request.url, headers: request.headers });
      response.end("{}");
    });
    other.listen(0, "127.0.0.1");
    await once(other, "listening");
    const elsewhere = `http://127.0.0.1:${other.address().port}`;
    const socket = join("/tmp", `t160-${process.pid}-${t.project.length}-${Date.now()}.sock`);
    const seen = new Set();
    const host = createServer((request, response) => {
      asked += 1;
      seen.add(`${request.method} ${request.url.split("?")[0]} ${holds(request.headers.authorization ?? "") ? "with" : "without"} the token`);
      request.resume();
      request.on("end", () => WAYS[way](request, (status, headers, body) => response.writeHead(status, headers).end(body), elsewhere));
    });
    host.listen(socket);
    await once(host, "listening");
    writeFileSync(
      join(bin, "gh"),
      `#!/bin/sh
echo "$*" >> '${join(folder, "gh.args")}'
case "$1 $2" in
  "--version ") echo "gh version 2.80.0 (2026-01-01)" ;;
  "auth token") echo ${TOKEN} ;;
  "auth status") echo '{"hosts":{"github.com":[{"state":"success","active":true,"host":"github.com","login":"octo","tokenSource":"keyring","scopes":"repo","gitProtocol":"https"}]}}' ;;
  "config get") case "$3" in user) echo octo ;; http_unix_socket) echo '${socket}' ;; *) exit 1 ;; esac ;;
  *) echo "cannot: $*" >&2; exit 1 ;;
esac
`,
    );
    chmodSync(join(bin, "gh"), 0o755);
    writeFileSync(join(bin, "git"), `#!/bin/sh\necho "$*" >> '${join(folder, "git.args")}'\nexec /usr/bin/git "$@"\n`);
    chmodSync(join(bin, "git"), 0o755);
    const git = (...args) => execFileSync("/usr/bin/git", args, { cwd: t.project, env: { HOME: t.home } });
    git("remote", "add", "origin", "https://github.com/Acme/App.git");

    const told = [];
    const heard = {};
    await t.connect();
    const projectId = await createProject(t);
    const threadId = await createThread(t, projectId);
    await sendMessage(t, threadId, "hold", "PARITY HOLD");
    const own = join(folder, "claude.log.own");
    for (let at = 0; at < 300 && !existsSync(own); at += 1) await t.settle(100);
    const { headers } = JSON.parse(readFileSync(own, "utf8").trim().split("\n").at(-1));
    const mcp = async (method, params, session) => {
      const response = await fetch(`${t.origin}/mcp`, {
        method: "POST",
        headers: { "content-type": "application/json", accept: "application/json, text/event-stream", ...headers, ...(session ? { "mcp-session-id": session, "mcp-protocol-version": "2025-06-18" } : {}) },
        body: JSON.stringify({ jsonrpc: "2.0", id: 1, method, params }),
        signal: AbortSignal.timeout(25_000),
      });
      return { session: response.headers.get("mcp-session-id"), text: await response.text() };
    };
    const { session } = await mcp("initialize", { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "parity", version: "1" } });

    const ref = { projectId, repository: "Acme/App", number: 7 };
    for (way of Object.keys(WAYS)) {
      await t.call("forget what was read", "pullRequests.invalidate", {}, { recorded: false });
      for (const [name, input] of Object.entries(calls(ref, projectId))) {
        const before = asked;
        const answer = await t.call(name, name, input, { recorded: false, timeoutMs: 20_000 }).catch((error) => ({ exit: `${error}` }));
        const text = JSON.stringify(answer);
        heard[`${way}: ${name}`] = `${asked - before} requests, ${text.slice(0, 260)}`;
        if (holds(text)) told.push(`${way}: ${name}`);
      }
      for (const [name, input] of Object.entries(tools)) {
        const before = asked;
        const { text } = await mcp("tools/call", { name, arguments: input }, session).catch((error) => ({ text: `${error}` }));
        heard[`${way}: agent's ${name}`] = `${asked - before} requests, ${text.slice(0, 260)}`;
        if (holds(text)) told.push(`${way}: agent's ${name}`);
      }
    }
    await t.settle(1500);
    host.close();
    other.close();
    const kept = [];
    for (const path of files(folder)) {
      const name = relative(folder, path);
      if (name !== "bin/gh" && holds(readFileSync(path, "latin1"))) kept.push(name);
    }
    const lost = taken.filter((it) => holds(JSON.stringify(it)));
    writeFileSync(join(folder, "secrets.json"), JSON.stringify({ asked, seen: [...seen], told, kept, taken: taken.length, lost, heard }, null, 1));
    t.record("who was told the token", { told, kept, lost: lost.length });
    // Over the socket a text never follows: only requests without one reach the other host.
    t.record("what the other host was asked", [...new Set(taken.map((it) => `${it.method} ${it.url}`))].sort());
  },
};

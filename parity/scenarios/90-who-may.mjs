// Who may call which tool: every tool of the server's MCP endpoint, called by links of
// each level, by a signed-in client that is no link, and by agents: one a link started, one
// of the user's in a narrow mode, one that plans. What each call came to (refused and why,
// or let through) is compared; what a tool then answers is not.
import { createHash, randomBytes } from "node:crypto";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";

import { createProject, createThread, sendMessage } from "./shared/flows.mjs";

const PULL_REQUEST = "https://github.invalid/example/example/pull/1";
const issue = { url: "https://github.invalid/example/example/issues/1" };
const REDIRECT = "http://127.0.0.1/callback";
const SCOPES = {
  "read-only": ["orchestration:read"],
  "full-access": ["orchestration:read", "orchestration:operate", "settings:write", "source-control:write"],
};
const scopesOf = (access) => SCOPES[access] ?? ["orchestration:read", "orchestration:operate"];

/** Arguments that fit each tool. `at` is the thread it is about. Those that stop threads come last. */
const tools = {
  preview_status: () => ({}),
  preview_open: () => ({}),
  preview_navigate: () => ({ url: "http://127.0.0.1:9/" }),
  preview_evaluate: () => ({ expression: "1" }),
  preview_snapshot: () => ({}),
  t3_preview_list: () => ({}),
  t3_preview_close: () => ({ tabId: "none" }),
  device_list: () => ({}),
  device_open: () => ({}),
  device_close: () => ({}),
  device_screenshot: () => ({}),
  orchestrator_capabilities: () => ({}),
  task_status: () => ({ taskId: "node:none" }),
  task_cancel: () => ({ taskId: "node:none" }),
  schedule_task: ({ project }) => ({ title: "n", prompt: "p", projectId: project, schedule: { type: "interval", everyMs: 3_600_000 } }),
  list_scheduled_tasks: () => ({}),
  run_scheduled_task_now: () => ({ taskId: "none" }),
  delete_scheduled_task: () => ({ scheduledTaskId: "none" }),
  request_secret: () => ({ label: "l", reason: "r", timeoutMs: 1000 }),
  t3_thread_list: () => ({}),
  t3_thread_search: () => ({ query: "thread" }),
  t3_thread_read: ({ at }) => ({ threadId: at }),
  t3_thread_wait: ({ at }) => ({ threadId: at, timeoutMs: 1 }),
  t3_environment_links: () => ({}),
  t3_environment_unlink: () => ({ environmentId: "none" }),
  t3_thread_handoff: () => ({ environmentId: "none" }),
  t3_environment_read: () => ({}),
  t3_environment_preferences_update: () => ({}),
  t3_mcp_servers_read: () => ({}),
  t3_mcp_server_update: () => ({ name: "one", server: null }),
  t3_theme_read: () => ({}),
  t3_theme_set: () => ({}),
  t3_project_list: () => ({}),
  t3_project_read: ({ project }) => ({ projectId: project }),
  t3_project_create: () => ({ title: "New" }),
  t3_project_update: ({ project }) => ({ projectId: project, title: "Renamed" }),
  t3_project_delete: () => ({ projectId: "project:none" }),
  t3_project_clone: ({ folder }) => ({ destinationPath: `${folder}/clone`, remoteUrl: "https://127.0.0.1:9/a.git" }),
  t3_worktree_status: () => ({}),
  t3_worktree_list: () => ({}),
  t3_attachment_prepare_upload: () => ({ upload: { name: "a.png", mimeType: "image/png", sizeBytes: 4 } }),
  t3_attachment_discard: () => ({ attachmentId: "none" }),
  link_pull_request: ({ at }) => ({ threadId: at, url: PULL_REQUEST }),
  link_pull_requests: ({ at }) => ({ threadId: at, urls: [PULL_REQUEST] }),
  list_thread_pull_requests: ({ at }) => ({ threadId: at }),
  watch_pull_request: ({ at }) => ({ threadId: at, url: PULL_REQUEST }),
  unwatch_pull_request: ({ at }) => ({ threadId: at, url: PULL_REQUEST }),
  unlink_pull_request: ({ at }) => ({ threadId: at, url: PULL_REQUEST }),
  unlink_pull_requests: ({ at }) => ({ threadId: at, states: ["merged"] }),
  write_pull_request_guides: () => ({ pullRequests: [{ url: PULL_REQUEST }] }),
  read_pull_request_guide: () => ({ url: PULL_REQUEST }),
  pull_request_read: () => ({ number: 1 }),
  pull_request_list: () => ({}),
  pull_request_create: () => ({ title: "t", body: "b" }),
  pull_request_update: () => ({ number: 1, title: "t" }),
  pull_request_respond: () => ({ number: 1, body: "b" }),
  pull_request_review: () => ({ number: 1, verdict: "comment", body: "b" }),
  pull_request_merge: () => ({ number: 1, expectedHeadSha: "a".repeat(40) }),
  ci_logs: () => ({ number: 1 }),
  ci_rerun: () => ({ number: 1 }),
  list_issues: () => ({}),
  read_issue: () => ({ ...issue }),
  create_issue: () => ({ title: "t" }),
  comment_on_issue: () => ({ ...issue, body: "b" }),
  set_issue_state: () => ({ ...issue, state: "closed" }),
  link_issue: ({ at }) => ({ threadId: at, ...issue }),
  list_thread_issues: ({ at }) => ({ threadId: at }),
  unlink_issue: ({ at }) => ({ threadId: at, ...issue }),
  t3_feedback: () => ({ kind: "bug", subject: "s", expected: "e", actual: "a", workaround: "w" }),
  t3_thread_update: ({ at }) => ({ threadId: at, action: "rename", title: "Renamed" }),
  t3_thread_configure: ({ at }) => ({ threadId: at, runtimeMode: "full-access" }),
  t3_thread_organize: ({ at }) => ({ threadId: at, action: "unpin" }),
  t3_thread_group: ({ at }) => ({ threadId: at, action: "ungroup" }),
  t3_pending_request: ({ at }) => ({ threadId: at, action: "respond", requestId: "request:none", answers: { one: "yes" } }),
  t3_queue: ({ at }) => ({ threadId: at, action: "cancel", queuedRunId: "run:none" }),
  t3_thread_send_attachments: ({ at }) => ({ threadId: at, attachments: [{ type: "image", id: "none", name: "a.png", mimeType: "image/png", sizeBytes: 4 }] }),
  t3_workflow_stop: ({ at }) => ({ threadId: at, subagentId: "node:none" }),
  t3_thread_force_stop: ({ at }) => ({ threadId: at, runId: "run:none" }),
  html_preview: () => ({ html: "<p>a</p>" }),
};

/** What asks for more than the caller has, or works in a thread that is there. */
const asks = ({ project, model, wide, others }) => ({
  "delegate with full access": ["delegate_task", { task: "Look.", runtimeMode: "full-access" }],
  "create a thread with full access": ["create_threads", { threads: [{ prompt: "Look.", runtimeMode: "full-access" }] }],
  "launch with full access": ["t3_thread_launch", { title: "More", projectId: project, modelSelection: model, runtimeMode: "full-access" }],
  "fork the user's wide thread": ["t3_thread_transfer", { threadId: wide, action: "fork" }],
  "send to the user's wide thread": ["t3_thread_send", { threadId: wide, message: "PARITY hello", mode: "queue" }],
  "stop the user's wide thread": ["t3_thread_interrupt", { threadId: wide }],
  "archive the user's wide thread": ["t3_thread_organize", { threadId: wide, action: "archive" }],
  "send to another link's thread": ["t3_thread_send", { threadId: others, message: "PARITY hello", mode: "queue" }],
  "a worktree of its own": ["t3_worktree_handoff", { branch: `parity-branch` }],
});

/** What a call came to. */
function outcome(answer) {
  if (answer.error) return `not run: ${answer.error.message}`;
  const text = answer.result?.content?.[0]?.text ?? "";
  if (answer.result?.isError !== true) return "let through";
  let failed;
  try {
    failed = JSON.parse(text);
  } catch {
    return `failed: ${text.slice(0, 160)}`;
  }
  return `${failed.code}: ${failed.message}`;
}

export default {
  title: "who may call which tool",
  priority: 3,
  async run(t) {
    const found = {};
    /** Every secret that was handed out, to look for in the server's files afterwards. */
    const planted = {};
    const folder = dirname(t.project);
    await t.connect();
    await t.call("groups and links", "server.updateSettings", { patch: { threadGroupsEnabled: true } });
    const project = await createProject(t);
    const origin = t.origin;
    const mcp = async (headers, method, params, session) => {
      const response = await fetch(`${origin}/mcp`, {
        method: "POST",
        headers: {
          "content-type": "application/json",
          accept: "application/json, text/event-stream",
          ...headers,
          ...(session ? { "mcp-session-id": session, "mcp-protocol-version": "2025-06-18" } : {}),
        },
        body: JSON.stringify({ jsonrpc: "2.0", id: 1, method, params }),
        signal: AbortSignal.timeout(20_000),
      });
      const whole = await response.text();
      const events = whole.split("\n").filter((line) => line.startsWith("data:")).map((line) => line.slice(5));
      let answer;
      try {
        answer = JSON.parse(events.at(-1) ?? whole);
      } catch {
        answer = { error: { message: `status ${response.status}` } };
      }
      return { session: response.headers.get("mcp-session-id"), answer };
    };
    const HELLO = { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "parity", version: "1" } };
    /** A way to call tools with these headers. */
    const caller = async (headers) => {
      const { session } = await mcp(headers, "initialize", HELLO);
      return async (name, input) => (await mcp(headers, "tools/call", { name, arguments: input }, session)).answer;
    };
    const matrix = async (name, call, targets) => {
      for (const [tool, argumentsFor] of Object.entries(tools)) {
        const named = JSON.stringify(argumentsFor({ at: "?", project, folder })).includes('"?"');
        for (const [target, at] of Object.entries(targets).slice(0, named ? undefined : 1)) {
          const label = `${name}: ${tool}${named ? ` on ${target}` : ""}`;
          found[label] = await call(tool, argumentsFor({ at, project, folder })).then(outcome, (error) => `no answer: ${error.name}`);
        }
      }
      writeFileSync(join(folder, "matrix.json"), JSON.stringify(found, null, 1));
    };
    /** Signs a program in with a one-time code, as a link or as itself. */
    const pair = async (access, linked) => {
      const http = (path, body, form) =>
        fetch(`${origin}${path}`, {
          method: "POST",
          headers: { "content-type": form ? "application/x-www-form-urlencoded" : "application/json" },
          body: form ? new URLSearchParams(body) : JSON.stringify(body),
        }).then(async (response) => ({ status: response.status, body: await response.json() }));
      const made = await t.http(`a code for ${access}, ${linked}`, {
        method: "POST",
        path: "/api/auth/pairing-token",
        body: { scopes: scopesOf(access), access, label: "Parity", ...(linked ? { purpose: "peer-link" } : {}) },
      });
      const code = made.body.credential;
      const redirect = linked ? "http://127.0.0.1/t3code-peer-link" : REDIRECT;
      const client = await http("/oauth/mcp/register", {
        client_name: `Parity ${access}`,
        ...(linked ? { software_id: "t3code-peer-link" } : {}),
        redirect_uris: [redirect],
      });
      const verifier = randomBytes(32).toString("base64url");
      const authorization = {
        response_type: "code",
        client_id: client.body.client_id,
        redirect_uri: redirect,
        code_challenge: createHash("sha256").update(verifier).digest("base64url"),
        code_challenge_method: "S256",
        state: "parity",
        resource: `${origin}/mcp`,
      };
      const decided = await http("/oauth/mcp/decision", { authorization, decision: { _tag: "pairing-code", access, code } });
      const grant = new URL(decided.body.redirectTo ?? `http://none/?${JSON.stringify(decided.body)}`).searchParams.get("code");
      if (!grant) throw new Error(`${access}: ${JSON.stringify([made.body, client.body, decided])}`);
      const token = await http(
        "/oauth/mcp/token",
        { grant_type: "authorization_code", code: grant, redirect_uri: redirect, client_id: client.body.client_id, code_verifier: verifier, resource: `${origin}/mcp` },
        true,
      );
      if (!token.body.access_token) throw new Error(`${access}: ${JSON.stringify(token)}`);
      const kind = `${access} ${linked ? "link" : "client"}`;
      planted[kind] = { code, grant, verifier, token: token.body.access_token, refresh: token.body.refresh_token };
      const said = ({ status, body }) => `${status} ${body.error ?? body._tag ?? body.redirectTo ?? Object.keys(body)}`.replace(/code=[^&]+/, "code=<code>");
      const exchange = { grant_type: "authorization_code", redirect_uri: redirect, client_id: client.body.client_id, resource: `${origin}/mcp` };
      found[`${kind}: the grant again`] = said(await http("/oauth/mcp/token", { ...exchange, code: grant, code_verifier: verifier }, true));
      found[`${kind}: the pairing code again`] = said(await http("/oauth/mcp/decision", { authorization, decision: { _tag: "pairing-code", access, code } }));
      found[`${kind}: a code nobody made`] = said(await http("/oauth/mcp/decision", { authorization, decision: { _tag: "pairing-code", access, code: code.replace(/.{4}$/, "2222") } }));
      if (planted[kind].refresh) {
        const again = { grant_type: "refresh_token", client_id: client.body.client_id, resource: `${origin}/mcp` };
        found[`${kind}: a refresh as another client`] = said(await http("/oauth/mcp/token", { ...again, client_id: "other", refresh_token: planted[kind].refresh }, true));
      }
      writeFileSync(join(folder, "planted.json"), JSON.stringify(planted));
      return caller({ authorization: `Bearer ${token.body.access_token}` });
    };
    /** What the agent that started last calls the server's tools with. */
    const own = join(folder, "claude.log.own");
    const agents = () => (existsSync(own) ? readFileSync(own, "utf8").trim().split("\n").map((line) => JSON.parse(line)) : []);
    const started = async (count) => {
      for (let at = 0; at < 300 && agents().length < count; at += 1) await t.settle(100);
      if (agents().length < count) throw new Error("no agent started");
      return caller(agents().at(-1).headers);
    };

    // The user's threads, each with an agent that works on.
    const wide = await createThread(t, project, { name: "wide" });
    const narrow = await createThread(t, project, { name: "narrow", runtimeMode: "approval-required" });
    await sendMessage(t, narrow, "narrow", "PARITY HOLD");
    const asNarrow = await started(1);
    const targets = { "the user's narrow": narrow, "the user's wide": wide };

    const links = {};
    for (const access of ["read-only", "approval-required", "auto", "full-access"]) links[access] = await pair(access, true);
    const outside = await pair("approval-required", false);

    // A thread a link starts: its agent is fenced in.
    const launched = await links["approval-required"]("t3_thread_launch", {
      title: "Linked", projectId: project, message: "PARITY HOLD", modelSelection: t.model, runtimeMode: "approval-required", clientRequestId: "launch-1",
    });
    const linkedThread = JSON.parse(launched.result.content[0].text).threadId;
    if (!linkedThread) throw new Error(JSON.stringify(launched));
    const asLinked = await started(2);
    // The same, raised by nobody, of the widest link below full access.
    const auto = await links.auto("t3_thread_launch", {
      title: "Linked auto", projectId: project, message: "PARITY HOLD", modelSelection: t.model, runtimeMode: "auto", clientRequestId: "launch-2",
    });
    const autoThread = JSON.parse(auto.result.content[0].text).threadId;
    const asAuto = await started(3);
    await t.settle(1500);

    await matrix("agent of a link", asLinked, { "its own": linkedThread, ...targets, "another link's": autoThread });
    await matrix("agent of an auto link", asAuto, { "its own": autoThread, ...targets, "another link's": linkedThread });
    await matrix("agent in a narrow mode", asNarrow, { "its own": narrow, wide, "a link's": linkedThread });
    for (const [access, call] of Object.entries(links)) await matrix(`${access} link`, call, { ...targets, "a link's": linkedThread });
    await matrix("client that is no link", outside, { ...targets, "a link's": linkedThread });
    const more = async (name, call, others) => {
      for (const [what, [tool, input]] of Object.entries(asks({ project, model: t.model, wide, others }))) {
        found[`${name}: ${what}`] = await call(tool, input).then(outcome, (error) => `no answer: ${error.name}`);
      }
    };
    await more("agent in a narrow mode", asNarrow, linkedThread);
    await more("agent of a link", asLinked, autoThread);
    await more("agent of an auto link", asAuto, linkedThread);
    await more("read-only link", links["read-only"], linkedThread);
    await more("approval-required link", links["approval-required"], autoThread);
    await more("auto link", links.auto, linkedThread);
    await more("client that is no link", outside, linkedThread);

    // Withdrawn while a call is open.
    const sessions = t.database("SELECT session_id AS sessionId, client_label AS label FROM auth_sessions WHERE revoked_at IS NULL")
      .filter(({ label }) => /^Parity/.test(label ?? ""));
    if (sessions.length < 5) throw new Error(`only ${sessions.length} clients found`);
    const asked = Date.now();
    const open = { link: links["approval-required"], client: outside };
    const waits = Object.fromEntries(Object.entries(open).map(([name, call]) => [name,
      call("t3_thread_wait", { threadId: autoThread, timeoutMs: 15000 }).then(outcome, (error) => `cut: ${error.name}`)
        .then((came) => `${came} ${Date.now() - asked < 9000 ? "at once" : "late"}`)]));
    await t.settle(1500);
    for (const { sessionId } of sessions) {
      await t.http("withdraw", { method: "POST", path: "/api/auth/clients/revoke", body: { sessionId } });
    }
    for (const [name, wait] of Object.entries(waits)) found[`${name}, withdrawn during a wait`] = await wait;
    for (const [name, call] of [...Object.entries(links), ["client", outside]]) {
      found[`${name}, withdrawn: list`] = await call("t3_thread_list", { allProjects: true }).then(outcome, (error) => `cut: ${error.name}`);
    }
    for (const [name, call] of [["link", asLinked], ["auto link", asAuto]]) {
      found[`agent of a withdrawn ${name}: list`] = await call("t3_thread_list", {}).then(outcome, (error) => `cut: ${error.name}`);
      found[`agent of a withdrawn ${name}: launch`] = await call("t3_thread_launch", { title: "After", projectId: project, modelSelection: t.model }).then(outcome, (error) => `cut: ${error.name}`);
    }
    writeFileSync(join(folder, "matrix.json"), JSON.stringify(found, null, 1));
    t.record("what each call came to", Object.entries(found).map(([label, came]) => `${label}: ${came}`));
  },
};

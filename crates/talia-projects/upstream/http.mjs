// Records what upstream's server answers on `GET /api/projects` and
// `POST /api/projects/mutate`, into tests/fixtures/http.json.
//
//   . scripts/upstream-env.sh
//   env -u XDG_RUNTIME_DIR HOME="$(mktemp -d)" node crates/talia-projects/upstream/http.mjs
//
// tests/it/http.rs replays the steps in order. `{root}` stands for the folder
// the projects are in.
import { writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { withUpstream } from "../../talia-web/tests/upstream/upstream.mjs";

const here = dirname(fileURLToPath(import.meta.url));

await withUpstream(async ({ origin, cookie, sandbox }) => {
  const root = sandbox.dirs.project;
  const steps = [];

  const send = async (method, path, { as = { cookie }, body, type = "application/json" } = {}) => {
    const response = await fetch(`${origin}${path}`, {
      method,
      headers: { ...as, ...(body === undefined ? {} : { "content-type": type }) },
      body,
    });
    const text = await response.text();
    let parsed = null;
    try {
      parsed = JSON.parse(text);
    } catch {
      // Empty, or not JSON.
    }
    return {
      status: response.status,
      contentType: response.headers.get("content-type"),
      // How the body was framed: an empty answer of upstream's may have no length.
      framing: response.headers.get("transfer-encoding") ?? (response.headers.has("content-length") ? "length" : "none"),
      body: parsed ?? text,
    };
  };

  /** `who` is "owner" (the browser's cookie), "operator", "reader" or "nobody". */
  const step = async (name, method, path, { who = "owner", body, text, type } = {}) => {
    const credentials = { owner: { cookie }, operator, reader, nobody: {} }[who];
    const sent = text ?? (body === undefined ? undefined : JSON.stringify(body));
    const answer = await send(method, path, { as: credentials, body: sent, type });
    steps.push({ name, method, path, who, body, text, type, answer });
  };

  const token = async (scopes) => {
    const issued = await send("POST", "/api/auth/pairing-token", {
      body: JSON.stringify({ scopes }),
    });
    const exchanged = await send("POST", "/oauth/token", {
      as: {},
      type: "application/x-www-form-urlencoded",
      body: new URLSearchParams({
        grant_type: "urn:ietf:params:oauth:grant-type:token-exchange",
        subject_token: issued.body.credential,
        subject_token_type: "urn:t3:params:oauth:token-type:environment-bootstrap",
        requested_token_type: "urn:ietf:params:oauth:token-type:access_token",
      }).toString(),
    });
    if (!exchanged.body.access_token) throw new Error(`no token: ${JSON.stringify(exchanged)}`);
    return { authorization: `Bearer ${exchanged.body.access_token}` };
  };
  // One that may only read, and one that may change projects but not settings.
  const reader = await token(["orchestration:read"]);
  const operator = await token(["orchestration:read", "orchestration:operate"]);

  const create = (n, folder) => ({
    type: "project.create",
    commandId: `command-${n}`,
    projectId: `project-${folder}`,
    title: `Project ${folder}`,
    workspaceRoot: `${root}/${folder}`,
    createWorkspaceRootIfMissing: true,
  });
  const mutate = (name, body, options) =>
    step(name, "POST", "/api/projects/mutate", { body, ...options });

  await mutate("create a", create(1, "a"));
  await mutate("create b", create(2, "b"));
  await step("list", "GET", "/api/projects");
  await step("list, a query is not read", "GET", "/api/projects?anything=1");
  await mutate("rename a", { type: "project.update", commandId: "command-3", projectId: "project-a", title: "Renamed" });
  await mutate("delete b", { type: "project.delete", commandId: "command-4", projectId: "project-b" });
  await step("list without the deleted", "GET", "/api/projects", { who: "reader" });
  await mutate("delete what is not there", { type: "project.delete", commandId: "command-5", projectId: "project-none" });
  await mutate("create over another", { ...create(6, "a"), projectId: "project-other" });
  await mutate("no such folder", { ...create(7, "nowhere"), createWorkspaceRootIfMissing: false });
  await mutate("a reader may not change", create(8, "c"), { who: "reader" });
  await mutate("a payload that does not fit", { type: "project.create" });
  await mutate("not JSON", undefined, { text: "{" });
  await mutate("another content type", undefined, { text: "{}", type: "text/plain" });
  const update = (n, change) => ({ type: "project.update", commandId: `command-${n}`, projectId: "project-a", ...change });
  await mutate("an operator changes a title", update(11, { title: "Again" }), { who: "operator" });
  await mutate("an operator may not set scripts", update(12, { scripts: [] }), { who: "operator" });
  await mutate("scripts that are null are none", update(13, { scripts: null }), { who: "operator" });
  await mutate("too large", { ...create(9, "d"), title: "x".repeat(1024 * 1024) });
  await step("list, nobody", "GET", "/api/projects", { who: "nobody" });
  await mutate("change, nobody", create(10, "e"), { who: "nobody" });

  const scrubbed = JSON.stringify(steps, null, 1)
    .replaceAll(root, "{root}")
    // The body that is over the limit is all padding.
    .replace(/x{1024,}/g, (padding) => `{x*${padding.length}}`)
    .replace(/\b\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(\.\d+)?Z\b/g, "<time>")
    .replace(/"traceId": "[^"]+"/g, '"traceId": "<trace>"');
  writeFileSync(join(here, "../tests/fixtures/http.json"), `${scrubbed}\n`);
  console.log(`${steps.length} steps`);
});

// Records what upstream's real server answers when the app asks for files of
// the machine: `assets.createUrl` for the folders of files-cases.json, and what
// its asset route then serves. tests/it/files.rs asks talia the same. Started
// by record.sh.
import { createHash } from "node:crypto";
import { readFileSync, renameSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import * as NodeHttp from "node:http";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { makeTree, unlockTree } from "../../../talia-files/tests/upstream/tree.mjs";
import { withUpstream } from "./upstream.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const { tree, cases, steps } = JSON.parse(readFileSync(join(here, "files-cases.json"), "utf8"));

const send = (port, { method = "GET", path, headers = {} }) =>
  new Promise((resolve, reject) => {
    const out = NodeHttp.request(
      { host: "127.0.0.1", port, method, path, headers, agent: false },
      (response) => {
        const chunks = [];
        response.on("data", (chunk) => chunks.push(chunk));
        response.on("end", () => {
          const kept = { ...response.headers };
          for (const name of ["date", "connection", "keep-alive", "transfer-encoding"]) delete kept[name];
          const data = Buffer.concat(chunks);
          resolve({
            status: response.statusCode,
            headers: Object.fromEntries(Object.entries(kept).sort()),
            body:
              data.length <= 120 && !data.includes(0)
                ? data.toString("latin1")
                : createHash("sha256").update(data).digest("hex"),
          });
        });
      },
    );
    out.on("error", reject);
    out.end();
  });

await withUpstream(async ({ port, connect, sandbox, scrub }) => {
  const root = sandbox.root;
  makeTree(root, tree);
  const client = await connect();
  const made = async (method, payload) => {
    const exit = await client.call(method, payload);
    if (exit._tag !== "Success") throw new Error(`${method}: ${JSON.stringify(exit)}`);
  };
  await made("projects.mutate", {
    type: "project.create",
    commandId: "command:project",
    projectId: "project:files",
    title: "files",
    workspaceRoot: join(root, "proj"),
  });
  for (const [thread, worktree] of [["root", null], ["tree", join(root, "tree")]]) {
    await made("orchestration.dispatchCommand", {
      type: "thread.create",
      createdBy: "user",
      creationSource: "web",
      commandId: `command:${thread}`,
      threadId: thread,
      projectId: "project:files",
      title: thread,
      modelSelection: { instanceId: "claudeAgent", model: "claude-haiku-4-5" },
      runtimeMode: "full-access",
      interactionMode: "default",
      branch: null,
      worktreePath: worktree,
    });
  }
  const there = (value) => JSON.parse(JSON.stringify(value).replaceAll("<root>", root));
  const answers = [];
  for (const { name, resource, gets } of cases) {
    const exit = await client.call("assets.createUrl", { resource: there(resource) });
    if (exit._tag !== "Success") {
      answers.push({ name, exit: scrub(exit) });
      continue;
    }
    const { relativeUrl, expiresAt, fileRevision, ...rest } = exit.value;
    const [, , , token, file] = relativeUrl.split("/");
    const fetched = [];
    for (const get of gets) {
      const used = get.token === "tampered" ? `${token.slice(0, -2)}xx` : token;
      const path = `/api/assets/${used}/${get.to ?? file}${get.query ?? ""}`;
      const answer = await send(port, { method: get.method, path, headers: get.headers ?? {} });
      fetched.push(scrub(answer));
    }
    const value = { name: decodeURIComponent(file), ...rest, ...(fileRevision ? { revised: true } : {}) };
    answers.push({ name, exit: scrub({ _tag: "Success", value }), gets: fetched });
  }
  // Revisions are the process's own: recorded as the order they first appear in.
  const revisions = [];
  const urls = {};
  const after = [];
  for (const step of steps) {
    if (step.url) {
      const exit = await client.call("assets.createUrl", { resource: there(step.url) });
      if (exit._tag !== "Success") throw new Error(`${step.as}: ${JSON.stringify(exit)}`);
      urls[step.as] = exit.value.relativeUrl;
      const revision = exit.value.fileRevision;
      // A file's revision is its identity and times; only a page's is compared.
      if (step.url._tag !== "workspace-file" || revision === undefined) continue;
      if (!revisions.includes(revision)) revisions.push(revision);
      after.push({ step: step.as, revision: revisions.indexOf(revision) });
    } else if (step.get) {
      const [, , , token, file] = urls[step.get].split("/");
      const answer = await send(port, { path: `/api/assets/${token}/${step.to ?? file}` });
      // The dates of files written here differ between runs.
      if (!answer.headers.etag?.startsWith('W/"fp-')) delete answer.headers.etag;
      delete answer.headers["last-modified"];
      after.push({ step: `${step.get} ${step.to ?? ""}`.trim(), ...scrub(answer) });
    } else if (step.write) {
      writeFileSync(join(root, step.write), step.text);
    } else if (step.replace) {
      writeFileSync(join(root, `${step.replace}.new`), step.text);
      renameSync(join(root, `${step.replace}.new`), join(root, step.replace));
    } else if (step.relink) {
      rmSync(join(root, step.relink), { recursive: true, force: true });
      symlinkSync(step.to, join(root, step.relink));
    } else {
      rmSync(join(root, step.remove), { recursive: true, force: true });
    }
  }
  writeFileSync(join(here, "expected/files.json"), `${JSON.stringify(answers, null, 1)}\n`);
  writeFileSync(join(here, "expected/files-after.json"), `${JSON.stringify(after, null, 1)}\n`);
  console.log(`files: ${answers.length} answers, ${after.length} after changes`);
  unlockTree(root, tree);
});

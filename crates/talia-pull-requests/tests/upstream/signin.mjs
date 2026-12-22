// Records how upstream's server signs in to its GitHub App with a code, and what
// that sign-in then reaches, against a made-up GitHub behind `gh`'s
// `http_unix_socket`.
import { chmodSync, mkdirSync, writeFileSync } from "node:fs";
import http from "node:http";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { createRoot, createSandbox, removeRoot, withServer } from "./sandbox.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const at = { provider: "github", host: "github.com" };
const reaches = (repository) => ({ name: `access to ${repository}`, method: "sourceControl.appAccess", input: { ...at, repository } });
const step = (name, method, more = {}) => ({ name, method, input: { ...at, ...more } });

// What GitHub says to the polls of one code, in turn.
const APPROVED = [
  { error: "authorization_pending" },
  { error: "slow_down", interval: 1 },
  { access_token: "app-access", expires_in: 28800, refresh_token: "app-refresh", refresh_token_expires_in: 15897600 },
];
const DENIED = [{ error: "access_denied" }];
const EXPIRED = [{ error: "expired_token" }];
const WAITING = [{ error: "authorization_pending" }];

const CASES = [
  reaches("octo/named"),
  step("another host", "sourceControl.signInStart", { host: "github.example.com" }),
  { ...step("starting", "sourceControl.signInStart"), polls: APPROVED },
  step("waiting for the approval", "sourceControl.signInWait"),
  step("waiting again", "sourceControl.signInWait"),
  reaches("octo/named"),
  reaches("https://github.com/Picked/One.git"),
  reaches("picked/other"),
  reaches("stranger/thing"),
  step("a request after the sign-in", "sourceControl.starred", { repository: "octo/named" }),
  { ...step("starting one that is turned down", "sourceControl.signInStart"), polls: DENIED },
  step("turned down", "sourceControl.signInWait"),
  { ...step("starting one that expires", "sourceControl.signInStart"), polls: EXPIRED },
  step("expired", "sourceControl.signInWait"),
  { ...step("starting one that is cancelled", "sourceControl.signInStart"), polls: WAITING },
  step("cancelling", "sourceControl.signInCancel"),
  step("waiting for the cancelled one", "sourceControl.signInWait"),
  { ...step("GitHub will not start", "sourceControl.signInStart"), device: { error: "unauthorized_client" } },
  { ...step("GitHub says why it will not start", "sourceControl.signInStart"), device: { error: "x", error_description: "Device flow is off for this app." } },
];

const root = createRoot();
const recorded = [];
let closeGitHub;
try {
  const sandbox = createSandbox(root, "a");
  sandbox.env.T3CODE_FEATURE_FLAGS = "github_app_client_id=Iv-made-up";
  let asked = [];
  let polls = [];
  let device = null;
  const answer = (method, path, form) => {
    if (method === "POST" && path === "/login/device/code") {
      return [200, device ?? { device_code: "device-1", user_code: "ABCD-1234", verification_uri: "https://github.com/login/device", expires_in: 900, interval: 1 }];
    }
    if (method === "POST" && path === "/login/oauth/access_token") {
      return [200, polls.length > 1 ? polls.shift() : polls[0]];
    }
    if (path === "/user") return [200, { login: "octo" }];
    if (path.startsWith("/user/installations?")) {
      return [200, { total_count: 2, installations: [
        { id: 1, repository_selection: "all", account: { login: "Octo" } },
        { id: 2, repository_selection: "selected", account: { login: "picked" } },
      ] }];
    }
    if (path.startsWith("/user/installations/2/repositories?")) {
      return [200, { total_count: 1, repositories: [{ full_name: "Picked/One" }] }];
    }
    if (path.startsWith("/user/starred/")) return [204, null];
    return [404, { message: "Not Found" }];
  };
  const server = http.createServer((request, response) => {
    const chunks = [];
    request.on("data", (chunk) => chunks.push(chunk));
    request.on("end", () => {
      const text = Buffer.concat(chunks).toString();
      const form = request.url.startsWith("/login/") ? Object.fromEntries(new URLSearchParams(text)) : null;
      const [status, reply] = answer(request.method, request.url, form);
      // The server also looks for pull requests of its own accord.
      if (!request.url.includes("graphql")) {
        const authorization = request.headers.authorization;
        asked.push({ method: request.method, path: request.url, ...(form ? { form } : {}), ...(authorization ? { authorization } : {}), status, reply });
      }
      response.writeHead(status, { "content-type": "application/json" });
      response.end(reply === null ? "" : JSON.stringify(reply));
    });
  });
  const socket = join(sandbox.dir, "gh.sock");
  await new Promise((done) => server.listen(socket, done));
  closeGitHub = () => {
    server.closeAllConnections();
    server.close();
  };
  mkdirSync(sandbox.bin, { recursive: true });
  writeFileSync(
    join(sandbox.bin, "gh"),
    `#!/bin/sh\ncase "$1 $2" in\n  "auth token") echo own-token ;;\n  "config get") case "$3" in http_unix_socket) echo '${socket}' ;; user) echo octo ;; *) exit 1 ;; esac ;;\n  *) exit 1 ;;\nesac\n`,
  );
  chmodSync(join(sandbox.bin, "gh"), 0o755);

  await withServer(sandbox, async (client) => {
    for (const test of CASES) {
      asked = [];
      polls = test.polls ? [...test.polls] : polls;
      device = test.device ?? null;
      const { exit, clientError } = await client.call(test.method, test.input, { timeoutMs: 60_000 });
      if (!exit) throw new Error(`${test.name}: ${clientError}`);
      let said;
      if (exit._tag === "Success") said = { ok: exit.value ?? null };
      else {
        const [{ error, defect }] = exit.cause;
        const { cause, ...rest } = error ?? { defect };
        said = { error: rest };
      }
      if (said.ok?.expiresAt) said.ok.expiresAt = "{expiresAt}";
      // A started sign-in polls in the background; only a wait sees them all.
      recorded.push({ ...test, answer: said, requests: asked });
      console.log(`${test.name}: ${exit._tag}`);
    }
  });
} finally {
  closeGitHub?.();
  removeRoot(root);
}
writeFileSync(join(here, "expected", "signin.json"), `${JSON.stringify(recorded, null, 1)}\n`);
process.exit(0);

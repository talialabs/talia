// Records what upstream's server answers to `server.discoverSourceControl` with
// scripted command-line tools on its PATH: the server itself is started, in the
// sandbox of `parity/`, so nothing of this machine's logins is visible to it.
// The scripts go into the expectation too, and the Rust test runs the same ones.
import { chmodSync, existsSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import "../../../../parity/lib/upstream.mjs";

const { openClient } = await import("../../../../parity/lib/run/client.mjs");
const { createRoot, createSandbox, removeRoot } = await import("../../../../parity/lib/run/sandbox.mjs");
const { freePort, startServer } = await import("../../../../parity/lib/run/server.mjs");

const here = dirname(fileURLToPath(import.meta.url));
const COMMAND =
  "node {upstream}/apps/server/src/bin.ts serve --port {port} --host 127.0.0.1 --base-dir {base_dir} {project}";

/** One invocation a tool knows: its arguments as one string, and what it does. */
const on = (args, stdout = "", exit = 0, stderr = "") => ({ args, stdout, stderr, exit });
const version = (text, args = "--version") => on(args, `${text}\n`);

const ghStatus = (hosts) => on("auth status --json hosts", JSON.stringify({ hosts }));
const account = (host, login, extra = {}) => ({
  state: "success",
  active: true,
  host,
  login,
  tokenSource: "keyring",
  ...extra,
});

const SIGNED_IN = {
  jj: [version("jj 0.30.0")],
  gh: [
    version("gh version 2.83.0 (2025-11-04)\nhttps://github.com/cli/cli/releases"),
    ghStatus({
      "github.com": [account("github.com", "octo"), account("github.com", "second", { active: false })],
      "ghe.example.test": [
        account("ghe.example.test", "worker", { state: "error", error: "HTTP 401: Bad credentials" }),
      ],
    }),
  ],
  glab: [
    version("glab 1.50.0 (2025-01-01)"),
    on(
      "auth status",
      "",
      0,
      "gitlab.com\n  ✓ Logged in to gitlab.com as octo (/home/x/.config/glab-cli/config.yml)\n  ✓ Token: **************************\n",
    ),
  ],
  az: [
    on("version --output yaml", "azure-cli: 2.70.0\nazure-cli-core: 2.70.0\n"),
    on("account show --query user.name -o tsv", "octo@example.test\n"),
  ],
  origin: [
    version("origin 0.4.0"),
    on("auth status --json", JSON.stringify({ authenticated: false })),
  ],
  cafe: [
    version("cafe 0.2.0"),
    on("--host https://git.cafe/api --no-input --no-update-check auth status --json", JSON.stringify({ schemaVersion: 1, data: { host: "git.cafe", username: "octo" } })),
  ],
};

const SIGNED_OUT = {
  gh: [
    version("gh version 2.83.0 (2025-11-04)"),
    on("auth status --json hosts", '{"hosts":{}}'),
  ],
  glab: [
    version("glab 1.50.0"),
    on(
      "auth status",
      "",
      1,
      "gitlab.com\n  x gitlab.com: API call failed: GET https://gitlab.com/api/v4/user: 401\n  ✓ Token: **************************\n  x not authenticated with glab\n",
    ),
    on("auth status --all", "", 1, "No GitLab instances have been authenticated with glab.\n"),
  ],
  az: [
    on("version --output yaml", "azure-cli: 2.70.0\n"),
    on("account show --query user.name -o tsv", "", 1, "ERROR: Please run 'az login' to setup account.\n"),
  ],
  origin: [version("origin 0.4.0"), on("auth status --json", "not json", 1)],
  cafe: [
    version("cafe 0.2.0"),
    on(
      "--host https://git.cafe/api --no-input --no-update-check auth status --json",
      "",
      1,
      '{"schemaVersion":1,"error":{"code":"AUTHENTICATION_REQUIRED","message":"Not signed in to git.cafe.","status":401}}\n',
    ),
  ],
  gt: [
    version("Version: 2.0.0", "version"),
    on("auth status --verify --json host,user,active,verified,error", "[]"),
  ],
  fj: [version("fj v0.6.0", "version"), on("auth list", "No logins.\n")],
};

const BROKEN = {
  jj: [on("--version", "", 2, "jj: broken install\n")],
  gh: [
    version("gh version 2.40.0 (2023-12-01)"),
    on("auth status --json hosts", "", 1, "unknown flag: --json\n\nUsage:  gh auth status [flags]\n"),
  ],
  glab: [on("--version", "", 1, "boom\n"), on("auth status", "", 1, "boom\n")],
  az: [
    on("version --output yaml", "azure-cli: 2.70.0\n"),
    on("account show --query user.name -o tsv", "", 0, ""),
  ],
  // Another program of the name `gt`, which rejects `version`.
  gt: [on("version", "", 1, "unknown command\n")],
};

const signedInHosts = (hosts) => ({ sourceControlHosts: { github: { hosts } } });

const CASES = [
  { name: "nothing", tools: {} },
  { name: "signed-in", tools: SIGNED_IN },
  { name: "signed-out", tools: SIGNED_OUT },
  { name: "broken", tools: BROKEN },
  {
    name: "gh-account-chosen",
    tools: { gh: SIGNED_IN.gh },
    settings: signedInHosts({ "github.com": { account: "second" } }),
  },
  {
    name: "gh-host-off",
    tools: { gh: SIGNED_IN.gh },
    settings: signedInHosts({ "github.com": { enabled: false } }),
  },
  {
    name: "gh-refused",
    tools: {
      gh: [
        version("gh version 2.83.0"),
        ghStatus({
          "github.com": [
            account("github.com", "octo", { state: "error", error: "HTTP 401: Bad credentials" }),
          ],
        }),
      ],
    },
  },
];

const quote = (text) => `'${text.replaceAll("'", "'\\''")}'`;

/** A tool as a shell script: one branch for each invocation it knows. */
function script(name, calls) {
  const branches = calls.map(
    (call) =>
      `  ${quote(call.args)}) printf '%s' ${quote(call.stdout)}; printf '%s' ${quote(call.stderr)} >&2; exit ${call.exit} ;;`,
  );
  return `#!/bin/sh\ncase "$*" in\n${branches.join("\n")}\n  *) echo "$*" >> "$0.unexpected"; exit 64 ;;\nesac\n`;
}

/** The real git, except that its version is the same on every machine. */
const GIT =
  '#!/bin/sh\nif [ "$*" = --version ]; then echo "git version 2.99.0"; exit 0; fi\nexec /usr/bin/git "$@"\n';

const recorded = [];
const root = createRoot();
try {
  for (const [index, test] of CASES.entries()) {
    const sandbox = createSandbox(root, `c${index}`);
    const tools = { git: GIT };
    for (const [name, calls] of Object.entries(test.tools)) tools[name] = script(name, calls);
    for (const [name, text] of Object.entries(tools)) {
      writeFileSync(join(sandbox.bin, name), text);
      chmodSync(join(sandbox.bin, name), 0o755);
    }
    if (test.settings) {
      writeFileSync(
        join(sandbox.base, "userdata", "settings.json"),
        JSON.stringify({ enableProviderUpdateChecks: false, ...test.settings }),
      );
    }
    const port = await freePort();
    const server = await startServer({ command: COMMAND, upstream: process.env.TALIA_UPSTREAM, sandbox, port });
    try {
      const descriptor = await (await fetch(`${server.origin}/.well-known/t3/environment`)).json();
      const signedIn = await fetch(`${server.origin}/api/auth/browser-session`, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ credential: server.token }),
      });
      const cookie = signedIn.headers.getSetCookie()[0].split(";")[0];
      const client = await openClient({ origin: server.origin, cookie, descriptor });
      const { exit, clientError } = await client.call("server.discoverSourceControl", {}, { timeoutMs: 60_000 });
      if (exit?._tag !== "Success") throw new Error(`${test.name}: ${clientError ?? JSON.stringify(exit)}`);
      const answer = JSON.parse(JSON.stringify(exit.value).replaceAll(sandbox.project, "{cwd}"));
      for (const name of Object.keys(tools)) {
        const log = join(sandbox.bin, `${name}.unexpected`);
        if (existsSync(log)) console.log(`${test.name}: ${name} was also asked: ${readFileSync(log, "utf8")}`);
      }
      recorded.push({ name: test.name, tools, settings: test.settings ?? {}, answer });
      console.log(`${test.name}: ${exit.value.sourceControlProviders.length} providers`);
    } finally {
      await server.stop();
    }
  }
} finally {
  removeRoot(root);
}
writeFileSync(join(here, "expected", "discovery.json"), `${JSON.stringify(recorded, null, 1)}\n`);
process.exit(0);

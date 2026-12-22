// Records the repository identity upstream's server gives a project whose
// remote's host names no forge, or whose pages the remote does not say, with
// scripted command-line tools on its PATH (`refineRepositoryIdentity`). The
// server itself is started, in the sandbox of `parity/`. The scripts go into the
// expectation too, and the Rust test runs the same ones.
import { execFileSync } from "node:child_process";
import { chmodSync, existsSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { createRoot, createSandbox, removeRoot, withServer } from "./sandbox.mjs";

const here = dirname(fileURLToPath(import.meta.url));
/** One invocation a tool knows: its arguments as one string, and what it does. */
const on = (args, stdout = "", exit = 0, stderr = "") => ({ args, stdout, stderr, exit });
const version = (text, args = "--version") => on(args, `${text}\n`);

const gh = (...calls) => [version("gh version 2.83.0 (2025-11-04)"), ...calls];
const ghToken = (host) => on(`auth token --hostname ${host}`, "test-token\n");
const glab = (...calls) => [version("glab 1.50.0"), ...calls];
const signedIn = (host) =>
  on(`auth status --hostname ${host}`, "", 0, `${host.toLowerCase()}\n  ✓ Logged in to ${host.toLowerCase()} as octo (/home/x/config.yml)\n`);
const signedOut = (host) =>
  on(`auth status --hostname ${host}`, "", 1, `x ${host} has not been authenticated with glab. Run \`glab auth login --hostname ${host}\` to authenticate.\n`);
const gt = (...hosts) => [
  version("Version: 2.0.0", "version"),
  on("auth status --json host,user,active", JSON.stringify(hosts.map((host) => ({ host, user: "octo", active: true })))),
];

const CASES = [
  { name: "gh holds the host", remote: "https://code.example.test/acme/widgets.git", tools: { gh: gh(ghToken("code.example.test")) } },
  { name: "a host turned off in Settings", remote: "git@code.example.test:acme/widgets.git", tools: { gh: gh() },
    settings: { sourceControlHosts: { github: { hosts: { "code.example.test": { enabled: false } } } } } },
  { name: "glab holds the host over SSH", remote: "git@code.example.test:group/sub/app.git", tools: { glab: glab(signedIn("code.example.test")) } },
  { name: "glab, the host as the remote spells it", remote: "https://Code.Example.Test:8443/group/app.git", tools: { glab: glab(signedIn("Code.Example.Test:8443")) } },
  { name: "gh before glab", remote: "https://code.example.test/acme/widgets.git", tools: { gh: gh(ghToken("code.example.test")), glab: glab(signedIn("code.example.test")) } },
  { name: "gt holds an instance below a path", remote: "https://code.example.test/git/acme/app.git", tools: { gt: gt("https://code.example.test/git") } },
  { name: "gt over SSH", remote: "ssh://git@code.example.test/acme/app.git", tools: { gt: gt("https://code.example.test") } },
  { name: "codeberg with a gt login", remote: "git@codeberg.org:acme/app.git", tools: { gt: gt("https://codeberg.org") } },
  { name: "codeberg without a login", remote: "git@codeberg.org:acme/app.git", tools: {} },
  { name: "Cursor Origin", remote: "https://origin.cursor.com/acme/app.git", tools: {} },
  { name: "no forge knows the host", remote: "https://code.example.test/acme/app.git", tools: { gh: gh(), glab: glab(signedOut("code.example.test")), gt: gt() } },
  { name: "github.com is asked about nobody", remote: "https://github.com/acme/app.git", tools: { gh: gh(), glab: glab() } },
];

const quote = (text) => `'${text.replaceAll("'", "'\\''")}'`;

/** A tool as a shell script: one branch for each invocation it knows. */
function script(calls) {
  const branches = calls.map(
    (call) =>
      `  ${quote(call.args)}) printf '%s' ${quote(call.stdout)}; printf '%s' ${quote(call.stderr)} >&2; exit ${call.exit} ;;`,
  );
  return `#!/bin/sh\ncase "$*" in\n${branches.join("\n")}\n  *) echo "$*" >> "$0.unexpected"; exit 1 ;;\nesac\n`;
}

/** The last identity the shell stream told of, if it told of one. */
function identityOf(value) {
  if (Array.isArray(value)) return value.map(identityOf).filter(Boolean).at(-1);
  if (value === null || typeof value !== "object") return undefined;
  if (value.repositoryIdentity) return value.repositoryIdentity;
  return identityOf(Object.values(value));
}

const SHELL = { compactShell: true, compactIds: true, acceptShellDeltas: true, requestCompletionMarker: true };

const recorded = [];
const root = createRoot();
try {
  for (const [index, test] of CASES.entries()) {
    const sandbox = createSandbox(root, `c${index}`);
    execFileSync("git", ["remote", "add", "origin", test.remote], { cwd: sandbox.project, env: sandbox.env });
    const tools = {};
    for (const [name, calls] of Object.entries(test.tools)) tools[name] = script(calls);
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
    await withServer(sandbox, async (client) => {
      const shell = await client.subscribe("orchestration.subscribeShell", SHELL);
      const { exit, clientError } = await client.call("projects.mutate", {
        type: "project.create",
        commandId: "claim-create",
        projectId: "claim-project",
        title: "Claim",
        workspaceRoot: sandbox.project,
      });
      if (exit?._tag !== "Success") throw new Error(`${test.name}: ${clientError ?? JSON.stringify(exit)}`);
      await shell.waitFor((items) => identityOf(items), 30_000);
      const identity = identityOf(shell.items);
      if (!identity) throw new Error(`${test.name}: no identity`);
      await shell.close();
      for (const name of Object.keys(tools)) {
        const log = join(sandbox.bin, `${name}.unexpected`);
        if (existsSync(log)) console.log(`${test.name}: ${name} was also asked: ${readFileSync(log, "utf8")}`);
      }
      const answer = { provider: identity.provider ?? null, webUrl: identity.webUrl ?? null };
      recorded.push({ name: test.name, remote: test.remote, tools, settings: test.settings ?? {}, answer });
      console.log(`${test.name}: ${JSON.stringify(answer)}`);
    });
  }
} finally {
  removeRoot(root);
}
writeFileSync(join(here, "expected", "claim.json"), `${JSON.stringify(recorded, null, 1)}\n`);
process.exit(0);

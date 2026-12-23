// What the walk installs from, on this machine: release servers in place of
// Google's and OpenAI's, whose Antigravity and Codex are the scripted stand-ins,
// and a `curl` in place of the vendors' websites.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { chmodSync, mkdirSync, mkdtempSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { PARITY } from "../../../../parity/lib/table.mjs";

/** The version the stand-in says it is. */
const VERSION = "1.6.1";

/** A `.tar.gz` that holds `antigravity` and nothing else, as `version`. */
function archive(version) {
  const folder = mkdtempSync(join(tmpdir(), "release-"));
  try {
    const program = join(folder, "antigravity");
    const script = join(PARITY, "fake-agy", "agy.mjs");
    writeFileSync(program, `#!/bin/sh\nFAKE_AGY_VERSION=${version} exec '${process.execPath}' '${script}' "$@"\n`);
    chmodSync(program, 0o755);
    return execFileSync("tar", ["-czf", "-", "-C", folder, "antigravity"]);
  } finally {
    rmSync(folder, { recursive: true, force: true });
  }
}

/** The release the walk has in the place of the one talia pins. */
const CODEX = "0.166.0";

/** A Codex package as OpenAI's, whose `codex` is the scripted stand-in as `version`. */
function codexPackage(version, target) {
  const folder = mkdtempSync(join(tmpdir(), "release-"));
  try {
    const file = (path, text) => {
      mkdirSync(join(folder, path, ".."), { recursive: true });
      writeFileSync(join(folder, path), text);
      chmodSync(join(folder, path), 0o755);
    };
    const manifest = { layoutVersion: 1, version, target, entrypoint: "bin/codex" };
    file("codex-package.json", JSON.stringify(manifest));
    const script = join(PARITY, "fake-codex", "codex.mjs");
    const run = `FAKE_CODEX_VERSION=${version} exec '${process.execPath}' '${script}' "$@"`;
    file("bin/codex", `#!/bin/sh\n${run}\n`);
    file("bin/codex-code-mode-host", "#!/bin/sh\n");
    file("codex-path/rg", "#!/bin/sh\n");
    const names = ["codex-package.json", "bin", "codex-path"];
    return execFileSync("tar", ["-czf", "-", "-C", folder, ...names]);
  } finally {
    rmSync(folder, { recursive: true, force: true });
  }
}

/** Serves `body` or what `answer` says until `close`; `base` ends with `/`. */
async function serve(answer) {
  let base;
  const server = createServer((request, response) => {
    const found = answer(request.url, base);
    response.writeHead(found === undefined ? 404 : 200, { "content-length": Buffer.byteLength(found ?? "") });
    response.end(found);
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  base = `http://127.0.0.1:${server.address().port}/`;
  return {
    base,
    close: () => {
      server.closeAllConnections();
      server.close();
    },
  };
}

/**
 * Serves until `close`; `base` is what `TALIA_CODEX_RELEASES` takes and `pin`
 * what `TALIA_CODEX_PIN` takes. npm names the version last published as the
 * newest, and GitHub lists the checksum of each.
 */
export async function codexReleases() {
  const cpu = process.arch === "x64" ? "x86_64" : "aarch64";
  const target = `${cpu}-${process.platform === "darwin" ? "apple-darwin" : "unknown-linux-musl"}`;
  const name = `codex-package-${target}.tar.gz`;
  const packages = new Map();
  let newest;
  const publish = (version) => {
    packages.set(version, codexPackage(version, target));
    newest = version;
  };
  publish(CODEX);
  const sha256 = (body) => createHash("sha256").update(body).digest("hex");
  const server = await serve((url) => {
    if (url === "/latest") return JSON.stringify({ version: newest });
    const [, version, file] = /^\/releases\/rust-v([^/]+)\/([^/]+)$/.exec(url) ?? [];
    const body = packages.get(version);
    if (body === undefined) return undefined;
    if (file === "codex-package_SHA256SUMS") return `${sha256(body)}  ${name}\n`;
    return file === name ? body : undefined;
  });
  const pinned = packages.get(CODEX);
  return { ...server, version: CODEX, publish, pin: `${CODEX}:${sha256(pinned)}:${pinned.length}` };
}

/** Serves until `close`; `base` is what `TALIA_ANTIGRAVITY_RELEASES` takes. */
export async function antigravityReleases() {
  let version = VERSION;
  let body = archive(version);
  const [os, system] = process.platform === "darwin" ? ["mac", "darwin"] : ["linux", "linux"];
  const [cpu, machine] = process.arch === "x64" ? ["x64", "x64"] : ["arm64", "arm"];
  let base;
  const server = createServer((request, response) => {
    const found = request.url.startsWith("/manifests/")
      ? JSON.stringify({
          version,
          url: `${base}antigravity-cli/${version}-42/${system}-${machine}/cli_${os}_${cpu}.tar.gz`,
          sha512: createHash("sha512").update(body).digest("hex"),
        })
      : body;
    response.writeHead(200, { "content-length": Buffer.byteLength(found) });
    response.end(found);
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  base = `http://127.0.0.1:${server.address().port}/`;
  return {
    base,
    publish: (next) => {
      version = next;
      body = archive(next);
    },
    close: () => {
      server.closeAllConnections();
      server.close();
    },
  };
}

/**
 * Takes the sandbox's `claude` away and gives it a `curl` whose answer to any
 * address is a script that puts it where Anthropic's does.
 */
export function replaceClaudeWithItsInstaller({ bin, dir }) {
  const kept = join(dir, "claude-to-install");
  renameSync(join(bin, "claude"), kept);
  const script = `mkdir -p "$HOME/.local/bin"\ncp '${kept}' "$HOME/.local/bin/claude"`;
  const curl = join(bin, "curl");
  writeFileSync(curl, `#!/bin/sh\ncat <<'SCRIPT'\n${script}\nSCRIPT\n`);
  chmodSync(curl, 0o755);
}

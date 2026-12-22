// What the walk installs from, on this machine: a release server in place of
// Google's, whose Antigravity is the scripted stand-in of `agy`, and a `curl`
// in place of the vendors' websites.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { chmodSync, mkdtempSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { PARITY } from "../../../../parity/lib/table.mjs";

/** The version the stand-in says it is. */
const VERSION = "1.6.1";

/** A `.tar.gz` that holds `antigravity` and nothing else. */
function archive() {
  const folder = mkdtempSync(join(tmpdir(), "release-"));
  try {
    const program = join(folder, "antigravity");
    const script = join(PARITY, "fake-agy", "agy.mjs");
    writeFileSync(program, `#!/bin/sh\nexec '${process.execPath}' '${script}' "$@"\n`);
    chmodSync(program, 0o755);
    return execFileSync("tar", ["-czf", "-", "-C", folder, "antigravity"]);
  } finally {
    rmSync(folder, { recursive: true, force: true });
  }
}

/** Serves until `close`; `base` is what `TALIA_ANTIGRAVITY_RELEASES` takes. */
export async function antigravityReleases() {
  const body = archive();
  const [os, system] = process.platform === "darwin" ? ["mac", "darwin"] : ["linux", "linux"];
  const [cpu, machine] = process.arch === "x64" ? ["x64", "x64"] : ["arm64", "arm"];
  let base;
  const server = createServer((request, response) => {
    const found = request.url.startsWith("/manifests/")
      ? JSON.stringify({
          version: VERSION,
          url: `${base}antigravity-cli/${VERSION}-42/${system}-${machine}/cli_${os}_${cpu}.tar.gz`,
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

// What the walk publishes a project to: a `gh` that is installed and signed
// in, so that the app offers GitHub, and the answers of GitHub that
// `servePage` of page-github.mjs does not have.
import { chmodSync, writeFileSync } from "node:fs";
import { join } from "node:path";

export const PUBLISH = { repository: "octo/walk-published" };

export function writeSignedInGh(bin, socket) {
  const account = { state: "success", active: true, host: "github.com", login: "octo", tokenSource: "keyring" };
  const status = JSON.stringify({ hosts: { "github.com": [account] } });
  const gh = join(bin, "gh");
  writeFileSync(
    gh,
    `#!/bin/sh
case "$1 $2" in
  "--version ") echo "gh version 2.83.0 (2025-11-04)" ;;
  "auth status") echo '${status}' ;;
  "auth token") echo test-token ;;
  "config get")
    case "$3" in
      http_unix_socket) echo '${socket}' ;;
      user) echo octo ;;
      *) exit 1 ;;
    esac ;;
  *) exit 1 ;;
esac
`,
  );
  chmodSync(gh, 0o755);
}

export function publishing(name) {
  if (name === "GET /user") return { login: "octo" };
  if (name !== "POST /user/repos") return undefined;
  return {
    full_name: PUBLISH.repository,
    html_url: `https://github.com/${PUBLISH.repository}`,
    ssh_url: `git@github.com:${PUBLISH.repository}.git`,
  };
}

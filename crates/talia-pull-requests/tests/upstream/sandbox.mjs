// Upstream's server, started for a recording in a sandbox of `parity/`: its
// own HOME, state and PATH, so nothing of this machine's logins is visible to
// it and nothing it asks leaves the machine.
import "../../../../parity/lib/upstream.mjs";

const { openClient } = await import("../../../../parity/lib/run/client.mjs");
const sandboxes = await import("../../../../parity/lib/run/sandbox.mjs");
const { freePort, startServer } = await import("../../../../parity/lib/run/server.mjs");

export const { createRoot, createSandbox, removeRoot } = sandboxes;

const COMMAND =
  "node {upstream}/apps/server/src/bin.ts serve --port {port} --host 127.0.0.1 --base-dir {base_dir} {project}";

/** Starts a server on `sandbox`, signs in and hands `use` its client. */
export async function withServer(sandbox, use) {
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
    return await use(await openClient({ origin: server.origin, cookie, descriptor }));
  } finally {
    await server.stop();
  }
}

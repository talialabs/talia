// Serves the built page to a headless browser at the address that it was built for, from this machine: a live key
// of Clerk is used only there (upstream's hasCloudPublicConfig), so at 127.0.0.1 nobody could sign in.
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync } from "node:fs";
import { createServer } from "node:http";
import { createServer as createSecureServer } from "node:https";
import { tmpdir } from "node:os";
import { join } from "node:path";

/** A certificate that nobody trusts, for a browser that is told not to look. */
export const certificateFor = (host) => {
  const folder = mkdtempSync(join(tmpdir(), "connect-page-"));
  try {
    execFileSync("openssl", ["req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes", "-days", "2",
      "-subj", `/CN=${host}`, "-keyout", join(folder, "key"), "-out", join(folder, "certificate")], { stdio: "ignore" });
    return { key: readFileSync(join(folder, "key")), cert: readFileSync(join(folder, "certificate")) };
  } finally {
    rmSync(folder, { recursive: true });
  }
};

const listening = async (server) => {
  await new Promise((ready) => server.listen(0, "127.0.0.1", ready));
  return server.address().port;
};

/**
 * `base` is the page's address in the browser, `local` the same without one. `args` are for the browser: no name
 * but the page's and those of `others` leads anywhere.
 */
export const serveAtItsAddress = async (answer, others = []) => {
  const { origin: base, hostname } = new URL(process.env.TALIA_CONNECT_PAGE_URL ?? "https://app.talialabs.dev");
  const plain = createServer(answer);
  const secure = createSecureServer(certificateFor(hostname), answer);
  const [plainPort, port] = [await listening(plain), await listening(secure)];
  const rules = [`MAP ${hostname} 127.0.0.1:${port}`, ...others.map((name) => `MAP ${name} 127.0.0.1`), "MAP * ~NOTFOUND", "EXCLUDE 127.0.0.1"];
  return {
    base,
    local: `http://127.0.0.1:${plainPort}`,
    args: [`--host-resolver-rules=${rules.join(", ")}`, "--ignore-certificate-errors", "--no-proxy-server"],
    close() {
      for (const server of [plain, secure]) {
        server.close();
        server.closeAllConnections();
      }
    },
  };
};

// Writes expected/favicons.json: which hosts' icons the web app asks a public service for, the
// address it asks, and which answer of the server says that a project has no icon, run from its
// own code. Needs `. scripts/upstream-env.sh`, then `node favicons.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], { encoding: "utf8" });

const work = mkdtempSync(join(tmpdir(), "favicons-"));
for (const name of ["hostClassification.ts", "favicon.ts"]) {
  writeFileSync(join(work, name), read(`packages/shared/src/${name}`));
}
writeFileSync(
  join(work, "projectFavicon.ts"),
  read("packages/shared/src/projectFavicon.ts").replace(/^import .*\n/gm, "const WORKSPACE_IMAGE_PREVIEW_EXTENSIONS = [];\n"),
);
const { isPublicFaviconHost } = await import(join(work, "hostClassification.ts"));
const { faviconUrlForOrigin } = await import(join(work, "favicon.ts"));
const { isProjectFaviconFallbackUrl, getProjectFaviconCacheKey } = await import(join(work, "projectFavicon.ts"));

const hosts = [
  "github.com", "example.com", "Example.COM", "docs.rs.", "a..", "localhost", "x.localhost", "printer.local",
  "box", "home.arpa", "a.home.arpa", "box.tail.ts.net", "nas.lan", "a.internal", "a.intranet.example.org",
  "corp.example.org", "a.corp", "a.onion", "a.test", "a.example", "a.invalid", "test", "latest.io", "myhome.io",
  "8.8.8.8", "10.1.2.3", "127.0.0.1", "0.0.0.0", "100.64.0.1", "100.128.0.1", "172.16.0.1", "172.32.0.1",
  "192.168.1.1", "169.254.1.1", "198.18.0.1", "198.20.0.1", "224.0.0.1", "192.0.0.9", "192.0.2.1", "192.88.99.1",
  "198.51.100.1", "203.0.113.1", "[::1]", "[::]", "[fe80::1]", "[fd00::1]", "[2001:4860:4860::8888]",
  "[2001:db8::1]", "[2002::1]", "[3fff::1]", "[2001:1::1]", "[2001:1::4]", "[2001:2::1]", "[2001:3::1]",
  "[2001:20::1]", "[64:ff9b::808:808]", "[64:ff9b::a00:1]", "[::ffff:8.8.8.8]", "[::ffff:10.0.0.1]",
  "[4000::1]", "100.100.100.100",
];
const pages = [
  "https://github.com/a/b", "http://docs.rs:8080/x?y#z", "https://user:secret@example.org/p", "ftp://example.org/",
  "mailto:a@example.org", "https://localhost:3000/", "https://nas.lan/", "https://bücher.de/x", "nonsense",
  "https://[2001:4860:4860::8888]/", "https://8.8.8.8/",
];
const urls = [
  "/api/assets/t0k/v0123-favicon.png", "/api/assets/t0k/project-favicon-missing",
  "/api/assets/t0k/project-favicon-missing?x=1", "/api/assets/t0k/logo.svg#a/b",
];

const expected = {
  hosts: hosts.map((host) => ({ host, public: isPublicFaviconHost(host) })),
  pages: pages.map((page) => ({ page, asked: faviconUrlForOrigin(page, 32) })),
  urls: urls.map((url) => ({
    url,
    missing: isProjectFaviconFallbackUrl(url),
    revision: JSON.parse(getProjectFaviconCacheKey("e", "/w", url))[2],
  })),
};
mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
writeFileSync(new URL("expected/favicons.json", import.meta.url), `${JSON.stringify(expected, null, 1)}\n`);
rmSync(work, { recursive: true, force: true });

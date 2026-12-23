// Writes expected/browser_settings.json: what the web app's own address bar makes of what is typed,
// with each search setting (`packages/shared/src/preview.ts`). Needs
// `. scripts/upstream-env.sh`, then `node browser_settings.mjs`.
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], { encoding: "utf8" });

const typed = [
  "lighthouse", "lamp oil", "  spaced out  ", "a&b=c?d#e", "100% sure", "café ☕", "",
  "example.com", "example.com/a b", "www.example.co.uk/path?q=1", "example.", ".example", "a..b",
  "localhost", "localhost:5173", "app.localhost:3000/x", "localhost:3000/a b", "localhost/a b",
  "127.0.0.1", "127.0.0.1:8080", "10.0.0.0/8 vs 172.16.0.0/12", "16:9/4:3 ratio", "[::1]:3000",
  "192.168.1.2:80/x y", "intranet:8080", "http://example.com", "https://example.com/a b",
  "HTTP://EXAMPLE.COM", "http:/example.com", "http:example.com", "https:", "ftp://host/x",
  "ws://host", "file:///etc/hosts", "javascript:alert(1)", "about:blank", "mailto:a@b.com",
  "data:text/plain,x", "std::vector", "re:invent", "tel:12345", "//example.com/x", "// comment",
  "alice@example.com", "alice@127.1", "user@host.localhost", "alice@example.com/path",
  "user:pass@example.com", "node.js", "what is node.js", "v1.2.3", "1.2", "a.b/c", "host:port",
];
const settings = [
  ...["duckduckgo", "google", "bing", "brave", "kagi", "ecosia"].map((engine) => [engine, ""]),
  ...[
    "", "https://example.com/search?q=%s", "  https://example.com/?q=%s&a=%s  ",
    "http://localhost:8080/find/%s", "https://example.com/search", "ftp://example.com/?q=%s",
    "https://%s.example.com/", "https://%s@example.com/", "https://example.com:%s/", "%s",
    "example.com/?q=%s", "https://example.com/#%s",
  ].map((url) => ["custom", url]),
];

const dir = mkdtempSync(join(tmpdir(), "browser-settings-"));
try {
  writeFileSync(join(dir, "hostClassification.ts"), read("packages/shared/src/hostClassification.ts"));
  writeFileSync(join(dir, "preview.ts"), read("packages/shared/src/preview.ts"));
  writeFileSync(join(dir, "package.json"), '{"type":"module"}');
  symlinkSync(join(process.env.TALIA_UPSTREAM, "packages/shared/node_modules"), join(dir, "node_modules"));
  const web = await import(join(dir, "preview.ts"));
  const templates = settings.map(([engine, url]) => ({
    engine,
    url,
    template: web.resolveSearchUrlTemplate({ browserSearchEngine: engine, browserCustomSearchUrl: url }),
    valid: web.isValidSearchUrlTemplate(url.trim()),
  }));
  const template = "https://s.example/?q=%s";
  const addresses = typed.map((input) => {
    if (input.trim() === "") return { input, opens: null };
    try {
      const made = web.resolveAddressBarInput(input, template);
      // An address is completed by the server: only that it is one is compared.
      return { input, opens: made.startsWith("https://s.example/?q=") ? made : input.trim() };
    } catch {
      return { input, opens: null };
    }
  });
  writeFileSync(
    new URL("./expected/browser_settings.json", import.meta.url),
    `${JSON.stringify({ template, templates, addresses })}\n`,
  );
} finally {
  rmSync(dir, { recursive: true, force: true });
}

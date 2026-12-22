// What upstream's `normalizePreviewUrl` answers for each input.
import { writeFileSync } from "node:fs";
import * as path from "node:path";

const upstream = process.env.TALIA_UPSTREAM!;
const { normalizePreviewUrl } = await import(path.join(upstream, "packages/shared/src/preview.ts"));

const inputs = [
  "",
  "   ",
  "\u00a0\ufeff",
  "localhost:5173",
  "localhost",
  "LocalHost:3000/x?y=1#z",
  "127.0.0.1:8080/a b",
  "0.0.0.0:3000",
  "[::1]:4000",
  "[::]:4000",
  "app.localhost:3000",
  "a.b.localhost.",
  "127.1.2.3",
  "example.com",
  "example.com:443",
  "example.com:8443/path",
  "http://example.com",
  "https://example.com:443/",
  "HTTP://EXAMPLE.COM/A",
  "http:/example.com",
  "http:example.com",
  "https:5173",
  "//example.com",
  "192.168.1.20:3000",
  "10.0.0.1",
  "my-host:8000",
  "user@host",
  "user:pass@localhost:3000",
  "http://user:pass@example.com/",
  "file:///etc/passwd",
  "File:///etc/passwd",
  "data:text/html,<b>hi</b>",
  "javascript:alert(1)",
  "about:blank",
  "chrome://version",
  "view-source:http://example.com",
  "ws://localhost:1",
  "wss://example.com",
  "mailto:a@b.co",
  "ftp://example.com",
  "tel:123",
  "custom://thing",
  "vscode:open",
  "a:b",
  " http://localhost:3000 ",
  "http://[::1]:3000/",
  "http://localhost:99999",
  "http://exa mple.com",
  "exa mple.com",
  "http://",
  "http://%zz",
  "?q=1",
  "/only/path",
  "ex\u00e4mple.de",
  "xn--bcher-kva.example",
  "host_with_underscore:80",
  "127.0.0.1.nip.io:3000",
  "http://0x7f000001:8/",
  "2130706433:80",
  "localhost.example.com:3000",
  "a\tb.com",
  "http://ex%41mple.com/%2e%2E/x",
  "example.com/\u{1F600}",
  "http://a.com:80/",
];

const results = inputs.map((input) => {
  try {
    return { input, ok: normalizePreviewUrl(input) };
  } catch (error: any) {
    return {
      input,
      error: {
        inputLength: error.inputLength,
        reason: error.reason,
        ...(error.protocol === undefined ? {} : { protocol: error.protocol }),
        message: error.message,
      },
    };
  }
});
writeFileSync(path.join(process.argv[2]!, "addresses.json"), `${JSON.stringify(results, null, 1)}\n`);

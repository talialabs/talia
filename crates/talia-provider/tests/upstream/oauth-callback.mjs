// Calls upstream's oauthCallback.ts on a table of inputs and prints what it
// returned: the address, or null where it threw. Regenerate with record.sh.
import { oauthCallbackUrl, pastedUrl } from "@t3tools/shared/oauthCallback";

const answer = (call) => {
  try {
    return call().toString();
  } catch {
    return null;
  }
};

const pasted = [
  "",
  "   ",
  "not an address",
  "localhost:1455/auth?code=a",
  "  127.0.0.1:1455/cb?code=a&state=b  ",
  "\uFEFFhttp://localhost/cb\n",
  "HTTP://LocalHost:80/a/../b?x=%20+#",
  "https://example.test/cb?code=a b",
  "custom+scheme.v1-x://host/path",
  "1http://host",
  "://host",
  "http://",
  "http:///path",
  "http://[::1]:9/cb",
  "http://user:pass@localhost/cb",
  "localhost",
  "/cb?code=a",
  "a://b://c",
  "mailto:someone@example.test",
  "http://exa mple.test/",
  "http://localhost:99999/",
];

const redirect = "http://127.0.0.1:1455/auth/callback";
const at = (tail) => `${redirect}${tail}`;
const callbacks = [
  [at("?code=c&state=s")],
  [at("?state=s&error=access_denied")],
  [at("?code=c&state=s&more=1")],
  ["127.0.0.1:1455/auth/callback?code=c&state=s"],
  ["  127.0.0.1:1455/auth/callback?code=c&state=s \n"],
  [at("?code=c")],
  [at("?state=s")],
  [at("?code=c&state=t")],
  [at("?code=c&state=s&state=s")],
  [at("?code=c&code=d&state=s")],
  [at("?code=&state=s")],
  [at("?error=&state=s")],
  [at("?code=c&error=e&state=s")],
  [at("?code=c&error=&state=s")],
  [at("?code=&error=e&state=s")],
  [at("?code=c&state=s#")],
  [at("?code=c&state=s#x")],
  [at("/?code=c&state=s")],
  [at("/../callback?code=c&state=s")],
  ["https://127.0.0.1:1455/auth/callback?code=c&state=s"],
  ["http://localhost:1455/auth/callback?code=c&state=s"],
  ["http://127.0.0.1:1456/auth/callback?code=c&state=s"],
  ["http://127.1:1455/auth/callback?code=c&state=s"],
  ["http://u@127.0.0.1:1455/auth/callback?code=c&state=s"],
  ["http://:p@127.0.0.1:1455/auth/callback?code=c&state=s"],
  ["http://@127.0.0.1:1455/auth/callback?code=c&state=s"],
  [at("?code=c&state=s%20t"), "s t"],
  [at("?code=c&state=s+t"), "s t"],
  [at(`?code=${"c".repeat(16_400)}&state=s`)],
  ["code=c&state=s"],
  [""],
  ["myapp://cb?code=c&state=s", "s", "myapp://cb"],
  ["cb?code=c&state=s", "s", "myapp://cb"],
  ["http://localhost/cb?code=c&state=s", "s", "http://localhost:80/cb"],
  ["https://app.test/cb?code=c&state=s", "s", "https://app.test/cb?kept=1"],
  [at("?code=c&state=s"), "s", "not a redirect"],
];

process.stdout.write(
  `${JSON.stringify(
    {
      pasted: pasted.map((value) => ({ value, url: answer(() => pastedUrl(value)) })),
      callbacks: callbacks.map(([value, state = "s", redirectUri = redirect]) => ({
        value,
        state,
        redirectUri,
        url: answer(() => oauthCallbackUrl(value, redirectUri, state)),
      })),
    },
    null,
    1,
  )}\n`,
);

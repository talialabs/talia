// Writes expected/broadcast.json: what the web app's broadcast mode finds in many made-up texts,
// run from its own patterns. Each text is kept with what was found in it, in order. Needs
// `. scripts/upstream-env.sh`, then `node broadcast.mjs`.
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { source } from "./web.mjs";

const hook = source("apps/web/src/hooks/useBroadcastMode.ts");
const start = hook.indexOf("const sensitive = new RegExp(");
const end = hook.indexOf("export function maskBroadcastText", start);
if (start < 0 || end < 0) throw new Error("useBroadcastMode.ts has changed");
const sensitive = new Function(`${hook.slice(start, end)}; return sensitive;`)();

// Pieces a text is made of. Every address, key and name is made up, and visibly so. Some key prefixes
// are written so that the scan of the repository does not take what follows for a real one.
const PIECES = [
  "name@example.com", "a.b+c%d-e@mail.example.org", "NAME@EXAMPLE.COM", "x@y.z", "x@y.zz", "@example.com",
  "name@", "example", ".", "..", "@", " ", " ", " ", "\n", "\t", "\u00a0", "\u202f", "\ufeff", "\u2003",
  "192.0.2.1", "192.0.2.255", "999.999.999.999", "192.0.2", "1.2.3.4.5", "v1.2.3", "2001:db8::1",
  "2001:db8:0:0:0:0:2:1", "::1", "fe80::", "ab::cd", "std::fmt", "Foo::bar", "a::b::c", "12:30:45",
  "aa:bb:cc:dd:ee:ff", "1:2", "::", ":", "sk-", "sk_", "SK-", "ghp_", "gho_", "github_pat__", "glpat-",
  "xoxa-", "AIza", "AKIA", "npm_", "hf_", "xxxxxxxx", "xxxxxxx", "XXXX_xx-XX", "task-", "desk_",
  "Bearer ", "bearer\t", "bearer", "api_key", "apikey", "API-KEY", "token", "Token", "password", "secret",
  "secrets", "MY_SECRET", "tokens", "=", " = ", ": ", '"', "'", "abcdef", "abc", "a.b+c/d%e=f~g-h",
  "$", "US$", "$US", "€", "£", "USD", "usd", "USDT", "12", "12.50", "1,000,000", "8", "0", "5 ",
  "é", "ſ", "K", "😀", "中", "(", ")", "[", "]", "{", "}", "<", ">", ",", ";", "-", "_", "+", "%",
  "/", "\\", "#", "?", "&", "|", "*", "`", "f", "F", "g", "z", "Z",
];

let state = 20261223;
const below = (n) => {
  state = (Math.imul(state, 1664525) + 1013904223) >>> 0;
  return Math.floor((state / 4294967296) * n);
};

const texts = [...PIECES];
for (let at = 0; at < 3000; at++) {
  let text = "";
  for (let piece = 1 + below(9); piece > 0; piece--) text += PIECES[below(PIECES.length)];
  texts.push(text);
}
texts.push(
  `${"x".repeat(70)}@example.com`,
  `${"x".repeat(70)}token=xxxxxxxx`,
  `1${",000".repeat(10)} USD`,
  "Contact demo@example.org at 192.0.2.1 with sk-xxxxxxxxxxxxxxxx",
  '{"password": "xxxxxxxxxxxx", "note": "nothing"}',
  "Authorization: Bearer xxxxxxxx.yyyyyyyy.zzzzzzzz",
);

const cases = [...new Set(texts)].map((text) => [text, [...text.matchAll(sensitive)].map((m) => m[0])]);
writeFileSync(
  join(import.meta.dirname, "expected/broadcast.json"),
  `[\n${cases.map((one) => JSON.stringify(one)).join(",\n")}\n]\n`,
);
console.log(`${cases.length} texts, ${cases.filter(([, found]) => found.length > 0).length} with something in them`);

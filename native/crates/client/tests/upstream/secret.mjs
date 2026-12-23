// Writes expected/secret.json: what the web app's own code says about a secret card: where the link
// in its reason is, its fields, and what saving sends.
// Needs `. scripts/upstream-env.sh`, then `node secret.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const git = (...args) => execFileSync("git", ["-C", upstream, ...args], { maxBuffer: 1 << 28 });
const read = (path) => git("show", `${WEB}:${path}`).toString("utf8");

const REASONS = [
  "", "  To try it  ", "Get one at https://example.com/keys.", "See https://example.com/a_(b)).",
  "(from https://example.com/x)", "Two: https://a.example/1 and https://b.example/2",
  "Twice https://a.example/1, https://a.example/1!", "`https://example.com/a.` then",
  "<https://example.com/a?b=1&c=2> page", "Open [the keys page](https://example.com/keys) first.",
  "Open [example.com](https://example.com/keys) first.", "Open [https://example.com/keys](https://example.com/keys).",
  "[a](https://en.example.org/x_(y)) ok", "**https://example.com/keys** now", "**Bold** then https://example.com/__",
  "_https://example.com/a_", "**_https://example.com/a_**", "* list https://example.com/a*",
  "http://localhost:3000/token", "HTTPS://Example.COM/Path", "https://example.com:443/a",
  "https://[::1]:8080/a", "https:// nothing", "ftp://example.com/a", "see https://exämple.com/ü,",
  "quote \"https://example.com/q\"", "https://example.com/a[b]c d", "https://example.com/a]b",
  "`https://example.com/a b`", "<https://example.com/a b>", "x](https://example.com/y z)",
  "Line one\nhttps://example.com/two\nLine three", "https://user@example.com/p",
];

const URLS = [undefined, "https://docs.example.com/token", "javascript:alert(1)", "http://example.com"];

const ITEMS = [
  { label: "OPENAI_API_KEY" },
  { label: "A token", placeholder: "sk-…" },
  { label: "Login", fields: [
    { name: "email", label: "Email", placeholder: "you@example.com", secret: false },
    { name: "password", label: "Password" },
    { name: "code", label: "One-time code", optional: true },
  ] },
  { label: "Optional only", fields: [
    { name: "a", label: "A", optional: true },
    { name: "b", label: "B", optional: true },
  ] },
];

const TYPED = [
  [""], ["  "], ["  hunter2  "], ["", "", ""], ["me@example.com", " pass word ", ""],
  ["me@example.com", "", "123456"], ["me@example.com", "p", " 123456 "], ["", ""], ["", " x "], ["1", "2"],
];

const dir = mkdtempSync(join(tmpdir(), "secret-"));
try {
  const source = read("packages/client-runtime/src/secretRequest.ts");
  const from = (start, end) => source.slice(source.indexOf(start), source.indexOf(end));
  const contract = read("packages/contracts/src/secretRequest.ts");
  writeFileSync(join(dir, "secret.ts"), [
    'const msg = (words, ...values) => typeof words === "string" ? words',
    '  : words.reduce((out, part, at) => out + Object.values(values[at - 1]).join("") + part);\n',
    "const mSource = (words) => words;\n",
    contract.match(/^export function secretRequestPageUrl\b[\s\S]*?\n}\n/m)[0],
    from("export const secretRequestPrivacyLabel", "export type SecretRequestDisplay"),
    from("export const secretRequestValue", "const USER_FACING_FAILURE_TAGS"),
  ].join(""));
  const web = await import(join(dir, "secret.ts"));

  const reasons = REASONS.flatMap((reason) =>
    URLS.map((url) => ({ reason, url, parts: web.secretRequestReasonParts({ reason, url }) })),
  );
  const cards = ITEMS.flatMap((item) =>
    [undefined, "file"].map((delivery) => {
      const asked = { id: "item-1", threadId: "thread-1", ...item, delivery };
      const inputs = web.secretRequestInputs(asked);
      return {
        item: asked,
        privacy: web.secretRequestPrivacyLabel(asked),
        note: web.secretRequestPrivacyNote(asked),
        inputs,
        saves: TYPED.filter((typed) => typed.length === inputs.length).map((typed) => ({
          typed,
          payload: web.secretRequestAnswerInput(asked, {
            type: "save",
            values: Object.fromEntries(inputs.map((input, at) => [input.key, typed[at]])),
          }),
        })),
        decline: web.secretRequestAnswerInput(asked, { type: "decline" }),
      };
    }),
  );
  mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
  writeFileSync(new URL("expected/secret.json", import.meta.url), `${JSON.stringify({ reasons, cards }, null, 1)}\n`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}

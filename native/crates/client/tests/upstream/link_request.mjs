// Writes expected/link_request.json: what the web app's own code says about a request to link a
// machine: where it leads, what the card reads, what answers it and which failures are shown.
// Needs `. scripts/upstream-env.sh`, then `node link_request.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const upstream = process.env.TALIA_UPSTREAM;
const git = (...args) => execFileSync("git", ["-C", upstream, ...args], { maxBuffer: 1 << 28 });
const source = git("show", `${WEB}:packages/client-runtime/src/linkRequest.ts`).toString("utf8");

const between = (from, to) => {
  const start = source.indexOf(from);
  const end = to === undefined ? source.length : source.indexOf(to);
  if (start < 0 || end < 0) throw new Error(`upstream moved: ${from}`);
  return source.slice(start, end);
};

const URLS = [
  "https://box.tail.ts.net", "https://box.tail.ts.net/", "https://box.tail.ts.net:443/pair#token=x",
  "http://10.0.0.2:4774/a?b=c", "https://me:pw@box.example/path", "HTTPS://Box.Example:8443",
  "  box.example  ", "ssh://box.example/x", "ftp://files.example", "not a url", "http://[::1]:80/",
  "https://bücher.example",
];

const CARDS = [];
for (const linkStatus of ["pending", "linked", "declined", "failed", "cancelled"])
  for (const url of [undefined, "https://box.example/pair"])
    for (const linkedLabel of [undefined, "Studio"])
      for (const linkedAccess of [undefined, "full-access"])
        for (const failure of [undefined, "the code has expired"])
          CARDS.push({ linkStatus, url, linkedLabel, linkedAccess, failure });

const ITEM = { id: "item", threadId: "thread" };
const ANSWERS = [
  { type: "decline" },
  { type: "link", target: { url: " https://box.example " }, access: "auto", pairingCode: " CODE " },
  { type: "link", target: { url: "https://box.example" }, access: "read-only", pairingCode: "  " },
  { type: "link", target: { url: "   " }, access: "auto", pairingCode: "CODE" },
];

const FAILURES = [
  { _tag: "PeerLinkRequestError", message: "This link request was already answered." },
  { _tag: "EnvironmentAuthorizationError", message: "Not allowed." },
  { _tag: "PeerPairingCodeError", message: "No code." },
  { _tag: "PeerLinkRequestError", message: "   " },
  { _tag: "RpcClientError", message: "the request held CODE" },
];

const dir = mkdtempSync(join(tmpdir(), "link-"));
try {
  const code = [
    'const msg = (words, ...values) => typeof words === "string" ? words',
    '  : words.reduce((out, part, at) => out + Object.values(values[at - 1]).join("") + part);',
    "const mSource = (words) => words;",
    "const errorDisplayMessage = () => undefined;",
    between("const parsedUrl", "/** A machine the user could link"),
    between("/** What a link request card shows"),
  ].join("\n");
  writeFileSync(join(dir, "link.ts"), code);
  const link = await import(join(dir, "link.ts"));
  mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
  writeFileSync(new URL("expected/link_request.json", import.meta.url), `${JSON.stringify({
    destinations: URLS.map((url) => [url, link.linkDestination(url)]),
    cards: CARDS.flatMap((item) => ["local", "inherited"].map((visibility) => ({
      item,
      local: visibility === "local",
      // The access is named by the client's own picker, so here it names itself.
      shown: link.linkRequestDisplay(item, visibility, (access) => access),
    }))),
    answers: ANSWERS.map((answer) => [answer, link.linkRequestAnswerInput(ITEM, answer)]),
    failures: FAILURES.map((failure) => [failure, link.linkRequestFailureMessage(failure)]),
  }, null, 1)}\n`);
} finally {
  rmSync(dir, { recursive: true, force: true });
}

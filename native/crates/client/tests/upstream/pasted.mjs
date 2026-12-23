// Writes expected/pasted.json: what the web app's own code (`secretRequest.ts`) recognises as a
// pasted key in made-up texts, and what it makes of names and of saved keys' references. Needs
// `. scripts/upstream-env.sh`, then `node pasted.mjs`.
//
// The keys are invented here. The file holds every text with a mark after each sixth character,
// so that nothing in this public repository has the shape of a key; the test takes them out.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const source = execFileSync(
  "git",
  ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:packages/client-runtime/src/secretRequest.ts`],
  { encoding: "utf8" },
);
const between = (from, to) => {
  const start = source.indexOf(from);
  const end = to === null ? source.length : source.indexOf(to, start);
  if (start < 0 || end < 0) throw new Error(`upstream has no ${from}`);
  return source.slice(start, end);
};
const program = [
  between("interface PastedKeyShape", "/** What `secrets.storePasted` saves"),
  between("/** What the message carries", "/**\n * A sent message's display copy"),
  between("// The shortest recognized key", null),
].join("\n");

const folder = mkdtempSync(join(tmpdir(), "pasted-"));
let web;
try {
  writeFileSync(join(folder, "web.ts"), program);
  web = await import(pathToFileURL(join(folder, "web.ts")).href);
} finally {
  rmSync(folder, { recursive: true, force: true });
}

let seed = 7;
const random = (count) => (seed = (seed * 48271) % 2147483647) % count;
const from = (letters, length) => Array.from({ length }, () => letters[random(letters.length)]).join("");
const lower = "abcdefghijklmnopqrstuvwxyz";
const upper = lower.toUpperCase();
const digits = "0123456789";
const alnum = lower + upper + digits;
// Has both cases, two capitals in a row and a digit, as `looksRandom` asks.
const body = (length, letters = alnum) => `aQZ7${from(letters, Math.max(0, length - 4))}`.slice(0, length);
const hex = (length) => from("0123456789abcdef", length);

// One of each shape, as [prefix, the rest].
const shapes = [
  ["sk-or-v1-", hex(64)],
  ["sk-ant-api03-", `${body(93)}AA`],
  ["sk-ant-admin01-", `${body(93)}AA`],
  ["sk-ant-oat01-", body(80)],
  ["sk-ant-oat01-", body(120)],
  ["sk-proj-", `${body(74)}T3BlbkFJ${body(58)}`],
  ["sk-svcacct-", `${body(58)}T3BlbkFJ${body(74)}`],
  ["sk-admin-", `${body(58)}T3BlbkFJ${body(58)}`],
  ["sk-", `${body(20)}T3BlbkFJ${body(20)}`],
  ["ghp_", body(36)],
  ["gho_", body(36)],
  ["github_pat_", `${body(22)}_${body(59)}`],
  ["AIza", body(35)],
  ["gsk_", body(52)],
  ["xai-", body(80)],
  ["hf_", body(34, lower + upper).replace("7", "b")],
  ["pplx-", body(48)],
  ["r8_", body(37)],
  ["sk_live_", body(24)],
  ["rk_test_", body(247)],
  ["npm_", body(36)],
  ["lin_api_", body(40)],
  ["SG.", `${body(22)}.${body(43)}`],
  ["xoxb-", `123456-654321-${body(24)}`],
  ["xoxp-", `123456-654321-111111-${body(64)}`],
];
const keys = shapes.map(([prefix, rest]) => prefix + rest);
const github = keys[9];

const texts = [
  ...keys,
  // One letter short, one too many, a letter the shape does not take.
  ...keys.map((key) => key.slice(0, -1)),
  ...keys.map((key) => `${key}a`),
  ...keys.map((key) => `${key}!`),
  // A shared prefix and no randomness.
  ...shapes.map(([prefix, rest]) => prefix + rest.toLowerCase()),
  ...shapes.map(([prefix, rest]) => prefix + rest.replace(/[0-9]/g, "z")),
  `gsk_${"the_name_of_something".repeat(3)}`.slice(0, 56),
  `  \t${github}\n`,
  `\u00a0\ufeff${github}\u3000`,
  `\u0085${github}`,
  `TOKEN=${github}`,
  `export GH_TOKEN="${github}"`,
  `export  GH_TOKEN = '${github}'   # the bot's`,
  `GH_TOKEN=${github}#no space`,
  `GH_TOKEN="${github}'`,
  `GH_TOKEN=${github} more`,
  `GH_TOKEN="${github}" more`,
  `GH_TOKEN=hello`,
  `GITHUB_TOKEN=`,
  `1TOKEN=${github}`,
  `${"A".repeat(65)}=${github}`,
  `${"A".repeat(64)}=${github}`,
  `NEXT_PUBLIC_KEY=${github}`,
  `vite_key=${github}`,
  `PUBLIC_KEY=${github}`,
  `MY_PUBLIC_KEY=${github}`,
  `use ${github} for this`,
  `"${github}"`,
  `${github} ${github}`,
  `T=${github}${" ".repeat(600)}`,
  `T=${github} #${"x".repeat(520)}`,
  "",
  "   ",
  "hello",
];

const [a, b] = [keys[1], keys[9]];
const pastes = [
  a,
  `${a}\n${b}`,
  `${a}\r\n${b}\r\n`,
  `here:\n${a}\nthanks`,
  `here:\r\n${a}\r\nthanks\r\n`,
  `\n${a}\n\n`,
  `${a}\r${b}\rend`,
  `ANTHROPIC=${a}\n# a comment\nGH=${b}`,
  "no keys\nhere at all",
  `${a} and more`,
  `   \n${a}\n   `,
];

const edits = [
  ["", a],
  ["", "short"],
  ["", `x${"y".repeat(30)}`],
  ["look: ", `look: ${b}`],
  ["ab\ncd", `ab\n${b}\ncd`],
  ["ab\n\ncd", `ab\n${a}\n${b}\ncd`],
  [`${b}\n`, `${b}\nmore words here, typed`],
  [`${b.slice(0, 3)}\n`, `${b}\n`],
  [b.slice(0, 30), b],
  [`x\n${b.slice(20)}`, `x\n${b}`],
  ["replace me here", `replace ${b} here`],
  ["words", `words\n${b}\n`],
  ["words ", `words ${b}`],
  [`${a}\nsame`, `${a}\nsame`],
  ["é😀\n", `é😀\n${b}`],
  ["\n😀", `\n${b}\n😀`],
  ["", `GH=${b}`],
];

const names = [
  "API_KEY", "_a", "a1", "1a", "", "with space", "dash-ed", "é", "A".repeat(64), "A".repeat(65),
  "taken", "TAKEN", b, `T=${b}`, "ghp_short",
];

const file = `/home/someone/.talia/userdata/secrets/files/${"0123456789abcdef".repeat(2)}`;
const windows = `C:\\talia\\secrets\\files\\${"f".repeat(32)}`;
const referenced = [
  web.pastedSecretReference("API_KEY", file),
  `use ${web.pastedSecretReference("A", file)} and ${web.pastedSecretReference("B_2", windows)} please`,
  web.pastedSecretReference("9bad", file),
  `x${web.pastedSecretReference("A", file)}`,
  `-${web.pastedSecretReference("A", file)}`,
  web.pastedSecretReference("A", file.slice(0, -1)),
  web.pastedSecretReference("A", `/tmp/${"0".repeat(32)}`),
  `é ${web.pastedSecretReference("A", file)} 😀 ${web.pastedSecretReference("A", file)}`,
  `[quoted](x) ${web.pastedSecretReference("A", file)}`,
  "A (saved in `x`; read it inside commands and never print it)",
  "never print it)",
];

const split = (text) => text.replace(/[^]{6}/gu, "$&\u00b7");
const secret = (found) => found && { value: split(found.value), name: split(found.name) };
const paste = (found) =>
  found && {
    lines: found.secrets.map((one) => ({ ...secret(one), text: split(one.text) })),
    rest: split(found.text),
  };

const expected = {
  texts: texts.map((text) => ({ text: split(text), found: secret(web.detectPastedSecret(text)) })),
  pastes: pastes.map((text) => ({ text: split(text), found: paste(web.detectPastedSecrets(text)) })),
  edits: edits.map(([previous, next]) => {
    const found = web.pastedSecretsInEdit(previous, next);
    return {
      previous: split(previous),
      next: split(next),
      // The range as the words in it: the web app counts in other units.
      found: found && { inserted: split(next.slice(found.start, found.end)), ...paste(found) },
    };
  }),
  names: names.map((name) => ({
    name: split(name),
    problem: web.pastedSecretNameProblem(name, ["taken"]),
  })),
  references: referenced.map((text) => ({
    text: split(text),
    found: web.pastedSecretReferenceFiles(text).map(({ name, file, start, end }) => ({
      name,
      file: split(file),
      whole: split(text.slice(start, end)),
    })),
  })),
};

mkdirSync(new URL("expected", import.meta.url), { recursive: true });
writeFileSync(new URL("expected/pasted.json", import.meta.url), `${JSON.stringify(expected, null, 1)}\n`);

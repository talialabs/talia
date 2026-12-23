// What upstream's `decodeGitText` makes of git output that is not all UTF-8.
//
//   . scripts/upstream-env.sh && node crates/talia-git/tests/upstream/make-git-text.mjs
import { writeFileSync } from "node:fs";
import { registerHooks } from "node:module";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

const upstream = process.env.TALIA_UPSTREAM;
if (!upstream) throw new Error("source scripts/upstream-env.sh first");
const core = pathToFileURL(join(upstream, "apps/server/src/vcs/GitVcsDriverCore.ts")).href;
registerHooks({
  load(url, context, next) {
    const loaded = next(url, context);
    if (url !== core) return loaded;
    return { ...loaded, source: `${loaded.source}\nexport { decodeGitText };\n` };
  },
});
const { decodeGitText } = await import(core);

// Node has no encoder for these: every pair of bytes is read once to make one.
const encoderOf = (label) => {
  const decoder = new TextDecoder(label, { fatal: true });
  const bytes = new Map();
  for (let lead = 0x81; lead <= 0xfe; lead++) {
    for (let trail = 0x40; trail <= 0xfe; trail++) {
      try {
        const text = decoder.decode(new Uint8Array([lead, trail]));
        if (text.length === 1 && !bytes.has(text)) bytes.set(text, [lead, trail]);
      } catch {}
    }
  }
  return (text) =>
    Buffer.from(
      [...text].flatMap((character) => {
        const code = character.charCodeAt(0);
        const found = code < 0x80 ? [code] : bytes.get(character);
        if (found === undefined) throw new Error(`no ${label} for ${character}`);
        return found;
      }),
    );
};
const gbk = encoderOf("gb18030");
const korean = encoderOf("euc-kr");
const utf8 = (text) => Buffer.from(text, "utf8");
const raw = (...bytes) => Buffer.from(bytes);
const join_ = (...parts) => Buffer.concat(parts.map((part) => (typeof part === "string" ? utf8(part) : part)));

const chinese = ["中文内容", "这是一个测试文件", "配置项不能为空", "打开文件失败", "价格", "乱码"];
const hangul = ["한글 내용", "설정 파일을 읽지 못했습니다", "사용자 이름", "가", "오류", "값"];
const header = "diff --git a/f.txt b/f.txt\n--- a/f.txt\n+++ b/f.txt\n@@ -1 +1 @@\n";

const named = [
  ["ascii", utf8("plain\n")],
  ["utf-8", utf8("déjà ✓ 中文\n")],
  ["a byte order mark stays", utf8("\ufeffx\n")],
  ["nothing", raw()],
  ["gb18030 lines", join_(gbk(chinese[0]), "\n", gbk(chinese[1]), "\n")],
  ["korean lines", join_(korean(hangul[0]), "\n", korean(hangul[1]), "\n")],
  ["one short korean line", join_(korean(hangul[3]), "\n")],
  ["two korean syllables", join_(korean(hangul[4]), "\n")],
  ["utf-8 beside gb18030", join_("中文\n", gbk(chinese[2]), "\n", "déjà\n")],
  ["latin-1", raw(0x63, 0x61, 0x66, 0xe9, 0x0a)],
  ["bytes of no encoding", raw(0xff, 0xff, 0x0a, 0x80, 0x0a, 0xc3, 0x0a)],
  ["a diff with both", join_(header, "-", gbk(chinese[3]), "\n+", korean(hangul[1]), "\n context ", gbk(chinese[4]), "\n")],
  [
    "two files of a diff",
    join_(header, "+", gbk(chinese[1]), "\n", header, "+", korean(hangul[1]), "\n+", korean(hangul[2]), "\n"),
  ],
  ["nul records", join_(gbk(chinese[0]), raw(0), korean(hangul[1]), raw(0), "ok", raw(0), korean(hangul[2]), raw(0))],
  ["no last newline", gbk(chinese[0])],
  ["a four byte gb18030 character", join_(raw(0x95, 0x32, 0x82, 0x36), gbk(chinese[0]), "\n")],
  ["the euro byte", raw(0x80, 0x31, 0x0a)],
];
const cut = [
  ["utf-8 cut in a character", utf8("abc 中").subarray(0, 5)],
  ["utf-8 cut after two lines", utf8("a\n中文\n中").subarray(0, 10)],
  ["gb18030 cut in a character", join_(gbk(chinese[0]), "\n", gbk(chinese[1]).subarray(0, 3))],
  ["korean cut in a character", join_(korean(hangul[1]), "\n", korean(hangul[2]).subarray(0, 3))],
  ["a whole line that is cut", utf8("abc\n")],
];

// Made up from the pieces above, the same ones on every run.
let seed = 7;
const next = (below) => {
  seed = (seed * 48271) % 0x7fffffff;
  return seed % below;
};
// A line holds one encoding beside its ASCII, as a line of a source file does.
// Node's `euc-kr` is KS X 1001 alone, without the syllables CP949 adds, so bytes
// that only CP949 reads are left out: talia reads them.
const kinds = [
  () => gbk(chinese[next(chinese.length)]),
  () => korean(hangul[next(hangul.length)]),
  () => utf8(chinese[next(chinese.length)]),
  () => raw(0xff),
  () => raw(0xb0 + next(0x19), 0xa1 + next(0x5e)),
];
const line = () => {
  const start = ["", "-", "+", " "][next(4)];
  const kind = kinds[next(kinds.length)];
  const parts = Array.from({ length: 1 + next(3) }, () => (next(4) === 0 ? utf8(" = value; ") : kind()));
  return join_(start, ...parts, ["\n", "\n", "\n", raw(0)][next(4)]);
};
const made = Array.from({ length: 160 }, (_, index) => {
  const parts = [];
  for (let count = 1 + next(6); count > 0; count--) parts.push(next(5) === 0 ? utf8(header) : line());
  let bytes = Buffer.concat(parts);
  const truncated = next(3) === 0;
  if (truncated) bytes = bytes.subarray(0, bytes.length - next(Math.min(4, bytes.length)));
  return [`made ${index}`, bytes, truncated];
});

const cases = [
  ...named.map(([name, bytes]) => [name, bytes, false]),
  ...cut.map(([name, bytes]) => [name, bytes, true]),
  ...made,
].map(([name, bytes, truncated]) => ({
  name,
  bytes: bytes.toString("base64"),
  truncated,
  text: decodeGitText(new Uint8Array(bytes), truncated),
}));
writeFileSync(
  join(import.meta.dirname, "expected/git_text.json"),
  `[\n${cases.map((value) => `  ${JSON.stringify(value)}`).join(",\n")}\n]\n`,
);
console.log(`${cases.length} texts`);

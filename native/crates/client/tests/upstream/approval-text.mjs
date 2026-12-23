// Writes expected/approval-text.json: how the redesigned web app shows what an approval asks to
// run (`approvalTextParts` of its `client-runtime/state/threadRequests.ts`, its own code), for
// made-up texts, and which code points its rules name. Needs `. scripts/upstream-env.sh`, then
// `node approval-text.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const source = execFileSync(
  "git",
  [
    "-C",
    process.env.TALIA_UPSTREAM,
    "show",
    `${WEB}:packages/client-runtime/src/state/threadRequests.ts`,
  ],
  { encoding: "utf8" },
);
const part = source.slice(
  source.indexOf("export interface ApprovalTextPart"),
  source.indexOf("export const PUSH_HOOKS_APPROVAL_LABEL"),
);

// A text is written as pieces, `[words, times]`, so that a long one stays short here.
const t = (...pieces) => pieces.map((piece) => (Array.isArray(piece) ? piece : [piece, 1]));
const made = (pieces) => pieces.map(([words, times]) => words.repeat(times)).join("");

const SMALL = { length: 20, namedRuns: 3, tailLength: 6, tailNamedRuns: 2 };
const WHOLE = [
  t("cargo test -p lamp"),
  t(""),
  t("echo ok \u202E\u2066 # hidden\u200B\u200C end"),
  t("a\r\nb\tc\u001B[31m\u0008x\u0000y\u007Fz\u0085w\u009F"),
  t("soft\u00ADhyphen \uFEFFmark\u2028line\u2029para\u00A0nbsp\u3000wide\u2800blank\u2002en"),
  t("\u3164filler \u115F\u034F\u061C\u180E\u2062\u2064\u206A\uFFA0 \u{E0041}\u{E007F}\u{E0100}"),
  t("family 👩‍👩‍👧 hand 👍🏽‍x heart ❤️ keys 1️⃣ #️⃣ *️ 2\uFE0F"),
  t("a\u200Db \u200D👩 👩\u200D 🏳️‍🌈 👨🏻‍💻 🧑🏿‍🚀 \u{1F3FD}\u200D👩 x\u{1F3FD}\u200D👩"),
  t("A\uFE0F ©\uFE0F ™\uFE0E 🀄\uFE0F \u{1FA00}\uFE0F 😀\uFE0E‍😀 🏴\u{E0067}\u{E007F}"),
  t("\u202Estart and end\u202E"),
];
const CUT = [
  t("abcdefghijklmnopqrst"),
  t("abcdefghijklmnopqrstu"),
  t("abcdefghijklm😀opqrstuvwxyz"),
  t("abcdefghijklmnopqrstuvw😀yzABCD"),
  t("abcdefghijklmnopqrstuvwxy😀ABCD"),
  t("a\u200Bb\u200Bc\u200Bd\u200Be\u200Bf"),
  t("a\u200Bb\u200Bc\u200Bd\u200Be\u200Bf\u200Bg\u200Bh\u200Bi\u200Bj\u200Bk\u200Bl\u200Bm"),
  t(["x", 30], "\u200Ba\u200Bb\u200Bc"),
  t("\u200Ba\u200Bb\u200Bc", ["x", 30]),
  t("\u200Ba\u200Bb\u200Bc", "xxxx"),
  t(["\u202E", 40]),
  t(["😀", 15]),
  t("👩‍👩‍👧 👩‍👩‍👧 👩‍👩‍👧 👩‍👩‍👧"),
];
const LONG = [
  t("cat > run.sh <<'EOF'\n", ["echo a line of the script\n", 1100], "EOF\nrm -rf build\n"),
  t("cat > run.sh <<'EOF'\n", ["echo a line of the script\n", 7700], "EOF\nrm -rf build\n"),
  t(["y", 100000]),
  t(["y", 100001]),
  t(["x\u200B", 2500], "the end"),
  t(["a", 95999], "😀", ["b", 5000]),
  t(["z", 120000], ["x\u200B", 300], "last"),
];

// How a row shows a command's control characters.
const label = execFileSync(
  "git",
  [
    "-C",
    process.env.TALIA_UPSTREAM,
    "show",
    `${WEB}:packages/client-runtime/src/work-log/commandLabel.ts`,
  ],
  { encoding: "utf8" },
);
const pictures = label.slice(
  label.indexOf("const CONTROL_CHARACTERS"),
  label.indexOf("\n}", label.indexOf("export function withVisibleControlCharacters")) + 2,
);
const CONTROLS = `${String.fromCharCode(...Array.from({ length: 0xa1 }, (_, code) => code))}\u202E`;

const dir = mkdtempSync(join(tmpdir(), "approval-text-"));
try {
  writeFileSync(join(dir, "logic.ts"), part);
  const web = await import(join(dir, "logic.ts"));
  writeFileSync(
    join(dir, "pictures.ts"),
    pictures.replace("export function commandDisplayText", "function unused"),
  );
  const rows = await import(join(dir, "pictures.ts"));

  // A long part is told by its ends and its length.
  const short = (words) =>
    words.length > 80 ? `${words.slice(0, 30)}…${words.slice(-30)}#${words.length}` : words;
  const parts = (list) => list.map((one) => [short(one.text), one.named === true]);
  const run = (pieces, limit) => {
    const shown = web.approvalTextParts(made(pieces), limit);
    return {
      text: pieces,
      parts: parts(shown.parts),
      tail: parts(shown.tail),
      shown: shown.shownLength,
      hidden: shown.hiddenLength,
      length: shown.length,
    };
  };

  // Which code points are named when they stand alone, and which of those that a joiner or a
  // selector may follow count as a picture, as ranges.
  const ranges = (is) => {
    const found = [];
    for (let code = 0; code <= 0x10ffff; code += 1) {
      if (code >= 0xd800 && code <= 0xdfff) continue;
      if (!is(String.fromCodePoint(code))) continue;
      const last = found.at(-1);
      if (last && last[1] === code - 1) last[1] = code;
      else found.push([code, code]);
    }
    return found;
  };
  const named = (text) => web.approvalTextParts(text).parts.some((one) => one.named);

  const expected = {
    controls: [CONTROLS, rows.withVisibleControlCharacters(CONTROLS)],
    whole: WHOLE.map((pieces) => run(pieces)),
    small: { limit: SMALL, cases: CUT.map((pieces) => run(pieces, SMALL)) },
    long: LONG.map((pieces) => run(pieces)),
    named: ranges(named),
    // A selector right after it is part of an emoji and keeps quiet.
    pictures: ranges((one) => one !== "\uFE0F" && !named(one) && !named(`${one}\uFE0F`)),
    // A joiner after its skin tone and before a picture keeps quiet.
    bases: ranges((one) => !named(`${one}\u{1F3FD}\u200D\u{1F469}`)),
  };
  mkdirSync(new URL("expected/", import.meta.url), { recursive: true });
  writeFileSync(
    new URL("expected/approval-text.json", import.meta.url),
    `${JSON.stringify(expected)}\n`,
  );
} finally {
  rmSync(dir, { recursive: true, force: true });
}

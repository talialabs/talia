// Records what upstream's JavaScript makes of awkward text and tool results,
// for the Rust ports of it.
//
//   . scripts/upstream-env.sh
//   node crates/talia-store/upstream/make-text-fixtures.mjs
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { upstreamModule } from "./lib.mjs";
import { imageItems, png, quote } from "./seeds.mjs";

const { readableSearchText, cjkSearchPairs } = await upstreamModule(
  "src/orchestration-v2/messageSearchIndex.ts",
);
const { stripUnservedToolOutputImageBytes } = await upstreamModule(
  "src/orchestration-v2/toolOutputImageBytes.ts",
);

// The same inputs every time.
let state = 2026;
const random = (limit) => {
  state = (state * 48271) % 2147483647;
  return state % limit;
};
const pick = (values) => values[random(values.length)];
const compose = (fragments, count) => Array.from({ length: count }, () => pick(fragments)).join("");

const markdown = [
  ..."[]()<>`\\!\"' \n\r\t.:#*_&;/?=%",
  "[",
  "]",
  "(",
  ")",
  "](",
  "![",
  "](<",
  ">)",
  "a",
  "file.md",
  "é",
  "😀",
  "&#91;",
  "&#93;",
  "``",
  "\n\n",
  "\u00a0",
  "\\[",
  "\\)",
  ' "t"',
  " 'u'",
  " (v)",
  "((((((((((((((((((((((((((((((((((",
];
const cjk = [
  "东",
  "京",
  "の",
  "灯",
  "台",
  "ア",
  "ー",
  "が",
  "\u3099",
  "か",
  "\u1112",
  "\u1161",
  "\u11ab",
  "한",
  "글",
  "豈",
  "︀",
  "々",
  "・",
  "。",
  "𠀋",
  "a",
  "é",
  " ",
  "\u1100",
];

const link = quote.slice(quote.indexOf("(") + 1, -1);
const href = (change) => `[Assistant quote](${change(link)})`;
const citations = [
  quote,
  `before ${quote} between ${quote} after`,
  href((value) => value.replace("start=0", "start=33")),
  href((value) => value.replace("start=0", "start=-1")),
  href((value) => value.replace("end=33", "end=9007199254740993")),
  href((value) => `${value}&extra=1`),
  href((value) => `${value}&text=again`),
  href((value) => value.replace("/thread%3Aquoted", "/%20")),
  href((value) => value.replace("/thread%3Aquoted", "/%ff")),
  href((value) => value.replace("/thread%3Aquoted", "/%zz")),
  href((value) => value.replace("/thread%3Aquoted", "/..")),
  href((value) => value.replace("/thread%3Aquoted", "")),
  href((value) => `${value}#`),
  href((value) => `${value}#x`),
  href((value) => value.replace("//v1/", "//v2/")),
  href((value) => value.replace(/text=[^&]*/, "text=+%20+")),
  href((value) => value.replace(/text=[^&]*/, `text=${"x".repeat(8001)}`)),
  href((value) => value.replace(/text=[^&]*/, `text=${"😀".repeat(4000)}`)),
  href((value) => value.replace(/prefix=[^&]*/, `prefix=${"p".repeat(33)}`)),
  href((value) => value.replace(/comment=[^&]*/, "comment=")),
  href((value) => value.replace(/&comment=[^&]*/, "")),
  href((value) => value.replace(/text=[^&]*/, "text=%ff%")),
  `[Assistant quote](${link} )`,
  `[Assistant quote](${link}`,
  `[assistant quote](${link})`,
  `[Assistant quote](t3-citation://v1/)`,
  `[[Assistant quote](${link})](https://example.test/outer)`,
];

const texts = [
  ...citations,
  "",
  "[a](b)",
  "[a\\](b)",
  "[[inner](x)](y)",
  "![[inner](x)](y)",
  "[![image](x)](y)",
  "[a](<b c> 'd')",
  "[a](<>)",
  "[a](<b)",
  "[a](b\n\nc)",
  "[a](\nb)",
  "`[a](b)` [`c`](d) [e`](f)`",
  "[\\_\\_init\\_\\_.py](file)",
  "[a&#91;0&#93;](b)",
  `[a](${"(".repeat(33)}${")".repeat(33)})`,
  `[a](${"(".repeat(32)}${")".repeat(32)})`,
];
const labels = ["a", "\\_", "\\[", "\\]", "\\.", "&#91;", "&#93;", "[", "]", "`", "![", "](x)", "é", " ", "\n"];
const addresses = ["x", "<a b>", "a(b)", "<>", "<", " x ", 'x "t"', "x 'u'", "x (v)", "x\n", "a\\)", "a b", ""];
for (let index = 0; index < 2500; index += 1) {
  const text = compose(markdown, 1 + random(30));
  // Most random runs hold no link, so give many of them the makings of one.
  texts.push(
    [
      () => text,
      () => `[${text}](${compose(markdown, random(8))})`,
      () => `${compose(labels, random(3))}[${compose(labels, 1 + random(8))}](${pick(addresses)})`,
    ][index % 3](),
  );
}
const words = [];
for (let index = 0; index < 600; index += 1) words.push(compose(cjk, 1 + random(14)));

const output = (depth) => {
  if (depth > 3 || random(3) === 0) {
    return pick([png, png.slice(0, 63), `${png}==`, `${png}===`, `data:image/png;base64,${png}`, "x", 1, null]);
  }
  if (random(4) === 0) return Array.from({ length: random(4) }, () => output(depth + 1));
  const keys = ["type", "data", "blob", "base64", "image", "mimeType", "source", "media_type", "content", "result", "sizeBytes", "file"];
  return Object.fromEntries(
    Array.from({ length: 1 + random(5) }, () => {
      const key = pick(keys);
      if (key === "type") return [key, pick(["image", "base64", "text", "image/png", 3])];
      if (key === "mimeType" || key === "media_type") {
        return [key, pick(["image/png", "IMAGE/JPEG", "image/svg+xml", "text/plain"])];
      }
      return [key, output(depth + 1)];
    }),
  );
};
const items = imageItems();
for (let index = 0; index < 400; index += 1) {
  items.push({
    type: "dynamic_tool",
    output: output(0),
    ...(random(5) === 0 ? { viewedImagePath: pick(["a.png", "a.txt", "file://a.jpg", "http://a.gif"]) } : {}),
  });
}

const write = (file, rows) => {
  const path = NodePath.join(import.meta.dirname, "../tests/fixtures", file);
  NodeFS.writeFileSync(path, `[\n${rows.map((row) => JSON.stringify(row)).join(",\n")}\n]\n`);
  console.log(`${file}: ${rows.length} rows, ${NodeFS.statSync(path).size} bytes`);
};

write(
  "search-text.json",
  texts.map((text) => [text, readableSearchText(text)]),
);
write(
  "cjk-pairs.json",
  [...words, "", "plain é", quote].map((text) => [text, cjkSearchPairs(text)]),
);
write(
  "tool-images.json",
  items.map((item) => {
    const json = JSON.stringify(item);
    // Parsed, as a stored row is: equal blocks are then distinct objects.
    const parsed = JSON.parse(json);
    const stripped = stripUnservedToolOutputImageBytes(parsed);
    return [json, stripped === parsed ? null : JSON.stringify(stripped)];
  }),
);

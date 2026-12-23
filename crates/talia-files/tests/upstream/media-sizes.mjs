// Writes $TALIA_OUT: what upstream's `readMessageMediaSizes` finds for many
// invented answers over a folder of made-up pictures.
//
//   { files: { path: base64 }, links: { path: target }, cases: [[markdown, sizes]] }
//
// `{root}` stands for the folder. Runs in upstream's server package.
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";

import * as NodeServices from "@effect/platform-node/NodeServices";
import * as Effect from "effect/Effect";

import { readMessageMediaSizes } from "./src/assets/MessageMediaSizes.ts";

const root = NodeFS.realpathSync(NodeFS.mkdtempSync(NodePath.join(process.env.HOME, "media-")));

const png = (width, height) => {
  const bytes = Buffer.alloc(33);
  bytes.set([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13]);
  bytes.write("IHDR", 12);
  bytes.writeUInt32BE(width, 16);
  bytes.writeUInt32BE(height, 20);
  return bytes;
};
const gif = (width, height) => {
  const bytes = Buffer.alloc(13);
  bytes.write("GIF89a");
  bytes.writeUInt16LE(width, 6);
  bytes.writeUInt16LE(height, 8);
  return bytes;
};
const names = [
  "a.png", "b.png", "dark.png", "light.png", "UP.PNG", "with space.png", "50%.png", "a%20b.png",
  "ä.png", "図.png", "q?x.png", "h#x.png", "p(1).png", "amp&b.png", "star*s*.png", "under_s_.png",
  "quote'.png", 'double".png', "back\\slash.png", "sub/c.png", "sub dir/d.png", ".hidden/e.png",
  "a:b.png", "plus+.png", "[x].png", "at@2x.png", "comma,.png", "C:/drive.png",
];
const files = Object.fromEntries(names.map((name, at) => [name, png(100 + at, 50 + at)]));
files["g.gif"] = gif(7, 9);
files["wrong.jpg"] = png(3, 4);
files["broken.png"] = Buffer.from("no picture");
files["empty.png"] = Buffer.alloc(0);
files["v.mp4"] = Buffer.from("no video");
files["n.txt"] = png(5, 6);
files["s.svg"] = Buffer.from('<svg width="3" height="4" xmlns="http://www.w3.org/2000/svg"/>');
for (let at = 0; at < 40; at += 1) files[`many/${at}.png`] = png(at + 1, 1);
const links = { "link.png": "sub/c.png", "gone.png": "nowhere.png", "linked": "sub" };
for (const [name, bytes] of Object.entries(files)) {
  const path = NodePath.join(root, name);
  NodeFS.mkdirSync(NodePath.dirname(path), { recursive: true });
  NodeFS.writeFileSync(path, bytes);
}
for (const [name, target] of Object.entries(links)) {
  NodeFS.symlinkSync(target, NodePath.join(root, name));
}
NodeFS.mkdirSync(NodePath.join(root, "folder.png"));

const destinations = [
  ...[...Object.keys(files).filter((name) => !name.startsWith("many/")), ...Object.keys(links)]
    .flatMap((name) => [name, encodeURI(name), encodeURIComponent(name), `{root}/${name}`]),
  "folder.png", "missing.png", "linked/c.png", "./a.png", "../a.png", "sub/../a.png", "/a.png",
  "//a.png", "//host/a.png", "~/a.png", "a.png?raw=1", "a.png#part", "?a.png", "#a.png", "",
  "a.png ", "http://example.com/a.png", "https://example.com/a.png", "HTTPS://example.com/a.png",
  "data:image/png;base64,AAAA", "javascript:a.png", "blob:a.png", "ftp://h/a.png", "mailto:a.png",
  "file://{root}/a.png", "file://localhost{root}/a.png", "file://host{root}/a.png",
  "FILE://{root}/a.png", "file:{root}/a.png", "file:///", "file://{root}/50%.png",
  "file://{root}/50%25.png", "file://{root}/with%20space.png", "file://{root}/with space.png",
  "file://{root}/sub/../a.png", "file://{root}/a.png?x#y", "file://{root}/%zz.png",
  "C:\\a.png", "C:/a.png", "/C:/a.png", "\\\\host\\a.png", "sub\\c.png", "a.png\\", "%61.png",
  "a%2Epng", "%ff.png", "a&#46;png", "a&period;png", "amp&amp;b.png", "&auml;.png", "{root}//a.png",
  "{root}/./a.png", "<a.png>", "a.png/", "a.p\\ng", "a\\.png", "a\u00a0b.png",
];
const syntaxes = [
  (to) => `![x](${to})`,
  (to) => `![x](<${to}>)`,
  (to) => `![x][r]\n\n[r]: ${to}`,
  (to) => `<img src="${to}">`,
  (to) => `a <img alt='x' src='${to}' /> b`,
  (to) => `<img src=${to}>`,
  (to) => `<picture><source media="(prefers-color-scheme: dark)" srcset="${to}"><img src="b.png"></picture>`,
];
const images = [
  "no picture", "![", "![x]", "![x](", "![](a.png)", '![x](a.png "title")', "![x](a.png 'title')",
  "![x](a.png (title))", "![x]( a.png )", "![x](\na.png\n)", "![x] (a.png)", "\\![x](a.png)",
  "!\\[x](a.png)", "`![x](a.png)`", "``![x](a.png)`` ![y](b.png)", "```\n![x](a.png)\n```",
  "~~~md\n![x](a.png)\n~~~\n![y](b.png)", "    ![x](a.png)", "\t![x](a.png)", "> ![x](a.png)",
  "- ![x](a.png)\n- ![y](b.png)", "1. one\n\n   ![x](a.png)", "- one\n\n      ![x](a.png)",
  "# ![x](a.png)", "![x](a.png)\n===", "**![x](a.png)**", "_![x](a.png)_", "~~![x](a.png)~~",
  "[![x](a.png)](https://example.com)", "[![x](a.png)](b.png)", "![x ![y](b.png)](a.png)",
  "![[y](b.png)](a.png)", "| a | b |\n| - | - |\n| ![x](a.png) | ![y](b.png) |",
  "| a |\n| - |\n| ![x\\|y](a.png) |", "a[^1]\n\n[^1]: ![x](a.png)", "[^1]: ![x](a.png)",
  "![x][a.png]", "![r]\n\n[r]: a.png", "![r][]\n\n[r]: <a.png> 'title'", "![R]\n\n[r]: a.png",
  "[r]: a.png", "![r]\n\n[r]: a.png\n[r]: b.png", "![x](a.png)![y](b.png)![z](a.png)",
  "![x](b.png)\n![y](a.png)", "![x](a.png)\r\n![y](b.png)", "- [ ] ![x](a.png)", "- [x] ![x](a.png)",
  "> [!NOTE]\n> ![x](a.png)", "![x](a.png){width=3}", "$![x](a.png)$", "$$\n![x](a.png)\n$$",
  "---\ntitle: ![x](a.png)\n---\n", "図![x](a.png)図", "**図![x](a.png)。**図",
  "  ![x](a.png)", " a\n   ![x](a.png)", "10) ![x](a.png)",
  "<IMG SRC=\"a.png\">", "<img src=\"a.png\"/>", "<img\n  src=\"a.png\"\n  width=\"3\"\n>",
  "<img src = \"a.png\">", "<img src>", "<img>", "<img src=\"\">", "<img src=\"a.png\" src=\"b.png\">",
  "<img alt=\"a > b\" src=\"a.png\">", "<img alt=\"src='b.png'\" src=\"a.png\">", "<img src=\"a.png\"",
  "<img data-src=\"a.png\">", "<image src=\"a.png\">", "<!-- <img src=\"a.png\"> -->",
  "<!-- <img src=\"a.png\"> --> <img src=\"b.png\">", "<!--\n\n<img src=\"a.png\">\n\n-->",
  "`<img src=\"a.png\">`", "```html\n<img src=\"a.png\">\n```", "    <img src=\"a.png\">",
  "\\<img src=\"a.png\">", "&lt;img src=\"a.png\"&gt;", "<div><img src=\"a.png\"></div>",
  "<div>\n\n![x](a.png)\n\n</div>", "<div>\n![x](a.png)\n</div>", "<p>![x](a.png)</p>",
  "<details><summary>s</summary>\n\n![x](a.png)\n\n<img src=\"b.png\">\n</details>",
  "<table><tr><td><img src=\"a.png\"></td></tr></table>", "<table><img src=\"a.png\"></table>",
  "<script><img src=\"a.png\"></script><img src=\"b.png\">", "<style><img src=\"a.png\"></style>",
  "<title><img src=\"a.png\"></title><img src=\"b.png\">", "<textarea><img src=\"a.png\"></textarea>",
  "<noscript><img src=\"a.png\"></noscript>", "<svg><img src=\"a.png\"></svg>",
  "<svg><image src=\"a.png\"/></svg>", "<template><img src=\"a.png\"></template>",
  "<iframe><img src=\"a.png\"></iframe>", "<video src=\"v.mp4\" poster=\"a.png\"></video>",
  "<a href=\"b.png\"><img src=\"a.png\"></a>", "<img srcset=\"a.png 2x\" src=\"b.png\">",
  "<img srcset=\"a.png 2x\">", "<style>\n\n![x](a.png)\n\n</style>", "<b><img src=\"a.png\">",
  "<script>\n\n![x](a.png)", "<unknown><img src=\"a.png\"></unknown>", "<select><img src=\"a.png\"></select>",
  "<div title=\"<img src='a.png'>\">x</div>", "<pre>![x](a.png)</pre>", "<pre><img src=\"a.png\"></pre>",
];
const dark = '<source media="(prefers-color-scheme: dark)" srcset="dark.png">';
const light = '<source media="(prefers-color-scheme: light)" srcset="light.png">';
const image = '<img src="a.png">';
images.push(
  `<picture>${dark}${light}${image}</picture>`, `<picture>${light}${dark}${image}</picture>`,
  `<picture>${dark}${image}</picture>`, `<picture>${dark}</picture>${image}`,
  `<picture>${image}${dark}</picture>`, `<picture>${dark}${dark.replace("dark.png", "b.png")}${image}</picture>`,
  `<picture>${dark}${image}<img src="b.png"></picture>`, `<picture>\n  ${dark}\n  ${light}\n  ${image}\n</picture>`,
  `<picture>\n\n${dark}\n\n${image}\n\n</picture>`, `<picture>${dark}![x](a.png)</picture>`,
  `<picture>${dark.replace("dark.png", "dark.png 2x, b.png 3x")}${image}</picture>`,
  `<picture>${dark.replace("dark.png", " dark.png, b.png")}${image}</picture>`,
  `<picture>${dark.replace("(prefers", "screen and (prefers")}${image}</picture>`,
  `<picture>${dark.replace("prefers-color-scheme: dark", " PREFERS-COLOR-SCHEME :DARK ")}${image}</picture>`,
  `<picture><source srcset="dark.png">${image}</picture>`, `${dark}${image}`,
  `<picture>${dark.replace("dark.png", "")}${dark}${image}</picture>`,
  `<picture>${dark}<span>${image}</span></picture>`, `<p align="center"><picture>${dark}${image}</picture></p>`,
  `<picture>${dark}<img alt="x"></picture>`, `<video>${dark}</video>${image}`,
  Array.from({ length: 40 }, (_, at) => `![${at}](many/${at}.png)`).join("\n"),
  Array.from({ length: 40 }, (_, at) => `![${at}](${at < 5 ? "missing" : "many/"}${at}.png)`).join(" "),
);
const cases = new Set(images);
for (const to of new Set(destinations)) for (const syntax of syntaxes) cases.add(syntax(to));

const shown = (text) => text.replaceAll(root, "{root}");
const rows = [];
for (const markdown of cases) {
  const sizes = await Effect.runPromise(
    readMessageMediaSizes(markdown.replaceAll("{root}", root), root).pipe(
      Effect.provide(NodeServices.layer),
    ),
  );
  const list = Object.entries(sizes ?? {}).map(([key, { width, height }]) => [shown(key), width, height]);
  rows.push(JSON.stringify([markdown, list]));
}
const encoded = Object.fromEntries(
  Object.entries(files).map(([name, bytes]) => [name, bytes.toString("base64")]),
);
NodeFS.writeFileSync(
  process.env.TALIA_OUT,
  `{"files":${JSON.stringify(encoded)},\n"links":${JSON.stringify(links)},\n"cases":[\n${rows.join(",\n")}\n]}\n`,
);
console.log("media sizes:", rows.length, "answers");
process.exit(0);

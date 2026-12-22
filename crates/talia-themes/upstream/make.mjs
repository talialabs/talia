// Writes data/themes.json, the texts and names the themes come with, and
// tests/fixtures/cases.json, what upstream says of some CSS and sidebar row
// layouts.
//
//   . scripts/upstream-env.sh
//   node crates/talia-themes/upstream/make.mjs
import * as NodeFS from "node:fs";
import * as NodeURL from "node:url";
import { load } from "./lib.mjs";

const shared = "node_modules/@t3tools/shared/src/";
const css = await load(`${shared}themeCss.ts`);
const layout = await load(`${shared}sidebarRowLayout.ts`);
const palettes = await load(`${shared}themePalettes.ts`);

const write = (path, value) =>
  NodeFS.writeFileSync(
    NodeURL.fileURLToPath(new URL(path, import.meta.url)),
    `${JSON.stringify(value, null, 2)}\n`,
  );

write("../data/themes.json", {
  guide: `${css.THEME_GUIDE}\n\n${layout.SIDEBAR_ROW_LAYOUT_GUIDE}`,
  defaultLayout: layout.DEFAULT_STORED_SIDEBAR_ROW_LAYOUT,
  builtIn: palettes.MOBILE_THEME_IDS,
  stock: palettes.MOBILE_DEFAULT_THEME_ID,
  unpublishable: [...palettes.UNPUBLISHABLE_THEME_IDS],
});

const sheets = [
  ".a{color:red}",
  "@import 'x.css';",
  "@IMPORT url(x.css);",
  "/* @import */ .a{}",
  '.a::after{content:"@import url(x)"}',
  ".a{background:url(https://example.com/a.png)}",
  ".a{background:url( 'https://example.com/a.png' )}",
  '.a{background:url("data:image/png;base64,AA==")}',
  ".a{background:url(data:image/png;base64,AA==)}",
  ".a{fill:url(#gradient)}",
  ".a{fill:URL( \"#g\")}",
  ".a{background:url(a.png)}",
  ".a{background:url(\u00a0data:x)}",
  ".a{background:image-set('a.png' 1x)}",
  ".a{src:SRC('a')}",
  ".a{content:'image-set('}",
  "@font-face{src:url(//example.com/f.woff)}",
  ".a{x:'/*'}.b{background:url(a.png)}/* */",
  ".a{x:\\'}.b{background:url(a.png)}",
  ".a{background:url(x'y)}.b{background:url(z)}",
  "/* url(a.png) */",
  "/* unterminated url(a.png)",
  '.a{x:"\\"url(a.png)"}',
  "",
];
const layouts = [
  {},
  layout.DEFAULT_STORED_SIDEBAR_ROW_LAYOUT,
  { top: ["title"] },
  { side: ["title"] },
  { keep: ["middle"] },
  { keep: [] },
  { keep: ["bottom", "middle"] },
  { top: ["titel"] },
  { top: ["title:wide"] },
  { top: ["branch:small"] },
  { top: ["time:wide"] },
  { top: ["time:a:b"] },
  { hidden: ["spacer"] },
  { hidden: ["title"] },
  { top: ["title", "title:wrap"] },
  { top: ["spacer", "spacer", "spacer", "spacer", "spacer", "spacer", "spacer"] },
  {
    top: ["title:wrap", "spacer", "spacer"],
    hidden: ["projectIcon", "projectName", "environment:compact", "branch", "terminals"],
    bottom: ["pullRequest", "issues", "agents", "subagents", "time"],
    keep: ["middle", "bottom"],
  },
];
write("../tests/fixtures/cases.json", {
  css: sheets.map((sheet) => [sheet, css.themeCssLoadsRemoteFiles(sheet)]),
  layouts: layouts.map((given) => [given, layout.sidebarRowLayoutProblem(given)]),
});

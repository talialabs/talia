// The states of the switch and of the checkbox on one picture each, to look at: ours, and beside it
// the web app's of the same state. Light and dark.
//
//   node sheet.mjs --ours <directory of pictures> --web <directory> --out <directory>
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { parseArgs } from "node:util";

import { openBrowser } from "./cdp.mjs";
import { fontFaces } from "./fonts.mjs";

const { values } = parseArgs({
  options: { ours: { type: "string" }, web: { type: "string" }, out: { type: "string" } },
});
const LOOKS = ["rest", "pointer", "pressed", "keys", "disabled", "disabled-pointer"];
const SHEETS = {
  switch: {
    width: 56,
    rows: ["usual", "small", "tiny"].flatMap((size) => ["off", "on", "mixed"].map((value) => `${size}-${value}`)),
  },
  checkbox: { width: 40, rows: ["off", "on", "mixed"] },
};

const cell = (folder, name, width) => {
  const path = folder && join(folder, `${name}.png`);
  return path && existsSync(path)
    ? `<img style="width:${width}px" src="data:image/png;base64,${readFileSync(path).toString("base64")}">`
    : `<span style="display:inline-block;width:${width}px;color:#999;text-align:center">–</span>`;
};

mkdirSync(values.out, { recursive: true });
const browser = await openBrowser();
try {
  for (const [part, { width, rows }] of Object.entries(SHEETS)) {
    const table = (theme) => {
      const ground = theme === "dark" ? "#000" : "#fff";
      const words = theme === "dark" ? "#ddd" : "#222";
      const body = rows.map((row) => `<tr><th>${row}</th>${LOOKS.map((look) => {
        const name = `${part}-${row}-${look}.${theme}`;
        return `<td>${cell(values.ours, name, width)}<i></i>${cell(values.web, name, width)}</td>`;
      }).join("")}</tr>`);
      return `<table style="background:${ground};color:${words}"><tr><th>${theme}</th>${LOOKS.map((look) => `<th>${look}<br><small>ours · web</small></th>`).join("")}</tr>${body.join("")}</table>`;
    };
    const html = `<!doctype html><meta charset="utf-8"><style>
${fontFaces()}
body{margin:0;padding:12px;background:#888;font:12px Inter,system-ui,sans-serif;display:inline-block}
table{border-collapse:collapse;margin-bottom:12px}
th,td{padding:4px 8px;border:1px solid #8886;text-align:center;white-space:nowrap}
img{vertical-align:middle}
i{display:inline-block;width:1px;height:28px;background:#8886;margin:0 4px;vertical-align:middle}
</style>${table("light")}<br>${table("dark")}`;
    const first = await browser.page(html, 1600, 800);
    const [wide, high] = await first.evaluate("[document.body.scrollWidth, document.body.scrollHeight]");
    const tab = await browser.page(html, wide, high);
    writeFileSync(join(values.out, `${part}-states.png`), await tab.picture());
    console.log(join(values.out, `${part}-states.png`));
  }
} finally {
  await browser.close();
}

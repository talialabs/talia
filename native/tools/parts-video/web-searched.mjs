// Measures the web app's own list with a search field, with refurnish on top, in a browser: the box
// of the panel, of the field and of its rows, and their colours at rest, marked, chosen and off. The
// answers are what `crates/parts/tests/searched.rs` holds ours against.
//
//   node web-searched.mjs --repo <web app checkout> --refurnish <checkout> [--ref <commit>]
//
// `--repo` lends its installed packages; neither checkout is written to.
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

import { bundle, sourceAt } from "./bundle.mjs";
import { openBrowser } from "./cdp.mjs";
import { fontFaces } from "./fonts.mjs";

const { values } = parseArgs({
  options: {
    repo: { type: "string" },
    refurnish: { type: "string" },
    ref: { type: "string", default: "121103fdb09f1065995f0f7fc9e53e7369c20656" },
    out: { type: "string", default: fileURLToPath(new URL("../../crates/parts/tests/web/searched.json", import.meta.url)) },
  },
});

/** The web app's own `cn`: which class wins over which hangs on how it is set up. */
function joined(source) {
  const file = readFileSync(join(source, "lib", "utils.ts"), "utf8");
  const setUp = /const twMerge = extendTailwindMerge\(\{.*?\n\}\);/s.exec(file);
  if (!setUp) throw new Error("lib/utils.ts sets up its classes another way");
  return `import { cx } from "class-variance-authority";
import { extendTailwindMerge } from "tailwind-merge";
${setUp[0]}
export const cn = (...inputs) => twMerge(cx(inputs));
`;
}

// The icons come from a package that is not in every checkout. Only their boxes and colours are
// measured, which the classes give them.
const ICONS = `const Sign = (props) => <svg viewBox="0 0 16 16" width="24" height="24" {...props}><circle cx="8" cy="8" r="4" /></svg>;
export { ${["CheckIcon", "ChevronsUpDownIcon", "ChevronDownIcon", "ChevronUpIcon", "SearchIcon", "XIcon"].map((name) => `Sign as ${name}`).join(", ")} };`;

const { script, style } = await sourceAt(values.refurnish, values.ref, (source) =>
  bundle({
    packages: values.repo,
    source,
    stubs: { "~/lib/utils": joined(source), "~/classicIcons": ICONS, "./spinner": "export const Spinner = () => null;", "~/components/ui/spinner": "export const Spinner = () => null;" },
    files: ["components/ui/combobox.tsx", "components/ui/input.tsx", "components/ui/scroll-area.tsx"],
    entry: `import { createRoot } from "react-dom/client";
import { flushSync } from "react-dom";
import * as C from ${JSON.stringify(join(source, "components", "ui", "combobox.tsx"))};
const Mark = () => <svg viewBox="0 0 16 16"><circle cx="8" cy="8" r="4" /></svg>;
const Words = ({ children }) => <span data-words>{children}</span>;
const List = ({ name, items, value, query, rows, children }) => <div style={{ height: 420 }}>
  <C.Combobox open items={items} value={value} inputValue={query} filter={null}>
    <C.ComboboxTrigger data-story={name + ".trigger"}>Open</C.ComboboxTrigger>
    <C.ComboboxPopup data-story={name + ".panel"} className="w-80">
      <C.ComboboxSearchInput data-story={name + ".field"} placeholder="Search" />
      <C.ComboboxEmpty data-story={name + ".none"}><Words>No matches found.</Words></C.ComboboxEmpty>
      <C.ComboboxList data-story={name + ".list"}>{rows}</C.ComboboxList>
      {children}
    </C.ComboboxPopup>
  </C.Combobox>
</div>;
const Page = () => <>
  <List name="some" items={["plain", "icon", "marked", "chosen", "both", "off"]} value="chosen" query="" rows={<>
    <C.ComboboxItem data-story="plain" value="plain"><Words>Send it</Words></C.ComboboxItem>
    <C.ComboboxItem data-story="icon" value="icon"><Mark /><Words>Send it</Words></C.ComboboxItem>
    <C.ComboboxItem data-story="marked" value="marked"><Words>Send it</Words></C.ComboboxItem>
    <C.ComboboxItem data-story="chosen" value="chosen"><Words>Send it</Words></C.ComboboxItem>
    <C.ComboboxItem data-story="both" value="chosen"><Words>Send it</Words></C.ComboboxItem>
    <C.ComboboxItem data-story="off" value="off" disabled><Words>Send it</Words></C.ComboboxItem>
  </>}><C.ComboboxStatus data-story="status"><Words>Showing 6 of 9</Words></C.ComboboxStatus></List>
  <List name="empty" items={[]} value={null} query="zz" rows={null} />
</>;
flushSync(() => createRoot(document.getElementById("root")).render(<Page />));
`,
  }),
);

// A headless browser says that it has no pointer, and then leaves out what is for one.
const page = (dark) => `<!doctype html><html class="${dark ? "dark" : ""}"><meta charset="utf-8"><style>
${fontFaces()}
${style.replaceAll(/@media \(hover:\s*hover\)/g, "@media all")}
#root{padding:20px;display:block}
</style><div id="root"></div><script>${script}</script>`;

// In the page: a colour as the eight bits a browser draws, with how much of it is seen.
const INSIDE = `
const drawn = (color) => {
  const canvas = Object.assign(document.createElement("canvas"), { width: 1, height: 1 });
  const pen = canvas.getContext("2d");
  pen.fillStyle = color;
  pen.fillRect(0, 0, 1, 1);
  const [r, g, b, a] = pen.getImageData(0, 0, 1, 1).data;
  return [r, g, b, Math.round((a / 255) * 100) / 100];
};
const one = (name) => {
  const found = document.querySelector('[data-story="' + name + '"]');
  if (!found) throw new Error("no " + name);
  return found;
};
const round = (value) => Math.round(value * 100) / 100;
const words = (name) => one(name).querySelector("[data-words]");
`;
const ROWS = ["plain", "icon", "marked", "chosen", "both", "off"];

const browser = await openBrowser();
try {
  const answer = { refurnish: values.ref, boxes: {}, light: {}, dark: {} };
  for (const theme of ["light", "dark"]) {
    const tab = await browser.page(page(theme === "dark"), 1200, 1400);
    // Base UI places what is open after a moment.
    await new Promise((done) => setTimeout(done, 800));
    // What the pointer or the arrows are at has this mark; Base UI sets it, here by hand.
    await tab.evaluate(`(() => { ${INSIDE}
      for (const marked of document.querySelectorAll("[data-highlighted]")) marked.removeAttribute("data-highlighted");
      for (const name of ["marked", "both"]) one(name).setAttribute("data-highlighted", "");
      document.activeElement?.blur();
    })()`);
    await new Promise((done) => setTimeout(done, 400));
    if (theme === "light") {
      answer.boxes = Object.fromEntries(await tab.evaluate(`(() => { ${INSIDE}
        const rect = (part) => part.getBoundingClientRect();
        const glass = (name) => one(name).closest(".dropdown-glass");
        const inner = (name) => {
          const row = one(name), look = getComputedStyle(row), said = getComputedStyle(words(name)), mark = row.querySelector("svg");
          return {
            high: round(rect(row).height), corner: parseFloat(look.borderTopLeftRadius), words: parseFloat(said.fontSize), weight: Number(said.fontWeight),
            left: round(rect(words(name)).left - rect(row).left), ...(mark ? { icon: round(rect(mark).width), mark: round(rect(mark).left - rect(row).left) } : {}),
          };
        };
        const panel = rect(glass("some.panel")), look = getComputedStyle(glass("some.panel"));
        const field = one("some.field"), line = field.closest("label").firstElementChild, sign = line.querySelector("svg");
        const none = one("empty.none"), empty = rect(glass("empty.panel"));
        const range = document.createRange(); range.selectNodeContents(words("empty.none"));
        return [
          ["panel", { corner: parseFloat(look.borderTopLeftRadius), edge: parseFloat(look.borderTopWidth), gap: round(panel.top - rect(one("some.trigger")).bottom), most: parseFloat(getComputedStyle(one("some.panel")).maxHeight.match(/23rem|\\d+(?:\\.\\d+)?px/)[0].replace("23rem", "368")) }],
          ["field", {
            top: round(rect(field).top - panel.top), high: round(rect(field).height), left: round(rect(field).left - panel.left + parseFloat(getComputedStyle(field).paddingLeft)), words: parseFloat(getComputedStyle(field).fontSize),
            sign: round(rect(sign).width), signLeft: round(rect(sign).left - panel.left), signTop: round(rect(sign).top - panel.top),
            line: round(rect(line).bottom - panel.top), lineLeft: round(rect(line).left - panel.left), lineRight: round(panel.right - rect(line).right), lineHigh: parseFloat(getComputedStyle(line).borderBottomWidth),
            list: round(rect(one("plain")).top - panel.top), listLeft: round(rect(one("plain")).left - panel.left),
          }],
          ...${JSON.stringify(ROWS)}.map((name) => [name, inner(name)]),
          ["none", { high: round(rect(none).height), words: parseFloat(getComputedStyle(words("empty.none")).fontSize), middle: round((rect(range).left + rect(range).right) / 2 - (empty.left + empty.right) / 2), all: round(empty.height) }],
          ["status", inner("status")],
        ];
      })()`));
    }
    answer[theme] = await tab.evaluate(`(() => { ${INSIDE}
      const shown = (name) => ({ fill: drawn(getComputedStyle(one(name)).backgroundColor), words: drawn(getComputedStyle(words(name)).color), seen: Number(getComputedStyle(one(name)).opacity) });
      const named = (name) => { document.body.style.setProperty("outline-color", "var(--" + name + ")"); return drawn(getComputedStyle(document.body).outlineColor); };
      const panel = getComputedStyle(one("some.panel").closest(".dropdown-glass")), field = one("some.field"), line = field.closest("label").firstElementChild;
      const rest = drawn(getComputedStyle(line).borderBottomColor);
      line.style.transition = "none"; field.focus();
      return {
        paint: Object.fromEntries(["background", "popover", "foreground", "muted-foreground", "ink-muted", "placeholder", "line", "ring"].map((name) => [name, named(name)])),
        panel: { fill: drawn(panel.backgroundColor), edge: drawn(panel.borderTopColor) },
        field: { words: drawn(getComputedStyle(field).color), empty: drawn(getComputedStyle(field, "::placeholder").color), sign: drawn(getComputedStyle(line.querySelector("svg")).color), line: rest, held: drawn(getComputedStyle(line).borderBottomColor) },
        none: shown("empty.none"), status: shown("status"),
        ...Object.fromEntries(${JSON.stringify(ROWS)}.map((name) => [name, shown(name)])),
      };
    })()`);
  }
  // A line for each, so that a change is seen.
  const lines = Object.entries(answer).map(([name, value]) => {
    if (typeof value === "string") return `"${name}": ${JSON.stringify(value)}`;
    const inside = Object.entries(value).map(([key, one]) => `  "${key}": ${JSON.stringify(one)}`);
    return `"${name}": {\n${inside.join(",\n")}\n}`;
  });
  writeFileSync(values.out, `{\n${lines.join(",\n")}\n}\n`);
  console.log(values.out);
} finally {
  await browser.close();
}

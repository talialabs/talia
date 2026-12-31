// Measures the web app's own menu and select, with refurnish on top, in a browser: the box of the
// panel and of each kind of row, and their colours at rest, marked by the pointer or the keys,
// chosen, and switched off. The answers are what `crates/parts/tests/menu.rs` holds ours against.
//
//   node web-menus.mjs --repo <web app checkout> --refurnish <checkout> [--ref <commit>]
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
    out: { type: "string", default: fileURLToPath(new URL("../../crates/parts/tests/web/menus.json", import.meta.url)) },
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
export { ${["CheckIcon", "ChevronRightIcon", "SearchIcon", "ChevronDownIcon", "ChevronUpIcon"].map((name) => `Sign as ${name}`).join(", ")} };`;

const TRIGGERS = ["xs", "compact", "sm", "default", "lg"];

const { script, style } = await sourceAt(values.refurnish, values.ref, (source) =>
  bundle({
    packages: values.repo,
    source,
    stubs: { "~/lib/utils": joined(source), "~/classicIcons": ICONS, "./spinner": "export const Spinner = () => null;" },
    files: ["components/ui/menu.tsx", "components/ui/select.tsx", "components/ui/button.tsx"],
    entry: `import { createRoot } from "react-dom/client";
import { flushSync } from "react-dom";
import * as M from ${JSON.stringify(join(source, "components", "ui", "menu.tsx"))};
import * as S from ${JSON.stringify(join(source, "components", "ui", "select.tsx"))};
const Mark = () => <svg viewBox="0 0 16 16"><circle cx="8" cy="8" r="4" /></svg>;
const Words = ({ children }) => <span data-words>{children}</span>;
const Page = () => <>
  <div style={{ height: 40 }}><M.Menu open modal={false}>
    <M.MenuTrigger data-story="menu.trigger">Open</M.MenuTrigger>
    <M.MenuPopup data-story="menu.panel" align="start">
      <M.MenuGroup>
        <M.MenuGroupLabel data-story="heading"><Words>Heading</Words></M.MenuGroupLabel>
        <M.MenuItem data-story="plain"><Words>Send it</Words></M.MenuItem>
        <M.MenuItem data-story="icon"><Mark /><Words>Send it</Words></M.MenuItem>
        <M.MenuItem data-story="lit"><Mark /><Words>Send it</Words></M.MenuItem>
        <M.MenuItem data-story="keys"><Words>Send it</Words><M.MenuShortcut data-end>K</M.MenuShortcut></M.MenuItem>
        <M.MenuItem data-story="detail"><Words>Send it</Words><M.MenuItemDetail data-end>18:00</M.MenuItemDetail></M.MenuItem>
        <M.MenuItem data-story="destructive" variant="destructive"><Mark /><Words>Send it</Words></M.MenuItem>
        <M.MenuItem data-story="off" disabled><Mark /><Words>Send it</Words></M.MenuItem>
      </M.MenuGroup>
      <M.MenuSeparator data-story="separator" />
      <M.MenuCheckboxItem data-story="check" checked><Words>Send it</Words></M.MenuCheckboxItem>
      <M.MenuCheckboxItem data-story="check.not" checked={false}><Words>Send it</Words></M.MenuCheckboxItem>
      <M.MenuCheckboxItem data-story="check.end" checked indicatorPlacement="end"><Words>Send it</Words></M.MenuCheckboxItem>
      <M.MenuRadioGroup value="a">
        <M.MenuRadioItem data-story="radio" value="a"><Words>Send it</Words></M.MenuRadioItem>
        <M.MenuRadioItem data-story="radio.lit" value="a"><Words>Send it</Words></M.MenuRadioItem>
        <M.MenuRadioItem data-story="radio.not" value="b"><Words>Send it</Words></M.MenuRadioItem>
      </M.MenuRadioGroup>
      <M.MenuSub><M.MenuSubTrigger data-story="submenu"><Mark /><Words>Send it</Words></M.MenuSubTrigger></M.MenuSub>
    </M.MenuPopup>
  </M.Menu></div>
  <div style={{ marginTop: 500 }}>
    {${JSON.stringify(TRIGGERS)}.map((size) => <div key={size}><S.Select value="a" items={{ a: "Send it" }}>
      <S.SelectTrigger data-story={"select." + size} size={size}><S.SelectValue data-words /></S.SelectTrigger></S.Select></div>)}
    {["pointer", "open"].map((look) => <div key={look}><S.Select value="a" items={{ a: "Send it" }}>
      <S.SelectTrigger data-story={"select." + look}><S.SelectValue data-words /></S.SelectTrigger></S.Select></div>)}
  </div>
  <div style={{ marginTop: 40 }}><S.Select open value="a" items={{ a: "Send it", b: "Keep it" }}>
    <S.SelectTrigger data-story="list.trigger"><S.SelectValue data-words /></S.SelectTrigger>
    <S.SelectPopup data-story="list.panel" alignItemWithTrigger={false}>
      <S.SelectItem data-story="option" value="a"><Words>Send it</Words></S.SelectItem>
      <S.SelectItem data-story="option.not" value="b"><Words>Keep it</Words></S.SelectItem>
    </S.SelectPopup>
  </S.Select></div>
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
`;
const ROWS = ["heading", "plain", "icon", "keys", "detail", "destructive", "check", "check.not", "check.end", "radio", "submenu", "option"];
const SHOWN = ["heading", "plain", "icon", "lit", "keys", "detail", "destructive", "off", "check", "check.not", "radio", "radio.lit", "radio.not", "submenu", "option", "option.not", "select.default", "select.pointer", "select.open"];

const browser = await openBrowser();
try {
  const answer = { refurnish: values.ref, boxes: {}, light: {}, dark: {} };
  for (const theme of ["light", "dark"]) {
    const tab = await browser.page(page(theme === "dark"), 1200, 1400);
    await tab.call("DOM.enable");
    await tab.call("CSS.enable");
    // Base UI places what is open after a moment.
    await new Promise((done) => setTimeout(done, 800));
    // What the pointer or the keys are at has this mark; Base UI sets it, here by hand.
    await tab.evaluate(`(() => { ${INSIDE}
      for (const marked of document.querySelectorAll("[data-highlighted]")) marked.removeAttribute("data-highlighted");
      for (const name of ["lit", "radio.lit"]) one(name).setAttribute("data-highlighted", "");
      one("select.open").setAttribute("data-popup-open", "");
    })()`);
    const { root } = await tab.call("DOM.getDocument", { depth: -1 });
    const { nodeId } = await tab.call("DOM.querySelector", { nodeId: root.nodeId, selector: '[data-story="select.pointer"]' });
    await tab.call("CSS.forcePseudoState", { nodeId, forcedPseudoClasses: ["hover"] });
    await new Promise((done) => setTimeout(done, 800));
    if (theme === "light") {
      answer.boxes = Object.fromEntries(await tab.evaluate(`(() => { ${INSIDE}
        const box = (name) => {
          const row = one(name);
          const [outer, words, mark, end] = [row, row.querySelector("[data-words]"), row.querySelector("svg"), row.querySelector("[data-end]")]
            .map((part) => part?.getBoundingClientRect());
          const look = getComputedStyle(row);
          const inner = getComputedStyle(row.querySelector("[data-words]"));
          return {
            high: round(outer.height), corner: parseFloat(look.borderTopLeftRadius),
            words: parseFloat(inner.fontSize), weight: Number(inner.fontWeight), left: round(words.left - outer.left),
            ...(mark ? { icon: round(mark.width), mark: round(mark.left - outer.left), after: round(outer.right - mark.right) } : {}),
            ...(end ? { end: parseFloat(getComputedStyle(row.querySelector("[data-end]")).fontSize), endWeight: Number(getComputedStyle(row.querySelector("[data-end]")).fontWeight), endRight: round(outer.right - end.right) } : {}),
          };
        };
        const panel = (name, first, trigger) => {
          // A select's panel is a box around the one that is seen.
          const outer = name === "list.panel" ? one(name).querySelector(".dropdown-glass") : one(name);
          const [a, b, c] = [outer, one(first), one(trigger)].map((part) => part.getBoundingClientRect());
          const look = getComputedStyle(outer);
          return { corner: parseFloat(look.borderTopLeftRadius), edge: parseFloat(look.borderTopWidth), left: round(b.left - a.left), top: round(b.top - a.top), gap: round(a.top - c.bottom), wide: round(a.width) };
        };
        const rule = one("separator").getBoundingClientRect();
        const [above, below] = [one("off"), one("check")].map((part) => part.getBoundingClientRect());
        return [
          ["menu", panel("menu.panel", "heading", "menu.trigger")],
          ["list", panel("list.panel", "option", "list.trigger")],
          ["separator", { high: round(rule.height), above: round(rule.top - above.bottom), below: round(below.top - rule.bottom), left: round(rule.left - above.left) }],
          ...${JSON.stringify(ROWS)}.map((name) => [name, box(name)]),
          ...${JSON.stringify(TRIGGERS)}.map((size) => ["select." + size, box("select." + size)]),
        ];
      })()`));
    }
    answer[theme] = await tab.evaluate(`(() => { ${INSIDE}
      const shown = (name) => {
        const row = one(name), look = getComputedStyle(row), mark = row.querySelector("svg"), end = row.querySelector("[data-end]");
        return {
          fill: drawn(look.backgroundColor), words: drawn(getComputedStyle(row.querySelector("[data-words]")).color), seen: Number(look.opacity),
          ...(mark ? { icon: drawn(getComputedStyle(mark).color), iconSeen: Number(getComputedStyle(mark).opacity) } : {}),
          ...(end ? { end: drawn(getComputedStyle(end).color) } : {}),
        };
      };
      const root = getComputedStyle(document.documentElement);
      const named = (name) => { document.body.style.setProperty("outline-color", "var(--" + name + ")"); return drawn(getComputedStyle(document.body).outlineColor); };
      const panel = getComputedStyle(one("menu.panel"));
      return {
        paint: Object.fromEntries(["background", "popover", "foreground", "muted-foreground", "ink-muted", "secondary-label", "icon-muted", "line", "destructive-foreground"].map((name) => [name, named(name)])),
        panel: { fill: drawn(panel.backgroundColor), edge: drawn(panel.borderTopColor), blur: panel.backdropFilter, moves: panel.transitionProperty + " " + panel.transitionDuration + " " + panel.animationName },
        separator: { fill: drawn(getComputedStyle(one("separator")).backgroundColor) },
        ...Object.fromEntries(${JSON.stringify(SHOWN)}.map((name) => [name, shown(name)])),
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

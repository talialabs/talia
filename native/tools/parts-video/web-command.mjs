// Measures the web app's own dialog with a search field and its rows (`components/ui/command.tsx`, as
// the command palette and the picker of a thread have it), with refurnish on top, in a browser: where
// the card, its field, its rows, its headings and its foot are, in a usual window, a narrow one and a
// low one, and the colours. The answers are what `crates/parts/tests/command.rs` holds ours against.
//
//   node web-command.mjs --repo <web app checkout> --refurnish <checkout> [--ref <commit>]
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
    out: { type: "string", default: fileURLToPath(new URL("../../crates/parts/tests/web/command.json", import.meta.url)) },
  },
});

const WINDOWS = { usual: [1200, 800], narrow: [400, 700], low: [1200, 400] };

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

const { script, style } = await sourceAt(values.refurnish, values.ref, (source) => {
  const ui = (name) => JSON.stringify(join(source, "components", "ui", name));
  return bundle({
    packages: values.repo,
    source,
    stubs: {
      "~/lib/utils": joined(source),
      "~/classicIcons": ICONS,
      "gt-react": "export const useGT = () => () => (parts) => parts[0];\n",
      "./spinner": "export const Spinner = () => null;",
      "~/components/ui/spinner": "export const Spinner = () => null;",
      "~/lib/windowControlsOverlay": "export const useNativeTitlebarHeight = () => 0;\n",
      "~/components/ui/open-popups": "export const closeOpenPopups = () => {};\n",
    },
    files: ["command.tsx", "autocomplete.tsx", "input.tsx", "kbd.tsx", "dialog-styles.ts", "scroll-area.tsx", "picker-row-content.tsx"].map((name) => `components/ui/${name}`),
    entry: `import { createRoot } from "react-dom/client";
import * as C from ${ui("command.tsx")};
import { PickerRowContent } from ${ui("picker-row-content.tsx")};
const Mark = () => <svg viewBox="0 0 16 16" width="16" height="16"><circle cx="8" cy="8" r="4" /></svg>;
const Words = ({ children }) => <span data-words>{children}</span>;
const Row = ({ name, under, ...rest }) => (
  <C.CommandItem data-story={name} value={name} {...rest}>
    <PickerRowContent icon={<Mark />} title={<Words>Send it</Words>} description={under && <span data-under className="truncate text-xs text-muted-foreground">Lighthouse</span>} />
  </C.CommandItem>
);
const many = document.body.dataset.story === "many";
createRoot(document.getElementById("root")).render(
  <C.CommandDialog open><C.CommandDialogPopup className="overflow-hidden">
    <C.Command mode="none" items={["rest", "marked", "under", "off"]}>
      <C.CommandInput placeholder="Search" />
      <C.CommandPanel className="flex max-h-[min(28rem,70vh)] flex-col"><C.CommandList>
        <C.CommandGroup items={["rest"]}>
          <C.CommandGroupLabel data-story="heading"><Words>Rows</Words></C.CommandGroupLabel>
          <Row name="rest" /><Row name="marked" /><Row name="under" under /><Row name="off" disabled />
        </C.CommandGroup>
        {many && Array.from({ length: 60 }, (_, at) => <Row key={at} name={"more-" + at} />)}
      </C.CommandList></C.CommandPanel>
      <C.CommandFooter><Words>Navigate</Words></C.CommandFooter>
    </C.Command>
  </C.CommandDialogPopup></C.CommandDialog>,
);
`,
  });
});

// A headless browser says that it has no pointer, and then leaves out what is for one.
const page = (dark, story) => `<!doctype html><html class="${dark ? "dark" : ""}"><meta charset="utf-8"><style>
${fontFaces()}
${style.replaceAll(/@media \(hover:\s*hover\)/g, "@media all")}
</style><body data-story="${story}"><div id="root"></div><script>${script}</script>`;

const INSIDE = `
const drawn = (color) => {
  const canvas = Object.assign(document.createElement("canvas"), { width: 1, height: 1 });
  const pen = canvas.getContext("2d");
  pen.fillStyle = color;
  pen.fillRect(0, 0, 1, 1);
  const [r, g, b, a] = pen.getImageData(0, 0, 1, 1).data;
  return [r, g, b, Math.round((a / 255) * 100) / 100];
};
const round = (value) => Math.round(value * 100) / 100;
const one = (name) => {
  const found = document.querySelector('[data-story="' + name + '"]');
  if (!found) throw new Error("no " + name);
  return found;
};
const card = document.querySelector('[data-slot="command-dialog-popup"]');
const slot = (name) => card.querySelector('[data-slot="' + name + '"]');
const outer = card.getBoundingClientRect();
const box = (part) => {
  const { left, top, width, height } = part.getBoundingClientRect();
  return [left - outer.left, top - outer.top, width, height].map(round);
};
const words = (part) => { const look = getComputedStyle(part); return { box: box(part), size: parseFloat(look.fontSize), line: parseFloat(look.lineHeight), weight: Number(look.fontWeight) }; };
// What the keyboard or the pointer is at has this mark; Base UI sets it, here by hand.
for (const marked of document.querySelectorAll("[data-highlighted]")) marked.removeAttribute("data-highlighted");
one("marked").setAttribute("data-highlighted", "");
`;

const browser = await openBrowser();
try {
  const answer = { refurnish: values.ref };
  for (const [name, size] of Object.entries(WINDOWS)) {
    answer[name] = { window: size };
    for (const story of ["few", "many"]) {
      const tab = await browser.page(page(false, story), ...size);
      // Longer than it takes to open.
      await new Promise((done) => setTimeout(done, 700));
      answer[name][story] = await tab.evaluate(`(() => { ${INSIDE}
        const input = card.querySelector('input:not([aria-hidden="true"])'), sign = slot("autocomplete-start-addon").querySelector("svg");
        return {
          card: [outer.left, outer.top, outer.width, outer.height].map(round), corner: parseFloat(getComputedStyle(card).borderTopLeftRadius), edge: parseFloat(getComputedStyle(card).borderTopWidth),
          field: { box: box(input), size: parseFloat(getComputedStyle(input).fontSize), left: round(box(input)[0] + parseFloat(getComputedStyle(input).paddingLeft)), sign: box(sign) },
          list: box(slot("command-list")), foot: words(slot("command-footer")),
          heading: { ...words(one("heading").querySelector("[data-words]")), all: box(one("heading")) },
          ...Object.fromEntries(["rest", "under"].map((row) => [row, { box: box(one(row)), corner: parseFloat(getComputedStyle(one(row)).borderTopLeftRadius), icon: box(one(row).querySelector("svg")), words: words(one(row).querySelector("[data-words]")) }])),
          second: words(one("under").querySelector("[data-under]")),
        };
      })()`);
    }
  }
  for (const theme of ["light", "dark"]) {
    const tab = await browser.page(page(theme === "dark", "few"), ...WINDOWS.usual);
    await new Promise((done) => setTimeout(done, 700));
    answer[theme] = await tab.evaluate(`(() => { ${INSIDE}
      const named = (name) => { document.body.style.setProperty("outline-color", "var(--" + name + ")"); return drawn(getComputedStyle(document.body).outlineColor); };
      const input = card.querySelector('input:not([aria-hidden="true"])'), foot = getComputedStyle(slot("command-footer"));
      const shown = (name) => { const row = one(name); row.style.transition = "none"; return { fill: drawn(getComputedStyle(row).backgroundColor), words: drawn(getComputedStyle(row.querySelector("[data-words]")).color), icon: drawn(getComputedStyle(row.querySelector("svg") ?? row).color), seen: Number(getComputedStyle(row).opacity) }; };
      return {
        paint: Object.fromEntries(["background", "popover", "foreground", "muted-foreground", "ink-muted", "placeholder", "line"].map((name) => [name, named(name)])),
        card: { fill: drawn(getComputedStyle(card).backgroundColor), edge: drawn(getComputedStyle(card).borderTopColor) },
        field: { words: drawn(getComputedStyle(input).color), empty: drawn(getComputedStyle(input, "::placeholder").color), sign: drawn(getComputedStyle(slot("autocomplete-start-addon").querySelector("svg")).color), seen: Number(getComputedStyle(slot("autocomplete-start-addon")).opacity) },
        heading: shown("heading"), rest: shown("rest"), marked: shown("marked"), off: shown("off"),
        second: drawn(getComputedStyle(one("under").querySelector("[data-under]")).color),
        foot: { fill: drawn(foot.backgroundColor), line: drawn(foot.borderTopColor), words: drawn(foot.color) },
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

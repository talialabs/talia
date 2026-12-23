// Writes expected/browser_styles.json: upstream's own style panel (`PickPreload.ts`) run on made-up
// elements, with a stand-in for the few things of a page it touches, and what its record builder
// (`previewAnnotationContextRecord`) says of the changes.
// Needs `. scripts/upstream-env.sh`, then `node browser_styles.mjs`.
import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const WEB = "6deba9acf37ba113e87354f4cf8d6aadf0370c1e";
const read = (path) =>
  execFileSync("git", ["-C", process.env.TALIA_UPSTREAM, "show", `${WEB}:${path}`], {
    encoding: "utf8",
    maxBuffer: 1 << 26,
  });

/** What stands between two places of a source, the first included. */
const between = (source, from, to) => {
  const start = source.indexOf(from);
  const end = source.indexOf(to, start);
  if (start < 0 || end < 0) throw new Error(`no ${from}`);
  return source.slice(start, end);
};
/** The named top-level function of a source file. */
const one = (source, name) => {
  const found = source.match(new RegExp(`^(export )?function ${name}\\b[\\s\\S]*?\\n}\\n`, "m"));
  if (!found) throw new Error(`no ${name}`);
  return found[0].replace(/^(export )?/, "export ");
};
const constant = (source, name) => {
  const found = source.match(new RegExp(`^(export )?const ${name} = .*;$`, "m"));
  if (!found) throw new Error(`no ${name}`);
  return found[0];
};

const picker = read("apps/desktop/src/preview/PickPreload.ts");
const controls = between(picker, "  const fontFamily = document.createElement", "  const tools: ReadonlyArray");

// The panel's code, between stand-ins for what it calls that is not its own.
const panel = `
export function panel(computed: any, rect: any) {
  const made: any[] = [];
  const set: any[] = [];
  const fields: any = {};
  const element = (): any => {
    const node: any = {
      value: "", type: "", dataset: {}, style: { cssText: "" }, className: "", options: [] as any[],
      on: {} as any, classList: { toggle() {} },
      addEventListener(type: string, listener: any) { node.on[type] = listener; },
      appendChild(child: any) { node.options.push(child); },
      append() {}, setAttribute() {}, replaceChildren() {},
    };
    made.push(node);
    return node;
  };
  const document = { createElement: element };
  const createSvg = () => ({});
  const createButton = () => element();
  const styleControl = () => {};
  const createUnitControl = () => element();
  const createUnitInput = () => element();
  const createStyleSection = () => element();
  const createField = (label: string, input: any) => ((fields[label] = input), element());
  const PRIMARY = "";
  const textSection = element(), colorsSection = element(), bordersSection = element(), sizingSection = element();
  const setStyleForSelected = (property: string, value: string) => set.push([property, value]);
  const selected = new Map([[1, { element: { getBoundingClientRect: () => rect } }]]);
  type SelectedElement = any;
  const getComputedStyle = () => computed;
${controls}
  return {
    fields: {
      ...fields,
      "Text color": textColor.text, Background: backgroundColor.text, "Border color": borderColor.text,
      Width: widthInput, Height: heightInput,
    },
    set,
    lock: aspectLock,
    sync: syncStyleControls,
  };
}
`;

const records = read("apps/web/src/lib/composerContextRecords.ts");
const elements = read("apps/web/src/lib/elementContext.ts");
const contracts = read("packages/contracts/src/composerContext.ts");
const record = [
  ...[
    "ELEMENT_STYLES_MAX_CHARS",
    "PREVIEW_COMMENT_MAX_CHARS",
    "PREVIEW_ELEMENTS_MAX",
    "PREVIEW_STYLE_CHANGES_MAX",
    "SHORT_STRING_MAX_CHARS",
  ].map((name) => constant(contracts, `COMPOSER_CONTEXT_${name}`)),
  one(read("packages/shared/src/assistantCitations.ts"), "splitsSurrogatePair"),
  one(elements, "truncateString"),
  one(elements, "clampOptionalShortString"),
  // What the record takes of other parts of the app, which is not under test here.
  "const previewAnnotationContextId = (id) => id, sanitizeComposerContextLabel = (label) => label;",
  "const previewAnnotationContextLabel = () => '', clampPageUrl = (url) => url, clampPageTitle = (title) => title;",
  "const clampContextText = (text) => text, previewAnnotationTargetSummary = () => '';",
  "const normalizeElementContextSelection = (element) => element, toKindScopedComposerContextId = (_, id) => id;",
  one(records, "previewAnnotationContextRecord"),
].join("\n");

const dir = mkdtempSync(join(tmpdir(), "browser-styles-"));
try {
  writeFileSync(join(dir, "panel.ts"), panel);
  writeFileSync(join(dir, "record.ts"), record);
  const { panel: make } = await import(join(dir, "panel.ts"));
  const { previewAnnotationContextRecord } = await import(join(dir, "record.ts"));

  const plain = {
    "font-family": '"Harbour Sans", sans-serif',
    "font-size": "13.5px",
    "font-weight": "400",
    "line-height": "normal",
    color: "rgb(0, 0, 0)",
    "background-color": "rgba(0, 0, 0, 0)",
    "border-color": "rgb(0, 0, 0)",
    opacity: "1",
    "border-radius": "0px",
    "border-width": "0px",
    padding: "1px 6px",
    margin: "0px",
    gap: "normal",
    rectWidth: 200,
    rectHeight: 100,
  };
  const looks = [
    plain,
    { ...plain, "font-family": "monospace", "font-weight": "bold", "font-size": "", gap: "4px 8px" },
    { ...plain, "font-size": "0px", "border-radius": "4.5px 2px", "border-width": "2.4px", rectWidth: 80.5, rectHeight: 0 },
    { ...plain, "border-radius": "50%", "font-weight": "650", "font-size": "1e2px", rectWidth: 31.49, rectHeight: 17.51 },
  ];
  const camel = (name) => name.replace(/-(\w)/g, (_, letter) => letter.toUpperCase());
  const computed = (all) =>
    Object.fromEntries(Object.entries(all).map(([name, value]) => [camel(name), value]));
  const open = (all) => {
    const made = make(computed(all), { width: all.rectWidth, height: all.rectHeight });
    made.sync();
    return made;
  };
  const shown = looks.map((all) => ({
    looks: all,
    controls: Object.fromEntries(Object.entries(open(all).fields).map(([label, field]) => [label, field.value])),
  }));

  // Each control, what it is set to (as a browser would hand it over) and the event it listens to.
  const values = {
    Font: ["change", ["serif", "system-ui"]],
    "Font size": ["input", ["20", "", "1.5", "016"]],
    "Font weight": ["change", ["700"]],
    "Line height": ["change", ["  1.4 ", "   "]],
    "Text color": ["change", [" red ", "#00ff00", ""]],
    Background: ["change", ["#112233", ""]],
    Opacity: ["input", ["0.35", "0"]],
    Radius: ["input", ["8", ""]],
    "Border color": ["change", ["blue"]],
    "Border width": ["input", ["3", ""]],
    Width: ["input", ["300", "1", "1.50", "0", "-5", ""]],
    Height: ["input", ["51", "0.2", "0", ""]],
    Padding: ["change", [" 1px 2px ", ""]],
    Margin: ["change", ["auto"]],
    Gap: ["change", ["12px"]],
  };
  const sets = [];
  for (const [field, [event, tries]] of Object.entries(values)) {
    for (const value of tries) {
      for (const all of field === "Width" || field === "Height" ? [plain, looks[3]] : [plain]) {
        for (const held of field === "Width" || field === "Height" ? [true, false] : [true]) {
          const made = open(all);
          if (!held) made.lock.on.click();
          const across = field === "Width" ? "Height" : field === "Height" ? "Width" : null;
          const before = across && made.fields[across].value;
          made.fields[field].value = value;
          made.fields[field].on[event]();
          const after = across && made.fields[across].value;
          sets.push({
            field,
            value,
            held,
            aspect: all.rectWidth / all.rectHeight,
            properties: made.set,
            // Where the other side was written, what it says now.
            other: across && held && made.set.length > 1 ? after : null,
            ...(across && before !== after && !held ? { moved: after } : {}),
          });
        }
      }
    }
  }

  const element = (selector) => ({ selector });
  const change = (targetId, property, previousValue, value) => ({ targetId, selector: null, property, previousValue, value });
  const annotations = [
    [["element_a", "#go"], ["element_b", null]].map(([id, selector]) => ({ id, element: element(selector) })),
    [{ id: "element_a", element: element("div > p") }],
    [{ id: "element_a", element: element("#go") }],
  ];
  const changes = [
    [change("element_a", "color", "rgb(0, 0, 0)", "red"), change("element_b", "gap", "", "4px")],
    [change("element_a", "line-height", `${"x".repeat(7_999)}👍`, `${"y".repeat(9_000)}`)],
    Array.from({ length: 205 }, (_, n) => change("element_a", "padding", "0px", `${n}px`)),
  ];
  const recordCases = annotations.map((targets, at) => {
    const told = changes[at];
    const styleChanges = told.map((one) => ({
      ...one,
      selector: targets.find((target) => target.id === one.targetId)?.element.selector ?? null,
    }));
    const made = previewAnnotationContextRecord({
      id: "annotation",
      pageUrl: "",
      pageTitle: null,
      comment: "",
      elements: targets,
      regions: [],
      strokes: [],
      styleChanges,
    });
    return {
      record: { elements: targets.map((target) => target.element), elementIds: targets.map((target) => target.id) },
      changes: told,
      styleChanges: made.styleChanges,
      styleChangeDetails: made.styleChangeDetails,
    };
  });

  mkdirSync(new URL("expected", import.meta.url), { recursive: true });
  writeFileSync(
    new URL("expected/browser_styles.json", import.meta.url),
    `${JSON.stringify({ shown, sets, records: recordCases }, null, 1)}\n`,
  );
} finally {
  rmSync(dir, { recursive: true, force: true });
}

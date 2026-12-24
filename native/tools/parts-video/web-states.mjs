// The web app's own switch and checkbox in each state that the gallery draws ours in, a picture
// each under the same name. What a pointer or a key would do is forced on the element.
//
//   node web-states.mjs --repo <checkout> [--ref <commit>] --out <directory>
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { parseArgs } from "node:util";

import { bundle, sourceAt } from "./bundle.mjs";
import { openBrowser } from "./cdp.mjs";

const { values } = parseArgs({
  options: {
    repo: { type: "string" },
    ref: { type: "string", default: "6deba9acf3" },
    out: { type: "string" },
  },
});

const LOOKS = {
  rest: [],
  pointer: ["hover"],
  pressed: ["hover", "active"],
  keys: ["focus", "focus-visible"],
  disabled: [],
  "disabled-pointer": ["hover"],
};
const stories = [];
// The web app has two sizes of the switch; the gallery's third one has nothing to stand beside.
for (const [called, size] of [["usual", "default"], ["small", "sm"]]) {
  for (const value of ["off", "on", "mixed"]) {
    for (const look of Object.keys(LOOKS)) {
      stories.push({ name: `switch-${called}-${value}-${look}`, part: "switch", size, value, look, width: 56, height: 36 });
    }
  }
}
for (const value of ["off", "on", "mixed"]) {
  for (const look of Object.keys(LOOKS)) stories.push({ name: `checkbox-${value}-${look}`, part: "checkbox", value, look, width: 40, height: 36 });
}

const { script, style } = await sourceAt(values.repo, values.ref, (source) =>
  bundle({
    packages: values.repo,
    source,
    files: ["components/ui/switch.tsx", "components/ui/checkbox.tsx"],
    entry: `import { createRoot } from "react-dom/client";
import { flushSync } from "react-dom";
import { Switch } from ${JSON.stringify(join(source, "components", "ui", "switch.tsx"))};
import { Checkbox } from ${JSON.stringify(join(source, "components", "ui", "checkbox.tsx"))};
const stories = ${JSON.stringify(stories)};
function One({ story }) {
  const shared = { "data-story": story.name, "aria-label": story.name, disabled: story.look.startsWith("disabled") };
  if (story.part === "switch") {
    return <Switch {...shared} size={story.size} checked={story.value === "on"} mixed={story.value === "mixed"} />;
  }
  return <Checkbox {...shared} checked={story.value === "on"} indeterminate={story.value === "mixed"} />;
}
flushSync(() => createRoot(document.getElementById("root")).render(stories.map((story) => (
  <div className="box" key={story.name} style={{ width: story.width, height: story.height }}><One story={story} /></div>
))));
`,
  }),
);

const page = (dark) => `<!doctype html><html class="${dark ? "dark" : ""}"><meta charset="utf-8"><style>
${style}
html,body{margin:0;background:var(--background);color:var(--foreground)}
#root{display:flex;flex-wrap:wrap}
.box{box-sizing:border-box;padding:8px;display:flex;align-items:flex-start}
</style><div id="root"></div><script>
${script}
window.loaded = true;
</script>`;

mkdirSync(values.out, { recursive: true });
const browser = await openBrowser();
try {
  for (const theme of ["light", "dark"]) {
    // As wide as a desktop window, which the components size themselves by.
    const tab = await browser.page(page(theme === "dark"), 1200, 800);
    await tab.call("DOM.enable");
    await tab.call("CSS.enable");
    const { root } = await tab.call("DOM.getDocument", { depth: -1 });
    for (const story of stories) {
      const { nodeId } = await tab.call("DOM.querySelector", { nodeId: root.nodeId, selector: `[data-story="${story.name}"]` });
      await tab.call("CSS.forcePseudoState", { nodeId, forcedPseudoClasses: LOOKS[story.look] });
    }
    // Longer than any of their transitions.
    await new Promise((done) => setTimeout(done, 800));
    for (const story of stories) {
      const box = await tab.evaluate(`(() => {
        const box = document.querySelector('[data-story="${story.name}"]').closest(".box").getBoundingClientRect();
        return { x: box.x, y: box.y, width: box.width, height: box.height };
      })()`);
      writeFileSync(join(values.out, `${story.name}.${theme}.png`), await tab.picture(box));
    }
  }
  console.log(`web: ${stories.length * 2} pictures`);
} finally {
  await browser.close();
}

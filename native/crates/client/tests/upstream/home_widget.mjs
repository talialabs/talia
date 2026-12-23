// Writes expected/home_widget.json: which tool calls the web app shows as a saved home screen
// widget (`homeWidgetIdFromToolItem`), for `src/html.rs`.
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { withPackages } from "./web.mjs";

const PROGRAM = `export { homeWidgetIdFromToolItem } from "./src/toolOutput.ts";`;

const NAMES = [
  "t3_widget_set", "mcp__t3-code__t3_widget_set", "mcp__t3_code__t3_widget_set", "t3-code.t3_widget_set",
  "t3-code_t3_widget_set", "mcp__t3-code__t3_widget_set completed", "execute", "widget_set",
  "mcp__other__t3_widget_set", "t3_widget_list",
];
const OUTPUTS = [
  { homeWidgetId: "w1" }, { widget: { id: "w1" } }, { homeWidgetId: "  " }, { homeWidgetId: 4 }, {},
  { homeWidgetId: "w1", isError: true },
];

await withPackages(async (dir) => {
  const folder = join(dir, "packages/shared");
  writeFileSync(join(folder, "web_widget.ts"), PROGRAM);
  const web = await import(pathToFileURL(join(folder, "web_widget.ts")).href);
  const cases = NAMES.flatMap((toolName) =>
    OUTPUTS.map((output) => ({
      toolName,
      output,
      widget: web.homeWidgetIdFromToolItem({ toolName, output }) !== undefined,
    })),
  );
  const lines = cases.map((one) => `  ${JSON.stringify(one)}`).join(",\n");
  writeFileSync(new URL("expected/home_widget.json", import.meta.url), `[\n${lines}\n]\n`);
});

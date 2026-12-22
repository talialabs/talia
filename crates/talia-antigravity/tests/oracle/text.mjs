// Writes tests/fixtures/text.json: for which contents of a profile's `config`
// folder upstream lets Antigravity write short texts.
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { bare, crate, load } from "./upstream.mjs";

const Effect = await bare("effect/Effect");
const NodeServices = await bare("@effect/platform-node/NodeServices");
const Config = await load("apps/server/src/provider/acp/AntigravityConfig.ts");

const cases = [];
const test = (name, files) => cases.push({ name, files });
test("no config folder", {});
for (const file of ["hooks.json", "mcp_config.json"]) {
  const key = file === "hooks.json" ? "hooks" : "mcpServers";
  const other = key === "hooks" ? "mcpServers" : "hooks";
  for (const [name, contents] of [
    ["empty", ""],
    ["blank", " \n\t "],
    ["an empty object", "{}"],
    ["an empty part", `{"${key}":{}}`],
    ["a part", `{"${key}":{"one":{}}}`],
    ["a part that is null", `{"${key}":null}`],
    ["null beside something", `{"${key}":null,"other":1}`],
    ["a part that is a list", `{"${key}":[]}`],
    ["a part that is a word", `{"${key}":"no"}`],
    ["something else", `{"${other}":{}}`],
    ["an empty part beside something", `{"${key}":{},"version":2}`],
    ["a list", "[]"],
    ["a word", '"no"'],
    ["nothing", "null"],
    ["not JSON", "{"],
    ["a comment", "{} // none"],
    ["too long", `{}${" ".repeat(64_000)}`],
    ["as long as it may be", `{}${" ".repeat(63_998)}`],
    ["a folder", null],
  ]) {
    test(`${file}: ${name}`, { [file]: contents });
  }
}
test("hooks beside an empty list of servers", { "hooks.json": '{"hooks":{"a":1}}', "mcp_config.json": "" });
test("servers beside no hooks", { "hooks.json": "{}", "mcp_config.json": '{"mcpServers":{"a":{}}}' });

for (const item of cases) {
  const profile = fs.mkdtempSync(path.join(os.tmpdir(), "text-"));
  for (const [name, contents] of Object.entries(item.files)) {
    const file = path.join(profile, "config", name);
    fs.mkdirSync(contents === null ? file : path.dirname(file), { recursive: true });
    if (contents !== null) fs.writeFileSync(file, contents);
  }
  item.available = await Effect.runPromise(
    Config.isAntigravityTextGenerationAvailable(profile).pipe(Effect.provide(NodeServices.layer)),
  );
  // A long run of spaces is written as how many there are.
  for (const [name, contents] of Object.entries(item.files)) {
    const long = contents?.match(/ {9999,}$/);
    if (long) item.files[name] = { before: contents.slice(0, long.index), spaces: long[0].length };
  }
  fs.rmSync(profile, { recursive: true, force: true });
}
fs.writeFileSync(path.join(crate, "tests/fixtures/text.json"), `${JSON.stringify(cases, null, 1)}\n`);
